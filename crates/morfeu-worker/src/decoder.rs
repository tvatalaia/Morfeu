//! Canal decoder / IRD (marco M7): TS por SRT, UDP ou RTP → vídeo e áudio na saída SDI.
//!
//! ```text
//! ┌ recepção (pipeline próprio, remontado quando cai) ───────────────────────────┐
//! │ srtsrc/udpsrc ─probe(CC, bytes)─ tsdemux ─┬─ parser ─ decoder ─ appsink (v) │
//! │                                            └─ parser ─ decoder ─ appsink (a) │
//! └────────────────────────────────────────────────────────────────────────────┬─┘
//! ┌ canal (nunca para) ───────────────────────────────────────────────────────── ▼ ┐
//! │ appsrc ─ desentrelaça ─ escala ─ cadência ─(entrelaça)─┐                        │
//! │ congelado ─────────────────────────────────────────────┼ fallbackswitch ─ tee ─ SDI
//! │ slate ─────────────────────────────────────────────────┘                  └ miniatura
//! └──────────────────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! A recepção fica separada porque o `srtsrc` listener manda EOS quando o caller sai e
//! não volta a escutar (achado A13). Assim, queda e reconexão da entrada nunca derrubam
//! a saída: o canal segue no congelado e depois no slate (User Flow 5.1).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use morfeu_core::decoder::{classify_video, describe, CcCounter, InputVideo, SdiFormat};
use morfeu_core::srt::AlarmChange;
use morfeu_core::state::ChannelEvent;
use morfeu_proto::config::Rational;
use morfeu_proto::io::{Input, OutputKind, SrtMode};
use morfeu_proto::worker::WorkerConfig;

use crate::pipeline::{
    audio_caps, chain, connect_switch, i32_of, link, make, thumbnail_branch, video_sources,
    BuildError, Built, SWITCH_TIMEOUT_MS,
};
use crate::shared::{lock, Shared};
use crate::srt::{configure, watch_listener, Link};

/// Caps do vídeo cru na saída SDI.
fn raw_caps(f: &SdiFormat) -> gst::Caps {
    let mut b = gst::Caps::builder("video/x-raw")
        .field("format", "I420")
        .field("width", i32_of(f.width))
        .field("height", i32_of(f.height))
        .field(
            "framerate",
            gst::Fraction::new(i32_of(f.fps.num), i32_of(f.fps.den)),
        )
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1));
    if f.interlaced {
        b = b
            .field("interlace-mode", "interleaved")
            .field("field-order", "top-field-first");
    }
    b.build()
}

fn progressive_caps(f: &SdiFormat, rate: Rational) -> gst::Caps {
    gst::Caps::builder("video/x-raw")
        .field("format", "I420")
        .field("width", i32_of(f.width))
        .field("height", i32_of(f.height))
        .field(
            "framerate",
            gst::Fraction::new(i32_of(rate.num), i32_of(rate.den)),
        )
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .field("interlace-mode", "progressive")
        .build()
}

/// Formato da saída: o da primeira saída SDI (a validação exige o mesmo em todas).
fn output_format(cfg: &WorkerConfig) -> Result<SdiFormat, BuildError> {
    cfg.spec
        .outputs
        .iter()
        .find_map(|o| match &o.kind {
            OutputKind::Sdi { sdi } => Some(sdi.format.as_str()),
            _ => None,
        })
        .and_then(SdiFormat::parse)
        .ok_or_else(|| BuildError::Unsupported("canal decoder sem saída SDI válida".into()))
}

