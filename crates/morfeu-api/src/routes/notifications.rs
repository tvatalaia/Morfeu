//! Destinos de notificação: SNMP v2c/v3 e webhooks (US-9.2, `API_SPEC.md` §5.7).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use morfeu_core::alarm::Severity;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::notify::{secret_aad, TargetConfig, V3Secret};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match, new_id};

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    kind: String,
    name: String,
    config: String,
    secret_last4: Option<String>,
    min_severity: String,
    enabled: i64,
    created_at: String,
    updated_at: String,
    version: i64,
}

impl Row {
    fn json(&self) -> Value {
        let config: Value = serde_json::from_str(&self.config).unwrap_or_else(|_| json!({}));
        json!({
            "id": self.id,
            "kind": self.kind,
            "name": self.name,
            "config": config,
            "secret": {"set": self.secret_last4.is_some(), "last4": self.secret_last4},
            "min_severity": self.min_severity,
            "enabled": self.enabled != 0,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "version": self.version,
        })
    }
}

async fn find(conn: impl sqlx::SqliteExecutor<'_>, id: &str) -> Result<Option<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, kind, name, config, secret_last4, min_severity, enabled, created_at, updated_at, version
         FROM notification_target WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// `GET /notification-targets`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::NotificationConfigure)?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, name, config, secret_last4, min_severity, enabled, created_at, updated_at, version
         FROM notification_target ORDER BY name",
    )
    .fetch_all(&st.db)
    .await?;
    // última entrega de cada destino, para a tela mostrar se está funcionando
    let mut items = Vec::new();
    for r in &rows {
        let mut v = r.json();
        let last: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT sent_at, gave_up_at, last_error FROM notification_outbox WHERE target_id = ?
             AND (sent_at IS NOT NULL OR gave_up_at IS NOT NULL OR last_error IS NOT NULL)
             ORDER BY id DESC LIMIT 1",
        )
        .bind(&r.id)
        .fetch_optional(&st.db)
        .await?;
        v["last_delivery"] = last.map_or(Value::Null, |(sent, gave_up, err)| {
            json!({"ok": sent.is_some(), "at": sent.or(gave_up), "error": err})
        });
        items.push(v);
    }
    Ok(Json(json!({"items": items})))
}

/// Corpo de criação.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTarget {
    kind: String,
    name: String,
    config: TargetConfig,
    #[serde(default)]
    secret: Option<Value>,
    #[serde(default)]
    min_severity: Option<Severity>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// Corpo de alteração (campos ausentes ficam como estão; `secret: null` apaga o segredo
/// do webhook).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchTarget {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    config: Option<TargetConfig>,
    /// Ausente: mantém; `null`: apaga; valor: troca.
    #[allow(clippy::option_option)]
    #[serde(default, deserialize_with = "some")]
    secret: Option<Option<Value>>,
    #[serde(default)]
    min_severity: Option<Severity>,
    #[serde(default)]
    enabled: Option<bool>,
}

#[allow(clippy::option_option)]
fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<Value>>, D::Error> {
    Option::<Value>::deserialize(d).map(Some)
}

fn err(field: &str, code: &str, message: &str) -> FieldError {
    FieldError {
        field: field.into(),
        code: code.into(),
        message: message.into(),
        ..FieldError::default()
    }
}

/// Valida tipo, configuração e segredo; devolve o segredo em texto (a cifrar).
fn validate(
    kind: &str,
    name: &str,
    cfg: &TargetConfig,
    secret: Option<&Value>,
    secret_already_set: bool,
) -> Result<Option<String>, ApiError> {
    let mut e = Vec::new();
    if name.trim().is_empty() || name.chars().count() > 64 {
        e.push(err("name", "INVALID_VALUE", "Use de 1 a 64 caracteres"));
    }
    let secret_text = match secret {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Object(_)) if kind == "snmp_v3" => {
            let v3: Result<V3Secret, _> =
                serde_json::from_value(secret.cloned().unwrap_or_default());
            match v3 {
                Ok(v) if v.auth.len() >= 8 && v.privacy.len() >= 8 => {
                    Some(serde_json::to_string(&v).unwrap_or_default())
                }
                _ => {
                    e.push(err(
                        "secret",
                        "INVALID_VALUE",
                        "Informe auth e priv com pelo menos 8 caracteres cada",
                    ));
                    None
                }
            }
        }
        None | Some(Value::Null) => None,
        Some(_) => {
            e.push(err(
                "secret",
                "INVALID_TYPE",
                "Formato do segredo inválido para este tipo",
            ));
            None
        }
    };
    let has_secret = secret_text.is_some() || (secret.is_none() && secret_already_set);
    match kind {
        "webhook" => check_webhook(cfg, secret_text.as_deref(), &mut e),
        "snmp_v2c" | "snmp_v3" => check_snmp(kind, cfg, secret, has_secret, &mut e),
        _ => e.push(err(
            "kind",
            "INVALID_VALUE",
            "Use snmp_v2c, snmp_v3 ou webhook",
        )),
    }
    if e.is_empty() {
        Ok(secret_text)
    } else {
        Err(ApiError::validation(e))
    }
}

