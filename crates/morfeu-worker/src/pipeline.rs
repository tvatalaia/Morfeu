//! Montagem do pipeline do canal encoder (ARCHITECTURE §3.2), sempre pela API do
//! GStreamer, nunca por texto de `gst-launch` (`SECURITY_AND_COMPLIANCE.md` §6, A03).
//!
//! ```text
//! fonte ─probe─┐
//!              ├─ fallbackswitch (vivo → congelado → slate) ─ tee ─┬─ codificador ─ mux ─ tee ─┬─ UDP/RTP
//! congelado ───┤                                                   └─ miniatura    (PCR 35 ms) └─ ...
//! slate ───────┘
//! ```

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use morfeu_core::capacity::{resolve_encoder, Encoder, Gpu, Hardware};
use morfeu_core::state::ChannelEvent;
use morfeu_proto::config::{
    AfterFreeze, AudioCodec, AudioTrack, ChannelType, LatencyMode, RateControl, Scan, VideoCodec,
    VideoConfig, VideoProfile,
};
use morfeu_proto::io::Input;
use morfeu_proto::worker::WorkerConfig;

use crate::shared::{lock, Shared};

/// Intervalo de PCR fixo (ADR-006, achado A1 da PoC).
pub const PCR_INTERVAL_MS: u32 = 35;
/// Espera do `fallbackswitch` antes de trocar de fonte (achado A3 da PoC).
pub const SWITCH_TIMEOUT_MS: u64 = 300;
/// Tamanho da miniatura.
pub const THUMB_SIZE: (i32, i32) = (320, 180);

/// Erro de montagem.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// Configuração que o worker ainda não suporta.
    #[error("não suportado: {0}")]
    Unsupported(String),
    /// Elemento GStreamer ausente nesta máquina.
    #[error("elemento GStreamer \"{0}\" não está instalado")]
    Missing(String),
    /// Erro do GStreamer.
    #[error("GStreamer: {0}")]
    Gst(String),
}

impl From<glib::BoolError> for BuildError {
    fn from(e: glib::BoolError) -> Self {
        Self::Gst(e.to_string())
    }
}

impl From<gst::PadLinkError> for BuildError {
    fn from(e: gst::PadLinkError) -> Self {
        Self::Gst(format!("falha ao ligar pads: {e:?}"))
    }
}

/// Pipeline montado.
#[derive(Debug)]
pub struct Built {
    /// Pipeline.
    pub pipeline: gst::Pipeline,
    /// Fonte do congelamento (alimentada pelo runtime).
    pub freeze_src: gst_app::AppSrc,
    /// Duração de um quadro.
    pub frame_duration: std::time::Duration,
}

pub(crate) fn make(factory: &str, name: &str) -> Result<gst::Element, BuildError> {
    gst::ElementFactory::make(factory)
        .name(name)
        .build()
        .map_err(|_| BuildError::Missing(factory.to_string()))
}

pub(crate) fn i32_of(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

pub(crate) fn link(a: &gst::Element, b: &gst::Element) -> Result<(), BuildError> {
    a.link(b)
        .map_err(|_| BuildError::Gst(format!("falha ao ligar {} → {}", a.name(), b.name())))
}

pub(crate) fn chain(pipeline: &gst::Pipeline, els: &[&gst::Element]) -> Result<(), BuildError> {
    pipeline.add_many(els.iter().copied())?;
    for w in els.windows(2) {
        link(w[0], w[1])?;
    }
    Ok(())
}

pub(crate) fn leaky_queue(name: &str, max_buffers: u32) -> Result<gst::Element, BuildError> {
    let q = make("queue", name)?;
    q.set_property_from_str("leaky", "downstream");
    q.set_property("max-size-buffers", max_buffers);
    q.set_property("max-size-bytes", 0u32);
    q.set_property("max-size-time", 0u64);
    Ok(q)
}

/// Caps de vídeo cru do canal: sempre 4:2:0 (I420), achado A2 da PoC.
fn video_caps(v: &VideoConfig) -> gst::Caps {
    let mut b = gst::Caps::builder("video/x-raw")
        .field("format", "I420")
        .field("width", i32_of(v.width))
        .field("height", i32_of(v.height))
        .field(
            "framerate",
            gst::Fraction::new(i32_of(v.fps.num), i32_of(v.fps.den)),
        )
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1));
    if v.scan == Scan::Interlaced {
        b = b
            .field("interlace-mode", "interleaved")
            .field("field-order", "top-field-first");
    }
    b.build()
}

pub(crate) fn audio_caps(channels: i32) -> gst::Caps {
    gst::Caps::builder("audio/x-raw")
        .field("format", "S16LE")
        .field("layout", "interleaved")
        .field("rate", 48_000i32)
        .field("channels", channels)
        .build()
}

/// Hardware visto por este worker.
fn hardware(emulation: bool) -> Hardware {
    let gpu = (!emulation && gst::ElementFactory::find("nvh264enc").is_some()).then_some(Gpu {
        nvenc_max_sessions: None,
        // conservador até o T1.7 confirmar (ADR-005)
        nvenc_interlaced: false,
    });
    Hardware {
        cpu_cores: 1.0,
        gpu,
    }
}

/// Codificador de vídeo que este canal usa (`nvenc`, `x264`, `x265`); `None` no decoder.
pub(crate) fn encoder_in_use(cfg: &WorkerConfig) -> Option<String> {
    if cfg.spec.channel_type == ChannelType::Decoder {
        return None;
    }
    Some(
        match resolve_encoder(&cfg.spec.config.video, &hardware(cfg.emulation)) {
            Encoder::Nvenc => "nvenc",
            Encoder::X264 => "x264",
            Encoder::X265 => "x265",
        }
        .to_string(),
    )
}

