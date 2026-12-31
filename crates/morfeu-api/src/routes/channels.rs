//! Canais: cadastro, validação, estado ao vivo e ações (US-2.x, US-9.1, US-10.x;
//! `API_SPEC.md` §5.4).

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use morfeu_core::capacity::{check, estimate, CostModel, Hardware, Load};
use morfeu_core::conflicts::{find_conflicts, Conflict};
use morfeu_core::validation::{validate_channel, FieldIssue, Report};
use morfeu_proto::io::{ChannelSpec, Input, Output, OutputKind};
use morfeu_proto::state::ChannelState;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::audit::{self, Entry};
use crate::channels::{self, ChannelRecord};
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::manager::{Live, LiveEvent};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match, new_id};

/// Prazo para o `apply` confirmar que o canal voltou ao ar.
const APPLY_TIMEOUT: Duration = Duration::from_secs(15);

fn issue(i: &FieldIssue) -> FieldError {
    FieldError {
        field: i.field.clone(),
        code: i.code.into(),
        message: i.message.clone(),
        min: i.min,
        max: i.max,
    }
}

fn validation_error(r: &Report) -> ApiError {
    ApiError::validation(r.errors.iter().map(issue).collect()).with("warnings", &r.warnings)
}

fn conflict_error(c: &[Conflict]) -> ApiError {
    let first = &c[0];
    ApiError::conflict(first.code, first.message.clone())
        .with("field", &first.field)
        .with("conflicting_channel", &first.conflicting_channel)
        .with("conflicts", c)
}

fn hardware(st: &AppState) -> Hardware {
    // GPU: detecção entra com o servidor (T1.6/T5.14); em emulação não há GPU
    Hardware {
        cpu_cores: st.cfg.cpu_cores,
        gpu: None,
    }
}

/// Carga dos canais em execução, exceto `except`.
async fn current_load(st: &AppState, except: Option<&str>) -> Result<Load, ApiError> {
    let running = st.manager.running().await;
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let hw = hardware(st);
    let m = CostModel::provisional();
    Ok(all
        .iter()
        .filter(|c| running.contains_key(&c.id) && Some(c.id.as_str()) != except)
        .map(|c| estimate(&c.spec, &hw, &m))
        .sum())
}

/// Portas SDI usadas pelo canal.
fn sdi_ports(spec: &ChannelSpec) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Input::Sdi { sdi_port_id } = &spec.input {
        out.push(("input.sdi_port_id".to_string(), sdi_port_id.clone()));
    }
    for (i, o) in spec.outputs.iter().enumerate() {
        if let OutputKind::Sdi { sdi } = &o.kind {
            out.push((
                format!("outputs[{i}].sdi.sdi_port_id"),
                sdi.sdi_port_id.clone(),
            ));
        }
    }
    out
}

/// Confere que as portas SDI existem (quando há portas detectadas).
async fn check_sdi_exist(st: &AppState, spec: &ChannelSpec) -> Result<(), ApiError> {
    let known: Vec<(String, String, i64, i64)> =
        sqlx::query_as("SELECT id, model, can_input, can_output FROM sdi_port")
            .fetch_all(&st.db)
            .await?;
    if known.is_empty() {
        return Ok(()); // detecção ainda não rodou
    }
    let errors: Vec<FieldError> = sdi_ports(spec)
        .into_iter()
        .filter_map(|(f, p)| {
            let input = f.starts_with("input.");
            let err = |code: &str, message: String| FieldError {
                field: f.clone(),
                code: code.into(),
                message,
                ..FieldError::default()
            };
            match known.iter().find(|k| k.0 == p) {
                None => Some(err("NOT_FOUND", format!("Porta SDI {p} não existe neste servidor"))),
                Some((_, model, ci, _)) if input && *ci == 0 => Some(err(
                    "WRONG_DIRECTION",
                    format!("A porta {p} ({model}) só tem saída SDI; a entrada precisa de uma placa que recebe sinal"),
                )),
                Some((_, model, _, co)) if !input && *co == 0 => Some(err(
                    "WRONG_DIRECTION",
                    format!("A porta {p} ({model}) só tem entrada SDI; a saída precisa de uma placa que gera sinal"),
                )),
                Some(_) => None,
            }
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::validation(errors))
    }
}

pub(crate) async fn check_slate(st: &AppState, slate_id: Option<&str>) -> Result<(), ApiError> {
    if let Some(s) = slate_id {
        let found: Option<String> =
            sqlx::query_scalar("SELECT id FROM slate WHERE id = ? AND deleted_at IS NULL")
                .bind(s)
                .fetch_optional(&st.db)
                .await?;
        if found.is_none() {
            return Err(ApiError::field(
                "slate_id",
                "NOT_FOUND",
                "Slate não encontrado",
            ));
        }
    }
    Ok(())
}

