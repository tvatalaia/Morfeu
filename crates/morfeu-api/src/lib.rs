//! Plano de controle do Morfeu: API REST com autenticação, perfis de acesso e auditoria.
//!
//! Rotas em `/api/v1` (ver `docs/02-arquitetura/API_SPEC.md`) e rotas operacionais
//! `/healthz` e `/readyz`.

pub mod alarms;
pub mod audit;
pub mod caliope;
pub mod channels;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod extract;
pub mod health;
pub mod manager;
pub mod mpts;
pub mod netif;
pub mod notify;
pub mod password;
pub mod principal;
pub mod ratelimit;
pub mod rbac;
pub mod remux_monitor;
pub mod request_id;
pub mod retention;
pub mod routes;
pub mod state;
pub mod units;
pub mod util;
pub mod vault;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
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
            units: cfg.systemd.then(|| units::Units {
                systemctl: cfg.systemctl_bin.clone(),
                journalctl: cfg.journalctl_bin.clone(),
            }),
        },
        Arc::clone(&clock),
    ));
    std::fs::create_dir_all(cfg.data_dir.join("slates"))?;
    tokio::spawn(persist_events(db.clone(), manager.subscribe()));
    let alarms =
        alarms::Alarms::start(db.clone(), Arc::clone(&clock), Arc::clone(&manager)).await?;
    let notifier = notify::Notifier::start(
        db.clone(),
        vault.clone(),
        Arc::clone(&clock),
        Arc::clone(&alarms),
        cfg.run_dir.clone(),
        cfg.webhook_allow_loopback,
    );
    let health = health::Health::start(
        db.clone(),
        Arc::clone(&clock),
        Arc::clone(&manager),
        Arc::clone(&alarms),
        cfg.data_dir.clone(),
    );
    let write_lock: Arc<tokio::sync::Mutex<()>> = Arc::default();
    retention::spawn(
        db.clone(),
        Arc::clone(&clock),
        Arc::clone(&write_lock),
        cfg.data_dir.clone(),
    );
    let muxes = Arc::new(mpts::Muxes::new(
        cfg.worker_bin.clone(),
        cfg.run_dir.clone(),
    ));
    let remuxes = Arc::new(mpts::Remuxes::new(
        cfg.worker_bin.clone(),
        cfg.run_dir.clone(),
    ));
    let st = AppState {
        muxes,
        remuxes,
        edges: Arc::default(),
        diagnostics: Arc::new(tokio::sync::Semaphore::new(2)),
        alarms,
        notifier,
        health,
        idempotency: Arc::default(),
        db,
        cfg: Arc::new(cfg),
        clock,
        limiter: Arc::new(RateLimiter::default()),
        ws_open: Arc::default(),
        write_lock,
        setup_done: Arc::new(AtomicBool::new(false)),
        vault,
        manager,
    };
    netif::spawn_monitor(st.clone());
    remux_monitor::spawn(st.clone());
    // o motor da legenda automática lê o vocabulário de um arquivo
    if let Ok(v) = caliope::load(&st).await {
        if let Err(e) = caliope::write_file(&st.cfg, &v) {
            tracing::warn!(erro = %e, "vocabulário da legenda não gravado em disco");
        }
    }
    Ok(st)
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
                // alarmes repassados a uma conexão nova já estão no log
                if data["replay"] == true {
                    continue;
                }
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

/// Rotas do Lote E: presets e MPTS (M14); alarmes, notificações e saúde (M12).
fn lote_e_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/presets",
            get(routes::presets::list).post(routes::presets::create),
        )
        .route(
            "/presets/{id}",
            get(routes::presets::get)
                .patch(routes::presets::patch)
                .delete(routes::presets::delete),
        )
        .route(
            "/channels/{id}/actions/save-as-preset",
            post(routes::presets::save_as),
        )
        .route("/config/export", get(routes::config::export))
        .route("/config/import", post(routes::config::import))
        .route(
            "/muxes",
            get(routes::muxes::list).post(routes::muxes::create),
        )
        .route(
            "/muxes/{id}",
            get(routes::muxes::get)
                .patch(routes::muxes::patch)
                .delete(routes::muxes::delete),
        )
        .route(
            "/remuxes",
            get(routes::remuxes::list).post(routes::remuxes::create),
        )
        .route(
            "/remuxes/{id}",
            get(routes::remuxes::get)
                .patch(routes::remuxes::patch)
                .delete(routes::remuxes::delete),
        )
        .route("/remuxes/{id}/actions/start", post(routes::remuxes::start))
        .route("/remuxes/{id}/actions/stop", post(routes::remuxes::stop))
        .route("/muxes/preview", post(routes::muxes::preview))
        .route("/muxes/import-backup", post(routes::muxes::import_backup))
        .route("/muxes/{id}/actions/start", post(routes::muxes::start))
        .route("/muxes/{id}/actions/stop", post(routes::muxes::stop))
        .route("/system/health", get(system::health))
        .route("/system/health/history", get(system::health_history))
        .route("/alarms/active", get(routes::alarms::active))
        .route("/alarms/history", get(routes::alarms::history))
        .route("/alarms/{id}/actions/ack", post(routes::alarms::ack))
        .route("/alarm-definitions", get(routes::alarms::definitions))
        .route(
            "/alarm-definitions/{code}",
            axum::routing::patch(routes::alarms::patch_definition),
        )
        .route(
            "/notification-targets",
            get(routes::notifications::list).post(routes::notifications::create),
        )
        .route(
            "/notification-targets/{id}",
            axum::routing::patch(routes::notifications::patch)
                .delete(routes::notifications::delete),
        )
        .route(
            "/notification-targets/{id}/actions/test",
            post(routes::notifications::test),
        )
        .route("/system/capacity", get(system::capacity))
        .route("/system/versions", get(system::versions))
        .route("/system/hardware/detect", post(system::detect))
        .route("/system/captions", get(system::captions))
        .route("/system/captions/vocabulary", put(system::put_vocabulary))
        .route("/system/diagnostics", get(routes::diagnostics::list))
        .route(
            "/system/diagnostics/{id}/run",
            post(routes::diagnostics::run),
        )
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
        .route(
            "/system/network",
            get(system::network).patch(system::set_network),
        )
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
        .merge(lote_e_routes())
        .fallback(not_found)
        .layer(from_fn_with_state(st.clone(), setup_gate));

    Router::new()
        .route("/healthz", get(ops::healthz))
        .route("/readyz", get(ops::readyz))
        .route("/metrics", get(routes::metrics::metrics))
        .nest("/api/v1", v1)
        .fallback(not_found)
        .layer(from_fn(request_id::layer))
        .with_state(st)
}
