//! Biblioteca da `morfeu-api`.
//!
//! Nesta fase expõe só as rotas operacionais `/healthz` e `/readyz`
//! (ver `API_SPEC.md` §5.10). As rotas `/api/v1` entram a partir do marco M3.

use axum::{http::StatusCode, routing::get, Json, Router};
use serde::Serialize;

/// Resposta de `/healthz`.
#[derive(Debug, Serialize)]
pub struct Health {
    /// Sempre `"ok"` quando o processo responde.
    pub status: &'static str,
    /// Versão do pacote.
    pub version: &'static str,
}

/// Monta o roteador HTTP da aplicação.
pub fn router() -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
}

async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: morfeu_core::VERSION,
    })
}

/// Fica `503` até o banco e os workers serem verificados (marco M3).
async fn readyz() -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}
