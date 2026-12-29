//! Canal transcoder (M14, US-12.1): recebe um TS por SRT, UDP ou RTP (a recepção do
//! decoder), decodifica e codifica de novo pelo mesmo caminho do encoder.
//!
//! O closed caption atravessa sozinho (o `avdec_h264` devolve o SEI A/53 como
//! `GstVideoCaptionMeta`, que o `x264enc` grava de novo). O SCTE-35 recebido é lido do TS
//! (antes do demux) e refeito pelo módulo `scte`, com PTS novo e IDR no ponto de corte.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use morfeu_core::scte35::SpliceCommand;
use morfeu_core::tsread::{pts_delta_ms, Cue};
use morfeu_proto::config::{Deinterlace, Scan};
use morfeu_proto::worker::WorkerConfig;

use crate::pipeline::{audio_caps, chain, make, BuildError};
use crate::shared::{lock, Shared};
use morfeu_proto::ipc::SpliceDirection;

/// Maior antecedência aceita para um corte recebido (o resto vira "agora").
const MAX_PREROLL_MS: i64 = 10_000;

/// Vídeo recebido → formato do canal: `appsrc` (`live_in`), conversão, desentrelaçamento,
/// escala e cadência. Devolve o último elemento (com as caps do canal).
///
/// # Errors
/// Elemento ausente ou ligação recusada.
pub fn video_in(
    cfg: &WorkerConfig,
    pipeline: &gst::Pipeline,
    caps: &gst::Caps,
) -> Result<gst::Element, BuildError> {
    let v = &cfg.spec.config.video;
    let src = gst_app::AppSrc::builder()
        .name("live_in")
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .max_buffers(4)
        .leaky_type(gst_app::AppLeakyType::Downstream)
        .build();
    let conv = make("videoconvert", "live_conv")?;
    let scale = make("videoscale", "live_scale")?;
    let rate = make("videorate", "live_rate")?;
    let out = make("capsfilter", "live_caps")?;
    out.set_property("caps", caps);
    if v.scan == Scan::Interlaced {
        // Canal entrelaçado (1080i): o que chega pode ser progressivo ou entrelaçado "misto"
        // (como o avdec_h264 marca o H.264 entrelaçado), e nem o videoconvert nem o
        // videoscale transformam isso em quadros entrelaçados: a negociação falhava e o canal
        // caía com "live_in: Internal data stream error". Mesmo caminho do decoder: tudo vira
        // progressivo na taxa de campos e os campos voltam a formar quadros (TFF).
        let deint = make("deinterlace", "live_deint")?;
        deint.set_property_from_str("fields", "all");
        let prog = make("capsfilter", "live_prog")?;
        prog.set_property(
            "caps",
            gst::Caps::builder("video/x-raw")
                .field("format", "I420")
                .field("width", i32::try_from(v.width).unwrap_or(i32::MAX))
                .field("height", i32::try_from(v.height).unwrap_or(i32::MAX))
                .field(
                    "framerate",
                    gst::Fraction::new(
                        i32::try_from(v.fps.num.saturating_mul(2)).unwrap_or(i32::MAX),
                        i32::try_from(v.fps.den).unwrap_or(1),
                    ),
                )
                .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                .field("interlace-mode", "progressive")
                .build(),
        );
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
    } else if v.scan == Scan::Progressive && v.deinterlace == Deinterlace::Adaptive {
        // `auto`: só mexe no que chega entrelaçado
        let deint = make("deinterlace", "live_deint")?;
        deint.set_property_from_str("mode", "auto");
        chain(
            pipeline,
            &[src.upcast_ref(), &conv, &deint, &scale, &rate, &out],
        )?;
    } else {
        chain(pipeline, &[src.upcast_ref(), &conv, &scale, &rate, &out])?;
    }
    Ok(out)
}

/// Áudio recebido (estéreo) num `tee` (`tc_atee`) de onde cada faixa tira o seu.
///
/// # Errors
/// Elemento ausente ou ligação recusada.
pub fn audio_in(pipeline: &gst::Pipeline) -> Result<gst::Element, BuildError> {
    let src = gst_app::AppSrc::builder()
        .name("a_in")
        .caps(&audio_caps(2))
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .max_buffers(16)
        .leaky_type(gst_app::AppLeakyType::Downstream)
        .build();
    let tee = make("tee", "tc_atee")?;
    tee.set_property("allow-not-linked", true);
    chain(pipeline, &[src.upcast_ref(), &tee])?;
    Ok(tee)
}

/// Faixa de áudio do transcoder: fila a partir do `tee` recebido e conversão para os
/// canais da faixa. Devolve o elemento que entra no `fallbackswitch` da faixa.
///
/// # Errors
/// Elemento ausente ou ligação recusada.
pub fn audio_track_source(
    pipeline: &gst::Pipeline,
    tee: &gst::Element,
    live_caps: &gst::Element,
    n: &dyn Fn(&str) -> String,
) -> Result<(), BuildError> {
    let q = make("queue", &n("rxq"))?;
    let conv = make("audioconvert", &n("conv0"))?;
    let res = make("audioresample", &n("res0"))?;
    pipeline.add_many([&q, &conv, &res])?;
    tee.link(&q)?;
    gst::Element::link_many([&q, &conv, &res, live_caps])?;
    Ok(())
}

/// Os `appsrc` do vídeo e do áudio recebidos.
///
/// # Errors
/// O pipeline não tem os elementos (montagem incompleta).
pub fn appsrcs(pipeline: &gst::Pipeline) -> Result<(gst_app::AppSrc, gst_app::AppSrc), BuildError> {
    let get = |name: &str| {
        pipeline
            .by_name(name)
            .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
            .ok_or_else(|| BuildError::Gst(format!("{name} ausente")))
    };
    Ok((get("live_in")?, get("a_in")?))
}

/// Repete na saída um corte SCTE-35 recebido: mesma identificação, duração e volta
/// automática; a antecedência vem da distância entre o PTS do corte e o último PTS de
/// vídeo visto antes dele.
pub fn relay_cue(sh: &Shared, cue: &Cue) {
    let SpliceCommand::Insert(ins) = &cue.info.command else {
        return; // splice_null e time_signal não viram break
    };
    if ins.cancel {
        return;
    }
    let Some(scte) = lock(&sh.scte).clone() else {
        return; // canal sem SCTE-35 na saída: nada a repassar
    };
    let preroll = match (ins.immediate, ins.pts_time, cue.video_pts) {
        (false, Some(t), Some(v)) => {
            let at = (t + cue.info.pts_adjustment) & ((1 << 33) - 1);
            let d = pts_delta_ms(v, at);
            u32::try_from(d.clamp(0, MAX_PREROLL_MS)).unwrap_or(0)
        }
        _ => 0,
    };
    let duration = ins
        .duration
        .as_ref()
        .and_then(|d| u32::try_from(d.duration / 90).ok());
    let auto = ins.duration.as_ref().map(|d| d.auto_return);
    let dir = if ins.out_of_network {
        SpliceDirection::Out
    } else {
        SpliceDirection::In
    };
    match scte.splice(sh, dir, ins.event_id, duration, Some(preroll), auto) {
        Ok(_) => sh.channel_event(
            "scte35_relayed",
            serde_json::json!({"event_id": ins.event_id, "out": ins.out_of_network, "preroll_ms": preroll}),
        ),
        Err(e) => sh.channel_event(
            "scte35_relay_skipped",
            serde_json::json!({"event_id": ins.event_id, "code": e.code, "message": e.message}),
        ),
    }
}
