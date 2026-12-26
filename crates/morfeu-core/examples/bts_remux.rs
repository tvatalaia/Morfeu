//! Grava o BTS de teste e o mesmo BTS depois do re-mux leve, para conferir com outras
//! ferramentas (TSDuck, analisador do Chronos).
//! Uso: `cargo run -p morfeu-core --example bts_remux -- <entrada.bts> <saida.bts> <canal> <area>`
#![allow(clippy::unwrap_used)]
use morfeu_core::bts::{test_signal, NitPatch, Remux};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let input = test_signal(40, true);
    std::fs::write(&a[1], &input).unwrap();
    let mut out = input.clone();
    let mut r = Remux::new(NitPatch {
        channel: Some(a[3].parse().unwrap()),
        area_code: Some(a[4].parse().unwrap()),
        ..NitPatch::default()
    });
    for c in out.chunks_mut(7 * 204) {
        r.process(c);
    }
    std::fs::write(&a[2], &out).unwrap();
    println!("{:?}", r.counters());
}
