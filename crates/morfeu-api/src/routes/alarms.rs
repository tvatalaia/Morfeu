//! Alarmes: ativos, histórico, reconhecimento e definições (US-9.2, `API_SPEC.md` §5.7).

use axum::extract::{Path, Query, State};
use axum::Json;
use base64::Engine;
use morfeu_core::alarm::Severity;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::alarms::{fetch, AlarmRow, SELECT_ALARM};
use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// `GET /alarms/active`: abertos, do mais grave para o mais brando e do mais recente
/// para o mais antigo.
pub async fn active(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rows: Vec<AlarmRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT_ALARM} WHERE a.cleared_at IS NULL
         ORDER BY CASE a.severity WHEN 'critical' THEN 1 WHEN 'major' THEN 2 WHEN 'minor' THEN 3
                  WHEN 'warning' THEN 4 ELSE 5 END, a.opened_at DESC"
    )))
    .fetch_all(&st.db)
    .await?;
    let items: Vec<Value> = rows.iter().map(AlarmRow::json).collect();
    let unacked = items.iter().filter(|a| a["acked_at"].is_null()).count();
    Ok(Json(json!({"items": items, "unacknowledged": unacked})))
}

/// Filtros do histórico.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryFilter {
    channel_id: Option<String>,
    code: Option<String>,
    severity: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

fn decode_cursor(c: &str) -> Result<(String, String), ApiError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(c)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| Some((v["at"].as_str()?.to_string(), v["id"].as_str()?.to_string())))
        .ok_or_else(|| ApiError::bad_request("cursor inválido"))
}

/// `GET /alarms/history`: mais recentes primeiro, paginado por cursor.
pub async fn history(
    State(st): State<AppState>,
    p: Principal,
    Query(f): Query<HistoryFilter>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    if let Some(s) = &f.severity {
        s.parse::<Severity>()
            .map_err(|_| ApiError::bad_request("severidade inválida"))?;
    }
    let limit = f.limit.unwrap_or(50).clamp(1, 500);
    let cursor = f.cursor.as_deref().map(decode_cursor).transpose()?;
    let mut sql = format!("{SELECT_ALARM} WHERE 1 = 1");
    let mut binds: Vec<String> = Vec::new();
    if let Some(c) = &f.channel_id {
        sql.push_str(" AND a.channel_id = ?");
        binds.push(c.clone());
    }
    if let Some(c) = &f.code {
        sql.push_str(" AND a.code = ?");
        binds.push(c.clone());
    }
    if let Some(s) = &f.severity {
        sql.push_str(" AND a.severity = ?");
        binds.push(s.clone());
    }
    if let Some(from) = &f.from {
        // o alarme ainda aberto, ou fechado depois do início, entra no período
        sql.push_str(" AND (a.cleared_at IS NULL OR a.cleared_at >= ?)");
        binds.push(from.clone());
    }
    if let Some(to) = &f.to {
        sql.push_str(" AND a.opened_at <= ?");
        binds.push(to.clone());
    }
    if let Some((at, id)) = &cursor {
        sql.push_str(" AND (a.opened_at < ? OR (a.opened_at = ? AND a.id < ?))");
        binds.extend([at.clone(), at.clone(), id.clone()]);
    }
    sql.push_str(" ORDER BY a.opened_at DESC, a.id DESC LIMIT ?");
    // `sql` só junta trechos fixos; os valores vão por bind
    let mut q = sqlx::query_as::<_, AlarmRow>(sqlx::AssertSqlSafe(sql));
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q.bind(i64::from(limit) + 1).fetch_all(&st.db).await?;
    let more = rows.len() > limit as usize;
    let rows = &rows[..rows.len().min(limit as usize)];
    let next = more.then(|| rows.last()).flatten().map(|r| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(json!({"at": r.opened_at(), "id": r.id()}).to_string())
    });
    Ok(Json(json!({
        "items": rows.iter().map(AlarmRow::json).collect::<Vec<_>>(),
        "next_cursor": next,
    })))
}

/// `POST /alarms/{id}/actions/ack`.
pub async fn ack(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::AlarmAck)?;
    let now = st.now_iso();
    let who = p.actor().name.unwrap_or_else(|| "?".into());
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = fetch(&mut tx, &id).await.map_err(|e| match e {
        sqlx::Error::RowNotFound => ApiError::not_found(),
        e => e.into(),
    })?;
    if cur["acked_at"].is_null() {
        sqlx::query("UPDATE alarm_event SET acked_by = ?, acked_at = ? WHERE id = ?")
            .bind(&who)
            .bind(&now)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "alarm.ack",
                object_type: Some("alarm"),
                object_id: Some(&id),
                before: None,
                after: Some(json!({"code": cur["code"], "channel": cur["channel_name"]})),
            },
        )
        .await?;
    }
    let row = fetch(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(Json(row))
}

