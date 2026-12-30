//! Binário `morfeu-worker`.
//!
//! - `morfeu-worker --version`
//! - `morfeu-worker check` — lista os elementos GStreamer exigidos.
//! - `morfeu-worker decklink` — placas DeckLink encontradas, em JSON (a API usa).
//! - `morfeu-worker run <config.json>` — põe o canal no ar (usado pelo systemd).
//! - `morfeu-worker mpts <config.json>` — junta canais num MPTS (US-2.5).
//! - `morfeu-worker remux <config.json>` — re-mux de BTS para retransmissora (ADR-009).
//! - `morfeu-worker edge <config.json>` — Morfeu Edge na retransmissora: SRT → UDP (H3).
//!
//! Códigos de saída: 0 parado a pedido, 2 configuração inválida, 3 não entrou no ar
//! em 10 s, 4 erro do pipeline, 5 falha ao iniciar.

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use morfeu_proto::worker::{WorkerConfig, WORKER_CONFIG_VERSION};
use morfeu_worker::{check_elements, runtime, REQUIRED_EMULATION, REQUIRED_PRODUCTION};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version") => {
            println!("morfeu-worker {}", morfeu_core::VERSION);
            ExitCode::SUCCESS
        }
        Some("check") => check(),
        Some("decklink") => match morfeu_worker::decklink::probe() {
            Ok(p) => {
                println!("{}", serde_json::to_string(&p).unwrap_or_default());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("morfeu-worker decklink: {e}");
                ExitCode::from(5)
            }
        },
        Some("run") => match args.get(2) {
            Some(path) => run(path),
            None => usage(),
        },
        Some("mpts") => match args.get(2) {
            Some(path) => mpts(path),
            None => usage(),
        },
        Some("remux") => match args.get(2) {
            Some(path) => remux(path),
            None => usage(),
        },
        Some("edge") => match args.get(2) {
            Some(path) => edge(path),
            None => usage(),
        },
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "uso: morfeu-worker [--version | check | decklink | run <config.json> | mpts <config.json> | remux <config.json> | edge <config.json>]"
    );
    ExitCode::from(2)
}

fn run(path: &str) -> ExitCode {
    let cfg: WorkerConfig = match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("morfeu-worker: configuração inválida em {path}: {e}");
            return ExitCode::from(2);
        }
    };
    if cfg.v != WORKER_CONFIG_VERSION {
        eprintln!("morfeu-worker: versão de configuração {} não suportada (esperada {WORKER_CONFIG_VERSION})", cfg.v);
        return ExitCode::from(2);
    }
    let term = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        if let Err(e) = signal_hook::flag::register(sig, Arc::clone(&term)) {
            eprintln!("morfeu-worker: não foi possível tratar o sinal {sig}: {e}");
        }
    }
    let handle = match runtime::start(&cfg) {
        Ok(h) => h,
        Err(e) => {
            eprintln!(
                "morfeu-worker: falha ao iniciar o canal {}: {e}",
                cfg.channel_id
            );
            return ExitCode::from(5);
        }
    };
    eprintln!(
        "morfeu-worker: canal {} iniciando (socket {})",
        cfg.channel_id,
        handle.socket.display()
    );
    let exit = handle.wait_with(|| term.load(Ordering::SeqCst));
    eprintln!(
        "morfeu-worker: canal {} encerrado: {exit:?}",
        cfg.channel_id
    );
    ExitCode::from(exit.code())
}

fn mpts(path: &str) -> ExitCode {
    let cfg: morfeu_proto::mpts::MptsConfig = match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("morfeu-worker: configuração de MPTS inválida em {path}: {e}");
            return ExitCode::from(2);
        }
    };
    if cfg.v != morfeu_proto::mpts::MPTS_CONFIG_VERSION {
        eprintln!(
            "morfeu-worker: versão de configuração de MPTS {} não suportada",
            cfg.v
        );
        return ExitCode::from(2);
    }
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
    }
    match morfeu_worker::mpts::run(&cfg, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("morfeu-worker: MPTS {}: {e}", cfg.mux_id);
            ExitCode::from(5)
        }
    }
}

fn remux(path: &str) -> ExitCode {
    let cfg: morfeu_proto::remux::RemuxConfig = match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("morfeu-worker: configuração de re-mux inválida em {path}: {e}");
            return ExitCode::from(2);
        }
    };
    if cfg.version != morfeu_proto::remux::REMUX_CONFIG_VERSION {
        eprintln!(
            "morfeu-worker: versão de configuração de re-mux {} não suportada",
            cfg.version
        );
        return ExitCode::from(2);
    }
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
    }
    match morfeu_worker::remux::run(&cfg, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("morfeu-worker: re-mux {}: {e}", cfg.remux_id);
            ExitCode::from(5)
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

fn edge(path: &str) -> ExitCode {
    let cfg: morfeu_proto::remux::EdgeConfig = match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("morfeu-worker: configuração do Edge inválida em {path}: {e}");
            return ExitCode::from(2);
        }
    };
    if cfg.version != morfeu_proto::remux::EDGE_CONFIG_VERSION {
        eprintln!(
            "morfeu-worker: versão de configuração do Edge {} não suportada",
            cfg.version
        );
        return ExitCode::from(2);
    }
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
    }
    match morfeu_worker::edge::run(&cfg, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("morfeu-worker: Edge {}: {e}", cfg.name);
            ExitCode::from(5)
        }
    }
}
