//! Biblioteca do worker de mídia.
//!
//! Nesta fase: verificação dos elementos GStreamer exigidos e um pipeline de
//! teste montado pela API do GStreamer (nunca por texto de `gst-launch`, ver
//! `SECURITY_AND_COMPLIANCE.md` §6, A03).

use anyhow::{bail, Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;

/// Elementos obrigatórios para o modo emulação (sem DeckLink nem GPU).
pub const REQUIRED_EMULATION: &[&str] = &["videotestsrc", "audiotestsrc", "mpegtsmux", "tsdemux"];

/// Elementos necessários em produção. A ausência gera aviso, não erro, até o marco M15.
pub const REQUIRED_PRODUCTION: &[&str] = &[
    "decklinkvideosrc",
    "decklinkvideosink",
    "nvh264enc",
    "x264enc",
    "srtsink",
    "srtsrc",
    "fallbackswitch",
    "hlssink3",
];

/// Resultado da verificação de elementos.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ElementReport {
    /// Elementos encontrados.
    pub present: Vec<&'static str>,
    /// Elementos ausentes.
    pub missing: Vec<&'static str>,
}

/// Verifica quais elementos da lista estão registrados no GStreamer.
///
/// # Errors
/// Retorna erro se o GStreamer não inicializar.
pub fn check_elements(names: &[&'static str]) -> Result<ElementReport> {
    gst::init().context("falha ao inicializar o GStreamer")?;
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