/// `GET /alarm-definitions`.
pub async fn definitions(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rows: Vec<DefRow> = sqlx::query_as(
        "SELECT code, severity, threshold, persistence_ms, clear_persistence_ms, enabled, scope, description,
                updated_at, updated_by
         FROM alarm_definition ORDER BY scope, code",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(
        json!({"items": rows.iter().map(DefRow::json).collect::<Vec<_>>()}),
    ))
}

#[derive(Debug, sqlx::FromRow)]
struct DefRow {
    code: String,
    severity: String,
    threshold: Option<f64>,
    persistence_ms: i64,
    clear_persistence_ms: i64,
    enabled: i64,
    scope: String,
    description: String,
    updated_at: Option<String>,
    updated_by: Option<String>,
}

impl DefRow {
    fn json(&self) -> Value {
        json!({
            "code": self.code,
            "severity": self.severity,
            "threshold": self.threshold,
            "persistence_ms": self.persistence_ms,
            "clear_persistence_ms": self.clear_persistence_ms,
            "enabled": self.enabled != 0,
            "scope": self.scope,
            "description": self.description,
            "updated_at": self.updated_at,
            "updated_by": self.updated_by,
        })
    }
}

/// Corpo de `PATCH /alarm-definitions/{code}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchDefinition {
    #[serde(default)]
    severity: Option<Severity>,
    /// Ausente: mantém; `null`: sem limite; número: novo limite.
    #[allow(clippy::option_option)]
    #[serde(default, with = "double_option")]
    threshold: Option<Option<f64>>,
    #[serde(default)]
    persistence_ms: Option<u64>,
    #[serde(default)]
    clear_persistence_ms: Option<u64>,
    #[serde(default)]
    enabled: Option<bool>,
}

#[allow(clippy::option_option)]
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<f64>>, D::Error> {
        Option::<f64>::deserialize(d).map(Some)
    }
}

/// Até 1 hora de persistência ou histerese.
const MAX_MS: u64 = 3_600_000;

/// `PATCH /alarm-definitions/{code}`: severidade, limite, tempos e liga/desliga.
pub async fn patch_definition(
    State(st): State<AppState>,
    p: Principal,
    Path(code): Path<String>,
    JsonBody(b): JsonBody<PatchDefinition>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::AlarmConfigure)?;
    let mut errors = Vec::new();
    for (field, v) in [
        ("persistence_ms", b.persistence_ms),
        ("clear_persistence_ms", b.clear_persistence_ms),
    ] {
        if v.is_some_and(|v| v > MAX_MS) {
            errors.push(FieldError {
                field: field.into(),
                code: "OUT_OF_RANGE".into(),
                message: "Use de 0 a 3 600 000 ms (1 hora)".into(),
                ..FieldError::default()
            });
        }
    }
    if let Some(Some(t)) = b.threshold {
        if !t.is_finite() {
            errors.push(FieldError {
                field: "threshold".into(),
                code: "INVALID_VALUE".into(),
                message: "Limite inválido".into(),
                ..FieldError::default()
            });
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }
    let now = st.now_iso();
    let who = p.actor().name.unwrap_or_default();
    let row = {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        let before: DefRow = sqlx::query_as(
            "SELECT code, severity, threshold, persistence_ms, clear_persistence_ms, enabled, scope, description,
                    updated_at, updated_by FROM alarm_definition WHERE code = ?",
        )
        .bind(&code)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(ApiError::not_found)?;
        if before.scope == "system" && b.threshold == Some(None) && before.threshold.is_some() {
            return Err(ApiError::field(
                "threshold",
                "REQUIRED",
                "Este alarme é por limite: informe um valor",
            ));
        }
        sqlx::query(
            "UPDATE alarm_definition SET severity = COALESCE(?, severity),
                threshold = CASE WHEN ? THEN ? ELSE threshold END,
                persistence_ms = COALESCE(?, persistence_ms),
                clear_persistence_ms = COALESCE(?, clear_persistence_ms),
                enabled = COALESCE(?, enabled), updated_at = ?, updated_by = ?
             WHERE code = ?",
        )
        .bind(b.severity.map(Severity::as_str))
        .bind(b.threshold.is_some())
        .bind(b.threshold.flatten())
        .bind(b.persistence_ms.and_then(|v| i64::try_from(v).ok()))
        .bind(b.clear_persistence_ms.and_then(|v| i64::try_from(v).ok()))
        .bind(b.enabled.map(i64::from))
        .bind(&now)
        .bind(&who)
        .bind(&code)
        .execute(&mut *tx)
        .await?;
        let after: DefRow = sqlx::query_as(
            "SELECT code, severity, threshold, persistence_ms, clear_persistence_ms, enabled, scope, description,
                    updated_at, updated_by FROM alarm_definition WHERE code = ?",
        )
        .bind(&code)
        .fetch_one(&mut *tx)
        .await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "alarm_definition.update",
                object_type: Some("alarm_definition"),
                object_id: Some(&code),
                before: Some(before.json()),
                after: Some(after.json()),
            },
        )
        .await?;
        tx.commit().await?;
        after
    };
    st.alarms.reload_definitions().await?;
    Ok(Json(row.json()))
}
