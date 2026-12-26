//! Grava o BTS de teste remontado numa transmissão nova (H2: camada B em 64QAM 3/4 ou a
//! modulação pedida), para conferir com outras ferramentas (TSDuck, analisador do Chronos).
//! Uso: `cargo run -p morfeu-core --example bts_rebuild -- <saida.bts> <canal> <modulacao-B>`
#![allow(clippy::unwrap_used)]
use morfeu_core::bts::{test_signal, NitPatch, Remux, TxParams, BTS};
use morfeu_core::isdb_frame::{hitachi_layout, Rebuilder};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut layout = hitachi_layout();
    layout.layers[1].modulation = serde_json::from_value(serde_json::json!(a[3])).unwrap();
    let mut input = test_signal(41, true);
    let mut r = Remux::with_tx(
        NitPatch {
            channel: Some(a[2].parse().unwrap()),
            ..NitPatch::default()
        },
        Some(TxParams::from_layout(&layout)),
    );
    let mut rb = Rebuilder::new(layout, true);
    let n = rb.slots_per_frame();
    let mut out = Vec::with_capacity(40 * n * BTS);
    for (k, c) in input.chunks_mut(n * BTS).enumerate() {
        r.process(c);
        rb.feed(c);
        // um quadro de folga: a saída começa depois do primeiro quadro de entrada
        if k == 0 {
            continue;
        }
        for _ in 0..n {
            out.extend_from_slice(&rb.next_slot());
        }
    }
    std::fs::write(&a[1], &out).unwrap();
    println!("{:?} lag={}", rb.counts(), rb.lag());
}
