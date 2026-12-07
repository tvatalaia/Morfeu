//! Breaks SCTE-35 pela API (marco M9, T9.6, US-6.2): o operador (ou a automação, com
//! token de integração) pede "break agora" e "volta".
//!
//! - **Idempotência:** com `Idempotency-Key`, a mesma chave do mesmo usuário em até 24 h
//!   devolve a resposta original sem repetir o break (duplo clique, nova tentativa da
//!   automação). Sem a chave, um `out` com break em andamento devolve **200** com o break
//!   atual em vez de abrir outro.
//! - **Limite:** 10 pedidos por minuto por canal (`API_SPEC.md` §7).

use std::collections::HashMap;
use std::sync::Mutex;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use morfeu_proto::ipc::{Command, SpliceDirection};
use serde::Deserialize;
use serde_json::{json, Value};

use super::channels::find;
use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::manager::HotError;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// (usuário, chave) → (quando, status, corpo).
type Saved = HashMap<(String, String), (i64, u16, Value)>;

/// Respostas guardadas por `Idempotency-Key` (memória; um servidor só).
#[derive(Debug, Default)]
pub struct IdempotencyStore {
    entries: Mutex<Saved>,
}

const IDEMPOTENCY_TTL_S: i64 = 24 * 3600;

impl IdempotencyStore {
    fn get(&self, who: &str, key: &str, now: i64) -> Option<(u16, Value)> {
        let mut m = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        m.retain(|_, (at, _, _)| now - *at < IDEMPOTENCY_TTL_S);
        m.get(&(who.to_string(), key.to_string()))
            .map(|(_, s, v)| (*s, v.clone()))
    }

    fn put(&self, who: &str, key: &str, now: i64, status: u16, body: Value) {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((who.to_string(), key.to_string()), (now, status, body));
    }
}

/// Corpo do pedido.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpliceBody {
    #[serde(rename = "type")]
    kind: SpliceDirection,
    duration_ms: Option<u32>,
    event_id: Option<u32>,
    preroll_ms: Option<u32>,
    auto_return: Option<bool>,
}

fn idempotency_key(h: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(v) = h.get("idempotency-key") else {
        return Ok(None);
    };
    let s = v
        .to_str()
        .ok()
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .ok_or_else(|| ApiError::bad_request("Idempotency-Key inválida (1 a 64 caracteres)"))?;
    Ok(Some(s.to_string()))
}

fn map_hot(e: HotError) -> ApiError {
    match e {
        HotError::NotRunning => ApiError::conflict("INVALID_STATE", "O canal não está no ar"),
        HotError::Unavailable => {
            ApiError::service_unavailable("O worker do canal não respondeu; tente de novo")
        }
        HotError::Rejected { code, message } => match code.as_str() {
            "SCTE_DISABLED" => ApiError::conflict("SCTE_DISABLED", message),
            "NO_ACTIVE_BREAK" => ApiError::conflict("NO_ACTIVE_BREAK", message),
            "BREAK_ACTIVE" => ApiError::conflict("BREAK_ACTIVE", message),
            _ => ApiError::conflict("SPLICE_REJECTED", message),
        },
    }
}

/// `POST /channels/{id}/splices`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<SpliceBody>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelSplice)?;
    let key = idempotency_key(&headers)?;
    let now_s = st.clock.now().unix_timestamp();
    if let Some(k) = &key {
        if let Some((status, body)) = st.idempotency.get(&p.id, k, now_s) {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            return Ok((code, Json(body)).into_response());
        }
    }
    let rec = find(&st, &id).await?;
    st.limiter
        .hit(&format!("splice:{id}"), 10, now_s)
        .map_err(ApiError::rate_limited)?;
    if let Some(d) = b.duration_ms {
        if d == 0 || d > 3_600_000 {
            return Err(ApiError::field(
                "duration_ms",
                "OUT_OF_RANGE",
                "Duração do break entre 1 ms e 1 h",
            ));
        }
    }
    if b.preroll_ms.is_some_and(|p| p > 60_000) {
        return Err(ApiError::field(
            "preroll_ms",
            "OUT_OF_RANGE",
            "Pré-rolagem de no máximo 60 s",
        ));
    }

    // break já em andamento: devolve o atual (o segundo clique não abre outro)
    if b.kind == SpliceDirection::Out {
        if let Some(cur) = current_break(&st, &id).await {
            let body = json!({"type": "out", "channel_id": id, "break": cur, "created": false});
            if let Some(k) = &key {
                st.idempotency.put(&p.id, k, now_s, 200, body.clone());
            }
            return Ok((StatusCode::OK, Json(body)).into_response());
        }
    }

    let event_id = b.event_id.unwrap_or_else(|| {
        // id do evento: segundos do dia + aleatório (SCTE-35 só exige que seja único no canal)
        u32::try_from(now_s.rem_euclid(86_400)).unwrap_or(0) * 1000 + rand_u32() % 1000
    });
    let res = st
        .manager
        .command(
            &id,
            Command::Splice {
                direction: b.kind,
                duration_ms: b.duration_ms,
                event_id,
                preroll_ms: b.preroll_ms,
                auto_return: b.auto_return,
            },
        )
        .await;
    let data = match res {
        Ok(d) => d.unwrap_or(Value::Null),
        // outro pedido abriu o break no meio do caminho: devolve o atual
        Err(HotError::Rejected { code, .. }) if code == "BREAK_ACTIVE" => {
            let cur = current_break(&st, &id).await;
            let body = json!({"type": "out", "channel_id": id, "break": cur, "created": false});
            return Ok((StatusCode::OK, Json(body)).into_response());
        }
        Err(e) => return Err(map_hot(e)),
    };
    st.manager
        .note_break(&id, (b.kind == SpliceDirection::Out).then(|| data.clone()))
        .await;

    let action = match b.kind {
        SpliceDirection::Out => "channel.splice_out",
        SpliceDirection::In => "channel.splice_in",
    };
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action,
                object_type: Some("channel"),
                object_id: Some(&id),
                before: None,
                after: Some(json!({"channel": rec.spec.name, "splice": data})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let body = json!({
        "type": b.kind, "channel_id": id, "break": data, "created": true,
    });
    if let Some(k) = &key {
        st.idempotency.put(&p.id, k, now_s, 201, body.clone());
    }
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

fn rand_u32() -> u32 {
    rand::random::<u32>()
}

async fn current_break(st: &AppState, id: &str) -> Option<Value> {
    st.manager.live(id).await.current_break
}

/// `GET /channels/{id}/splices/current`.
pub async fn current(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    find(&st, &id).await?;
    Ok(Json(json!({"break": current_break(&st, &id).await})))
}
