//! Presets (US-10.1, `API_SPEC.md` §5.7): modelos de canal sem entrada e sem segredos.
//! Um preset "modelo" também perde os destinos das saídas; quem cria o canal completa.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use morfeu_proto::config::CONFIG_SCHEMA_VERSION;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::channels::find;
use crate::audit::{self, Entry};
use crate::channels;
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match, new_id};

/// Campos que nunca vão num preset (nem na exportação).
const SECRET_KEYS: [&str; 3] = ["passphrase", "key", "id"];

/// Tira os segredos de uma saída (`srt.passphrase`, `biss.key`, `biss.id`).
pub fn strip_secrets(out: &mut Value) {
    if let Some(s) = out.get_mut("srt").and_then(Value::as_object_mut) {
        s.remove("passphrase");
    }
    if let Some(b) = out.get_mut("biss").and_then(Value::as_object_mut) {
        for k in SECRET_KEYS.iter().skip(1) {
            b.remove(*k);
        }
    }
}

/// Saída de um preset: sem id, sem segredos e, no modelo, sem destino.
#[must_use]
pub fn preset_output(o: &Value, template: bool) -> Value {
    let mut v = o.clone();
    if let Some(m) = v.as_object_mut() {
        m.remove("id");
    }
    strip_secrets(&mut v);
    if template {
        for (section, keys) in [
            ("udp", &["address", "port"][..]),
            ("srt", &["address", "port"][..]),
            ("sdi", &["sdi_port_id"][..]),
        ] {
            if let Some(s) = v.get_mut(section).and_then(Value::as_object_mut) {
                for k in keys {
                    s.remove(*k);
                }
            }
        }
    }
    v
}

/// Corpo guardado a partir de uma especificação de canal.
#[must_use]
pub fn body_from_spec(spec: &Value, template: bool) -> Value {
    let outputs: Vec<Value> = spec["outputs"]
        .as_array()
        .map(|a| a.iter().map(|o| preset_output(o, template)).collect())
        .unwrap_or_default();
    json!({
        "config": spec["config"],
        "outputs": outputs,
        "protected": spec["protected"],
        "autostart": spec["autostart"],
    })
}

/// Mescla JSON (RFC 7396).
pub fn merge(a: &mut Value, b: Value) {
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

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    name: String,
    channel_type: String,
    is_template: i64,
    body: String,
    version: i64,
    created_at: String,
    updated_at: String,
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "type": self.channel_type,
            "is_template": self.is_template != 0,
            "body": serde_json::from_str::<Value>(&self.body).unwrap_or_default(),
            "version": self.version,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}

async fn find_preset(
    conn: impl sqlx::SqliteExecutor<'_>,
    id: &str,
) -> Result<Option<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, channel_type, is_template, body, version, created_at, updated_at
         FROM preset WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// Especificação de canal montada a partir de um preset e do pedido de criação: o
/// pedido traz nome e entrada; `outputs`, se vier, ajusta as saídas do preset por
/// posição (mescla) e acrescenta as que sobrarem.
///
/// # Errors
/// Preset inexistente.
pub async fn spec_from_preset(
    st: &AppState,
    preset_id: &str,
    req: &Value,
) -> Result<Value, ApiError> {
    let row = find_preset(&st.db, preset_id)
        .await?
        .ok_or_else(|| ApiError::field("preset_id", "NOT_FOUND", "Preset não encontrado"))?;
    let body: Value = serde_json::from_str(&row.body).map_err(|e| ApiError::internal(&e))?;
    let mut outputs: Vec<Value> = body["outputs"].as_array().cloned().unwrap_or_default();
    if let Some(over) = req["outputs"].as_array() {
        for (i, o) in over.iter().enumerate() {
            match outputs.get_mut(i) {
                Some(base) => merge(base, o.clone()),
                None => outputs.push(o.clone()),
            }
        }
    }
    let mut spec = Map::new();
    spec.insert("name".into(), req["name"].clone());
    spec.insert("type".into(), json!(row.channel_type));
    spec.insert("input".into(), req["input"].clone());
    spec.insert("config".into(), body["config"].clone());
    spec.insert("outputs".into(), json!(outputs));
    for k in ["protected", "autostart"] {
        let v = if req[k].is_null() { &body[k] } else { &req[k] };
        if !v.is_null() {
            spec.insert(k.into(), v.clone());
        }
    }
    if !req["slate_id"].is_null() {
        spec.insert("slate_id".into(), req["slate_id"].clone());
    }
    Ok(Value::Object(spec))
}

/// `GET /presets`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, channel_type, is_template, body, version, created_at, updated_at
         FROM preset WHERE deleted_at IS NULL ORDER BY name",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(
        json!({"items": rows.iter().map(Row::json).collect::<Vec<_>>()}),
    ))
}

/// `GET /presets/{id}`.
pub async fn get(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::ChannelRead)?;
    let r = find_preset(&st.db, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(([etag(r.version)], Json(r.json())))
}

/// Corpo de criação: nome, tipo e o conteúdo (`config`, `outputs`…).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePreset {
    name: String,
    #[serde(rename = "type")]
    channel_type: String,
    #[serde(default)]
    is_template: bool,
    body: Value,
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if name.trim().is_empty() || name.chars().count() > 64 {
        return Err(ApiError::field(
            "name",
            "INVALID_VALUE",
            "Use de 1 a 64 caracteres",
        ));
    }
    Ok(())
}