/// Validação completa: regras, conflitos e aviso de capacidade.
pub(crate) async fn full_check(
    st: &AppState,
    self_id: Option<&str>,
    spec: &ChannelSpec,
) -> Result<Report, ApiError> {
    let report = validate_channel(spec);
    if !report.is_ok() {
        return Err(validation_error(&report));
    }
    check_sdi_exist(st, spec).await?;
    crate::netif::check_spec(st, spec).await?;
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let conflicts = find_conflicts(self_id, spec, &channels::as_existing(&all));
    if !conflicts.is_empty() {
        return Err(conflict_error(&conflicts));
    }
    Ok(report)
}

/// Aviso (não bloqueia o salvamento) se o canal não caberia no ar agora (US-9.3).
async fn capacity_warning(
    st: &AppState,
    id: Option<&str>,
    spec: &ChannelSpec,
) -> Result<Option<String>, ApiError> {
    let hw = hardware(st);
    let new = estimate(spec, &hw, &CostModel::provisional());
    Ok(check(current_load(st, id).await?, new, &hw)
        .err()
        .map(|e| e.message))
}

pub(crate) async fn view(st: &AppState, rec: &ChannelRecord) -> Value {
    let live = st.manager.live(&rec.id).await;
    let mut v = serde_json::to_value(&rec.spec).unwrap_or_default();
    if let Value::Object(m) = &mut v {
        m.insert("id".into(), json!(rec.id));
        m.insert("version".into(), json!(rec.version));
        m.insert("slate_id".into(), json!(rec.slate_id));
        m.insert("desired_state".into(), json!(rec.desired_state));
        m.insert("created_at".into(), json!(rec.created_at));
        m.insert("updated_at".into(), json!(rec.updated_at));
        m.insert("updated_by".into(), json!(rec.updated_by));
        m.insert(
            "restart_required".into(),
            json!(restart_required(rec, &live)),
        );
        m.insert("status".into(), json!(live));
        // URLs para quem consome (Íris, T8.8)
        if let Some(Value::Array(outs)) = m.get_mut("outputs") {
            for (o, spec_o) in outs.iter_mut().zip(&rec.spec.outputs) {
                if let (Value::Object(om), Some(url)) =
                    (o, super::outputs::public_url(st, &rec.id, spec_o))
                {
                    om.insert("url".into(), json!(url));
                }
            }
        }
    }
    v
}

/// No ar com uma configuração diferente da que está rodando.
fn restart_required(rec: &ChannelRecord, live: &Live) -> bool {
    live.state.is_running()
        && rec
            .applied
            .as_deref()
            .and_then(|a| serde_json::from_str::<Value>(a).ok())
            != serde_json::to_value(&rec.spec).ok()
}

pub(crate) async fn find(st: &AppState, id: &str) -> Result<ChannelRecord, ApiError> {
    let mut conn = st.db.acquire().await?;
    channels::load(&mut conn, id)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub(crate) fn audit_spec(spec: &ChannelSpec) -> Value {
    serde_json::to_value(spec).unwrap_or_default()
}

// ------------------------------------------------------------------ leitura

/// `GET /channels`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT channel_id, COUNT(*) FROM alarm_event WHERE cleared_at IS NULL AND channel_id IS NOT NULL
         GROUP BY channel_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut items = Vec::with_capacity(all.len());
    for c in &all {
        let live = st.manager.live(&c.id).await;
        let alarms = counts
            .iter()
            .find(|(id, _)| *id == c.id)
            .map_or(0, |(_, n)| *n);
        let bitrate: f64 = live
            .metrics
            .as_ref()
            .map_or(0.0, |m| m.outputs.values().map(|o| o.bitrate_kbps).sum());
        items.push(json!({
            "id": c.id, "name": c.spec.name, "type": c.spec.channel_type, "state": live.state,
            "protected": c.spec.protected, "bitrate_kbps": bitrate, "active_alarms": alarms,
            "oneseg": c.spec.config.oneseg.is_some(),
        }));
    }
    Ok(Json(json!({"items": items})))
}

/// `GET /channels/{id}`.
pub async fn get(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelRead)?;
    let rec = find(&st, &id).await?;
    Ok(([etag(rec.version)], Json(view(&st, &rec).await)).into_response())
}

