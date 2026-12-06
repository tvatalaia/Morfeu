//! Plano de controle do Morfeu: API REST com autenticação, perfis de acesso e auditoria.
//!
//! Rotas em `/api/v1` (ver `docs/02-arquitetura/API_SPEC.md`) e rotas operacionais
//! `/healthz` e `/readyz`.

pub mod audit;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod extract;
pub mod password;
pub mod principal;
pub mod ratelimit;
pub mod rbac;
pub mod request_id;
pub mod routes;
pub mod state;
pub mod util;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;

use crate::clock::Clock;
use crate::config::Config;
use crate::error::ApiError;
use crate::ratelimit::RateLimiter;
use crate::routes::{audit as audit_routes, auth, ops, setup, tokens, users};
use crate::state::AppState;

/// Cria o estado: abre o banco e aplica as migrations.
///
/// # Errors
/// Falha ao abrir ou migrar o banco.
pub async fn build_state(cfg: Config, clock: Arc<dyn Clock>) -> anyhow::Result<AppState> {
    let db = db::connect(&cfg.database_url).await?;
    Ok(AppState {
        db,
        cfg: Arc::new(cfg),
        clock,
        limiter: Arc::new(RateLimiter::default()),
        write_lock: Arc::default(),
        setup_done: Arc::new(AtomicBool::new(false)),
    })
}

/// Enquanto o assistente não terminou, só `/api/v1/setup` responde (US-1.1).
async fn setup_gate(State(st): State<AppState>, req: Request, next: Next) -> Response {
    // dentro do `nest`, o caminho chega sem o prefixo; o original fica nas extensões
    let path = req
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map_or_else(|| req.uri().path().to_string(), |u| u.path().to_string());
    if path == "/api/v1/setup" {
        return next.run(req).await;
    }
    match st.is_setup_done().await {
        Ok(true) => next.run(req).await,
        Ok(false) => ApiError::setup_required().into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

async fn not_found() -> ApiError {
    ApiError::not_found()
}

/// Monta o roteador.
pub fn router(st: AppState) -> Router {
    let v1 = Router::new()
        .route("/setup", get(setup::status).post(setup::complete))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me))
        .route("/auth/password", post(auth::change_password))
        .route("/users", get(users::list).post(users::create))
        .route(
            "/users/{id}",
            get(users::get).patch(users::patch).delete(users::delete),
        )
        .route("/users/{id}/actions/unlock", post(users::unlock))
        .route(
            "/users/{id}/actions/reset-password",
            post(users::reset_password),
        )
        .route("/tokens", get(tokens::list).post(tokens::create))
        .route("/tokens/{id}", delete(tokens::revoke))
        .route("/audit", get(audit_routes::list))
        .route("/audit/export.csv", get(audit_routes::export_csv))
        .route("/audit/verify", get(audit_routes::check))
        .fallback(not_found)
        .layer(from_fn_with_state(st.clone(), setup_gate));

    Router::new()
        .route("/healthz", get(ops::healthz))
        .route("/readyz", get(ops::readyz))
        .nest("/api/v1", v1)
        .fallback(not_found)
        .layer(from_fn(request_id::layer))
        .with_state(st)
}
