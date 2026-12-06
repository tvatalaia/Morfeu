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

    axum::serve(listener, morfeu_api::router(st))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("servidor HTTP encerrou com erro")
}
