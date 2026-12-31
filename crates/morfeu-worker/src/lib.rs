//! Plano de mídia do Morfeu: um processo por canal (ARCHITECTURE §3, ADR-004).
//!
//! - [`pipeline`]: montagem do pipeline GStreamer pela API (nunca por texto).
//! - [`decoder`]: canal decoder/IRD (TS por rede → SDI).
//! - [`runtime`]: ciclo de vida, métricas, congelamento e encerramento limpo.
//! - [`ipc`]: socket Unix de controle.
//! - [`outputs`]: saídas como blocos que entram e saem com o canal no ar.
//! - [`srt`]: conexões SRT, estatísticas, reconexão e alarmes.
//!
//! O worker escreve diagnósticos no stderr, que o systemd leva ao journald.

pub mod autocap;
pub mod bts_srt;
pub mod captions;
pub mod csa;
pub mod decklink;
pub mod decoder;
pub mod disk;
pub mod edge;
pub mod ipc;
pub mod mpts;
pub mod oneseg;
pub mod outputs;
pub mod pipeline;
pub mod remux;
pub mod runtime;
pub mod scte;
pub mod shared;
pub mod srt;
pub mod transcoder;

use anyhow::{bail, Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;

/// Elementos obrigatórios para o modo emulação (sem DeckLink nem GPU).
pub const REQUIRED_EMULATION: &[&str] = &[
    "videotestsrc",
    "audiotestsrc",
    "x264enc",
    "avenc_aac",
    "mpegtsmux",
    "tsdemux",
    "udpsink",
    "srtsink",
    "srtsrc",
    "udpsrc",
    "rtpmp2tdepay",
    "avdec_h264",
    "avdec_h265",
    "avdec_mpeg2video",
    "avdec_aac",
    "avdec_ac3",
    "deinterlace",
    "interlace",
    "fallbackswitch",
    "hlssink2",
    "jpegenc",
    "level",
];

/// Elementos necessários em produção. A ausência gera aviso, não erro, até o marco M15.
pub const REQUIRED_PRODUCTION: &[&str] = &[
    "decklinkvideosrc",
    "decklinkaudiosrc",
    "decklinkvideosink",
    "decklinkaudiosink",
    "nvh264enc",
    "fdkaacenc",
];

/// Resultado da verificação de elementos.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ElementReport {
    /// Elementos encontrados.
    pub present: Vec<&'static str>,
    /// Elementos ausentes.
    pub missing: Vec<&'static str>,
}

/// Verifica quais elementos da lista estão registrados no GStreamer
/// (incluindo os embutidos no binário, como o `fallbackswitch`).
///
/// # Errors
/// Retorna erro se o GStreamer não inicializar.
pub fn check_elements(names: &[&'static str]) -> Result<ElementReport> {
    runtime::init_gst().context("falha ao inicializar o GStreamer")?;
    let mut report = ElementReport::default();
    for &name in names {
        if gst::ElementFactory::find(name).is_some() {
            report.present.push(name);
        } else {
            report.missing.push(name);
        }
    }
    Ok(report)
}

/// Roda um pipeline sintético curto (`videotestsrc` → `fakesink`) até o fim do fluxo.
///
/// # Errors
/// Retorna erro se o pipeline não puder ser montado ou terminar com erro.
pub fn run_smoke_pipeline(num_buffers: i32) -> Result<()> {
    gst::init().context("falha ao inicializar o GStreamer")?;
    let pipeline = gst::Pipeline::with_name("smoke");
    let src = gst::ElementFactory::make("videotestsrc")
        .property("num-buffers", num_buffers)
        .build()?;
    let sink = gst::ElementFactory::make("fakesink")
        .property("sync", false)
        .build()?;
    pipeline.add_many([&src, &sink])?;
    src.link(&sink)?;

    pipeline.set_state(gst::State::Playing)?;
    let bus = pipeline.bus().context("pipeline sem barramento")?;
    let outcome = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(10),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null)?;

    match outcome.as_ref().map(|m| m.view()) {
        Some(gst::MessageView::Eos(_)) => Ok(()),
        Some(gst::MessageView::Error(err)) => bail!("erro no pipeline: {}", err.error()),
        _ => bail!("pipeline não terminou em 10 s"),
    }
}
