//! Exportação e importação de configuração (US-10.1, T14.3): JSON sem segredos, com
//! simulação antes de gravar.

use axum::extract::{Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use morfeu_proto::config::CONFIG_SCHEMA_VERSION;
use morfeu_proto::io::ChannelSpec;
use serde::Deserialize;
use serde_json::{json, Value};

use super::presets::{preset_output, strip_secrets};
use crate::audit::{self, Entry};
use crate::channels;
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::new_id;

/// Marca do formato.
pub const FORMAT: &str = "morfeu-config";

/// Filtro da exportação.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportQuery {
    include: Option<String>,
}

/// Especificação exportável: sem ids de saída, sem segredos e sem as saídas internas
/// do MPTS.
fn export_spec(spec: &ChannelSpec, internal: &[String]) -> Value {
    let mut v = serde_json::to_value(spec).unwrap_or_default();
    if let Some(outs) = v["outputs"].as_array_mut() {
        outs.retain(|o| {
            !o["id"]
                .as_str()
                .is_some_and(|i| internal.iter().any(|x| x == i))
        });
        for o in outs.iter_mut() {
            *o = preset_output(o, false);
        }
    }
    if let Some(input) = v.get_mut("input") {
        strip_secrets(input);
    }
    v
}

/// `GET /config/export?include=channels,presets,muxes`.
pub async fn export(
    State(st): State<AppState>,
    p: Principal,
    Query(q): Query<ExportQuery>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::ChannelWrite)?;
    let include = q.include.unwrap_or_else(|| "channels,presets,muxes".into());
    let want = |k: &str| include.split(',').any(|x| x.trim() == k);
    let internal: Vec<String> = sqlx::query_scalar("SELECT output_id FROM mpts_member")
        .fetch_all(&st.db)
        .await?;
    let mut doc = json!({
        "format": FORMAT,
        "schema_version": CONFIG_SCHEMA_VERSION,
        "morfeu_version": morfeu_core::VERSION,
        "exported_at": st.now_iso(),
    });
    if want("channels") {
        let mut conn = st.db.acquire().await?;
        let all = channels::load_all(&mut conn).await?;
        let mut items = Vec::new();
        for c in &all {
            let slate: Option<String> = match &c.slate_id {
                Some(s) => {
                    sqlx::query_scalar("SELECT name FROM slate WHERE id = ?")
                        .bind(s)
                        .fetch_optional(&mut *conn)
                        .await?
                }
                None => None,
            };
            let mut v = export_spec(&c.spec, &internal);
            v["slate"] = json!(slate);
            items.push(v);
        }
        doc["channels"] = json!(items);
    }
    if want("presets") {
        let rows: Vec<(String, String, i64, String)> = sqlx::query_as(
            "SELECT name, channel_type, is_template, body FROM preset WHERE deleted_at IS NULL ORDER BY name",
        )
        .fetch_all(&st.db)
        .await?;
        doc["presets"] = json!(rows
            .iter()
            .map(|(n, t, tpl, b)| json!({"name": n, "type": t, "is_template": *tpl != 0,
                                         "body": serde_json::from_str::<Value>(b).unwrap_or_default()}))
            .collect::<Vec<_>>());
    }
    if want("muxes") {
        let rows: Vec<(String, String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT id, name, tsid, onid, mux_rate_kbps, output FROM mpts_mux WHERE deleted_at IS NULL ORDER BY name",
        )
        .fetch_all(&st.db)
        .await?;
        let mut items = Vec::new();
        for (id, name, tsid, onid, rate, output) in rows {
            let members: Vec<(String, i64, i64)> = sqlx::query_as(
                "SELECT c.name, x.service_id, x.pid_offset FROM mpts_member x JOIN channel c ON c.id = x.channel_id
                 WHERE x.mpts_mux_id = ? ORDER BY x.position",
            )
            .bind(&id)
            .fetch_all(&st.db)
            .await?;
            items.push(json!({
                "name": name, "tsid": tsid, "onid": onid, "mux_rate_kbps": rate,
                "output": serde_json::from_str::<Value>(&output).unwrap_or_default(),
                "members": members.iter().map(|(c, s, o)| json!({"channel": c, "service_id": s, "pid_offset": o})).collect::<Vec<_>>(),
            }));
        }
        doc["muxes"] = json!(items);
    }
    let file = format!(
        "attachment; filename=\"morfeu-config-{}.json\"",
        st.now_iso().get(..10).unwrap_or("hoje")
    );
    Ok((
        [
            (header::CONTENT_DISPOSITION, file),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Json(doc),
    ))
}