/// Monta o canal decoder.
///
/// # Errors
/// [`BuildError`] quando falta elemento ou a configuração não é suportada.
pub fn build(cfg: &WorkerConfig, sh: &Arc<Shared>) -> Result<Built, BuildError> {
    let csa = input_key(cfg)?;
    let fmt = output_format(cfg)?;
    let caps = raw_caps(&fmt);
    let pipeline = gst::Pipeline::with_name(&format!("canal-{}", cfg.channel_id));
    let frame_duration = Duration::from_secs_f64(1.0 / fmt.fps.as_f64());

    // ---------------------------------------------------------------- vídeo
    let c = &cfg.spec.config.captions;
    *lock(&sh.captions) = Some(Arc::new(crate::captions::Presence::new(c.absence_alarm_s)));
    let (live_in, live_out) = conform_chain(&pipeline, &fmt)?;
    let (vswitch, freeze_src) = video_sources(cfg, &pipeline, &live_out, &caps, sh)?;
    let vtee = make("tee", "vtee")?;
    vtee.set_property("allow-not-linked", true);
    pipeline.add(&vtee)?;
    link(&vswitch, &vtee)?;
    count_and_announce(&vtee, sh);
    thumbnail_branch(cfg, &pipeline, &vtee)?;

    // ---------------------------------------------------------------- áudio
    let (audio_in, atee) = audio_chain(&pipeline, sh)?;

    // ---------------------------------------------------------------- saídas (SDI, HLS)
    let taps = crate::outputs::Taps {
        pipeline: pipeline.clone(),
        ts: None,
        ts_oneseg: None,
        video: vtee.clone(),
        audio: Some(atee),
        fps: fmt.fps,
        audio_kbps: 128,
    };
    let mut outs = crate::outputs::Outputs::new(taps, cfg);
    outs.build_all(sh);
    *lock(&sh.outputs) = Some(outs);

    // ---------------------------------------------------------------- recepção
    let receiver = Receiver::new(cfg, live_in, audio_in, sh, csa);
    lock(&sh.side_threads).push(receiver.spawn());

    Ok(Built {
        pipeline,
        freeze_src,
        frame_duration,
    })
}

/// `appsrc` do vídeo recebido e a conversão para o formato da saída.
fn conform_chain(
    pipeline: &gst::Pipeline,
    fmt: &SdiFormat,
) -> Result<(gst_app::AppSrc, gst::Element), BuildError> {
    let src = gst_app::AppSrc::builder()
        .name("live_in")
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .max_buffers(4)
        .leaky_type(gst_app::AppLeakyType::Downstream)
        .build();
    let conv = make("videoconvert", "live_conv")?;
    // fields=all: material entrelaçado vira progressivo na taxa de campos
    let deint = make("deinterlace", "live_deint")?;
    deint.set_property_from_str("fields", "all");
    let scale = make("videoscale", "live_scale")?;
    let rate = make("videorate", "live_rate")?;
    let prog = make("capsfilter", "live_prog")?;
    prog.set_property("caps", progressive_caps(fmt, fmt.field_rate()));
    let out = make("capsfilter", "live_caps")?;
    out.set_property("caps", raw_caps(fmt));
    if fmt.interlaced {
        // campos voltam a formar quadros entrelaçados (TFF) para a saída 1080i
        let inter = make("interlace", "live_interlace")?;
        inter.set_property("top-field-first", true);
        inter.set_property_from_str("field-pattern", "1:1");
        chain(
            pipeline,
            &[
                src.upcast_ref(),
                &conv,
                &deint,
                &scale,
                &rate,
                &prog,
                &inter,
                &out,
            ],
        )?;
    } else {
        chain(
            pipeline,
            &[src.upcast_ref(), &conv, &deint, &scale, &rate, &prog, &out],
        )?;
    }
    Ok((src, out))
}

/// Conta quadros na saída e avisa quando o canal estiver no ar.
fn count_and_announce(vtee: &gst::Element, sh: &Arc<Shared>) {
    let sh = Arc::clone(sh);
    let fired = std::sync::atomic::AtomicBool::new(false);
    if let Some(pad) = vtee.static_pad("sink") {
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            sh.count_frame();
            if !fired.swap(true, Ordering::SeqCst) {
                let input_present = sh.input_present.load(Ordering::SeqCst);
                sh.transition(ChannelEvent::PipelineUp { input_present }, None);
            }
            gst::PadProbeReturn::Ok
        });
    }
}

