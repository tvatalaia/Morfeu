//! Grava PES de legenda ABNT num arquivo, para conferir com um decodificador de referência.
//! Uso: `cargo run -p morfeu-core --example abnt_dump -- <arquivo> <hd|1seg>`
#![allow(clippy::unwrap_used)]
use morfeu_core::abnt_cc::{management_group, pes, statement_body, statement_group, Plane};
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let plane = if args.get(2).map(String::as_str) == Some("1seg") {
        Plane::OneSeg
    } else {
        Plane::FullSeg
    };
    let caps: [&[&str]; 3] = [
        &["Boa noite, Aracaju!"],
        &["Atenção: previsão de chuva", "no litoral sergipano às 15h."],
        &[],
    ];
    let mut out = Vec::new();
    let mut pts = 90_000_u64;
    out.extend(pes(&management_group(), pts));
    for c in caps {
        let lines: Vec<String> = c.iter().map(|s| (*s).to_string()).collect();
        out.extend(pes(&statement_group(&statement_body(&lines, plane)), pts));
        pts += 3 * 90_000;
    }
    std::fs::File::create(&args[1])
        .unwrap()
        .write_all(&out)
        .unwrap();
}
