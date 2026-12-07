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
use morfeu_proto::io::{Input, OutputKind};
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

/// Monta o pipeline do canal.
///
/// # Errors
/// [`BuildError`] quando falta elemento ou a configuração não é suportada.
pub fn build(cfg: &WorkerConfig, sh: &Arc<Shared>) -> Result<Built, BuildError> {
    match cfg.spec.channel_type {
        ChannelType::Encoder => {}
        ChannelType::Decoder => return crate::decoder::build(cfg, sh),
        ChannelType::Transcoder => {
            return Err(BuildError::Unsupported(
                "canal transcoder entra no marco M14".into(),
            ))
        }
    }
    let c = &cfg.spec.config;
    if c.ts.pcr_pid != c.ts.video_pid {
        return Err(BuildError::Unsupported(
            "PCR em PID próprio ainda não é suportado; use o PID do vídeo".into(),
        ));
    }
    let pipeline = gst::Pipeline::with_name(&format!("canal-{}", cfg.channel_id));
    let caps = video_caps(&c.video);
    let frame_duration = std::time::Duration::from_secs_f64(1.0 / c.video.fps.as_f64());

    let live_out = live_video_source(cfg, &pipeline, &caps)?;
    let (vswitch, freeze_src) = video_sources(cfg, &pipeline, &live_out, &caps, sh)?;

    // ---------------------------------------------------------------- vídeo: tee → codificador + miniatura
    let vtee = make("tee", "vtee")?;
    pipeline.add(&vtee)?;
    link(&vswitch, &vtee)?;

    let mux = make("mpegtsmux", "mux")?;
    mux.set_property("alignment", 7i32);
    mux.set_property("bitrate", u64::from(c.ts.mux_rate_kbps) * 1000);
    // ticks de 90 kHz (ADR-006); o mapa de programas precisa existir antes de pedir os pads
    mux.set_property("pcr-interval", PCR_INTERVAL_MS * 90);
    mux.set_property("prog-map", program_map(c));
    pipeline.add(&mux)?;

    let enc_tail = video_encoder(cfg, &pipeline)?;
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
    for (i, t) in c.audio.iter().enumerate() {
        audio_track(cfg, &pipeline, &mux, i, t, sh)?;
    }

    // primeiro pacote na saída do mux = pipeline no ar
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

    outputs(cfg, &pipeline, &mux, sh)?;

    Ok(Built {
        pipeline,
        freeze_src,
        frame_duration,
    })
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

    install_live_probe(live_out, sh);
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

/// `tee` depois do mux e uma ramificação por saída ligada.
fn outputs(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    mux: &gst::Element,
    sh: &Arc<Shared>,
) -> Result<(), BuildError> {
    let ttee = make("tee", "ttee")?;
    ttee.set_property("allow-not-linked", true);
    pipeline.add(&ttee)?;
    link(mux, &ttee)?;
    let mut any = false;
    for (i, o) in cfg.spec.outputs.iter().enumerate() {
        let id = o.id.clone().unwrap_or_else(|| format!("o{i}"));
        if !o.enabled {
            continue;
        }
        match ts_output(cfg, pipeline, &ttee, &id, &o.kind, sh) {
            Ok(()) => any = true,
            Err(e) => {
                lock(&sh.output_errors).insert(id, e.to_string());
            }
        }
    }
    if !any {
        // sem saída ligada, o TS vai para um descarte (o canal continua medindo e com miniatura)
        let q = leaky_queue("q_null", 64)?;
        let sink = make("fakesink", "null_out")?;
        sink.set_property("sync", true);
        chain(pipeline, &[&q, &sink])?;
        link(&ttee, &q)?;
    }
    Ok(())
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
) -> Result<gst::Element, BuildError> {
    let filter = make("capsfilter", "live_caps")?;
    filter.set_property("caps", caps);
    if cfg.emulation {
        let src = make("videotestsrc", "live_src")?;
        src.set_property("is-live", true);
        src.set_property_from_str("pattern", "ball");
        chain(pipeline, &[&src, &filter])?;
        return Ok(filter);
    }
    let Input::Sdi { sdi_port_id } = &cfg.spec.input else {
        return Err(BuildError::Unsupported("encoder exige entrada SDI".into()));
    };
    let (device, _port) = parse_sdi_port(sdi_port_id)?;
    // ⚠️ caminho de produção: validado só no servidor (T4.10)
    let src = make("decklinkvideosrc", "live_src")?;
    src.set_property("device-number", device);
    src.set_property_from_str("connection", "sdi");
    src.set_property_from_str("mode", "auto");
    let conv = make("videoconvert", "live_conv")?;
    let scale = make("videoscale", "live_scale")?;
    chain(pipeline, &[&src, &conv, &scale, &filter])?;
    Ok(filter)
}

pub(crate) fn parse_sdi_port(id: &str) -> Result<(i32, i32), BuildError> {
    id.strip_prefix("decklink:")
        .and_then(|r| r.split_once(':'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .ok_or_else(|| BuildError::Unsupported(format!("porta SDI inválida: {id}")))
}

/// Guarda o último quadro, marca a hora do último sinal e, na emulação, descarta
/// os quadros enquanto a "entrada" estiver desligada.
pub(crate) fn install_live_probe(el: &gst::Element, sh: &Arc<Shared>) {
    let sh = Arc::clone(sh);
    if let Some(pad) = el.static_pad("src") {
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if sh.emulation && !sh.emulated_input.load(Ordering::SeqCst) {
                return gst::PadProbeReturn::Drop;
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

fn x264(v: &VideoConfig, emulation: bool) -> Result<gst::Element, BuildError> {
    let e = make("x264enc", "venc")?;
    e.set_property("bitrate", v.bitrate_kbps);
    e.set_property("key-int-max", v.gop_frames);
    e.set_property("bframes", v.b_frames);
    e.set_property_from_str(
        "speed-preset",
        if emulation { "superfast" } else { "veryfast" },
    );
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
    e.set_property_from_str(
        "speed-preset",
        if emulation { "superfast" } else { "veryfast" },
    );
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
) -> Result<(), BuildError> {
    let channels = i32::try_from(t.pairs.len() * 2).unwrap_or(2);
    let caps = audio_caps(channels);
    let n = |s: &str| format!("a{i}_{s}");

    // fonte ao vivo
    let live_caps = make("capsfilter", &n("caps"))?;
    live_caps.set_property("caps", &caps);
    if cfg.emulation {
        let src = make("audiotestsrc", &n("src"))?;
        src.set_property("is-live", true);
        src.set_property("freq", 440.0 * f64::from(u32::try_from(i + 1).unwrap_or(1)));
        src.set_property("volume", 0.25f64);
        let conv = make("audioconvert", &n("conv0"))?;
        chain(pipeline, &[&src, &conv, &live_caps])?;
    } else {
        return Err(BuildError::Unsupported(
            "áudio embutido da DeckLink entra no T4.10 (servidor)".into(),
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
    let (enc, parse) = match t.codec {
        AudioCodec::AacLc => (
            make("avenc_aac", &n("enc"))?,
            make("aacparse", &n("parse"))?,
        ),
        AudioCodec::Mp2 => (
            make("avenc_mp2", &n("enc"))?,
            make("mpegaudioparse", &n("parse"))?,
        ),
        AudioCodec::HeAacV1 | AudioCodec::HeAacV2 => {
            // fdkaacenc não vem nos pacotes do Ubuntu (achado A8)
            return Err(BuildError::Missing("fdkaacenc".into()));
        }
        AudioCodec::Passthrough => {
            return Err(BuildError::Unsupported(
                "pass-through de áudio exige a DeckLink (T4.10)".into(),
            ));
        }
    };
    enc.set_property("bitrate", i32_of(t.bitrate_kbps.unwrap_or(128) * 1000));
    let q = make("queue", &n("q_out"))?;
    pipeline.add_many([&level, &conv, &resample, &enc, &parse, &q])?;
    link(&aswitch, &level)?;
    gst::Element::link_many([&level, &conv, &resample, &enc, &parse, &q])?;
    let pad = mux
        .request_pad_simple(&format!("sink_{}", t.pid))
        .ok_or_else(|| BuildError::Gst("pad de áudio do mux".into()))?;
    q.static_pad("src")
        .ok_or_else(|| BuildError::Gst("fila sem src".into()))?
        .link(&pad)?;
    Ok(())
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

/// Saída de TS: UDP, RTP ou SRT. HLS chega no marco M8.
fn ts_output(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    ttee: &gst::Element,
    id: &str,
    kind: &OutputKind,
    sh: &Arc<Shared>,
) -> Result<(), BuildError> {
    let safe = id.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    // saída travada descarta os próprios pacotes e não segura as outras (US-2.3)
    let q = leaky_queue(&format!("q_{safe}"), 256)?;
    let sink = match kind {
        OutputKind::Udp { udp, biss: None } | OutputKind::Rtp { udp, biss: None } => {
            let sink = make("udpsink", &format!("out_{safe}"))?;
            sink.set_property("host", udp.address.as_str());
            sink.set_property("port", i32::from(udp.port));
            sink.set_property("ttl-mc", i32::from(udp.ttl));
            sink.set_property("ttl", i32::from(udp.ttl));
            if let Some(iface) = &udp.interface {
                sink.set_property("multicast-iface", iface.as_str());
            }
            sink.set_property("sync", true);
            sink.set_property("async", false);
            if matches!(kind, OutputKind::Rtp { .. }) {
                let pay = make("rtpmp2tpay", &format!("pay_{safe}"))?;
                chain(pipeline, &[&q, &pay, &sink])?;
            } else {
                chain(pipeline, &[&q, &sink])?;
            }
            sink
        }
        OutputKind::Srt { srt: s, biss: None } => {
            let pass = cfg
                .secrets
                .get(&format!("output:{id}.srt.passphrase"))
                .cloned();
            if s.passphrase.is_set() && pass.is_none() {
                return Err(BuildError::Unsupported(
                    "passphrase SRT não chegou ao worker".into(),
                ));
            }
            // A10: a conexão SRT roda num pipeline próprio, alimentado por este appsink
            let srt_link = crate::srt::Link::new(Some(id.to_string()), s.mode, true);
            let (sender, thread) = crate::srt::spawn_sender(&srt_link, s, pass, sh);
            lock(&sh.srt_links).push(srt_link);
            lock(&sh.side_threads).push(thread);
            let (sh_c, id_c) = (Arc::clone(sh), id.to_string());
            let sink = gst_app::AppSink::builder()
                .name(format!("out_{safe}"))
                .sync(false)
                .max_buffers(64)
                .drop(true)
                .callbacks(
                    gst_app::AppSinkCallbacks::builder()
                        .new_sample(move |a| {
                            let sample = a.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                            if let Some(buf) = sample.buffer_owned() {
                                let n = u64::try_from(buf.size()).unwrap_or(0);
                                if sender.push(buf) {
                                    sh_c.add_output_bytes(&id_c, n);
                                }
                            }
                            Ok(gst::FlowSuccess::Ok)
                        })
                        .build(),
                )
                .build();
            sink.set_property("async", false);
            chain(pipeline, &[&q, sink.upcast_ref()])?;
            return link(ttee, &q);
        }
        OutputKind::Udp { .. } | OutputKind::Rtp { .. } | OutputKind::Srt { .. } => {
            return Err(BuildError::Unsupported("BISS entra no marco M11".into()));
        }
        OutputKind::Hls { .. } => {
            return Err(BuildError::Unsupported(
                "saída HLS entra no marco M8".into(),
            ))
        }
        OutputKind::Sdi { .. } => {
            return Err(BuildError::Unsupported("encoder não tem saída SDI".into()))
        }
    };
    let sh = Arc::clone(sh);
    let id = id.to_string();
    if let Some(pad) = sink.static_pad("sink") {
        pad.add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, info| {
                let n = match &info.data {
                    Some(gst::PadProbeData::Buffer(b)) => b.size(),
                    Some(gst::PadProbeData::BufferList(l)) => l.calculate_size(),
                    _ => 0,
                };
                sh.add_output_bytes(&id, u64::try_from(n).unwrap_or(0));
                gst::PadProbeReturn::Ok
            },
        );
    }
    link(ttee, &q)
}