/// Áudio: recebido (estéreo 48 kHz) ou silêncio, medidor e `tee` para as saídas.
fn audio_chain(
    pipeline: &gst::Pipeline,
    sh: &Arc<Shared>,
) -> Result<(gst_app::AppSrc, gst::Element), BuildError> {
    let caps = audio_caps(2);
    let src = gst_app::AppSrc::builder()
        .name("a_in")
        .caps(&caps)
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .max_buffers(16)
        .leaky_type(gst_app::AppLeakyType::Downstream)
        .build();
    let live_caps = make("capsfilter", "a0_caps")?;
    live_caps.set_property("caps", &caps);
    chain(pipeline, &[src.upcast_ref(), &live_caps])?;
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
    let aswitch = make("fallbackswitch", "a0_switch")?;
    aswitch.set_property("timeout", SWITCH_TIMEOUT_MS * 1_000_000);
    aswitch.set_property("immediate-fallback", true);
    pipeline.add(&aswitch)?;
    connect_switch(pipeline, &live_caps, &aswitch, 0, "a0_q_live")?;
    let silence = make("audiotestsrc", "a0_silence")?;
    silence.set_property("is-live", true);
    silence.set_property_from_str("wave", "silence");
    let silence_caps = make("capsfilter", "a0_silence_caps")?;
    silence_caps.set_property("caps", &caps);
    chain(pipeline, &[&silence, &silence_caps])?;
    connect_switch(pipeline, &silence_caps, &aswitch, 1, "a0_q_silence")?;

    let level = make("level", "level_0")?;
    level.set_property("interval", 200_000_000u64);
    level.set_property("post-messages", true);
    let atee = make("tee", "atee")?;
    atee.set_property("allow-not-linked", true);
    pipeline.add_many([&level, &atee])?;
    link(&aswitch, &level)?;
    link(&level, &atee)?;
    Ok((src, atee))
}

// ===================================================================== recepção

/// Recepção da entrada IP, num pipeline próprio.
pub(crate) struct Receiver {
    cfg: WorkerConfig,
    video: gst_app::AppSrc,
    audio: gst_app::AppSrc,
    sh: Arc<Shared>,
    srt: Option<Arc<Link>>,
    csa: Option<Arc<crate::csa::CsaKey>>,
}

/// Chave BISS da entrada (T11.4), se configurada.
pub(crate) fn input_key(cfg: &WorkerConfig) -> Result<Option<Arc<crate::csa::CsaKey>>, BuildError> {
    let biss = match &cfg.spec.input {
        Input::Srt { biss, .. } | Input::Udp { biss, .. } | Input::Rtp { biss, .. } => biss,
        Input::Sdi { .. } => &None,
    };
    let Some(b) = biss else { return Ok(None) };
    let key = cfg.secrets.get("input.biss.key").ok_or_else(|| {
        BuildError::Unsupported("chave BISS da entrada não chegou ao worker".into())
    })?;
    let cw = morfeu_core::biss::control_word(
        b.mode == morfeu_proto::io::BissMode::BissE,
        key,
        cfg.secrets.get("input.biss.id").map(String::as_str),
    )
    .map_err(BuildError::Unsupported)?;
    let key = crate::csa::CsaKey::new(&cw)
        .ok_or_else(|| BuildError::Gst("libdvbcsa sem memória".into()))?;
    Ok(Some(Arc::new(key)))
}

/// Avalia a chave BISS pelos inícios de PES decifrados (a cada ~2 s de TS).
#[derive(Debug, Default)]
struct KeyCheck {
    ok: u64,
    bad: u64,
    invalid: bool,
}

impl KeyCheck {
    /// Soma um trecho; devolve `Some(true)` quando a chave passa a ser inválida e
    /// `Some(false)` quando volta a valer.
    fn add(&mut self, st: morfeu_core::biss::DescrambleStats) -> Option<bool> {
        self.ok += st.pes_ok;
        self.bad += st.pes_bad;
        if self.ok + self.bad < 8 {
            return None;
        }
        let invalid = self.ok == 0;
        self.ok = 0;
        self.bad = 0;
        (invalid != self.invalid).then(|| {
            self.invalid = invalid;
            invalid
        })
    }
}

