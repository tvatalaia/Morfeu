//! Saídas de um canal, inclusive com o canal no ar (marco M8, US-2.3, US-5.2).
//!
//! Com o canal no ar, a alteração vai primeiro ao worker (`add_output`,
//! `remove_output`, `update_output`, `set_output_enabled`); só se ele aceitar o banco
//! é gravado, junto com a configuração aplicada. Assim, o que está gravado nunca
//! diverge do que está no ar por causa de uma saída que não subiu.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use morfeu_proto::io::{ChannelSpec, Output, OutputKind, SrtMode};
use morfeu_proto::ipc::Command;
use serde_json::{json, Value};

use super::channels::{audit_spec, find, full_check, require_stop_permission, view};
use crate::audit::{self, Entry};
use crate::channels::{self, ChannelRecord};
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::manager::{HotError, LiveEvent};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match};

/// URL pública de uma saída (HLS, ou SRT listener quando o host público está configurado).
#[must_use]
pub fn public_url(st: &AppState, channel_id: &str, o: &Output) -> Option<String> {
    let id = o.id.as_deref()?;
    match &o.kind {
        OutputKind::Hls { .. } => Some(format!(
            "{}/{channel_id}/{}/master.m3u8",
            st.cfg.hls_public_base,
            id.replace(
                |c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "_"
            )
        )),
        OutputKind::Srt { srt, .. } if srt.mode == SrtMode::Listener => {
            let host = st.cfg.public_host.as_deref()?;
            let mut u = format!("srt://{host}:{}", srt.port);
            if let Some(sid) = srt.stream_id.as_deref().filter(|s| !s.is_empty()) {
                u = format!("{u}?streamid={sid}");
            }
            Some(u)
        }
        _ => None,
    }
}

fn output_view(st: &AppState, rec: &ChannelRecord, o: &Output, live: &Value) -> Value {
    let mut v = serde_json::to_value(o).unwrap_or_default();
    let id = o.id.clone().unwrap_or_default();
    if let Value::Object(m) = &mut v {
        if let Some(url) = public_url(st, &rec.id, o) {
            m.insert("url".into(), json!(url));
        }
        let metrics = &live["metrics"]["outputs"][&id];
        if !metrics.is_null() {
            m.insert("status".into(), metrics.clone());
        }
    }
    v
}

fn find_output<'a>(spec: &'a ChannelSpec, oid: &str) -> Result<(usize, &'a Output), ApiError> {
    spec.outputs
        .iter()
        .enumerate()
        .find(|(_, o)| o.id.as_deref() == Some(oid))
        .ok_or_else(ApiError::not_found)
}

/// `GET /channels/{id}/outputs`.
pub async fn list(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rec = find(&st, &id).await?;
    let live = json!(st.manager.live(&id).await);
    let items: Vec<Value> = rec
        .spec
        .outputs
        .iter()
        .map(|o| output_view(&st, &rec, o, &live))
        .collect();
    Ok(Json(json!({"items": items})))
}

/// Configuração do worker para a nova especificação, com os segredos novos (ainda
/// não gravados) por cima dos que já estão no cofre.
async fn hot_wc(
    st: &AppState,
    cur: &ChannelRecord,
    spec: &ChannelSpec,
) -> Result<morfeu_proto::worker::WorkerConfig, ApiError> {
    let slate_image = match &cur.slate_id {
        Some(s) => {
            let file: Option<String> = sqlx::query_scalar("SELECT file FROM slate WHERE id = ?")
                .bind(s)
                .fetch_optional(&st.db)
                .await?;
            file.map(|f| st.cfg.data_dir.join("slates").join(f))
        }
        None => None,
    };
    let mut wc =
        super::channels::build_wc(st, cur, st.cfg.run_dir.join(&cur.id), slate_image).await?;
    wc.spec = spec.clone();
    for (field, sf) in channels::secret_fields(spec) {
        if let Some(v) = sf.value() {
            wc.secrets.insert(field, v.expose().to_string());
        }
    }
    Ok(wc)
}

