//! Binário `morfeu-api`.

use anyhow::Context;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::try_from_env("MORFEU_LOG").unwrap_or_else(|_| "info".into()))
        .init();

    let addr = std::env::var("MORFEU_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("não foi possível escutar em {addr}"))?;
    tracing::info!(%addr, version = morfeu_core::VERSION, "morfeu-api iniciada");

    axum::serve(listener, morfeu_api::router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .context("servidor HTTP encerrou com erro")
}