impl Receiver {
    pub(crate) fn new(
        cfg: &WorkerConfig,
        video: gst_app::AppSrc,
        audio: gst_app::AppSrc,
        sh: &Arc<Shared>,
        csa: Option<Arc<crate::csa::CsaKey>>,
    ) -> Self {
        let srt = match &cfg.spec.input {
            Input::Srt { srt, .. } => {
                let l = Link::new(None, srt.mode, false);
                lock(&sh.srt_links).push(Arc::clone(&l));
                Some(l)
            }
            _ => None,
        };
        Self {
            cfg: cfg.clone(),
            video,
            audio,
            sh: Arc::clone(sh),
            srt,
            csa,
        }
    }

    pub(crate) fn spawn(self) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || self.run())
    }

    fn run(self) {
        let cc = Arc::new(Mutex::new(CcCounter::default()));
        while !self.sh.shutdown.load(Ordering::SeqCst) {
            let t = Instant::now();
            lock(&cc).new_stream();
            let session = match self.session(&cc) {
                Ok(p) => p,
                Err(e) => {
                    *lock(&self.sh.fatal) = Some(format!("recepção: {e}"));
                    return;
                }
            };
            let ok = session.set_state(gst::State::Playing).is_ok();
            let shutdown = ok && watch(&session, &self.sh, self.srt.as_deref());
            let _ = session.set_state(gst::State::Null);
            if let Some(l) = &self.srt {
                l.set_element(None);
                l.closed(&self.sh);
            }
            if shutdown {
                break;
            }
            // listener e UDP voltam a escutar logo; caller espera 1, 2, 4… 30 s
            let wait = match (&self.srt, &self.cfg.spec.input) {
                (Some(l), Input::Srt { srt, .. }) if srt.mode != SrtMode::Listener => {
                    l.session_ended(&self.sh, t.elapsed(), Instant::now())
                }
                _ => Duration::from_millis(200),
            };
            if !nap(&self.sh, wait) {
                break;
            }
        }
    }

    /// Monta uma sessão de recepção.
    fn session(&self, cc: &Arc<Mutex<CcCounter>>) -> Result<gst::Pipeline, BuildError> {
        let p = gst::Pipeline::with_name("recepcao");
        let (src_tail, service_id) = self.source(&p)?;
        // bytes e continuidade do TS, antes do demux (T7.8)
        let (sh, cc, csa) = (Arc::clone(&self.sh), Arc::clone(cc), self.csa.clone());
        let check = Mutex::new(KeyCheck::default());
        // transcoder: o SCTE-35 recebido é lido aqui e refeito na saída (US-12.1)
        let cues = (self.cfg.spec.channel_type == morfeu_proto::config::ChannelType::Transcoder)
            .then(|| Mutex::new(morfeu_core::tsread::ScteWatcher::new(service_id)));
        if let Some(pad) = src_tail.static_pad("src") {
            pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                if sh.emulation && !sh.emulated_input.load(Ordering::SeqCst) {
                    return gst::PadProbeReturn::Drop;
                }
                let Some(buf) = info.buffer_mut() else {
                    return gst::PadProbeReturn::Ok;
                };
                if let Ok(map) = buf.map_readable() {
                    sh.input_bytes
                        .fetch_add(map.size() as u64, Ordering::Relaxed);
                    let mut c = lock(&cc);
                    c.feed(map.as_slice());
                    sh.cc_errors.store(c.errors, Ordering::Relaxed);
                }
                // BISS (T11.4): decifra antes do demux; chave errada → sem entrada + alarme
                if let Some(key) = &csa {
                    let b = buf.make_mut();
                    let st = match b.map_writable() {
                        Ok(mut m) => morfeu_core::biss::descramble(&mut m, &mut |d| key.decrypt(d)),
                        Err(_) => return gst::PadProbeReturn::Ok,
                    };
                    let mut k = lock(&check);
                    match k.add(st) {
                        Some(true) => sh.alarm(
                            "BISS_CHAVE_INVALIDA",
                            None,
                            AlarmChange::Raised(0.0),
                            "A chave BISS da entrada não decifra o sinal; confira a chave (e o ID, no BISS-E)",
                        ),
                        Some(false) => sh.alarm("BISS_CHAVE_INVALIDA", None, AlarmChange::Cleared, ""),
                        None => {}
                    }
                    if k.invalid {
                        return gst::PadProbeReturn::Drop;
                    }
                }
                if let (Some(w), Ok(map)) = (&cues, buf.map_readable()) {
                    let found = lock(w).feed(map.as_slice());
                    for cue in &found {
                        crate::transcoder::relay_cue(&sh, cue);
                    }
                }
                gst::PadProbeReturn::Ok
            });
        }
        let q = make("queue", "rx_q")?;
        let demux = make("tsdemux", "rx_demux")?;
        if let Some(sid) = service_id {
            demux.set_property("program-number", i32::from(sid));
        }
        p.add_many([&q, &demux])?;
        link(&src_tail, &q)?;
        link(&q, &demux)?;

        let (sh, video, audio, emulation) = (
            Arc::clone(&self.sh),
            self.video.clone(),
            self.audio.clone(),
            self.cfg.emulation,
        );
        let has_audio = std::sync::atomic::AtomicBool::new(false);
        let pw = p.downgrade();
        demux.connect_pad_added(move |_, pad| {
            let Some(p) = pw.upgrade() else { return };
            let r = on_pad(&p, pad, &sh, &video, &audio, emulation, &has_audio);
            if let Err(e) = r {
                eprintln!("morfeu-worker: {e}");
            }
        });
        Ok(p)
    }

    /// Fonte conforme o tipo de entrada; devolve o último elemento e o Service ID.
    fn source(&self, p: &gst::Pipeline) -> Result<(gst::Element, Option<u16>), BuildError> {
        let ts_caps = gst::Caps::builder("video/mpegts")
            .field("systemstream", true)
            .field("packetsize", 188i32)
            .build();
        match &self.cfg.spec.input {
            Input::Srt {
                srt, service_id, ..
            } => {
                let src = make("srtsrc", "rx_srt")?;
                let pass = self.cfg.secrets.get("input.srt.passphrase");
                if srt.passphrase.is_set() && pass.is_none() {
                    return Err(BuildError::Unsupported(
                        "passphrase SRT da entrada não chegou ao worker".into(),
                    ));
                }
                configure(&src, srt, pass.map(String::as_str), false);
                if let Some(l) = &self.srt {
                    if srt.mode == SrtMode::Listener {
                        watch_listener(l, &src, srt, &self.sh);
                    }
                    l.set_element(Some(src.clone()));
                }
                let filter = make("capsfilter", "rx_caps")?;
                filter.set_property("caps", &ts_caps);
                chain(p, &[&src, &filter])?;
                Ok((filter, *service_id))
            }
            Input::Udp {
                udp, service_id, ..
            } => {
                let src = make("udpsrc", "rx_udp")?;
                udp_source(&src, udp);
                src.set_property("caps", &ts_caps);
                p.add(&src)?;
                Ok((src, *service_id))
            }
            Input::Rtp {
                udp, service_id, ..
            } => {
                let src = make("udpsrc", "rx_udp")?;
                udp_source(&src, udp);
                src.set_property(
                    "caps",
                    gst::Caps::builder("application/x-rtp")
                        .field("media", "video")
                        .field("clock-rate", 90_000i32)
                        .field("encoding-name", "MP2T")
                        .build(),
                );
                let jb = make("rtpjitterbuffer", "rx_jitter")?;
                jb.set_property("latency", 50u32);
                let depay = make("rtpmp2tdepay", "rx_depay")?;
                chain(p, &[&src, &jb, &depay])?;
                Ok((depay, *service_id))
            }
            Input::Sdi { .. } => Err(BuildError::Unsupported(
                "canal decoder recebe por rede".into(),
            )),
        }
    }
}