/// Junta ao comando os segredos da saída que ele leva: sem isso o worker monta uma saída
/// SRT com passphrase ou com BISS adicionada a quente sem a chave e recusa (achado do QA).
fn with_output_secrets(cmd: &mut Command, wc: &morfeu_proto::worker::WorkerConfig) {
    if let Command::AddOutput { output, secrets } | Command::UpdateOutput { output, secrets } = cmd
    {
        let prefix = format!("output:{}.", output.id.as_deref().unwrap_or_default());
        secrets.extend(
            wc.secrets
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .map(|(k, v)| (k.clone(), v.clone())),
        );
    }
}

/// Valida, aplica a quente (se no ar) e grava. Devolve o canal gravado.
pub(crate) async fn commit(
    st: &AppState,
    p: &Principal,
    cur: &ChannelRecord,
    mut spec: ChannelSpec,
    expected: Option<i64>,
    cmd: impl FnOnce(&ChannelSpec) -> Command,
    action: &'static str,
) -> Result<ChannelRecord, ApiError> {
    if let Some(e) = expected {
        if cur.version != e {
            return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
        }
    }
    {
        let mut conn = st.db.acquire().await?;
        channels::fill_stored_last4(&mut conn, &cur.id, &mut spec).await?;
    }
    channels::assign_output_ids(&mut spec);
    full_check(st, Some(&cur.id), &spec).await?;

    let running = st.manager.running().await.contains_key(&cur.id);
    let mut applied = false;
    if running {
        let wc = hot_wc(st, cur, &spec).await?;
        let mut command = cmd(&spec);
        with_output_secrets(&mut command, &wc);
        match st.manager.hot(&cur.id, command, wc).await {
            Ok(()) => applied = true,
            Err(HotError::NotRunning) => {}
            Err(HotError::Unavailable) => {
                return Err(ApiError::service_unavailable(
                    "O worker do canal não respondeu; tente de novo",
                ))
            }
            Err(HotError::Rejected { code, message }) => {
                return Err(ApiError::conflict(
                    "OUTPUT_REJECTED",
                    format!("A saída não entrou no ar: {message}"),
                )
                .with("worker_code", code));
            }
        }
    }

    let now = st.now_iso();
    let guard = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    channels::save(
        &mut tx,
        &st.vault,
        &cur.id,
        &spec,
        cur.slate_id.as_deref(),
        &p.id,
        &now,
        false,
    )
    .await?;
    if applied {
        // a configuração no ar é a nova (restart_required continua falso)
        sqlx::query("UPDATE channel SET applied = ? WHERE id = ?")
            .bind(serde_json::to_string(&spec).unwrap_or_default())
            .bind(&cur.id)
            .execute(&mut *tx)
            .await?;
    }
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action,
            object_type: Some("channel"),
            object_id: Some(&cur.id),
            before: Some(audit_spec(&cur.spec)),
            after: Some(json!({"spec": audit_spec(&spec), "hot": applied})),
        },
    )
    .await?;
    let rec = channels::load(&mut tx, &cur.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    drop(guard);
    st.manager.publish(LiveEvent::ConfigChanged {
        object_type: "channel",
        object_id: cur.id.clone(),
        version: rec.version,
        updated_by: p.name.clone(),
    });
    Ok(rec)
}

/// `POST /channels/{id}/outputs`: adiciona (a quente, se no ar).
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    JsonBody(mut o): JsonBody<Output>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelWrite)?;
    let cur = find(&st, &id).await?;
    o.id = None;
    let mut spec = cur.spec.clone();
    spec.outputs.push(o);
    let rec = commit(
        &st,
        &p,
        &cur,
        spec,
        None,
        |s| Command::AddOutput {
            output: s.outputs.last().cloned().unwrap_or_else(|| unreachable!()),
            secrets: std::collections::BTreeMap::new(),
        },
        "channel.output_add",
    )
    .await?;
    let live = json!(st.manager.live(&id).await);
    let new = rec.spec.outputs.last().ok_or_else(ApiError::not_found)?;
    Ok((
        StatusCode::CREATED,
        [etag(rec.version)],
        Json(output_view(&st, &rec, new, &live)),
    )
        .into_response())
}