/// Monta o pipeline do canal.
///
/// # Errors
/// [`BuildError`] quando falta elemento ou a configuração não é suportada.
pub fn build(cfg: &WorkerConfig, sh: &Arc<Shared>) -> Result<Built, BuildError> {
    if cfg.spec.channel_type == ChannelType::Decoder {
        return crate::decoder::build(cfg, sh);
    }
    let transcoder = cfg.spec.channel_type == ChannelType::Transcoder;
    let c = &cfg.spec.config;
    let pipeline = gst::Pipeline::with_name(&format!("canal-{}", cfg.channel_id));
    let caps = video_caps(&c.video);
    let frame_duration = std::time::Duration::from_secs_f64(1.0 / c.video.fps.as_f64());

    *lock(&sh.captions) = Some(Arc::new(crate::captions::Presence::new(
        c.captions.absence_alarm_s,
    )));
    let live_out = if transcoder {
        crate::transcoder::video_in(cfg, &pipeline, &caps)?
    } else {
        live_video_source(cfg, &pipeline, &caps, sh)?
    };
    // legenda automática (Calíope): entra no vídeo ao vivo, antes da troca para o congelado
    crate::autocap::install(cfg, &live_out, sh)?;
    let (vswitch, freeze_src) = video_sources(cfg, &pipeline, &live_out, &caps, sh)?;

    // ---------------------------------------------------------------- vídeo: tee → codificador + miniatura
    let vtee = make("tee", "vtee")?;
    vtee.set_property("allow-not-linked", true);
    pipeline.add(&vtee)?;
    link(&vswitch, &vtee)?;

    let mux = make("mpegtsmux", "mux")?;
    mux.set_property("alignment", 7i32);
    mux.set_property("bitrate", u64::from(c.ts.mux_rate_kbps) * 1000);
    // ticks de 90 kHz (ADR-006); o mapa de programas precisa existir antes de pedir os pads
    mux.set_property("pcr-interval", PCR_INTERVAL_MS * 90);
    mux.set_property("prog-map", program_map(c));
    // SCTE-35 (M9): o mux declara o PID na PMT (tipo 0x86, CUEI) e manda splice_null
    if let (true, Some(pid)) = (c.scte.enabled(), c.ts.scte35_pid) {
        mux.set_property("scte-35-pid", u32::from(pid));
        // batimento (splice_null) a cada 2 s: o PID nunca fica mudo (TR 101 290 1.6)
        mux.set_property("scte-35-null-interval", 2u32 * 90_000);
        let scte = crate::scte::Scte::new(pid, c.ts.service_id, &pipeline, c.scte.auto_return);
        scte.install(&mux);
        *lock(&sh.scte) = Some(scte);
    }
    pipeline.add(&mux)?;

    let enc_tail = video_encoder(cfg, &pipeline)?;
    if let (Some(s), Some(venc)) = (lock(&sh.scte).as_ref(), pipeline.by_name("venc")) {
        lock(&s.encoders).push(venc);
    }
    let vq = make("queue", "vq_enc")?;
    pipeline.add(&vq)?;
    link(&vtee, &vq)?;
    link(&vq, &enc_tail.0)?;
    let sh_f = Arc::clone(sh);
    enc_tail
        .0
        .static_pad("sink")
        .ok_or_else(|| BuildError::Gst("codificador sem sink".into()))?
        .add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            sh_f.count_frame();
            gst::PadProbeReturn::Ok
        });
    let vpad = mux
        .request_pad_simple(&format!("sink_{}", c.ts.video_pid))
        .ok_or_else(|| BuildError::Gst("pad de vídeo do mux".into()))?;
    enc_tail
        .1
        .static_pad("src")
        .ok_or_else(|| BuildError::Gst("parser sem src".into()))?
        .link(&vpad)?;

    thumbnail_branch(cfg, &pipeline, &vtee)?;

    // ---------------------------------------------------------------- áudio
    audio_tracks(cfg, &pipeline, &mux, sh, transcoder)?;

    install_ts_fix(&mux, c)?;
    announce_on_mux(&mux, sh)?;

    let ttee = ts_tee(&pipeline, &mux)?;
    // programa 1seg (PIP): mesma imagem e áudio, num TS próprio
    let oneseg_ts = match &c.oneseg {
        Some(o) => Some(crate::oneseg::build(cfg, o, &pipeline, &vtee)?),
        None => None,
    };
    let taps = crate::outputs::Taps {
        pipeline: pipeline.clone(),
        ts: Some(ttee),
        ts_oneseg: oneseg_ts,
        video: vtee.clone(),
        audio: pipeline.by_name("a0_rawtee"),
        fps: c.video.fps,
        audio_kbps: c.audio.first().and_then(|a| a.bitrate_kbps).unwrap_or(128),
    };
    let mut outs = crate::outputs::Outputs::new(taps, cfg);
    outs.build_all(sh);
    *lock(&sh.outputs) = Some(outs);

    if transcoder {
        let (video, audio) = crate::transcoder::appsrcs(&pipeline)?;
        let rx =
            crate::decoder::Receiver::new(cfg, video, audio, sh, crate::decoder::input_key(cfg)?);
        lock(&sh.side_threads).push(rx.spawn());
    }

    Ok(Built {
        pipeline,
        freeze_src,
        frame_duration,
    })
}

/// Primeiro pacote na saída do mux = pipeline no ar.
/// Ajuste do TS para o perfil ISDB-Tb e para PCR em PID próprio (ADR-007), na saída do mux.
fn install_ts_fix(
    mux: &gst::Element,
    c: &morfeu_proto::config::ChannelConfig,
) -> Result<(), BuildError> {
    match ts_fix_config(c) {
        Some(f) => install_fix(mux, f),
        None => Ok(()),
    }
}

