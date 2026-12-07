//! Retenção (T12.9, `DATABASE_SCHEMA.md` §4): apaga o que passou do prazo, remove de vez
//! os objetos excluídos e anonimiza os usuários excluídos (LGPD). Roda a cada hora.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::audit::{self, Actor, Entry};
use crate::clock::{iso, Clock};

/// Intervalo entre rodadas.
pub const EVERY: Duration = Duration::from_secs(3600);

/// O que uma rodada removeu.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct Report {
    /// Linhas de `metric_minute`.
    pub metrics: u64,
    /// Linhas de `channel_event`.
    pub channel_events: u64,
    /// Alarmes fechados.
    pub alarms: u64,
    /// Entregas concluídas ou abandonadas.
    pub outbox: u64,
    /// Linhas de auditoria.
    pub audit: u64,
    /// Sessões vencidas.
    pub sessions: u64,
    /// Canais excluídos removidos de vez.
    pub channels: u64,
    /// Slates excluídos removidos de vez.
    pub slates: u64,
    /// Usuários anonimizados.
    pub users_anonymized: u64,
}

async fn days(db: &SqlitePool, key: &str, default: i64) -> i64 {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM setting WHERE key = ?")
        .bind(key)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
    v.and_then(|s| s.trim_matches('"').parse::<i64>().ok())
        .filter(|d| *d >= 1)
        .unwrap_or(default)
}

/// Uma rodada.
///
/// # Errors
/// Erro do banco.
pub async fn run_once(
    db: &SqlitePool,
    clock: &dyn Clock,
    write_lock: &Mutex<()>,
    data_dir: &std::path::Path,
) -> Result<Report, sqlx::Error> {
    let now_t = clock.now();
    let now = iso(now_t);
    let cutoff = |d: i64| iso(now_t - time::Duration::days(d));
    let mut r = Report::default();
    let del = |sql: &'static str, at: String| async move {
        sqlx::query(sql)
            .bind(at)
            .execute(db)
            .await
            .map(|x| x.rows_affected())
    };
    r.metrics = del(
        "DELETE FROM metric_minute WHERE minute < ?",
        cutoff(days(db, "retention.metric_days", 7).await),
    )
    .await?;
    r.channel_events = del(
        "DELETE FROM channel_event WHERE at < ?",
        cutoff(days(db, "retention.channel_event_days", 90).await),
    )
    .await?;
    r.outbox = del(
        "DELETE FROM notification_outbox WHERE COALESCE(sent_at, gave_up_at) < ?",
        cutoff(days(db, "retention.outbox_days", 30).await),
    )
    .await?;
    r.alarms = del(
        "DELETE FROM alarm_event WHERE cleared_at IS NOT NULL AND cleared_at < ?",
        cutoff(days(db, "retention.alarm_days", 365).await),
    )
    .await?;
    r.sessions = del("DELETE FROM session WHERE expires_at < ?", now.clone()).await?;

    let gone = cutoff(days(db, "retention.deleted_days", 30).await);
    purge_deleted(db, &now, &gone, data_dir, &mut r).await?;
    let audit_cutoff = cutoff(days(db, "retention.audit_days", 365).await);
    r.audit = purge_audit(db, write_lock, &now, &audit_cutoff).await?;
    if r != Report::default() {
        tracing::info!(?r, "retenção aplicada");
    }
    Ok(r)
}

/// Roda a retenção a cada hora.
pub fn spawn(db: SqlitePool, clock: Arc<dyn Clock>, write_lock: Arc<Mutex<()>>, data_dir: PathBuf) {
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(EVERY);
        loop {
            iv.tick().await;
            if let Err(e) = run_once(&db, clock.as_ref(), &write_lock, &data_dir).await {
                tracing::warn!("retenção falhou: {e}");
            }
        }
    });
}

/// Remove de vez canais e slates excluídos há mais que o prazo e anonimiza os usuários.
async fn purge_deleted(
    db: &SqlitePool,
    now: &str,
    gone: &str,
    data_dir: &std::path::Path,
    r: &mut Report,
) -> Result<(), sqlx::Error> {
    r.channels = sqlx::query("DELETE FROM channel WHERE deleted_at IS NOT NULL AND deleted_at < ?")
        .bind(gone)
        .execute(db)
        .await?
        .rows_affected();
    let slates: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, file FROM slate WHERE deleted_at IS NOT NULL AND deleted_at < ?
         AND id NOT IN (SELECT slate_id FROM channel WHERE slate_id IS NOT NULL)",
    )
    .bind(gone)
    .fetch_all(db)
    .await?;
    for (id, file) in slates {
        sqlx::query("DELETE FROM slate WHERE id = ?")
            .bind(&id)
            .execute(db)
            .await?;
        let _ = std::fs::remove_file(data_dir.join("slates").join(file));
        r.slates += 1;
    }
    // o ID fica (a auditoria aponta para ele); nome, e-mail e senha saem
    r.users_anonymized = sqlx::query(
        "UPDATE user SET username = 'excluido-' || substr(id, 1, 8), display_name = 'Usuário excluído',
                email = NULL, password_hash = '!', last_login_at = NULL, locked_until = NULL,
                first_failed_at = NULL, failed_logins = 0, version = version + 1, updated_at = ?
         WHERE deleted_at IS NOT NULL AND deleted_at < ? AND username NOT LIKE 'excluido-%'",
    )
    .bind(now)
    .bind(gone)
    .execute(db)
    .await?
    .rows_affected();
    Ok(())
}

/// Auditoria: a trava só abre dentro desta transação, e a remoção vira um registro novo.
async fn purge_audit(
    db: &SqlitePool,
    write_lock: &Mutex<()>,
    now: &str,
    cutoff: &str,
) -> Result<u64, sqlx::Error> {
    let _g = write_lock.lock().await;
    let mut tx = db.begin().await?;
    let old: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE at < ?")
        .bind(cutoff)
        .fetch_one(&mut *tx)
        .await?;
    if old == 0 {
        return Ok(0);
    }
    sqlx::query("UPDATE audit_retention_guard SET allowed = 1 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    let removed = sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("UPDATE audit_retention_guard SET allowed = 0 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        now,
        &Actor::system(),
        Entry {
            action: "audit.retention",
            object_type: Some("audit_log"),
            object_id: None,
            before: None,
            after: Some(json!({"removed": removed, "before": cutoff})),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(removed)
}
