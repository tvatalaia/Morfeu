//! Consulta, exportação e verificação da auditoria (US-11.2, `API_SPEC.md` §5.9).

use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use base64::Engine;
use serde::Deserialize;
use serde_json::json;

use crate::audit::{csv_field, verify, Row, Verification};
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// Filtros.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    actor_id: Option<String>,
    action: Option<String>,
    object_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

fn decode_cursor(c: &str) -> Result<i64, ApiError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(c)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["seq"].as_i64())
        .ok_or_else(|| ApiError::bad_request("cursor inválido"))
}

fn encode_cursor(seq: i64) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({"seq": seq}).to_string())
}

async fn query(
    st: &AppState,
    f: &Filter,
    before_seq: Option<i64>,
    limit: i64,
) -> Result<Vec<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT * FROM audit_log
         WHERE (?1 IS NULL OR actor_id = ?1) AND (?2 IS NULL OR action = ?2) AND (?3 IS NULL OR object_id = ?3)
           AND (?4 IS NULL OR at >= ?4) AND (?5 IS NULL OR at < ?5) AND (?6 IS NULL OR seq < ?6)
         ORDER BY seq DESC LIMIT ?7",
    )
    .bind(&f.actor_id)
    .bind(&f.action)
    .bind(&f.object_id)
    .bind(&f.from)
    .bind(&f.to)
    .bind(before_seq)
    .bind(limit)
    .fetch_all(&st.db)
    .await
}

/// `GET /audit`: mais recentes primeiro, paginado por cursor.
pub async fn list(
    State(st): State<AppState>,
    p: Principal,
    Query(f): Query<Filter>,
) -> ApiResult<Json<serde_json::Value>> {
    p.require(Permission::AuditRead)?;
    let limit = i64::from(f.limit.unwrap_or(50).clamp(1, 500));
    let before = f.cursor.as_deref().map(decode_cursor).transpose()?;
    let mut rows = query(&st, &f, before, limit + 1).await?;
    let next = if rows.len() > usize::try_from(limit).unwrap_or(500) {
        rows.pop();
        rows.last().map(|r| encode_cursor(r.seq))
    } else {
        None
    };
    Ok(Json(json!({"items": rows, "next_cursor": next})))
}

/// `GET /audit/export.csv`.
pub async fn export_csv(
    State(st): State<AppState>,
    p: Principal,
    Query(f): Query<Filter>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::AuditRead)?;
    let rows = query(&st, &f, None, 100_000).await?;
    let mut out = String::from(
        "seq,at,actor_type,actor_id,actor_name,ip,action,object_type,object_id,before,after\n",
    );
    for r in rows.iter().rev() {
        let cols = [
            r.seq.to_string(),
            r.at.clone(),
            r.actor_type.clone(),
            r.actor_id.clone().unwrap_or_default(),
            r.actor_name.clone().unwrap_or_default(),
            r.ip.clone().unwrap_or_default(),
            r.action.clone(),
            r.object_type.clone().unwrap_or_default(),
            r.object_id.clone().unwrap_or_default(),
            r.before.clone().unwrap_or_default(),
            r.after.clone().unwrap_or_default(),
        ];
        out.push_str(
            &cols
                .iter()
                .map(|c| csv_field(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"auditoria-morfeu.csv\"",
            ),
        ],
        out,
    ))
}

/// `GET /audit/verify`.
pub async fn check(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Verification>> {
    p.require(Permission::AuditRead)?;
    let mut conn = st.db.acquire().await?;
    Ok(Json(verify(&mut conn).await?))
}