/// Aplica o ajuste de TS (`TsFix`) em tudo que sai do mux.
pub(crate) fn install_fix(
    mux: &gst::Element,
    fix_cfg: morfeu_core::tsfix::FixConfig,
) -> Result<(), BuildError> {
    let fix = std::sync::Mutex::new(morfeu_core::tsfix::TsFix::new(fix_cfg));
    mux.static_pad("src")
        .ok_or_else(|| BuildError::Gst("mux sem src".into()))?
        .add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, info| {
                let mut f = lock(&fix);
                match info.data {
                    Some(gst::PadProbeData::Buffer(ref mut buf)) => {
                        if let Ok(mut map) = buf.make_mut().map_writable() {
                            f.process(map.as_mut_slice());
                        }
                    }
                    Some(gst::PadProbeData::BufferList(ref mut list)) => {
                        list.make_mut().foreach_mut(|mut buf, _| {
                            if let Ok(mut map) = buf.make_mut().map_writable() {
                                f.process(map.as_mut_slice());
                            }
                            std::ops::ControlFlow::Continue(Some(buf))
                        });
                    }
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
    Ok(())
}

/// O que ajustar no TS deste canal; `None` quando a saída do `mpegtsmux` já serve.
#[must_use]
pub fn ts_fix_config(
    c: &morfeu_proto::config::ChannelConfig,
) -> Option<morfeu_core::tsfix::FixConfig> {
    let ts = &c.ts;
    if !ts.isdb_tb && ts.pcr_pid == ts.video_pid {
        return None;
    }
    let mut tags: Vec<(u16, u8)> = Vec::new();
    if ts.isdb_tb {
        tags.extend(ts.video_component_tag.map(|t| (ts.video_pid, t)));
        tags.extend(
            c.audio
                .iter()
                .filter_map(|a| a.component_tag.map(|t| (a.pid, t))),
        );
    }
    // legenda ABNT: só no perfil e com legenda chegando no vídeo (SEI A/53): a da
    // entrada ou a automática
    let caption_pid = ts
        .caption_pid
        .filter(|_| ts.isdb_tb && c.captions_in_video());
    if let Some(pid) = caption_pid {
        tags.push((pid, ts.caption_component_tag.unwrap_or(0x30)));
    }
    Some(morfeu_core::tsfix::FixConfig {
        pmt_pid: ts.pmt_pid,
        video_pid: ts.video_pid,
        pcr_pid: ts.pcr_pid,
        latm_pids: if ts.isdb_tb {
            c.audio.iter().map(|a| a.pid).collect()
        } else {
            Vec::new()
        },
        component_tags: tags,
        bitrate_bps: u64::from(ts.mux_rate_kbps) * 1000,
        caption_pid,
    })
}

fn announce_on_mux(mux: &gst::Element, sh: &Arc<Shared>) -> Result<(), BuildError> {
    let sh_up = Arc::clone(sh);
    let fired = std::sync::atomic::AtomicBool::new(false);
    mux.static_pad("src")
        .ok_or_else(|| BuildError::Gst("mux sem src".into()))?
        .add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, _| {
                if !fired.swap(true, Ordering::SeqCst) {
                    let input_present = sh_up.input_present.load(Ordering::SeqCst);
                    sh_up.transition(ChannelEvent::PipelineUp { input_present }, None);
                }
                gst::PadProbeReturn::Ok
            },
        );

    Ok(())
}

/// Faixas de áudio; no transcoder, todas partem do áudio recebido.
fn audio_tracks(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    mux: &gst::Element,
    sh: &Arc<Shared>,
    transcoder: bool,
) -> Result<(), BuildError> {
    let rx_audio = if transcoder {
        Some(crate::transcoder::audio_in(pipeline)?)
    } else {
        None
    };
    // encoder com entrada SDI de verdade: o áudio embutido da DeckLink, uma fonte só
    // para todas as faixas (cada faixa escolhe os pares dela)
    let sdi_audio = if !transcoder && !cfg.emulation {
        Some(sdi_audio_in(cfg, pipeline)?)
    } else {
        None
    };
    for (i, t) in cfg.spec.config.audio.iter().enumerate() {
        let from = match (&sdi_audio, &rx_audio) {
            (Some(sdi), _) => AudioIn::Sdi(sdi),
            (None, Some(tee)) => AudioIn::Received(tee),
            (None, None) => AudioIn::Generated,
        };
        audio_track(cfg, pipeline, mux, i, t, sh, &from)?;
    }
    crate::autocap::tap_audio(pipeline, sh)?;
    Ok(())
}

/// De onde vem o áudio de uma faixa.
enum AudioIn<'a> {
    /// Emulação: tom de teste.
    Generated,
    /// Transcoder: o áudio recebido.
    Received(&'a gst::Element),
    /// Encoder: o áudio embutido no SDI.
    Sdi(&'a SdiAudio),
}

/// Áudio embutido no SDI (DeckLink): `decklinkaudiosrc` → `tee`.
struct SdiAudio {
    tee: gst::Element,
    /// Canais pedidos à placa (8 ou 16).
    channels: u32,
}

/// Quantos canais pedir à placa para caber o maior par usado (8 ou 16; pares 1 a 8).
fn sdi_channels(audio: &[AudioTrack]) -> u32 {
    let max_pair = audio
        .iter()
        .flat_map(|t| t.pairs.iter().copied())
        .max()
        .unwrap_or(1);
    if max_pair <= 4 {
        8
    } else {
        16
    }
}

/// Matriz do `audioconvert` que tira os pares escolhidos (1 = canais 1 e 2) dos
/// `total` canais da placa: uma linha por canal de saída, uma coluna por canal de entrada.
fn pair_matrix(pairs: &[u8], total: u32) -> Vec<Vec<f32>> {
    let mut rows = Vec::new();
    for &p in pairs {
        for side in 0..2u32 {
            let src = (u32::from(p.max(1)) - 1) * 2 + side;
            rows.push(
                (0..total)
                    .map(|c| if c == src { 1.0 } else { 0.0 })
                    .collect(),
            );
        }
    }
    rows
}

fn sdi_audio_in(cfg: &WorkerConfig, pipeline: &gst::Pipeline) -> Result<SdiAudio, BuildError> {
    let Input::Sdi { sdi_port_id } = &cfg.spec.input else {
        return Err(BuildError::Unsupported("encoder exige entrada SDI".into()));
    };
    let channels = sdi_channels(&cfg.spec.config.audio);
    // ⚠️ caminho de produção: validado só no servidor (T4.10)
    let src = make("decklinkaudiosrc", "sdi_audio_src")?;
    select_decklink(&src, cfg, sdi_port_id)?;
    src.set_property_from_str("connection", "embedded");
    src.set_property_from_str("channels", &channels.to_string());
    let conv = make("audioconvert", "sdi_audio_conv")?;
    let tee = make("tee", "sdi_audio_tee")?;
    tee.set_property("allow-not-linked", true);
    chain(pipeline, &[&src, &conv, &tee])?;
    Ok(SdiAudio { tee, channels })
}

/// Liga uma faixa aos pares dela no áudio do SDI.
fn sdi_audio_track_source(
    pipeline: &gst::Pipeline,
    sdi: &SdiAudio,
    pairs: &[u8],
    live_caps: &gst::Element,
    n: &dyn Fn(&str) -> String,
) -> Result<(), BuildError> {
    let q = make("queue", &n("sdiq"))?;
    let pick = make("audioconvert", &n("pairs"))?;
    let matrix = gst::Array::new(
        pair_matrix(pairs, sdi.channels)
            .into_iter()
            .map(|row| gst::Array::new(row).to_send_value()),
    );
    pick.set_property("mix-matrix", &matrix);
    let res = make("audioresample", &n("sdires"))?;
    pipeline.add_many([&q, &pick, &res])?;
    sdi.tee.link(&q)?;
    gst::Element::link_many([&q, &pick, &res, live_caps])?;
    Ok(())
}

/// Três fontes de vídeo no `fallbackswitch`: ao vivo (0), congelado (1), slate (2).
pub(crate) fn video_sources(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    live_out: &gst::Element,
    caps: &gst::Caps,
    sh: &Arc<Shared>,
) -> Result<(gst::Element, gst_app::AppSrc), BuildError> {
    let vswitch = make("fallbackswitch", "vswitch")?;
    vswitch.set_property("timeout", SWITCH_TIMEOUT_MS * 1_000_000);
    vswitch.set_property("immediate-fallback", true);
    pipeline.add(&vswitch)?;

    // com a legenda automática ligada, a legenda dos quadros (a do sinal ou a gerada,
    // conforme o modo) segue para o codificador
    let keep_cc = cfg.spec.config.captions_in_video();
    install_live_probe(live_out, sh, keep_cc);
    connect_switch(pipeline, live_out, &vswitch, 0, "vq_live")?;

    let freeze_src = gst_app::AppSrc::builder()
        .name("freeze")
        .caps(caps)
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .max_buffers(2)
        .build();
    pipeline.add(&freeze_src)?;
    connect_switch(pipeline, freeze_src.upcast_ref(), &vswitch, 1, "vq_freeze")?;

    let slate_out = slate_source(cfg, pipeline, caps)?;
    connect_switch(pipeline, &slate_out, &vswitch, 2, "vq_slate")?;

    let sh_sw = Arc::clone(sh);
    vswitch.connect_notify(Some("active-pad"), move |el, _| {
        let pad: Option<gst::Pad> = el.property("active-pad");
        let live = pad.is_some_and(|p| p.name() == "sink_0");
        let was = sh_sw.input_present.swap(live, Ordering::SeqCst);
        // durante a partida só registra a presença; o estado sai do PipelineUp
        if was != live && sh_sw.state() != morfeu_proto::state::ChannelState::Starting {
            if live {
                sh_sw.transition(ChannelEvent::InputRestored, None);
            } else {
                sh_sw.transition(
                    ChannelEvent::InputLost,
                    Some("entrada sem sinal; no ar com congelamento/slate".into()),
                );
            }
        }
    });

    Ok((vswitch, freeze_src))
}

/// `tee` depois do mux (as saídas de TS se ligam nele) e um descarte que mantém o
/// ritmo do canal mesmo sem saídas ligadas.
pub(crate) fn ts_tee_named(
    pipeline: &gst::Pipeline,
    mux: &gst::Element,
    prefix: &str,
) -> Result<gst::Element, BuildError> {
    let ttee = make("tee", &format!("{prefix}ttee"))?;
    ttee.set_property("allow-not-linked", true);
    pipeline.add(&ttee)?;
    link(mux, &ttee)?;
    let q = leaky_queue(&format!("{prefix}q_null"), 64)?;
    let sink = make("fakesink", &format!("{prefix}null_out"))?;
    sink.set_property("sync", true);
    chain(pipeline, &[&q, &sink])?;
    link(&ttee, &q)?;
    Ok(ttee)
}

fn ts_tee(pipeline: &gst::Pipeline, mux: &gst::Element) -> Result<gst::Element, BuildError> {
    ts_tee_named(pipeline, mux, "")
}

/// Service ID, PID da PMT e PCR no vídeo (`mpegtsmux` prog-map).
fn program_map(c: &morfeu_proto::config::ChannelConfig) -> gst::Structure {
    let sid = i32::from(c.ts.service_id);
    let mut prog = gst::Structure::builder("program_map")
        .field(format!("sink_{}", c.ts.video_pid), sid)
        // o mux lê o PID da PMT como inteiro sem sinal; com i32 ele ignora em silêncio
        .field(format!("PMT_{sid}"), u32::from(c.ts.pmt_pid))
        .field(format!("PCR_{sid}"), format!("sink_{}", c.ts.video_pid));
    for t in &c.audio {
        prog = prog.field(format!("sink_{}", t.pid), sid);
    }
    prog.build()
}

pub(crate) fn connect_switch(
    pipeline: &gst::Pipeline,
    from: &gst::Element,
    switch: &gst::Element,
    priority: u32,
    qname: &str,
) -> Result<(), BuildError> {
    let q = make("queue", qname)?;
    pipeline.add(&q)?;
    link(from, &q)?;
    let pad = switch
        .request_pad_simple("sink_%u")
        .ok_or_else(|| BuildError::Gst("pad do fallbackswitch".into()))?;
    pad.set_property("priority", priority);
    q.static_pad("src")
        .ok_or_else(|| BuildError::Gst("fila sem src".into()))?
        .link(&pad)?;
    Ok(())
}

/// Fonte ao vivo: barras animadas na emulação; DeckLink em produção.
fn live_video_source(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    caps: &gst::Caps,
    sh: &Arc<Shared>,
) -> Result<gst::Element, BuildError> {
    let filter = make("capsfilter", "live_caps")?;
    filter.set_property("caps", caps);
    let c = &cfg.spec.config;
    if cfg.emulation {
        let src = make("videotestsrc", "live_src")?;
        src.set_property("is-live", true);
        src.set_property_from_str("pattern", "ball");
        chain(pipeline, &[&src, &filter])?;
        // a emulação "recebe" uma legenda de teste quando o canal repassa CC (T10.1)
        if c.captions.passthrough_608_708 {
            return crate::captions::emulated_source(pipeline, &filter, c.video.fps, sh);
        }
        return Ok(filter);
    }
    let Input::Sdi { sdi_port_id } = &cfg.spec.input else {
        return Err(BuildError::Unsupported("encoder exige entrada SDI".into()));
    };
    // ⚠️ caminho de produção: validado só no servidor (T4.10)
    let src = make("decklinkvideosrc", "live_src")?;
    select_decklink(&src, cfg, sdi_port_id)?;
    src.set_property_from_str("connection", "sdi");
    src.set_property_from_str("mode", "auto");
    // CEA-608/708 da VANC vira GstVideoCaptionMeta, que o x264enc grava como SEI A/53
    src.set_property("output-cc", c.captions.passthrough_608_708);
    let conv = make("videoconvert", "live_conv")?;
    let scale = make("videoscale", "live_scale")?;
    chain(pipeline, &[&src, &conv, &scale, &filter])?;
    Ok(filter)
}

/// Aponta um elemento DeckLink para a placa da porta: pelo `persistent-id` quando a
/// detecção o gravou (não muda se a ordem das placas mudar), senão pelo número.
pub(crate) fn select_decklink(
    e: &gst::Element,
    cfg: &WorkerConfig,
    port: &str,
) -> Result<(), BuildError> {
    let (device, _) = parse_sdi_port(port)?;
    e.set_property("device-number", device);
    if let Some(pid) = cfg.sdi_persistent.get(port) {
        e.set_property("persistent-id", *pid);
    }
    Ok(())
}

pub(crate) fn parse_sdi_port(id: &str) -> Result<(i32, i32), BuildError> {
    id.strip_prefix("decklink:")
        .and_then(|r| r.split_once(':'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .ok_or_else(|| BuildError::Unsupported(format!("porta SDI inválida: {id}")))
}

/// Guarda o último quadro, marca a hora do último sinal e, na emulação, descarta
/// os quadros enquanto a "entrada" estiver desligada.
pub(crate) fn install_live_probe(el: &gst::Element, sh: &Arc<Shared>, passthrough: bool) {
    let sh = Arc::clone(sh);
    if let Some(pad) = el.static_pad("src") {
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if sh.emulation && !sh.emulated_input.load(Ordering::SeqCst) {
                return gst::PadProbeReturn::Drop;
            }
            if let Some(buf) = info.buffer_mut() {
                if crate::captions::has_captions(buf) {
                    let off = sh.emulation && !sh.emulated_captions.load(Ordering::SeqCst);
                    if passthrough && !off {
                        if let Some(p) = lock(&sh.captions).as_ref() {
                            p.seen();
                        }
                    } else {
                        crate::captions::strip(buf.make_mut());
                    }
                }
            }
            if let Some(buf) = info.buffer() {
                *lock(&sh.last_frame) = Some(buf.clone());
                *lock(&sh.last_live_at) = Some(Instant::now());
            }
            gst::PadProbeReturn::Ok
        });
    }
}

/// Slate: imagem do usuário ou barras de cor (ou preto).
pub(crate) fn slate_source(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    caps: &gst::Caps,
) -> Result<gst::Element, BuildError> {
    let filter = make("capsfilter", "slate_caps")?;
    filter.set_property("caps", caps);
    let black = cfg.spec.config.input_loss.then == AfterFreeze::Black;
    if let (Some(path), false) = (&cfg.slate_image, black) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let dec = match ext.as_str() {
            "png" => make("pngdec", "slate_dec")?,
            "jpg" | "jpeg" => make("jpegdec", "slate_dec")?,
            _ => return Err(BuildError::Unsupported("slate em PNG ou JPEG".into())),
        };
        let src = make("filesrc", "slate_file")?;
        src.set_property("location", path.to_string_lossy().to_string());
        let conv = make("videoconvert", "slate_conv")?;
        let scale = make("videoscale", "slate_scale")?;
        let freeze = make("imagefreeze", "slate_freeze")?;
        freeze.set_property("is-live", true);
        let rate = make("videorate", "slate_rate")?;
        chain(
            pipeline,
            &[&src, &dec, &conv, &scale, &freeze, &rate, &filter],
        )?;
    } else {
        let src = make("videotestsrc", "slate_src")?;
        src.set_property("is-live", true);
        src.set_property_from_str("pattern", if black { "black" } else { "smpte" });
        chain(pipeline, &[&src, &filter])?;
    }
    Ok(filter)
}

/// Codificador de vídeo; devolve (entrada, saída do parser).
fn video_encoder(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
) -> Result<(gst::Element, gst::Element), BuildError> {
    let v = &cfg.spec.config.video;
    let enc = match (resolve_encoder(v, &hardware(cfg.emulation)), v.codec) {
        (Encoder::X264, _) => x264(v, cfg.emulation)?,
        (Encoder::X265, _) => x265(v, cfg.emulation)?,
        (Encoder::Nvenc, VideoCodec::H264) => nvenc(v, "nvh264enc")?,
        (Encoder::Nvenc, VideoCodec::Hevc) => nvenc(v, "nvh265enc")?,
    };
    let (media, parser) = match v.codec {
        VideoCodec::H264 => ("video/x-h264", make("h264parse", "vparse")?),
        VideoCodec::Hevc => ("video/x-h265", make("h265parse", "vparse")?),
    };
    parser.set_property("config-interval", -1i32);
    let profile = match (v.codec, v.profile) {
        (VideoCodec::H264, VideoProfile::Baseline) => "constrained-baseline",
        (VideoCodec::H264, VideoProfile::Main) | (VideoCodec::Hevc, _) => "main",
        (VideoCodec::H264, VideoProfile::High) => "high",
    };
    let mut ecaps = gst::Caps::builder(media).field("profile", profile);
    if let Some(level) = &v.level {
        ecaps = ecaps.field("level", level.as_str());
    }
    let filter = make("capsfilter", "venc_caps")?;
    filter.set_property("caps", ecaps.build());
    chain(pipeline, &[&enc, &filter, &parser])?;
    Ok((enc, parser))
}

/// `speed-preset` do x264/x265: o escolhido no canal; em emulação nunca mais pesado que
/// `superfast` (notebook).
pub(crate) fn cpu_preset(v: &VideoConfig, emulation: bool) -> &'static str {
    use morfeu_proto::config::CpuUsage;
    match (emulation, v.cpu_usage) {
        (true, CpuUsage::Normal) => "superfast",
        (_, u) => u.preset(),
    }
}

