//! Binário `morfeu-worker`.
//!
//! Uso nesta fase:
//! - `morfeu-worker --version`
//! - `morfeu-worker check` — lista os elementos GStreamer exigidos.

use std::process::ExitCode;

use morfeu_worker::{check_elements, REQUIRED_EMULATION, REQUIRED_PRODUCTION};

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("--version") => {
            println!("morfeu-worker {}", morfeu_core::VERSION);
            ExitCode::SUCCESS
        }
        Some("check") => check(),
        _ => {
            eprintln!("uso: morfeu-worker [--version | check]");
            ExitCode::from(2)
        }
    }
}

fn check() -> ExitCode {
    let mut ok = true;
    for (label, list, mandatory) in [
        ("emulação", REQUIRED_EMULATION, true),
        ("produção", REQUIRED_PRODUCTION, false),
    ] {
        match check_elements(list) {
            Ok(report) => {
                println!("[{label}] presentes: {}", report.present.join(", "));
                if !report.missing.is_empty() {
                    println!("[{label}] ausentes:  {}", report.missing.join(", "));
                    ok &= !mandatory;
                }
            }
            Err(err) => {
                eprintln!("erro: {err:#}");
                return ExitCode::FAILURE;
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