fn check_webhook(cfg: &TargetConfig, secret: Option<&str>, e: &mut Vec<FieldError>) {
    match cfg.url.as_deref().map(reqwest::Url::parse) {
        Some(Ok(u)) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
            if !u.username().is_empty() || u.password().is_some() {
                e.push(err(
                    "config.url",
                    "INVALID_VALUE",
                    "Não ponha usuário e senha na URL; use o segredo do HMAC",
                ));
            }
        }
        Some(_) => e.push(err(
            "config.url",
            "INVALID_VALUE",
            "Use uma URL http:// ou https://",
        )),
        None => e.push(err("config.url", "REQUIRED", "Informe a URL")),
    }
    if cfg.host.is_some() || cfg.user.is_some() {
        e.push(err("config", "NOT_ALLOWED", "Webhook usa só a URL"));
    }
    if secret.is_some_and(|s| s.len() < 16) {
        e.push(err(
            "secret",
            "TOO_SHORT",
            "O segredo do HMAC precisa de pelo menos 16 caracteres",
        ));
    }
}

fn check_snmp(
    kind: &str,
    cfg: &TargetConfig,
    secret: Option<&Value>,
    has_secret: bool,
    e: &mut Vec<FieldError>,
) {
    let host_ok = cfg.host.as_deref().is_some_and(|h| {
        !h.is_empty()
            && h.len() <= 253
            && h.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
    });
    if !host_ok {
        e.push(err(
            "config.host",
            "INVALID_VALUE",
            "Informe o IP ou o nome do receptor de traps",
        ));
    }
    if cfg.url.is_some() {
        e.push(err("config.url", "NOT_ALLOWED", "SNMP não usa URL"));
    }
    if cfg.port == Some(0) {
        e.push(err("config.port", "INVALID_VALUE", "Porta inválida"));
    }
    if !has_secret {
        let what = if kind == "snmp_v2c" {
            "a community"
        } else {
            "as credenciais auth e priv"
        };
        e.push(err("secret", "REQUIRED", &format!("Informe {what}")));
    }
    if kind == "snmp_v3" {
        if cfg.user.as_deref().is_none_or(str::is_empty) {
            e.push(err("config.user", "REQUIRED", "Informe o usuário SNMPv3"));
        }
        if !matches!(
            cfg.auth_protocol.as_deref(),
            None | Some("SHA" | "SHA-256" | "SHA-512")
        ) {
            e.push(err(
                "config.auth_protocol",
                "INVALID_VALUE",
                "Use SHA, SHA-256 ou SHA-512",
            ));
        }
        if !matches!(cfg.priv_protocol.as_deref(), None | Some("AES" | "AES-256")) {
            e.push(err(
                "config.priv_protocol",
                "INVALID_VALUE",
                "Use AES ou AES-256",
            ));
        }
        if let Some(id) = &cfg.engine_id {
            let hex = id.trim_start_matches("0x");
            if !(10..=64).contains(&hex.len()) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                e.push(err(
                    "config.engine_id",
                    "INVALID_VALUE",
                    "Engine ID em hexadecimal (5 a 32 bytes)",
                ));
            }
        }
    } else {
        if cfg.user.is_some() || cfg.auth_protocol.is_some() || cfg.priv_protocol.is_some() {
            e.push(err(
                "config",
                "NOT_ALLOWED",
                "Usuário e protocolos são do SNMPv3",
            ));
        }
        if secret.is_some_and(Value::is_object) {
            e.push(err(
                "secret",
                "INVALID_TYPE",
                "No SNMPv2c o segredo é a community (texto)",
            ));
        }
    }
}

fn last4(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

/// `POST /notification-targets`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreateTarget>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::NotificationConfigure)?;
    let secret = validate(&b.kind, &b.name, &b.config, b.secret.as_ref(), false)?;
    let id = new_id();
    let sealed = secret
        .as_deref()
        .map(|s| st.vault.seal(s, &secret_aad(&id)))
        .transpose()
        .map_err(|e| ApiError::internal(&e))?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let dup: Option<String> =
        sqlx::query_scalar("SELECT id FROM notification_target WHERE name = ?")
            .bind(b.name.trim())
            .fetch_optional(&mut *tx)
            .await?;
    if dup.is_some() {
        return Err(ApiError::field(
            "name",
            "DUPLICATE",
            "Já existe um destino com esse nome",
        ));
    }
    sqlx::query(
        "INSERT INTO notification_target (id, kind, name, config, secret_ciphertext, secret_nonce, secret_last4,
                                          min_severity, enabled, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&b.kind)
    .bind(b.name.trim())
    .bind(serde_json::to_string(&b.config).unwrap_or_default())
    .bind(sealed.as_ref().map(|s| s.ciphertext.clone()))
    .bind(sealed.as_ref().map(|s| s.nonce.clone()))
    .bind(secret.as_deref().map(|s| last4(if b.kind == "snmp_v3" { "****" } else { s })))
    .bind(b.min_severity.unwrap_or(Severity::Warning).as_str())
    .bind(i64::from(b.enabled.unwrap_or(true)))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    let row = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "notification_target.create",
            object_type: Some("notification_target"),
            object_id: Some(&id),
            before: None,
            after: Some(row.json()),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, [etag(row.version)], Json(row.json())))
}