fn x264(v: &VideoConfig, emulation: bool) -> Result<gst::Element, BuildError> {
    let e = make("x264enc", "venc")?;
    e.set_property("bitrate", v.bitrate_kbps);
    e.set_property("key-int-max", v.gop_frames);
    e.set_property("bframes", v.b_frames);
    e.set_property_from_str("speed-preset", cpu_preset(v, emulation));
    let low = v.latency_mode == LatencyMode::Low;
    if low {
        e.set_property_from_str("tune", "zerolatency");
    }
    e.set_property("vbv-buf-capacity", if low { 500u32 } else { 1000u32 });
    e.set_property("interlaced", v.scan == Scan::Interlaced);
    let opts = match v.rate_control {
        RateControl::Cbr => "nal-hrd=cbr:force-cfr=1".to_string(),
        RateControl::CappedVbr => format!(
            "vbv-maxrate={}:force-cfr=1",
            v.max_bitrate_kbps.unwrap_or(v.bitrate_kbps)
        ),
    };
    e.set_property("option-string", opts);
    Ok(e)
}

fn x265(v: &VideoConfig, emulation: bool) -> Result<gst::Element, BuildError> {
    let e = make("x265enc", "venc")?;
    e.set_property("bitrate", v.bitrate_kbps);
    e.set_property("key-int-max", i32_of(v.gop_frames));
    e.set_property_from_str("speed-preset", cpu_preset(v, emulation));
    if v.latency_mode == LatencyMode::Low {
        e.set_property_from_str("tune", "zerolatency");
    }
    e.set_property(
        "option-string",
        format!(
            "bframes={}:vbv-maxrate={}:vbv-bufsize={}",
            v.b_frames,
            v.peak_kbps(),
            v.peak_kbps()
        ),
    );
    Ok(e)
}