fn udp_source(src: &gst::Element, udp: &morfeu_proto::io::UdpSettings) {
    src.set_property("address", udp.address.as_str());
    src.set_property("port", i32::from(udp.port));
    src.set_property("auto-multicast", true);
    if let Some(iface) = &udp.interface {
        src.set_property("multicast-iface", iface.as_str());
    }
    src.set_property("buffer-size", 4 * 1024 * 1024i32);
}

/// Novo fluxo no demux: vídeo e o primeiro áudio vão para o canal; o resto é descartado.
fn on_pad(
    p: &gst::Pipeline,
    pad: &gst::Pad,
    sh: &Arc<Shared>,
    video: &gst_app::AppSrc,
    audio: &gst_app::AppSrc,
    emulation: bool,
    has_audio: &std::sync::atomic::AtomicBool,
) -> Result<(), BuildError> {
    let caps = pad
        .current_caps()
        .ok_or_else(|| BuildError::Gst("fluxo sem caps".into()))?;
    let s = caps
        .structure(0)
        .ok_or_else(|| BuildError::Gst("caps vazias".into()))?;
    let media = s.name().as_str();
    let name = pad.name();
    let mut els: Vec<gst::Element> = Vec::new();
    if media.starts_with("video/") || media.starts_with("image/") {
        match classify_video(media, s.get::<i32>("mpegversion").ok()) {
            Ok(codec) => {
                sh.alarm("CODEC_NAO_SUPORTADO", None, AlarmChange::Cleared, "");
                els.extend(video_decoder(codec, emulation, &name)?);
                els.push(video_sink(video, sh, &name));
            }
            Err(codec) => {
                sh.alarm(
                    "CODEC_NAO_SUPORTADO",
                    None,
                    AlarmChange::Raised(0.0),
                    &format!("Entrada com vídeo {codec}, que o decoder não suporta (use H.264, HEVC ou MPEG-2)"),
                );
                sh.channel_event(
                    "input_codec_unsupported",
                    serde_json::json!({"codec": codec}),
                );
            }
        }
    } else if media.starts_with("audio/") && !has_audio.swap(true, Ordering::SeqCst) {
        if let Some(dec) = audio_decoder(media, s.get::<i32>("mpegversion").ok(), &name)? {
            els.extend(dec);
            els.push(audio_sink(audio, &name));
        }
    }
    if els.is_empty() {
        els.push(make("fakesink", &format!("rx_drop_{name}"))?);
    }
    let q = make("queue", &format!("rx_q_{name}"))?;
    let mut all = vec![q];
    all.extend(els);
    let refs: Vec<&gst::Element> = all.iter().collect();
    chain(p, &refs)?;
    for e in &all {
        e.sync_state_with_parent()?;
    }
    let sink = all[0]
        .static_pad("sink")
        .ok_or_else(|| BuildError::Gst("fila sem sink".into()))?;
    pad.link(&sink)?;
    Ok(())
}