/// `GET /channels/{id}/status`.
pub async fn status(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Live>> {
    p.require(Permission::ChannelRead)?;
    find(&st, &id).await?;
    Ok(Json(st.manager.live(&id).await))
}

/// Filtros do log de eventos.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventFilter {
    #[serde(rename = "type")]
    kind: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

/// `GET /channels/{id}/events`: log de eventos, mais recentes primeiro (cursor = id).
pub async fn events(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    Query(f): Query<EventFilter>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    find(&st, &id).await?;
    let limit = i64::from(f.limit.unwrap_or(50).clamp(1, 500));
    let before = match f.cursor.as_deref() {
        None => None,
        Some(c) => Some(
            c.parse::<i64>()
                .map_err(|_| ApiError::bad_request("cursor inválido"))?,
        ),
    };
    let mut rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, at, type, data FROM channel_event
         WHERE channel_id = ?1 AND (?2 IS NULL OR type = ?2) AND (?3 IS NULL OR at >= ?3)
           AND (?4 IS NULL OR at < ?4) AND (?5 IS NULL OR id < ?5)
         ORDER BY id DESC LIMIT ?6",
    )
    .bind(&id)
    .bind(&f.kind)
    .bind(&f.from)
    .bind(&f.to)
    .bind(before)
    .bind(limit + 1)
    .fetch_all(&st.db)
    .await?;
    let next = if rows.len() > usize::try_from(limit).unwrap_or(500) {
        rows.pop();
        rows.last().map(|r| r.0.to_string())
    } else {
        None
    };
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(eid, at, kind, data)| {
            json!({"id": eid, "at": at, "type": kind,
                   "data": serde_json::from_str::<Value>(&data).unwrap_or(Value::Null)})
        })
        .collect();
    Ok(Json(json!({"items": items, "next_cursor": next})))
}

/// `GET /channels/{id}/thumbnail.jpg`.
pub async fn thumbnail(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelRead)?;
    find(&st, &id).await?;
    let path = st.cfg.run_dir.join(&id).join("thumb.jpg");
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::not_found().detail("Sem miniatura: o canal não está no ar"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "max-age=1"),
        ],
        bytes,
    )
        .into_response())
}

// ------------------------------------------------------------------ cadastro

/// Corpo de criação/validação: canal + slate.
#[derive(Debug, Deserialize)]
pub struct CreateBody {
    #[serde(flatten)]
    spec: ChannelSpec,
    #[serde(default)]
    slate_id: Option<String>,
}

/// Canal sendo editado, para a validação não se comparar com ele mesmo.
#[derive(Debug, Deserialize)]
pub struct ValidateQuery {
    #[serde(default)]
    channel_id: Option<String>,
}

/// `POST /channels/validate[?channel_id=]`: valida sem salvar. O editor chama enquanto a
/// pessoa digita (US-2.1); com `channel_id`, as portas do próprio canal não são conflito e
/// os segredos mascarados valem os salvos.
pub async fn validate(
    State(st): State<AppState>,
    p: Principal,
    Query(q): Query<ValidateQuery>,
    JsonBody(b): JsonBody<CreateBody>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelWrite)?;
    let self_id = match q.channel_id {
        Some(id) => Some(find(&st, &id).await?.id),
        None => None,
    };
    let mut spec = b.spec;
    if let Some(id) = &self_id {
        let mut conn = st.db.acquire().await?;
        channels::fill_stored_last4(&mut conn, id, &mut spec).await?;
    }
    let report = full_check(&st, self_id.as_deref(), &spec).await?;
    check_slate(&st, b.slate_id.as_deref()).await?;
    let cap = capacity_warning(&st, self_id.as_deref(), &spec).await?;
    Ok(Json(
        json!({"ok": true, "warnings": report.warnings, "capacity_warning": cap}),
    ))
}

