//! Assistente de configuração inicial (US-1.1, `API_SPEC.md` §5.1).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::audit::{self, Actor, Entry};
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::password;
use crate::routes::users;
use crate::state::AppState;
use crate::util::{new_id, valid_username};

/// `GET /setup`: público enquanto a configuração não foi concluída.
pub async fn status(State(st): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let done = st.is_setup_done().await?;
    if done {
        return Ok(Json(json!({"completed": true})));
    }
    // etapa de hardware (US-1.1): só enquanto o assistente está aberto, sem login
    let ports: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT device_index, model, COUNT(*) FROM sdi_port WHERE present = 1
         GROUP BY device_index, model ORDER BY device_index",
    )
    .fetch_all(&st.db)
    .await?;
    let decklink: Vec<serde_json::Value> = ports
        .into_iter()
        .map(|(device, model, n)| json!({"device": device, "model": model, "ports": n}))
        .collect();
    let gpus = st.health.latest().gpus;
    Ok(Json(json!({
        "completed": false,
        "hardware": {
            "emulation": st.cfg.emulation,
            "cpu_cores": st.cfg.cpu_cores,
            "decklink": decklink,
            "gpus": gpus,
        },
    })))
}

/// Administrador inicial.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminIn {
    username: String,
    display_name: String,
    password: String,
    #[serde(default)]
    email: Option<String>,
}

/// Corpo de `POST /setup`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupIn {
    admin: AdminIn,
    /// Fuso IANA para exibição (ex.: `America/Sao_Paulo`).
    #[serde(default)]
    timezone: Option<String>,
}

/// `POST /setup`: cria o Admin e encerra o assistente. Só funciona uma vez.
pub async fn complete(
    State(st): State<AppState>,
    JsonBody(b): JsonBody<SetupIn>,
) -> ApiResult<impl IntoResponse> {
    let mut errors = Vec::new();
    if !valid_username(&b.admin.username) {
        errors.push(FieldError {
            field: "admin.username".into(),
            code: "INVALID_VALUE".into(),
            message:
                "Use de 3 a 32 caracteres: letras minúsculas, números, ponto, hífen ou sublinhado"
                    .into(),
            ..FieldError::default()
        });
    }
    if b.admin.display_name.trim().is_empty() {
        errors.push(FieldError {
            field: "admin.display_name".into(),
            code: "REQUIRED".into(),
            message: "Informe o nome".into(),
            ..FieldError::default()
        });
    }
    errors.extend(password::check_policy(
        &b.admin.password,
        &b.admin.username,
        "admin.password",
    ));
    let tz = b.timezone.unwrap_or_else(|| "America/Sao_Paulo".into());
    if !tz.contains('/') || tz.len() > 64 {
        errors.push(FieldError {
            field: "timezone".into(),
            code: "INVALID_VALUE".into(),
            message: "Use um fuso IANA, como America/Sao_Paulo".into(),
            ..FieldError::default()
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }
    let hash =
        password::hash(&b.admin.password, st.cfg.argon2).map_err(|e| ApiError::internal(&e))?;

    let _g = st.write_lock.lock().await;
    // checagem dentro da trava: duas abas concluindo ao mesmo tempo → só a primeira cria
    if st.is_setup_done().await? {
        return Err(ApiError::conflict(
            "SETUP_ALREADY_DONE",
            "A configuração inicial já foi concluída",
        ));
    }
    let now = st.now_iso();
    let id = new_id();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO user (id, username, display_name, email, role, password_hash, must_change_password, created_at, updated_at)
         VALUES (?, ?, ?, ?, 'admin', ?, 0, ?, ?)",
    )
    .bind(&id)
    .bind(&b.admin.username)
    .bind(b.admin.display_name.trim())
    .bind(b.admin.email.as_deref().filter(|e| !e.is_empty()))
    .bind(&hash)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    for (k, v) in [
        ("setup.completed", json!(now)),
        ("system.timezone", json!(tz)),
    ] {
        sqlx::query("INSERT INTO setting (key, value, updated_at, updated_by) VALUES (?, ?, ?, ?)")
            .bind(k)
            .bind(v.to_string())
            .bind(&now)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    audit::record(
        &mut tx,
        &now,
        &Actor::system(),
        Entry {
            action: "setup.complete",
            object_type: Some("user"),
            object_id: Some(&id),
            before: None,
            after: Some(json!({"admin": b.admin.username, "timezone": tz})),
        },
    )
    .await?;
    let row = users::find(&mut *tx, &id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({"user": row.view(&now)}))))
}