fn video_decoder(
    codec: InputVideo,
    emulation: bool,
    name: &str,
) -> Result<Vec<gst::Element>, BuildError> {
    let (parser, sw, hw) = match codec {
        InputVideo::H264 => ("h264parse", "avdec_h264", "nvh264dec"),
        InputVideo::Hevc => ("h265parse", "avdec_h265", "nvh265dec"),
        InputVideo::Mpeg2 => ("mpegvideoparse", "avdec_mpeg2video", "nvmpegvideodec"),
    };
    // NVDEC no servidor; software na emulação (ou se a GPU não tiver o decoder)
    let dec = if !emulation && gst::ElementFactory::find(hw).is_some() {
        hw
    } else {
        sw
    };
    Ok(vec![
        make(parser, &format!("rx_vparse_{name}"))?,
        make(dec, &format!("rx_vdec_{name}"))?,
        make("videoconvert", &format!("rx_vconv_{name}"))?,
    ])
}

fn audio_decoder(
    media: &str,
    mpegversion: Option<i32>,
    name: &str,
) -> Result<Option<Vec<gst::Element>>, BuildError> {
    let (parser, dec) = match (media, mpegversion) {
        ("audio/mpeg", Some(2 | 4)) => ("aacparse", "avdec_aac"),
        ("audio/mpeg", _) => ("mpegaudioparse", "avdec_mp2float"),
        ("audio/x-ac3" | "audio/x-eac3", _) => ("ac3parse", "avdec_ac3"),
        _ => return Ok(None),
    };
    let caps = make("capsfilter", &format!("rx_acaps_{name}"))?;
    caps.set_property("caps", audio_caps(2));
    Ok(Some(vec![
        make(parser, &format!("rx_aparse_{name}"))?,
        make(dec, &format!("rx_adec_{name}"))?,
        make("audioconvert", &format!("rx_aconv_{name}"))?,
        make("audioresample", &format!("rx_ares_{name}"))?,
        caps,
    ]))
}