/// Mescla JSON (RFC 7396).
fn merge(a: &mut Value, b: Value) {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                if v.is_null() {
                    a.remove(&k);
                } else {
                    merge(a.entry(k).or_insert(Value::Null), v);
                }
            }
        }
        (a, b) => *a = b,
    }
}

/// `PATCH /channels/{id}/outputs/{oid}` (exige `If-Match` com a versão do canal).
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path((id, oid)): Path<(String, String)>,
    headers: HeaderMap,
    JsonBody(body): JsonBody<Value>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelWrite)?;
    let expected = if_match(&headers)?;
    let cur = find(&st, &id).await?;
    let (pos, old) = find_output(&cur.spec, &oid)?;
    let mut v = serde_json::to_value(old).unwrap_or_default();
    merge(&mut v, body);
    let mut new: Output = serde_json::from_value(v)
        .map_err(|e| ApiError::field("output", "INVALID_VALUE", format!("Saída inválida: {e}")))?;
    new.id = Some(oid.clone());
    let mut spec = cur.spec.clone();
    spec.outputs[pos] = new;
    let rec = commit(
        &st,
        &p,
        &cur,
        spec,
        Some(expected),
        |s| Command::UpdateOutput {
            output: s.outputs[pos].clone(),
            secrets: std::collections::BTreeMap::new(),
        },
        "channel.output_update",
    )
    .await?;
    let live = json!(st.manager.live(&id).await);
    let (_, o) = find_output(&rec.spec, &oid)?;
    Ok(([etag(rec.version)], Json(output_view(&st, &rec, o, &live))).into_response())
}

/// `DELETE /channels/{id}/outputs/{oid}` (exige `If-Match`).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path((id, oid)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    p.require(Permission::ChannelWrite)?;
    let expected = if_match(&headers)?;
    let cur = find(&st, &id).await?;
    let (pos, _) = find_output(&cur.spec, &oid)?;
    let feeds: Option<String> = sqlx::query_scalar(
        "SELECT m.name FROM mpts_member x JOIN mpts_mux m ON m.id = x.mpts_mux_id WHERE x.output_id = ?",
    )
    .bind(&oid)
    .fetch_optional(&st.db)
    .await?;
    if let Some(mux) = feeds {
        return Err(ApiError::conflict(
            "OUTPUT_IN_MPTS",
            format!("Esta saída alimenta o MPTS \"{mux}\"; exclua o MPTS para removê-la"),
        ));
    }
    let mut spec = cur.spec.clone();
    spec.outputs.remove(pos);
    let rec = commit(
        &st,
        &p,
        &cur,
        spec,
        Some(expected),
        |_| Command::RemoveOutput {
            output_id: oid.clone(),
        },
        "channel.output_remove",
    )
    .await?;
    Ok((StatusCode::NO_CONTENT, [etag(rec.version)]).into_response())
}

async fn set_enabled(
    st: &AppState,
    p: &Principal,
    id: &str,
    oid: &str,
    enabled: bool,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelStartStop)?;
    let cur = find(st, id).await?;
    require_stop_permission(p, &cur)?;
    let (pos, _) = find_output(&cur.spec, oid)?;
    let mut spec = cur.spec.clone();
    spec.outputs[pos].enabled = enabled;
    let rec = commit(
        st,
        p,
        &cur,
        spec,
        None,
        |_| Command::SetOutputEnabled {
            output_id: oid.to_string(),
            enabled,
        },
        if enabled {
            "channel.output_enable"
        } else {
            "channel.output_disable"
        },
    )
    .await?;
    Ok(Json(view(st, &rec).await))
}

/// `POST /channels/{id}/outputs/{oid}/actions/enable`.
pub async fn enable(
    State(st): State<AppState>,
    p: Principal,
    Path((id, oid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    set_enabled(&st, &p, &id, &oid, true).await
}

/// `POST /channels/{id}/outputs/{oid}/actions/disable`.
pub async fn disable(
    State(st): State<AppState>,
    p: Principal,
    Path((id, oid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    set_enabled(&st, &p, &id, &oid, false).await
}