/// `POST /channels`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(raw): JsonBody<Value>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelWrite)?;
    // a partir de um preset (US-10.1): o pedido traz nome, entrada e ajustes das saídas
    let raw = match raw["preset_id"].as_str() {
        Some(pid) => super::presets::spec_from_preset(&st, pid, &raw).await?,
        None => raw,
    };
    let b: CreateBody = serde_json::from_value(raw).map_err(|e| {
        ApiError::field(
            "body",
            "INVALID_VALUE",
            format!("Canal incompleto ou inválido: {e}"),
        )
    })?;
    let mut spec = b.spec;
    if spec.outputs.iter().any(|o| o.id.is_some()) {
        return Err(ApiError::field(
            "outputs",
            "NOT_ALLOWED",
            "O id das saídas é definido pelo servidor",
        ));
    }
    let report = full_check(&st, None, &spec).await?;
    check_slate(&st, b.slate_id.as_deref()).await?;
    let cap = capacity_warning(&st, None, &spec).await?;
    channels::assign_output_ids(&mut spec);

    let id = new_id();
    let now = st.now_iso();
    let guard = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    channels::save(
        &mut tx,
        &st.vault,
        &id,
        &spec,
        b.slate_id.as_deref(),
        &p.id,
        &now,
        true,
    )
    .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "channel.create",
            object_type: Some("channel"),
            object_id: Some(&id),
            before: None,
            after: Some(audit_spec(&spec)),
        },
    )
    .await?;
    let rec = channels::load(&mut tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    drop(guard);

    let mut body = view(&st, &rec).await;
    body["warnings"] = json!(report.warnings);
    body["capacity_warning"] = json!(cap);
    Ok((StatusCode::CREATED, [etag(rec.version)], Json(body)).into_response())
}

/// Corpo do `PATCH` (campos ausentes ficam como estão).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    protected: Option<bool>,
    #[serde(default)]
    autostart: Option<bool>,
    /// Ausente = mantém; `null` = remove o slate; texto = troca.
    #[allow(clippy::option_option)]
    #[serde(default, with = "double_option")]
    slate_id: Option<Option<String>>,
    #[serde(default)]
    input: Option<Input>,
    #[serde(default)]
    config: Option<morfeu_proto::config::ChannelConfig>,
    #[serde(default)]
    outputs: Option<Vec<Output>>,
}

#[allow(clippy::option_option)]
mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        Option::<String>::deserialize(d).map(Some)
    }
}

/// `PATCH /channels/{id}` (exige `If-Match`). No ar, a mudança só vale após `actions/apply`.
#[allow(clippy::too_many_lines)]
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchBody>,
) -> ApiResult<Response> {
    p.require(Permission::ChannelWrite)?;
    let expected = if_match(&headers)?;
    let cur = find(&st, &id).await?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    let mut spec = cur.spec.clone();
    if let Some(v) = b.name {
        spec.name = v;
    }
    if let Some(v) = b.protected {
        spec.protected = v;
    }
    if let Some(v) = b.autostart {
        spec.autostart = v;
    }
    if let Some(v) = b.input {
        spec.input = v;
    }
    if let Some(v) = b.config {
        spec.config = v;
    }
    if let Some(v) = b.outputs {
        let known: HashSet<String> = cur
            .spec
            .outputs
            .iter()
            .filter_map(|o| o.id.clone())
            .collect();
        if let Some(bad) = v
            .iter()
            .filter_map(|o| o.id.as_ref())
            .find(|i| !known.contains(*i))
        {
            return Err(ApiError::field(
                "outputs",
                "NOT_FOUND",
                format!("Saída {bad} não existe neste canal"),
            ));
        }
        spec.outputs = v;
    }
    let slate_id = b.slate_id.unwrap_or(cur.slate_id.clone());
    {
        let mut conn = st.db.acquire().await?;
        channels::fill_stored_last4(&mut conn, &id, &mut spec).await?;
    }
    let report = full_check(&st, Some(&id), &spec).await?;
    check_slate(&st, slate_id.as_deref()).await?;
    channels::assign_output_ids(&mut spec);

    let now = st.now_iso();
    let guard = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let v: i64 = sqlx::query_scalar("SELECT version FROM channel WHERE id = ?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    if v != expected {
        return Err(ApiError::version_mismatch(v, &cur.updated_at));
    }
    channels::save(
        &mut tx,
        &st.vault,
        &id,
        &spec,
        slate_id.as_deref(),
        &p.id,
        &now,
        false,
    )
    .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "channel.update",
            object_type: Some("channel"),
            object_id: Some(&id),
            before: Some(audit_spec(&cur.spec)),
            after: Some(audit_spec(&spec)),
        },
    )
    .await?;
    let rec = channels::load(&mut tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    drop(guard);
    let rec = hot_captions_alarm(&st, rec).await;

    st.manager.publish(LiveEvent::ConfigChanged {
        object_type: "channel",
        object_id: id.clone(),
        version: rec.version,
        updated_by: p.name.clone(),
    });
    let mut body = view(&st, &rec).await;
    body["warnings"] = json!(report.warnings);
    Ok(([etag(rec.version)], Json(body)).into_response())
}