/// ⚠️ caminho de produção: validado só no servidor (T4.10).
fn nvenc(v: &VideoConfig, factory: &str) -> Result<gst::Element, BuildError> {
    let e = make(factory, "venc")?;
    e.set_property("bitrate", v.bitrate_kbps);
    e.set_property("gop-size", i32_of(v.gop_frames));
    e.set_property_from_str(
        "rc-mode",
        if v.rate_control == RateControl::Cbr {
            "cbr"
        } else {
            "vbr"
        },
    );
    if v.latency_mode == LatencyMode::Low {
        e.set_property("zerolatency", true);
    }
    Ok(e)
}

/// Faixa de áudio: fonte → troca para silêncio → medidor → codificador → mux.
fn audio_track(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    mux: &gst::Element,
    i: usize,
    t: &AudioTrack,
    sh: &Arc<Shared>,
    from: &AudioIn<'_>,
) -> Result<(), BuildError> {
    let channels = i32::try_from(t.pairs.len() * 2).unwrap_or(2);
    let caps = audio_caps(channels);
    let n = |s: &str| format!("a{i}_{s}");

    // fonte ao vivo
    let live_caps = make("capsfilter", &n("caps"))?;
    live_caps.set_property("caps", &caps);
    if let AudioIn::Received(tee) = from {
        // transcoder: todas as faixas partem do áudio recebido (o 1º do programa)
        pipeline.add(&live_caps)?;
        crate::transcoder::audio_track_source(pipeline, tee, &live_caps, &n)?;
    } else if let AudioIn::Sdi(sdi) = from {
        pipeline.add(&live_caps)?;
        sdi_audio_track_source(pipeline, sdi, &t.pairs, &live_caps, &n)?;
    } else if cfg.emulation {
        let src = make("audiotestsrc", &n("src"))?;
        src.set_property("is-live", true);
        src.set_property("freq", 440.0 * f64::from(u32::try_from(i + 1).unwrap_or(1)));
        src.set_property("volume", 0.25f64);
        let conv = make("audioconvert", &n("conv0"))?;
        chain(pipeline, &[&src, &conv, &live_caps])?;
        // emulação do silêncio (alarme AUDIO_SILENCIO): zera as amostras do tom
        let sh_m = Arc::clone(sh);
        if let Some(pad) = src.static_pad("src") {
            pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                if !sh_m.emulated_audio.load(Ordering::SeqCst) {
                    if let Some(buf) = info.buffer_mut() {
                        if let Ok(mut map) = buf.make_mut().map_writable() {
                            map.as_mut_slice().fill(0);
                        }
                    }
                }
                gst::PadProbeReturn::Ok
            });
        }
    } else {
        return Err(BuildError::Unsupported(
            "sem fonte de áudio para o canal".into(),
        ));
    }
    let sh_a = Arc::clone(sh);
    if let Some(pad) = live_caps.static_pad("src") {
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            if sh_a.emulation && !sh_a.emulated_input.load(Ordering::SeqCst) {
                gst::PadProbeReturn::Drop
            } else {
                gst::PadProbeReturn::Ok
            }
        });
    }

    let aswitch = make("fallbackswitch", &n("switch"))?;
    aswitch.set_property("timeout", SWITCH_TIMEOUT_MS * 1_000_000);
    aswitch.set_property("immediate-fallback", true);
    pipeline.add(&aswitch)?;
    connect_switch(pipeline, &live_caps, &aswitch, 0, &n("q_live"))?;

    let silence = make("audiotestsrc", &n("silence"))?;
    silence.set_property("is-live", true);
    silence.set_property_from_str("wave", "silence");
    let silence_caps = make("capsfilter", &n("silence_caps"))?;
    silence_caps.set_property("caps", &caps);
    chain(pipeline, &[&silence, &silence_caps])?;
    connect_switch(pipeline, &silence_caps, &aswitch, 1, &n("q_silence"))?;

    let level = make("level", &format!("level_{i}"))?;
    level.set_property("interval", 200_000_000u64);
    level.set_property("post-messages", true);
    let conv = make("audioconvert", &n("conv"))?;
    let resample = make("audioresample", &n("resample"))?;
    let (enc, he_caps, parse) = audio_encoder(pipeline, t, &n)?;
    enc.set_property("bitrate", i32_of(t.bitrate_kbps.unwrap_or(128) * 1000));
    let q_out = make("queue", &n("q_out"))?;
    // áudio cru para as saídas que codificam de novo (HLS)
    let rawtee = make("tee", &n("rawtee"))?;
    rawtee.set_property("allow-not-linked", true);
    let qenc = make("queue", &n("q_enc"))?;
    pipeline.add_many([
        &level, &rawtee, &qenc, &conv, &resample, &enc, &parse, &q_out,
    ])?;
    link(&aswitch, &level)?;
    gst::Element::link_many([&level, &rawtee, &qenc, &conv, &resample, &enc])?;
    match &he_caps {
        Some(c) => gst::Element::link_many([&enc, c, &parse])?,
        None => link(&enc, &parse)?,
    }
    link(&parse, &q_out)?;
    let pad = mux
        .request_pad_simple(&format!("sink_{}", t.pid))
        .ok_or_else(|| BuildError::Gst("pad de áudio do mux".into()))?;
    q_out
        .static_pad("src")
        .ok_or_else(|| BuildError::Gst("fila sem src".into()))?
        .link(&pad)?;
    Ok(())
}

