//! Programa 1seg (PIP): a mesma imagem e o mesmo áudio do canal, num TS próprio.
//!
//! Como o "PIP Transport Stream" dos encoders de mercado (Ateme Kyrion): o vídeo sai do
//! `vtee` (depois da troca para congelado/slate, com a legenda nos quadros), é
//! desentrelaçado, reduzido e codificado em H.264 *baseline*; o áudio sai cru da faixa
//! escolhida, em estéreo, HE-AAC. Um `mpegtsmux` próprio monta o TS com a PMT e os PIDs
//! do 1seg, e o mesmo ajuste ISDB-Tb do principal (LATM, *component tags*, legenda ABNT)
//! vale aqui com as tags do 1seg (vídeo 0x81, áudio 0x83, legenda 0x87).
//! As saídas com `program: "oneseg"` se ligam no `tee` do fim.

use gstreamer as gst;
use gstreamer::prelude::*;

use morfeu_proto::config::{AudioTrack, OneSegConfig, Scan};
use morfeu_proto::worker::WorkerConfig;

use crate::pipeline::{
    audio_encoder, chain, cpu_preset, i32_of, install_fix, link, make, ts_tee_named, BuildError,
    PCR_INTERVAL_MS,
};

/// Component tags do 1seg (ABNT NBR 15603): vídeo, áudio e legenda.
pub const TAG_VIDEO: u8 = 0x81;
/// Áudio do 1seg.
pub const TAG_AUDIO: u8 = 0x83;
/// Legenda do 1seg.
pub const TAG_CAPTION: u8 = 0x87;

/// Monta o programa 1seg e devolve o `tee` do TS dele.
///
/// # Errors
/// Elemento ausente ou ligação recusada.
pub fn build(
    cfg: &WorkerConfig,
    o: &OneSegConfig,
    pipeline: &gst::Pipeline,
    vtee: &gst::Element,
) -> Result<gst::Element, BuildError> {
    let c = &cfg.spec.config;
    let mux = make("mpegtsmux", "os_mux")?;
    mux.set_property("alignment", 7i32);
    mux.set_property("bitrate", u64::from(o.mux_rate_kbps) * 1000);
    mux.set_property("pcr-interval", PCR_INTERVAL_MS * 90);
    let sid = i32::from(o.service_id);
    mux.set_property(
        "prog-map",
        gst::Structure::builder("program_map")
            .field(format!("sink_{}", o.video_pid), sid)
            .field(format!("sink_{}", o.audio_pid), sid)
            .field(format!("PMT_{sid}"), u32::from(o.pmt_pid))
            .field(format!("PCR_{sid}"), format!("sink_{}", o.video_pid))
            .build(),
    );
    pipeline.add(&mux)?;

    video(cfg, o, pipeline, vtee, &mux)?;
    audio(o, pipeline, &mux)?;

    if let Some(f) = fix_config(c, o) {
        install_fix(&mux, f)?;
    }
    ts_tee_named(pipeline, &mux, "os_")
}

/// Ajuste do TS do 1seg; `None` fora do perfil ISDB-Tb (o `mpegtsmux` já serve).
#[must_use]
pub fn fix_config(
    c: &morfeu_proto::config::ChannelConfig,
    o: &OneSegConfig,
) -> Option<morfeu_core::tsfix::FixConfig> {
    let pcr_pid = o.pcr_pid.unwrap_or(o.video_pid);
    if !c.ts.isdb_tb && pcr_pid == o.video_pid {
        return None;
    }
    let isdb = c.ts.isdb_tb;
    let caption_pid = o.caption_pid.filter(|_| isdb && c.captions_in_video());
    let mut tags = Vec::new();
    if isdb {
        tags.extend([(o.video_pid, TAG_VIDEO), (o.audio_pid, TAG_AUDIO)]);
    }
    if let Some(pid) = caption_pid {
        tags.push((pid, TAG_CAPTION));
    }
    Some(morfeu_core::tsfix::FixConfig {
        pmt_pid: o.pmt_pid,
        video_pid: o.video_pid,
        pcr_pid,
        latm_pids: if isdb { vec![o.audio_pid] } else { Vec::new() },
        component_tags: tags,
        bitrate_bps: u64::from(o.mux_rate_kbps) * 1000,
        caption_pid,
    })
}

