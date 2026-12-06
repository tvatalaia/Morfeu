//! Rotas operacionais (`API_SPEC.md` §5.10).

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;

use crate::state::AppState;

/// Resposta de `/healthz`.
#[derive(Debug, Serialize)]
pub struct Health {
    /// Sempre `"ok"`.
    pub status: &'static str,
    /// Versão.
    pub version: &'static str,
}

/// O processo responde.
pub async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: morfeu_core::VERSION,
    })
}

/// O banco responde (os workers entram no marco M5).
pub async fn readyz(State(st): State<AppState>) -> StatusCode {
    match sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&st.db)
        .await
    {
        Ok(_) => StatusCode::OK,
        Err(e) => {
            tracing::warn!(error = %e, "banco indisponível no readyz");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}