/// Codificador da faixa: (codificador, caps do perfil HE-AAC, parser).
pub(crate) fn audio_encoder(
    pipeline: &gst::Pipeline,
    t: &AudioTrack,
    n: &dyn Fn(&str) -> String,
) -> Result<(gst::Element, Option<gst::Element>, gst::Element), BuildError> {
    Ok(match t.codec {
        AudioCodec::AacLc => (
            make("avenc_aac", &n("enc"))?,
            None,
            make("aacparse", &n("parse"))?,
        ),
        AudioCodec::Mp2 => (
            make("avenc_mp2", &n("enc"))?,
            None,
            make("mpegaudioparse", &n("parse"))?,
        ),
        AudioCodec::HeAacV1 | AudioCodec::HeAacV2 => {
            // fdkaacenc: plugin compilado no pacote (packaging/fdkaac, achados A8 e A14).
            // O perfil sai das caps pedidas logo depois do codificador.
            let enc = make("fdkaacenc", &n("enc"))?;
            let profile = if t.codec == AudioCodec::HeAacV1 {
                "he-aac-v1"
            } else {
                "he-aac-v2"
            };
            let caps = make("capsfilter", &n("enc_caps"))?;
            caps.set_property(
                "caps",
                gst::Caps::builder("audio/mpeg")
                    .field("mpegversion", 4i32)
                    .field("profile", profile)
                    // sem ADTS a negociação com o aacparse/mux falha
                    .field("stream-format", "adts")
                    .build(),
            );
            pipeline.add(&caps)?;
            (enc, Some(caps), make("aacparse", &n("parse"))?)
        }
        AudioCodec::Passthrough => {
            return Err(BuildError::Unsupported(
                "pass-through de áudio exige a DeckLink (T4.10)".into(),
            ));
        }
    })
}