fn video(
    cfg: &WorkerConfig,
    o: &OneSegConfig,
    pipeline: &gst::Pipeline,
    vtee: &gst::Element,
    mux: &gst::Element,
) -> Result<(), BuildError> {
    let v = &cfg.spec.config.video;
    // fila com vazamento: o 1seg nunca segura o principal
    let q = make("queue", "os_vq")?;
    q.set_property_from_str("leaky", "downstream");
    q.set_property("max-size-buffers", 8u32);
    q.set_property("max-size-time", 0u64);
    q.set_property("max-size-bytes", 0u32);
    let mut els = vec![q];
    if v.scan == Scan::Interlaced {
        // o método mais barato; o 1seg é progressivo
        let d = make("deinterlace", "os_deint")?;
        d.set_property_from_str("method", "linear");
        d.set_property_from_str("fields", "top");
        els.push(d);
    }
    let scale = make("videoconvertscale", "os_scale")?;
    let caps = make("capsfilter", "os_vcaps")?;
    caps.set_property(
        "caps",
        gst::Caps::builder("video/x-raw")
            .field("format", "I420")
            .field("width", i32_of(o.width))
            .field("height", i32_of(o.height))
            .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
            .field("interlace-mode", "progressive")
            .build(),
    );
    let enc = make("x264enc", "os_venc")?;
    enc.set_property("bitrate", o.video_bitrate_kbps);
    enc.set_property("key-int-max", o.gop_frames);
    enc.set_property("bframes", 0u32);
    // sem fila de análise: a latência do 1seg não pode passar a do principal (a do
    // pipeline é a maior das duas, e o principal travaria esperando)
    enc.set_property_from_str("tune", "zerolatency");
    enc.set_property_from_str("speed-preset", cpu_preset(v, cfg.emulation));
    enc.set_property("vbv-buf-capacity", 1000u32);
    enc.set_property("option-string", "nal-hrd=cbr:force-cfr=1");
    let ecaps = make("capsfilter", "os_venc_caps")?;
    ecaps.set_property(
        "caps",
        gst::Caps::builder("video/x-h264")
            .field("profile", "constrained-baseline")
            // 320×180 a 29,97 cabe no nível 1.3 (receptores 1seg)
            .field("level", "1.3")
            .build(),
    );
    let parse = make("h264parse", "os_vparse")?;
    parse.set_property("config-interval", -1i32);
    carry_captions(&scale, &caps)?;
    els.extend([scale, caps, enc, ecaps, parse]);
    let refs: Vec<&gst::Element> = els.iter().collect();
    chain(pipeline, &refs)?;
    link(vtee, &els[0])?;
    let pad = mux
        .request_pad_simple(&format!("sink_{}", o.video_pid))
        .ok_or_else(|| BuildError::Gst("pad de vídeo do mux do 1seg".into()))?;
    els.last()
        .and_then(|e| e.static_pad("src"))
        .ok_or_else(|| BuildError::Gst("parser do 1seg sem src".into()))?
        .link(&pad)?;
    Ok(())
}

fn audio(o: &OneSegConfig, pipeline: &gst::Pipeline, mux: &gst::Element) -> Result<(), BuildError> {
    let rawtee = pipeline
        .by_name(&format!("a{}_rawtee", o.audio_track))
        .ok_or_else(|| BuildError::Unsupported("faixa de áudio do 1seg não existe".into()))?;
    let track = AudioTrack {
        pairs: vec![1],
        codec: o.audio_codec,
        bitrate_kbps: Some(o.audio_bitrate_kbps),
        lang: None,
        pid: o.audio_pid,
        component_tag: None,
    };
    let n = |s: &str| format!("os_a_{s}");
    let q = make("queue", &n("q"))?;
    q.set_property_from_str("leaky", "downstream");
    let conv = make("audioconvert", &n("conv"))?;
    let res = make("audioresample", &n("res"))?;
    // HE-AAC v2 (estéreo paramétrico) só existe em 2 canais
    let stereo = make("capsfilter", &n("caps"))?;
    stereo.set_property(
        "caps",
        gst::Caps::builder("audio/x-raw")
            .field("channels", 2i32)
            .field("rate", 48_000i32)
            .build(),
    );
    let (enc, he_caps, parse) = audio_encoder(pipeline, &track, &n)?;
    enc.set_property("bitrate", i32_of(o.audio_bitrate_kbps * 1000));
    let q_out = make("queue", &n("q_out"))?;
    pipeline.add_many([&q, &conv, &res, &stereo, &enc, &parse, &q_out])?;
    gst::Element::link_many([&q, &conv, &res, &stereo, &enc])?;
    match &he_caps {
        Some(c) => gst::Element::link_many([&enc, c, &parse])?,
        None => link(&enc, &parse)?,
    }
    link(&parse, &q_out)?;
    link(&rawtee, &q)?;
    let pad = mux
        .request_pad_simple(&format!("sink_{}", o.audio_pid))
        .ok_or_else(|| BuildError::Gst("pad de áudio do mux do 1seg".into()))?;
    q_out
        .static_pad("src")
        .ok_or_else(|| BuildError::Gst("fila sem src".into()))?
        .link(&pad)?;
    Ok(())
}

/// O `videoconvertscale` não leva a legenda (`GstVideoCaptionMeta`) quando muda o
/// tamanho: guarda a de cada quadro pela hora (PTS) antes e devolve depois.
fn carry_captions(before: &gst::Element, after: &gst::Element) -> Result<(), BuildError> {
    use gstreamer_video as gst_video;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    type Captions = Vec<(gst_video::VideoCaptionType, Vec<u8>)>;
    let held: Arc<Mutex<BTreeMap<u64, Captions>>> = Arc::default();
    let h_in = Arc::clone(&held);
    before
        .static_pad("sink")
        .ok_or_else(|| BuildError::Gst("escala sem sink".into()))?
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(b) = info.buffer() {
                let caps: Captions = b
                    .iter_meta::<gst_video::VideoCaptionMeta>()
                    .map(|m| (m.caption_type(), m.data().to_vec()))
                    .collect();
                if let (Some(pts), false) = (b.pts(), caps.is_empty()) {
                    let mut m = h_in
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    m.insert(pts.nseconds(), caps);
                    // nunca cresce: quadros que a escala não devolveu saem
                    while m.len() > 64 {
                        m.pop_first();
                    }
                }
            }
            gst::PadProbeReturn::Ok
        });
    after
        .static_pad("src")
        .ok_or_else(|| BuildError::Gst("caps sem src".into()))?
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            let Some(pts) = info.buffer().and_then(|b| b.pts()) else {
                return gst::PadProbeReturn::Ok;
            };
            let caps = held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&pts.nseconds());
            if let (Some(caps), Some(buf)) = (caps, info.buffer_mut()) {
                let buf = buf.make_mut();
                if buf.meta::<gst_video::VideoCaptionMeta>().is_none() {
                    for (t, d) in caps {
                        gst_video::VideoCaptionMeta::add(buf, t, &d);
                    }
                }
            }
            gst::PadProbeReturn::Ok
        });
    Ok(())
}
