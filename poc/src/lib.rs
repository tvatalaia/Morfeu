//! Utilitários comuns da PoC.
use anyhow::{bail, Context, Result};
use gst::prelude::*;

/// Inicializa o GStreamer e registra estaticamente os plugins Rust usados na PoC.
pub fn init() -> Result<()> {
    gst::init()?;
    gstfallbackswitch::plugin_register_static().context("registrar fallbackswitch")?;
    Ok(())
}

pub fn make(factory: &str) -> Result<gst::Element> {
    gst::ElementFactory::make(factory).build().with_context(|| format!("elemento {factory}"))
}

/// Roda o pipeline até EOS, erro ou o tempo limite.
pub fn run_until_eos(pipeline: &gst::Pipeline, timeout_s: u64) -> Result<()> {
    pipeline.set_state(gst::State::Playing)?;
    let bus = pipeline.bus().context("sem barramento")?;
    let msg = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(timeout_s),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null)?;
    match msg.as_ref().map(|m| m.view()) {
        Some(gst::MessageView::Eos(_)) => Ok(()),
        Some(gst::MessageView::Error(e)) => bail!("erro: {} ({:?})", e.error(), e.debug()),
        _ => bail!("tempo limite de {timeout_s} s"),
    }
}