/// `DELETE /channels/{id}` (exige `If-Match` e canal parado).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::ChannelWrite)?;
    let expected = if_match(&headers)?;
    let cur = find(&st, &id).await?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    if let Some(mux) = super::muxes::mux_of(&st, &id).await? {
        return Err(ApiError::conflict(
            "CHANNEL_IN_MPTS",
            format!("O canal faz parte do MPTS \"{mux}\"; tire-o do MPTS antes de excluir"),
        ));
    }
    if cur.desired_state == "running" || st.manager.running().await.contains_key(&id) {
        return Err(ApiError::conflict(
            "INVALID_STATE",
            "Pare o canal antes de excluir",
        ));
    }
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE channel SET deleted_at = ?, updated_at = ?, version = version + 1 WHERE id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    // libera portas e destinos na hora; os segredos saem junto
    sqlx::query("DELETE FROM resource_claim WHERE channel_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM secret WHERE channel_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "channel.delete",
            object_type: Some("channel"),
            object_id: Some(&id),
            before: Some(audit_spec(&cur.spec)),
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ ações

async fn set_desired(
    st: &AppState,
    p: &Principal,
    id: &str,
    desired: &str,
    action: &str,
    detail: Option<Value>,
) -> Result<(), ApiError> {
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE channel SET desired_state = ? WHERE id = ?")
        .bind(desired)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action,
            object_type: Some("channel"),
            object_id: Some(id),
            before: None,
            after: detail,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Configuração do worker de um canal.
///
/// # Errors
/// Erro do banco ou do cofre.
pub(crate) async fn build_wc(
    st: &AppState,
    rec: &ChannelRecord,
    run_dir: std::path::PathBuf,
    slate_image: Option<std::path::PathBuf>,
) -> Result<morfeu_proto::worker::WorkerConfig, ApiError> {
    let mut wc = {
        let mut conn = st.db.acquire().await?;
        channels::worker_config(
            &mut conn,
            &st.vault,
            rec,
            run_dir,
            st.cfg.emulation,
            slate_image,
        )
        .await?
    };
    wc.hls_dir = Some(st.cfg.data_dir.join("hls").join(&rec.id));
    let ids: Vec<(String, i64)> =
        sqlx::query_as("SELECT id, persistent_id FROM sdi_port WHERE persistent_id IS NOT NULL")
            .fetch_all(&st.db)
            .await?;
    let used: Vec<String> = sdi_ports(&rec.spec).into_iter().map(|(_, p)| p).collect();
    wc.sdi_persistent = ids.into_iter().filter(|(p, _)| used.contains(p)).collect();
    if rec.spec.config.captions.auto != morfeu_proto::config::AutoCaptions::Off {
        wc.auto_captions = crate::caliope::engine(&st.cfg);
    }
    Ok(wc)
}

/// Põe o canal no ar com a especificação gravada (usado por `start`, `restart`, `apply` e boot).
///
/// # Errors
/// Erro do banco, do cofre ou capacidade insuficiente.
pub async fn launch(
    st: &AppState,
    rec: &ChannelRecord,
    check_capacity: bool,
) -> Result<(), ApiError> {
    if check_capacity {
        let hw = hardware(st);
        let new = estimate(&rec.spec, &hw, &CostModel::provisional());
        check(current_load(st, Some(&rec.id)).await?, new, &hw).map_err(|e| {
            ApiError::field("channel", "CAPACITY_EXCEEDED", e.message.clone())
                .with("resource", e.resource)
                .with("used", e.used)
                .with("needed", e.needed)
                .with("limit", e.limit)
        })?;
    }
    let wc = worker_config(st, rec).await?;
    let applied = serde_json::to_string(&rec.spec).unwrap_or_default();
    let db = st.db.clone();
    let id = rec.id.clone();
    st.manager
        .start(
            wc,
            Box::new(move || {
                let (db, id, applied) = (db.clone(), id.clone(), applied.clone());
                tokio::spawn(async move {
                    if let Err(e) = sqlx::query("UPDATE channel SET applied = ? WHERE id = ?").bind(&applied).bind(&id).execute(&db).await {
                        tracing::warn!(channel_id = %id, error = %e, "não gravou a configuração aplicada");
                    }
                });
            }),
        )
        .await;
    Ok(())
}

/// Configuração do worker para o canal (a mesma da partida).
async fn worker_config(
    st: &AppState,
    rec: &ChannelRecord,
) -> Result<morfeu_proto::worker::WorkerConfig, ApiError> {
    let slate_image = match &rec.slate_id {
        Some(s) => {
            let file: Option<String> = sqlx::query_scalar("SELECT file FROM slate WHERE id = ?")
                .bind(s)
                .fetch_optional(&st.db)
                .await?;
            file.map(|f| st.cfg.data_dir.join("slates").join(f))
        }
        None => None,
    };
    let run_dir = st.cfg.run_dir.join(&rec.id);
    // o caminho de um socket Unix tem limite de 108 bytes (sun_path)
    if run_dir.join("ctl.sock").as_os_str().len() >= 100 {
        return Err(ApiError::internal(&format!(
            "diretório de execução longo demais para o socket: {}",
            run_dir.display()
        )));
    }
    build_wc(st, rec, run_dir, slate_image).await
}

/// Com o canal no ar, o alarme de legenda ausente muda na hora, sem reiniciar (um sinal
/// que não tem legenda não deve exigir derrubar o canal para calar o alarme). O resto da
/// edição continua pedindo "aplicar".
async fn hot_captions_alarm(st: &AppState, rec: ChannelRecord) -> ChannelRecord {
    let want = rec.spec.config.captions.absence_alarm_s;
    // mexe só no campo, no JSON gravado: o resto do "aplicado" fica igual byte a byte
    let Some(mut applied) = rec
        .applied
        .as_deref()
        .and_then(|a| serde_json::from_str::<Value>(a).ok())
    else {
        return rec;
    };
    let Some(field) = applied.pointer_mut("/config/captions/absence_alarm_s") else {
        return rec;
    };
    if field.as_u64() == Some(u64::from(want)) || !st.manager.running().await.contains_key(&rec.id)
    {
        return rec;
    }
    let Ok(wc) = worker_config(st, &rec).await else {
        return rec;
    };
    let cmd = morfeu_proto::ipc::Command::SetCaptionsAlarm {
        absence_alarm_s: want,
    };
    if let Err(e) = st.manager.hot(&rec.id, cmd, wc).await {
        tracing::warn!(channel_id = %rec.id, erro = ?e, "alarme de legenda não aplicado a quente");
        return rec;
    }
    if let Some(f) = applied.pointer_mut("/config/captions/absence_alarm_s") {
        *f = json!(want);
    }
    let text = serde_json::to_string(&applied).unwrap_or_default();
    if sqlx::query("UPDATE channel SET applied = ? WHERE id = ?")
        .bind(&text)
        .bind(&rec.id)
        .execute(&st.db)
        .await
        .is_err()
    {
        return rec;
    }
    ChannelRecord {
        applied: Some(text),
        ..rec
    }
}

/// `POST /channels/{id}/actions/start` (idempotente).
pub async fn start(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Live>> {
    p.require(Permission::ChannelStartStop)?;
    let rec = find(&st, &id).await?;
    if st.manager.running().await.contains_key(&id) {
        return Ok(Json(st.manager.live(&id).await));
    }
    launch(&st, &rec, true).await?;
    set_desired(&st, &p, &id, "running", "channel.start", None).await?;
    Ok(Json(st.manager.live(&id).await))
}

/// Corpo do `stop`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopBody {
    #[serde(default)]
    confirm_name: Option<String>,
}

pub(crate) fn require_stop_permission(p: &Principal, rec: &ChannelRecord) -> Result<(), ApiError> {
    p.require(Permission::ChannelStartStop)?;
    if rec.spec.protected && !p.permissions.contains(&Permission::ChannelStopProtected) {
        return Err(ApiError::channel_protected());
    }
    Ok(())
}

/// `POST /channels/{id}/actions/stop` (idempotente; no ar exige `confirm_name`).
pub async fn stop(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Live>> {
    let body: StopBody = if body.is_empty() {
        StopBody::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError::field("body", "INVALID_VALUE", e.to_string()))?
    };
    let rec = find(&st, &id).await?;
    require_stop_permission(&p, &rec)?;
    let live = st.manager.live(&id).await;
    if !st.manager.running().await.contains_key(&id) {
        if rec.desired_state == "running" {
            set_desired(&st, &p, &id, "stopped", "channel.stop", None).await?;
        }
        return Ok(Json(live));
    }
    let confirm = body.confirm_name;
    if live.state.is_running() && confirm.as_deref() != Some(rec.spec.name.as_str()) {
        return Err(ApiError::field(
            "confirm_name",
            "CONFIRMATION_REQUIRED",
            format!(
                "O canal está no ar; para parar, envie confirm_name igual a \"{}\"",
                rec.spec.name
            ),
        ));
    }
    set_desired(&st, &p, &id, "stopped", "channel.stop", None).await?;
    st.manager.stop(&id).await;
    Ok(Json(st.manager.live(&id).await))
}

/// `POST /channels/{id}/actions/restart`.
pub async fn restart(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Live>> {
    let rec = find(&st, &id).await?;
    require_stop_permission(&p, &rec)?;
    st.manager.stop(&id).await;
    launch(&st, &rec, true).await?;
    set_desired(&st, &p, &id, "running", "channel.restart", None).await?;
    Ok(Json(st.manager.live(&id).await))
}

/// `POST /channels/{id}/actions/apply`: reinicia com a configuração gravada; se não
/// voltar ao ar, restaura a anterior e devolve `409 CONFIG_REJECTED` (US-10.2).
pub async fn apply(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Live>> {
    p.require(Permission::ChannelWrite)?;
    let rec = find(&st, &id).await?;
    require_stop_permission(&p, &rec)?;
    if !st.manager.running().await.contains_key(&id) {
        return Err(ApiError::conflict(
            "INVALID_STATE",
            "O canal não está no ar; use actions/start",
        ));
    }
    st.manager.stop(&id).await;
    launch(&st, &rec, true).await?;
    let reached = st.manager.wait_settled(&id, APPLY_TIMEOUT).await;
    if matches!(
        reached,
        ChannelState::OnAir | ChannelState::NoInput | ChannelState::Degraded
    ) {
        set_desired(&st, &p, &id, "running", "channel.apply", None).await?;
        return Ok(Json(st.manager.live(&id).await));
    }

    // volta automática
    let reason = st
        .manager
        .live(&id)
        .await
        .reason
        .unwrap_or_else(|| "o canal não entrou no ar".into());
    st.manager.stop(&id).await;
    let Some(previous) = rec
        .applied
        .as_deref()
        .and_then(|a| serde_json::from_str::<ChannelSpec>(a).ok())
    else {
        set_desired(
            &st,
            &p,
            &id,
            "stopped",
            "channel.config_rejected",
            Some(json!({"reason": reason})),
        )
        .await?;
        return Err(ApiError::conflict("CONFIG_REJECTED", format!("Configuração rejeitada: {reason}. Não havia configuração anterior; o canal ficou parado")));
    };
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        channels::save(
            &mut tx,
            &st.vault,
            &id,
            &previous,
            rec.slate_id.as_deref(),
            &p.id,
            &now,
            false,
        )
        .await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "channel.config_rejected",
                object_type: Some("channel"),
                object_id: Some(&id),
                before: Some(audit_spec(&rec.spec)),
                after: Some(json!({"restored": audit_spec(&previous), "reason": reason})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let restored = find(&st, &id).await?;
    launch(&st, &restored, false).await?;
    let _ = st.manager.wait_settled(&id, APPLY_TIMEOUT).await;
    Err(ApiError::conflict(
        "CONFIG_REJECTED",
        format!("Configuração rejeitada ({reason}); a anterior foi restaurada"),
    )
    .with("status", st.manager.live(&id).await))
}

// ------------------------------------------------------------------ boot

/// Portas SDI emuladas (modo emulação).
pub const EMULATED_SDI_PORTS: u8 = 4;

/// Registra as portas SDI. Em emulação, 4 portas fictícias; em produção a detecção
/// pela DeckLink entra com o servidor (T5.14).
///
/// # Errors
/// Erro do banco.
pub async fn detect_hardware(st: &AppState) -> Result<HardwareProbe, ApiError> {
    if !st.cfg.emulation {
        return detect_decklink(st).await;
    }
    let now = st.now_iso();
    for port in 0..EMULATED_SDI_PORTS {
        sqlx::query(
            "INSERT INTO sdi_port (id, device_index, port_index, model, present, last_seen_at)
             VALUES (?, 0, ?, 'DeckLink (emulada)', 1, ?)
             ON CONFLICT (id) DO UPDATE SET present = 1, last_seen_at = excluded.last_seen_at",
        )
        .bind(format!("decklink:0:{port}"))
        .bind(i64::from(port))
        .bind(&now)
        .execute(&st.db)
        .await?;
    }
    Ok(HardwareProbe {
        plugin: true,
        found: usize::from(EMULATED_SDI_PORTS),
        error: None,
    })
}

/// Resultado da detecção das placas.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HardwareProbe {
    /// Plugin `decklink` do GStreamer instalado.
    pub plugin: bool,
    /// Portas encontradas.
    pub found: usize,
    /// Por que a detecção não rodou.
    pub error: Option<String>,
}

#[derive(serde::Deserialize)]
struct ProbePort {
    device: i32,
    model: String,
    input: bool,
    output: bool,
    #[serde(default)]
    persistent_id: Option<i64>,
}

#[derive(serde::Deserialize)]
struct ProbeOut {
    plugin: bool,
    ports: Vec<ProbePort>,
}

/// Produção: pergunta ao `morfeu-worker decklink` quais placas o GStreamer enxerga e
/// atualiza `sdi_port` (porta que sumiu fica `present = 0`, com o canal que a usa).
async fn detect_decklink(st: &AppState) -> Result<HardwareProbe, ApiError> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        tokio::process::Command::new(&st.cfg.worker_bin)
            .arg("decklink")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let parsed: Result<ProbeOut, String> = match out {
        Err(_) => Err("a detecção das placas não respondeu em 20 s".into()),
        Ok(Err(e)) => Err(format!("não executou {}: {e}", st.cfg.worker_bin.display())),
        Ok(Ok(o)) if !o.status.success() => {
            Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
        Ok(Ok(o)) => {
            serde_json::from_slice(&o.stdout).map_err(|e| format!("resposta inválida: {e}"))
        }
    };
    let p = match parsed {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(erro = %e, "detecção das placas DeckLink falhou");
            return Ok(HardwareProbe {
                plugin: false,
                found: 0,
                error: Some(e),
            });
        }
    };
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE sdi_port SET present = 0")
        .execute(&mut *tx)
        .await?;
    for port in &p.ports {
        sqlx::query(
            "INSERT INTO sdi_port (id, device_index, port_index, model, present, last_seen_at, can_input, can_output, persistent_id)
             VALUES (?, ?, 0, ?, 1, ?, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET model = excluded.model, present = 1,
               last_seen_at = excluded.last_seen_at, can_input = excluded.can_input,
               can_output = excluded.can_output, persistent_id = excluded.persistent_id",
        )
        .bind(format!("decklink:{}:0", port.device))
        .bind(i64::from(port.device))
        .bind(&port.model)
        .bind(&now)
        .bind(i64::from(port.input))
        .bind(i64::from(port.output))
        .bind(port.persistent_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if p.ports.is_empty() {
        tracing::warn!(plugin = p.plugin, "nenhuma placa DeckLink encontrada");
    }
    Ok(HardwareProbe {
        plugin: p.plugin,
        found: p.ports.len(),
        error: (!p.plugin).then(|| "plugin decklink do GStreamer ausente".to_string()),
    })
}

/// Retoma os canais que estavam no ar com `autostart` (US-10.3, User Flow 7).
///
/// # Errors
/// Erro do banco.
pub async fn resume_on_boot(st: &AppState) -> Result<usize, ApiError> {
    detect_hardware(st).await?;
    let all = {
        let mut conn = st.db.acquire().await?;
        channels::load_all(&mut conn).await?
    };
    let absent: Vec<String> = sqlx::query_scalar("SELECT id FROM sdi_port WHERE present = 0")
        .fetch_all(&st.db)
        .await?;
    let mut started = 0;
    let mut keep = std::collections::HashSet::new();
    for rec in all.iter().filter(|c| c.desired_state == "running") {
        // a API reiniciou e o canal seguiu no ar pelo systemd: reconecta, mesmo sem
        // `autostart` (ADR-004)
        let still_up = st.manager.unit_alive(&rec.id).await;
        if !still_up && !rec.spec.autostart {
            continue;
        }
        keep.insert(rec.id.clone());
        if still_up {
            if let Err(e) = launch(st, rec, false).await {
                tracing::error!(channel_id = %rec.id, error = ?e.code(), "não reconectou ao canal");
            } else {
                started += 1;
            }
            continue;
        }
        if let Some((_, port)) = sdi_ports(&rec.spec)
            .into_iter()
            .find(|(_, p)| absent.contains(p))
        {
            st.manager.mark_failed(
                &rec.id,
                format!("HARDWARE_AUSENTE: porta SDI {port} não encontrada"),
            );
            continue;
        }
        if let Err(e) = launch(st, rec, false).await {
            tracing::error!(channel_id = %rec.id, error = ?e.code(), "não retomou o canal no boot");
            continue;
        }
        started += 1;
        tokio::time::sleep(st.cfg.boot_spacing).await;
    }
    let reaped = st.manager.reap_orphans(&keep).await;
    if reaped > 0 {
        tracing::warn!(
            canais = reaped,
            "unidades de canais fora do previsto desligadas"
        );
    }
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    audit::record(
        &mut tx,
        &now,
        &audit::Actor::system(),
        Entry {
            action: "system.boot_resume",
            object_type: None,
            object_id: None,
            before: None,
            after: Some(json!({"started": started})),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(started)
}