/// Miniatura JPEG 1 vez por segundo, em baixa prioridade (fila com vazamento de 1 quadro).
pub(crate) fn thumbnail_branch(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    vtee: &gst::Element,
) -> Result<(), BuildError> {
    let q = leaky_queue("thumb_q", 1)?;
    let rate = make("videorate", "thumb_rate")?;
    rate.set_property("drop-only", true);
    rate.set_property("max-rate", 1i32);
    let scale = make("videoscale", "thumb_scale")?;
    let caps = make("capsfilter", "thumb_caps")?;
    caps.set_property(
        "caps",
        gst::Caps::builder("video/x-raw")
            .field("width", THUMB_SIZE.0)
            .field("height", THUMB_SIZE.1)
            .build(),
    );
    let jpeg = make("jpegenc", "thumb_jpeg")?;
    jpeg.set_property("quality", 70i32);
    let path = cfg.thumbnail_path();
    let tmp = path.with_extension("jpg.tmp");
    let sink = gst_app::AppSink::builder()
        .name("thumb_sink")
        .sync(false)
        .max_buffers(1)
        .drop(true)
        .callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(map) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                        // grava e renomeia: quem lê nunca vê um JPEG pela metade
                        if std::fs::write(&tmp, map.as_slice()).is_ok() {
                            let _ = std::fs::rename(&tmp, &path);
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        )
        .build();
    chain(
        pipeline,
        &[&q, &rate, &scale, &caps, &jpeg, sink.upcast_ref()],
    )?;
    link(vtee, &q)
}

