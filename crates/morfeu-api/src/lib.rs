//! Plano de controle do Morfeu: API REST com autenticação, perfis de acesso e auditoria.
//!
//! Rotas em `/api/v1` (ver `docs/02-arquitetura/API_SPEC.md`) e rotas operacionais
//! `/healthz` e `/readyz`.

pub mod audit;
pub mod channels;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod extract;
pub mod manager;
pub mod password;
pub mod principal;
pub mod ratelimit;
pub mod rbac;
pub mod request_id;
pub mod routes;
pub mod state;
pub mod util;
pub mod vault;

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
use crate::routes::{
    audit as audit_routes, auth, channels as ch, ops, outputs as outs, setup, slates, system,
    tokens, users, ws,
};
use crate::state::AppState;

/// Cria o estado: abre o banco e aplica as migrations.
///
/// # Errors
/// Falha ao abrir ou migrar o banco.
pub async fn build_state(cfg: Config, clock: Arc<dyn Clock>) -> anyhow::Result<AppState> {
    let db = db::connect(&cfg.database_url).await?;
    let vault = match &cfg.master_key_path {
        Some(p) => vault::Vault::from_file(p)?,
        None => vault::Vault::random(),
    };
    let manager = Arc::new(manager::Manager::new(
        manager::ManagerConfig {
            worker_bin: cfg.worker_bin.clone(),
            run_dir: cfg.run_dir.clone(),
            restart_delay: cfg.restart_delay,
            max_failures: cfg.max_failures,
            failure_window: cfg.failure_window,
            hang_timeout: cfg.hang_timeout,
        },
        Arc::clone(&clock),
    ));
    std::fs::create_dir_all(cfg.data_dir.join("slates"))?;
    tokio::spawn(persist_events(db.clone(), manager.subscribe()));
    Ok(AppState {
        idempotency: Arc::default(),
        db,
        cfg: Arc::new(cfg),
        clock,
        limiter: Arc::new(RateLimiter::default()),
        write_lock: Arc::default(),
        setup_done: Arc::new(AtomicBool::new(false)),
        vault,
        manager,
    })
}

/// Grava no `channel_event` os eventos operacionais publicados pelo supervisor.
async fn persist_events(
    db: sqlx::SqlitePool,
    mut rx: tokio::sync::broadcast::Receiver<manager::LiveEvent>,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match rx.recv().await {
            Ok(manager::LiveEvent::ChannelEvent {
                channel_id,
                at,
                kind,
                data,
            }) => {
                let r = sqlx::query(
                    "INSERT INTO channel_event (channel_id, at, type, data) VALUES (?, ?, ?, ?)",
                )
                .bind(&channel_id)
                .bind(&at)
                .bind(&kind)
                .bind(data.to_string())
                .execute(&db)
                .await;
                if let Err(e) = r {
                    tracing::warn!(%channel_id, %kind, "evento não gravado: {e}");
                }
            }
            Ok(_) => {}
            Err(RecvError::Lagged(n)) => tracing::warn!("{n} eventos ao vivo perdidos"),
            Err(RecvError::Closed) => break,
        }
    }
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
        .route("/channels", get(ch::list).post(ch::create))
        .route("/channels/validate", post(ch::validate))
        .route(
            "/channels/{id}",
            get(ch::get).patch(ch::patch).delete(ch::delete),
        )
        .route("/channels/{id}/status", get(ch::status))
        .route("/channels/{id}/events", get(ch::events))
        .route("/channels/{id}/splices", post(routes::splices::create))
        .route(
            "/channels/{id}/secrets/{field}/actions/reveal",
            post(routes::secrets::reveal),
        )
        .route(
            "/channels/{id}/splices/current",
            get(routes::splices::current),
        )
        .route("/channels/{id}/outputs", get(outs::list).post(outs::create))
        .route(
            "/channels/{id}/outputs/{oid}",
            axum::routing::patch(outs::patch).delete(outs::delete),
        )
        .route(
            "/channels/{id}/outputs/{oid}/actions/enable",
            post(outs::enable),
        )
        .route(
            "/channels/{id}/outputs/{oid}/actions/disable",
            post(outs::disable),
        )
        .route("/channels/{id}/thumbnail.jpg", get(ch::thumbnail))
        .route("/channels/{id}/actions/start", post(ch::start))
        .route("/channels/{id}/actions/stop", post(ch::stop))
        .route("/channels/{id}/actions/restart", post(ch::restart))
        .route("/channels/{id}/actions/apply", post(ch::apply))
        .route("/system/hardware", get(system::hardware))
        .route("/system/capacity", get(system::capacity))
        .route(
            "/slates",
            get(slates::list)
                .post(slates::upload)
                .layer(axum::extract::DefaultBodyLimit::max(
                    slates::MAX_BYTES + 64 * 1024,
                )),
        )
        .route("/slates/{id}", delete(slates::delete))
        .route("/ws", get(ws::upgrade))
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