/// Confere se o corpo vira um canal válido quando completado (configuração de
/// codificação; as saídas do modelo podem estar incompletas).
fn check_body(channel_type: &str, body: &Value) -> Result<(), ApiError> {
    if !matches!(channel_type, "encoder" | "decoder" | "transcoder") {
        return Err(ApiError::field(
            "type",
            "INVALID_VALUE",
            "Use encoder, decoder ou transcoder",
        ));
    }
    serde_json::from_value::<morfeu_proto::config::ChannelConfig>(body["config"].clone()).map_err(
        |e| {
            ApiError::field(
                "body.config",
                "INVALID_VALUE",
                format!("Configuração inválida: {e}"),
            )
        },
    )?;
    if !body["outputs"].is_array() && !body["outputs"].is_null() {
        return Err(ApiError::field(
            "body.outputs",
            "INVALID_TYPE",
            "outputs deve ser uma lista",
        ));
    }
    Ok(())
}

async fn insert(
    st: &AppState,
    p: &Principal,
    name: &str,
    channel_type: &str,
    template: bool,
    body: &Value,
    action: &str,
) -> Result<Row, ApiError> {
    let id = new_id();
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let dup: Option<String> =
        sqlx::query_scalar("SELECT id FROM preset WHERE name = ? AND deleted_at IS NULL")
            .bind(name.trim())
            .fetch_optional(&mut *tx)
            .await?;
    if dup.is_some() {
        return Err(ApiError::field(
            "name",
            "DUPLICATE",
            "Já existe um preset com esse nome",
        ));
    }
    sqlx::query(
        "INSERT INTO preset (id, name, channel_type, is_template, body, config_schema_version, created_by,
                             created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name.trim())
    .bind(channel_type)
    .bind(i64::from(template))
    .bind(body.to_string())
    .bind(i64::from(CONFIG_SCHEMA_VERSION))
    .bind((p.via == crate::principal::Via::Session).then(|| p.id.clone()))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    let row = find_preset(&mut *tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action,
            object_type: Some("preset"),
            object_id: Some(&id),
            before: None,
            after: Some(
                json!({"name": row.name, "type": row.channel_type, "is_template": template}),
            ),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Corpo guardado a partir do que o usuário mandou (sem segredos; modelo sem destinos).
fn clean_body(body: &Value, template: bool) -> Value {
    let mut spec = body.clone();
    if spec.get("outputs").is_none() {
        spec["outputs"] = json!([]);
    }
    body_from_spec(&spec, template)
}

/// `POST /presets`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreatePreset>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    check_name(&b.name)?;
    check_body(&b.channel_type, &b.body)?;
    let body = clean_body(&b.body, b.is_template);
    let row = insert(
        &st,
        &p,
        &b.name,
        &b.channel_type,
        b.is_template,
        &body,
        "preset.create",
    )
    .await?;
    Ok((StatusCode::CREATED, [etag(row.version)], Json(row.json())))
}

/// Corpo de "salvar como preset".
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveAs {
    name: String,
    #[serde(default)]
    is_template: bool,
}

/// `POST /channels/{id}/actions/save-as-preset`.
pub async fn save_as(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    JsonBody(b): JsonBody<SaveAs>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    check_name(&b.name)?;
    let rec = find(&st, &id).await?;
    let mut spec = serde_json::to_value(&rec.spec).map_err(|e| ApiError::internal(&e))?;
    // saídas internas do MPTS não entram
    let internal: Vec<String> =
        sqlx::query_scalar("SELECT output_id FROM mpts_member WHERE channel_id = ?")
            .bind(&id)
            .fetch_all(&st.db)
            .await?;
    if let Some(outs) = spec["outputs"].as_array_mut() {
        outs.retain(|o| {
            !o["id"]
                .as_str()
                .is_some_and(|i| internal.iter().any(|x| x == i))
        });
    }
    let body = body_from_spec(&spec, b.is_template);
    let row = insert(
        &st,
        &p,
        &b.name,
        channels::type_name(rec.spec.channel_type),
        b.is_template,
        &body,
        "preset.create_from_channel",
    )
    .await?;
    Ok((StatusCode::CREATED, [etag(row.version)], Json(row.json())))
}

/// Corpo de alteração.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchPreset {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    is_template: Option<bool>,
    #[serde(default)]
    body: Option<Value>,
}

/// `PATCH /presets/{id}` (exige `If-Match`).
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchPreset>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find_preset(&mut *tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    let name = b.name.unwrap_or_else(|| cur.name.clone());
    check_name(&name)?;
    let template = b.is_template.unwrap_or(cur.is_template != 0);
    let body = match &b.body {
        Some(v) => {
            check_body(&cur.channel_type, v)?;
            clean_body(v, template)
        }
        None => clean_body(
            &serde_json::from_str(&cur.body).unwrap_or_default(),
            template,
        ),
    };
    if name.trim() != cur.name {
        let dup: Option<String> = sqlx::query_scalar(
            "SELECT id FROM preset WHERE name = ? AND deleted_at IS NULL AND id <> ?",
        )
        .bind(name.trim())
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?;
        if dup.is_some() {
            return Err(ApiError::field(
                "name",
                "DUPLICATE",
                "Já existe um preset com esse nome",
            ));
        }
    }
    sqlx::query(
        "UPDATE preset SET name = ?, is_template = ?, body = ?, version = version + 1, updated_at = ? WHERE id = ?",
    )
    .bind(name.trim())
    .bind(i64::from(template))
    .bind(body.to_string())
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    let row = find_preset(&mut *tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "preset.update",
            object_type: Some("preset"),
            object_id: Some(&id),
            before: Some(cur.json()),
            after: Some(row.json()),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(([etag(row.version)], Json(row.json())))
}

/// `DELETE /presets/{id}` (exclusão lógica; exige `If-Match`).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find_preset(&mut *tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    sqlx::query(
        "UPDATE preset SET deleted_at = ?, updated_at = ?, version = version + 1 WHERE id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "preset.delete",
            object_type: Some("preset"),
            object_id: Some(&id),
            before: Some(cur.json()),
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