#[cfg(test)]
mod sdi_audio_tests {
    use super::{pair_matrix, sdi_channels};
    use morfeu_proto::config::AudioTrack;

    fn track(pairs: &[u8]) -> AudioTrack {
        serde_json::from_value(
            serde_json::json!({"pairs": pairs, "codec": "aac_lc", "pid": 258, "lang": "por"}),
        )
        .unwrap()
    }

    #[test]
    fn matriz_de_pares_negocia_e_roda_no_gstreamer() {
        use gst::prelude::*;
        use gstreamer as gst;
        gst::init().unwrap();
        let p = gst::Pipeline::new();
        let src = gst::ElementFactory::make("audiotestsrc")
            .property("num-buffers", 20i32)
            .build()
            .unwrap();
        let caps8 = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("format", "S16LE")
                    .field("layout", "interleaved")
                    .field("rate", 48_000i32)
                    .field("channels", 8i32)
                    .field("channel-mask", gst::Bitmask::new(0))
                    .build(),
            )
            .build()
            .unwrap();
        let tee = gst::ElementFactory::make("tee").build().unwrap();
        p.add_many([&src, &caps8, &tee]).unwrap();
        gst::Element::link_many([&src, &caps8, &tee]).unwrap();
        let sdi = super::SdiAudio { tee, channels: 8 };
        for (i, pairs) in [vec![1u8], vec![2, 3]].iter().enumerate() {
            let caps = gst::ElementFactory::make("capsfilter")
                .property(
                    "caps",
                    super::audio_caps(i32::try_from(pairs.len() * 2).unwrap()),
                )
                .build()
                .unwrap();
            let sink = gst::ElementFactory::make("fakesink").build().unwrap();
            p.add_many([&caps, &sink]).unwrap();
            caps.link(&sink).unwrap();
            let n = |s: &str| format!("t{i}_{s}");
            super::sdi_audio_track_source(&p, &sdi, pairs, &caps, &n).unwrap();
        }
        p.set_state(gst::State::Playing).unwrap();
        let bus = p.bus().unwrap();
        let msg = bus
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(10),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("sem fim");
        p.set_state(gst::State::Null).unwrap();
        assert_eq!(msg.type_(), gst::MessageType::Eos, "{msg:?}");
    }

    #[test]
    fn pares_viram_canais_da_placa() {
        assert_eq!(sdi_channels(&[track(&[1]), track(&[2])]), 8);
        assert_eq!(sdi_channels(&[track(&[1]), track(&[5])]), 16);
        // par 2 = canais 3 e 4 (índices 2 e 3) de 8
        let m = pair_matrix(&[2], 8);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0], vec![0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(m[1], vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        // dois pares (1 e 3) viram 4 canais na faixa
        let m = pair_matrix(&[1, 3], 8);
        assert_eq!(m.len(), 4);
        assert!((m[2][4] - 1.0).abs() < f32::EPSILON);
        assert!((m[3][5] - 1.0).abs() < f32::EPSILON);
    }
}

#[cfg(test)]
mod cpu_tests {
    use super::cpu_preset;
    use morfeu_proto::config::{CpuUsage, VideoConfig};

    fn v(u: CpuUsage) -> VideoConfig {
        let mut v: VideoConfig = serde_json::from_value(serde_json::json!({
            "codec": "h264", "profile": "high", "width": 1920, "height": 1080,
            "fps": "30000/1001", "bitrate_kbps": 15000, "gop_frames": 30
        }))
        .unwrap();
        v.cpu_usage = u;
        v
    }

    #[test]
    fn uso_do_processador_vira_o_preset_do_x264() {
        assert_eq!(cpu_preset(&v(CpuUsage::Normal), false), "veryfast");
        assert_eq!(cpu_preset(&v(CpuUsage::Economico), false), "superfast");
        assert_eq!(cpu_preset(&v(CpuUsage::Minimo), false), "ultrafast");
        // emulação: nunca mais pesado que superfast
        assert_eq!(cpu_preset(&v(CpuUsage::Normal), true), "superfast");
        assert_eq!(cpu_preset(&v(CpuUsage::Minimo), true), "ultrafast");
        // canal antigo, sem o campo: padrão
        assert_eq!(v(CpuUsage::default()).cpu_usage, CpuUsage::Normal);
    }
}