/// `PATCH /notification-targets/{id}` (exige `If-Match`).
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchTarget>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::NotificationConfigure)?;
    let expected = if_match(&headers)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    let cfg: TargetConfig = match &b.config {
        Some(c) => c.clone(),
        None => serde_json::from_str(&cur.config).map_err(|e| ApiError::internal(&e))?,
    };
    let name = b.name.clone().unwrap_or_else(|| cur.name.clone());
    let secret_in = b.secret.as_ref().map(|s| s.clone().unwrap_or(Value::Null));
    if cur.kind != "webhook" && secret_in.as_ref().is_some_and(Value::is_null) {
        return Err(ApiError::field(
            "secret",
            "REQUIRED",
            "SNMP precisa do segredo",
        ));
    }
    let secret = validate(
        &cur.kind,
        &name,
        &cfg,
        secret_in.as_ref(),
        cur.secret_last4.is_some(),
    )?;
    if name.trim() != cur.name {
        let dup: Option<String> =
            sqlx::query_scalar("SELECT id FROM notification_target WHERE name = ? AND id <> ?")
                .bind(name.trim())
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await?;
        if dup.is_some() {
            return Err(ApiError::field(
                "name",
                "DUPLICATE",
                "Já existe um destino com esse nome",
            ));
        }
    }
    sqlx::query(
        "UPDATE notification_target SET name = ?, config = ?, min_severity = COALESCE(?, min_severity),
             enabled = COALESCE(?, enabled), updated_at = ?, version = version + 1 WHERE id = ?",
    )
    .bind(name.trim())
    .bind(serde_json::to_string(&cfg).unwrap_or_default())
    .bind(b.min_severity.map(Severity::as_str))
    .bind(b.enabled.map(i64::from))
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    match (&secret_in, &secret) {
        (Some(Value::Null), _) => {
            sqlx::query(
                "UPDATE notification_target SET secret_ciphertext = NULL, secret_nonce = NULL, secret_last4 = NULL WHERE id = ?",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        }
        (_, Some(s)) => {
            let sealed = st
                .vault
                .seal(s, &secret_aad(&id))
                .map_err(|e| ApiError::internal(&e))?;
            sqlx::query(
                "UPDATE notification_target SET secret_ciphertext = ?, secret_nonce = ?, secret_last4 = ? WHERE id = ?",
            )
            .bind(sealed.ciphertext)
            .bind(sealed.nonce)
            .bind(last4(if cur.kind == "snmp_v3" { "****" } else { s }))
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    let row = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "notification_target.update",
            object_type: Some("notification_target"),
            object_id: Some(&id),
            before: Some(cur.json()),
            after: Some(row.json()),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(([etag(row.version)], Json(row.json())))
}

/// `DELETE /notification-targets/{id}` (exige `If-Match`).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::NotificationConfigure)?;
    let expected = if_match(&headers)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    sqlx::query("DELETE FROM notification_target WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "notification_target.delete",
            object_type: Some("notification_target"),
            object_id: Some(&id),
            before: Some(cur.json()),
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    st.alarms
        .signal_system("NOTIFICACAO_FALHOU", Some(&id), false, "");
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /notification-targets/{id}/actions/test`: envia agora uma notificação de teste
/// e devolve o resultado (sem novas tentativas).
pub async fn test(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::NotificationConfigure)?;
    let target = st
        .notifier
        .target(&id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let now = st.now_iso();
    let delivery = new_id();
    let body = json!({
        "event": "test",
        "alarm": {"id": null, "code": "TESTE", "severity": "info", "opened_at": now,
                  "cleared_at": null, "value": null, "output_id": null,
                  "message": "Notificação de teste do Morfeu"},
        "channel": null,
        "server": crate::alarms::server_name(),
    })
    .to_string();
    let result = st.notifier.deliver(&target, &delivery, &body).await;
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "notification_target.test",
                object_type: Some("notification_target"),
                object_id: Some(&id),
                before: None,
                after: Some(json!({"name": target.name, "ok": result.is_ok()})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    Ok(Json(match result {
        Ok(detail) => json!({"ok": true, "detail": detail, "delivery_id": delivery}),
        Err(error) => json!({"ok": false, "error": error, "delivery_id": delivery}),
    }))
}