/// Parâmetros da importação.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportQuery {
    #[serde(default)]
    dry_run: Option<bool>,
}

/// Resultado de um item.
#[allow(clippy::needless_pass_by_value)]
fn item(kind: &str, name: &str, action: &str, messages: Vec<String>) -> Value {
    json!({"type": kind, "name": name, "action": action, "messages": messages})
}

/// `POST /config/import?dry_run=true`: simula (padrão) ou grava. Itens com nome já
/// existente ficam de fora; canais entram parados.
pub async fn import(
    State(st): State<AppState>,
    p: Principal,
    Query(q): Query<ImportQuery>,
    JsonBody(doc): JsonBody<Value>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::SystemConfigure)?;
    let dry = q.dry_run.unwrap_or(true);
    if doc["format"] != FORMAT {
        return Err(ApiError::field(
            "format",
            "INVALID_VALUE",
            "Não é uma exportação do Morfeu",
        ));
    }
    let ver = doc["schema_version"].as_u64().unwrap_or(0);
    if ver > u64::from(CONFIG_SCHEMA_VERSION) {
        return Err(ApiError::field(
            "schema_version",
            "SCHEMA_TOO_NEW",
            format!(
                "Exportação de uma versão mais nova do Morfeu (esquema {ver}; este servidor lê até {CONFIG_SCHEMA_VERSION}); atualize este servidor antes de importar"
            ),
        ));
    }
    let ports: Vec<String> = sqlx::query_scalar("SELECT id FROM sdi_port WHERE present = 1")
        .fetch_all(&st.db)
        .await?;
    let mut items = Vec::new();
    let mut created = 0;
    for pr in doc["presets"].as_array().cloned().unwrap_or_default() {
        let (it, ok) = import_preset(&st, &p, &pr, &ports, dry).await?;
        created += usize::from(ok && !dry);
        items.push(it);
    }
    for ch in doc["channels"].as_array().cloned().unwrap_or_default() {
        let (it, ok) = import_channel(&st, &p, &ch, dry).await?;
        created += usize::from(ok && !dry);
        items.push(it);
    }
    for m in doc["muxes"].as_array().cloned().unwrap_or_default() {
        let name = m["name"].as_str().unwrap_or("?");
        items.push(item(
            "mux",
            name,
            "manual",
            vec![
                "Recrie o MPTS depois de conferir os canais (os PIDs e portas são deste servidor)"
                    .into(),
            ],
        ));
    }
    if !dry {
        let now = st.now_iso();
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "config.import",
                object_type: None,
                object_id: None,
                before: None,
                after: Some(json!({"created": created, "items": items.len()})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    Ok(Json(
        json!({"dry_run": dry, "created": created, "items": items}),
    ))
}

async fn import_preset(
    st: &AppState,
    p: &Principal,
    pr: &Value,
    ports: &[String],
    dry: bool,
) -> Result<(Value, bool), ApiError> {
    let name = pr["name"].as_str().unwrap_or("").trim().to_string();
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM preset WHERE name = ? AND deleted_at IS NULL")
            .bind(&name)
            .fetch_optional(&st.db)
            .await?;
    if exists.is_some() {
        return Ok((
            item(
                "preset",
                &name,
                "skip",
                vec!["Já existe um preset com esse nome".into()],
            ),
            false,
        ));
    }
    let mut body = pr["body"].clone();
    let mut msgs = Vec::new();
    // porta SDI que não existe aqui: importa sem ela, com aviso (US-10.1)
    if let Some(outs) = body["outputs"].as_array_mut() {
        for o in outs {
            let missing = o["sdi"]["sdi_port_id"]
                .as_str()
                .is_some_and(|id| !ports.iter().any(|x| x == id));
            if missing {
                let id = o["sdi"]["sdi_port_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if let Some(s) = o["sdi"].as_object_mut() {
                    s.remove("sdi_port_id");
                }
                msgs.push(format!(
                    "Porta SDI {id} não existe neste servidor: importado sem a porta"
                ));
            }
        }
    }
    let kind = pr["type"].as_str().unwrap_or("");
    if serde_json::from_value::<morfeu_proto::config::ChannelConfig>(body["config"].clone())
        .is_err()
        || !matches!(kind, "encoder" | "decoder" | "transcoder")
        || name.is_empty()
    {
        return Ok((
            item(
                "preset",
                &name,
                "error",
                vec!["Preset ilegível ou de tipo desconhecido".into()],
            ),
            false,
        ));
    }
    if !dry {
        let id = new_id();
        let now = st.now_iso();
        sqlx::query(
            "INSERT INTO preset (id, name, channel_type, is_template, body, config_schema_version, created_by,
                                 created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(kind)
        .bind(i64::from(pr["is_template"].as_bool().unwrap_or(false)))
        .bind(body.to_string())
        .bind(i64::from(CONFIG_SCHEMA_VERSION))
        .bind((p.via == crate::principal::Via::Session).then(|| p.id.clone()))
        .bind(&now)
        .bind(&now)
        .execute(&st.db)
        .await?;
    }
    Ok((item("preset", &name, "create", msgs), true))
}

async fn import_channel(
    st: &AppState,
    p: &Principal,
    ch: &Value,
    dry: bool,
) -> Result<(Value, bool), ApiError> {
    let name = ch["name"].as_str().unwrap_or("").to_string();
    let exists: Option<String> =
        sqlx::query_scalar("SELECT id FROM channel WHERE name = ? AND deleted_at IS NULL")
            .bind(&name)
            .fetch_optional(&st.db)
            .await?;
    if exists.is_some() {
        return Ok((
            item(
                "channel",
                &name,
                "skip",
                vec!["Já existe um canal com esse nome".into()],
            ),
            false,
        ));
    }
    let mut v = ch.clone();
    let slate_name = v.as_object_mut().and_then(|m| m.remove("slate"));
    let spec: ChannelSpec = match serde_json::from_value(v) {
        Ok(s) => s,
        Err(e) => {
            return Ok((
                item(
                    "channel",
                    &name,
                    "error",
                    vec![format!("Canal ilegível: {e}")],
                ),
                false,
            ))
        }
    };
    let mut msgs = Vec::new();
    let slate_id: Option<String> = match slate_name.as_ref().and_then(Value::as_str) {
        Some(sn) => {
            let id: Option<String> =
                sqlx::query_scalar("SELECT id FROM slate WHERE name = ? AND deleted_at IS NULL")
                    .bind(sn)
                    .fetch_optional(&st.db)
                    .await?;
            if id.is_none() {
                msgs.push(format!(
                    "Slate \"{sn}\" não existe aqui: o canal usa o padrão"
                ));
            }
            id
        }
        None => None,
    };
    let mut spec = spec;
    match super::channels::full_check(st, None, &spec).await {
        Ok(r) => msgs.extend(r.warnings.iter().map(|w| w.message.clone())),
        Err(e) => {
            let mut m = vec!["Não passa na validação deste servidor".to_string()];
            m.extend(e.messages());
            return Ok((item("channel", &name, "error", m), false));
        }
    }
    if !dry {
        channels::assign_output_ids(&mut spec);
        let id = new_id();
        let now = st.now_iso();
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        channels::save(
            &mut tx,
            &st.vault,
            &id,
            &spec,
            slate_id.as_deref(),
            &p.id,
            &now,
            true,
        )
        .await?;
        tx.commit().await?;
    }
    Ok((item("channel", &name, "create", msgs), true))
}
