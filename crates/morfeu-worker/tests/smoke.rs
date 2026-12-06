//! Testes de fumaça do worker: rodam sem DeckLink e sem GPU.

use morfeu_worker::{check_elements, run_smoke_pipeline, REQUIRED_EMULATION};

#[test]
fn elementos_de_emulacao_estao_instalados() {
    let report = check_elements(REQUIRED_EMULATION).unwrap();
    assert!(report.missing.is_empty(), "ausentes: {:?}", report.missing);
}

#[test]
fn pipeline_sintetico_termina_com_eos() {
    run_smoke_pipeline(30).unwrap();
}