/// Entrega os quadros decodificados ao canal, no ritmo do fluxo.
fn video_sink(video: &gst_app::AppSrc, sh: &Arc<Shared>, name: &str) -> gst::Element {
    let (video, sh) = (video.clone(), Arc::clone(sh));
    let last_caps: Mutex<Option<gst::Caps>> = Mutex::new(None);
    gst_app::AppSink::builder()
        .name(format!("rx_vsink_{name}"))
        .sync(true)
        .max_buffers(4)
        .callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |a| {
                    let sample = a.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let caps = sample.caps_owned();
                    {
                        let mut last = lock(&last_caps);
                        if caps.is_some() && *last != caps {
                            if let Some(c) = &caps {
                                record_format(c, &sh);
                            }
                            video.set_caps(caps.as_ref());
                            last.clone_from(&caps);
                        }
                    }
                    if let Some(buf) = sample.buffer_owned() {
                        let _ = video.push_buffer(retime(buf));
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        )
        .build()
        .upcast()
}

fn audio_sink(audio: &gst_app::AppSrc, name: &str) -> gst::Element {
    let audio = audio.clone();
    gst_app::AppSink::builder()
        .name(format!("rx_asink_{name}"))
        .sync(true)
        .max_buffers(16)
        .callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |a| {
                    let sample = a.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buf) = sample.buffer_owned() {
                        let _ = audio.push_buffer(retime(buf));
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        )
        .build()
        .upcast()
}

/// Tira as marcas de tempo da sessão de recepção: o canal carimba na chegada.
fn retime(mut buf: gst::Buffer) -> gst::Buffer {
    {
        let b = buf.make_mut();
        b.set_pts(gst::ClockTime::NONE);
        b.set_dts(gst::ClockTime::NONE);
        b.set_duration(gst::ClockTime::NONE);
    }
    buf
}

/// Formato detectado (`1080i59.94`), publicado nas métricas e no log quando muda.
fn record_format(caps: &gst::Caps, sh: &Shared) {
    let Some(s) = caps.structure(0) else { return };
    let (Ok(w), Ok(h)) = (s.get::<i32>("width"), s.get::<i32>("height")) else {
        return;
    };
    let fps = s
        .get::<gst::Fraction>("framerate")
        .ok()
        .and_then(|f| {
            Some(Rational {
                num: u32::try_from(f.numer()).ok().filter(|n| *n > 0)?,
                den: u32::try_from(f.denom()).ok().filter(|d| *d > 0)?,
            })
        })
        .unwrap_or(Rational::NTSC);
    let interlaced = s
        .get::<&str>("interlace-mode")
        .is_ok_and(|m| m != "progressive");
    let name = describe(
        u32::try_from(w).unwrap_or(0),
        u32::try_from(h).unwrap_or(0),
        interlaced,
        fps,
    );
    let changed = lock(&sh.input_format).replace(name.clone()) != Some(name.clone());
    if changed {
        sh.channel_event("input_format_changed", serde_json::json!({"format": name}));
    }
}

/// Vigia a sessão; `true` = encerramento do canal, `false` = a sessão caiu.
fn watch(p: &gst::Pipeline, sh: &Shared, srt: Option<&Link>) -> bool {
    let Some(bus) = p.bus() else { return false };
    loop {
        if sh.shutdown.load(Ordering::SeqCst) {
            return true;
        }
        if srt.is_some_and(|l| l.restart.load(Ordering::SeqCst)) {
            return false;
        }
        if let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match m.view() {
                gst::MessageView::Eos(_) => return false,
                gst::MessageView::Error(e) => {
                    eprintln!("morfeu-worker: recepção: {}", e.error());
                    return false;
                }
                _ => {}
            }
        }
    }
}

fn nap(sh: &Shared, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if sh.shutdown.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50).min(end - Instant::now()));
    }
    !sh.shutdown.load(Ordering::SeqCst)
}
