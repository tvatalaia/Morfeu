//! Binário `morfeu-api`.

use std::sync::Arc;

use anyhow::Context;
use morfeu_api::clock::SystemClock;
use morfeu_api::config::Config;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::try_from_env("MORFEU_LOG").unwrap_or_else(|_| "info".into()))
        .init();

    let cfg = Config::from_env();
    let addr = cfg.listen.clone();
    let st = morfeu_api::build_state(cfg, Arc::new(SystemClock))
        .await
        .context("falha ao abrir o banco")?;
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("não foi possível escutar em {addr}"))?;
    tracing::info!(%addr, version = morfeu_core::VERSION, "morfeu-api iniciada");

    let manager = std::sync::Arc::clone(&st.manager);
    let emulation = st.cfg.emulation;
    let served = axum::serve(listener, morfeu_api::router(st))
        .with_graceful_shutdown(stop_signal())
        .await
        .context("servidor HTTP encerrou com erro");
    // em emulação os workers são filhos desta API e param junto;
    // em produção (systemd) eles seguem no ar (ADR-004)
    if emulation {
        manager.stop_all().await;
    }
    served
}

/// SIGINT (Ctrl+C) ou SIGTERM (`kill`, systemd, Docker): encerramento limpo. Sem o
/// SIGTERM, a API em emulação saía deixando os workers filhos órfãos no ar.
async fn stop_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        }
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}
