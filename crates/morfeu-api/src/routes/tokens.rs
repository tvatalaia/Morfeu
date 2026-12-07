//! Tokens de API (US-5.2, US-11.1, `API_SPEC.md` §5.2).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::audit::{self, Entry};
use crate::clock::parse_iso;
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::principal::{sha256_hex, Principal, TOKEN_PREFIX};
use crate::rbac::{Permission, Role, INTEGRATION_ALLOWED};
use crate::state::AppState;
use crate::util::{new_id, random_token};

/// Token como sai na API (o segredo nunca volta).
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TokenView {
    id: String,
    name: String,
    prefix: String,
    role: String,
    #[sqlx(json)]
    permissions: Vec<Permission>,
    created_by: String,
    created_at: String,
    expires_at: Option<String>,
    last_used_at: Option<String>,
    revoked_at: Option<String>,
}

/// `GET /tokens`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<serde_json::Value>> {
    p.require(Permission::TokenManage)?;
    let rows: Vec<TokenView> = sqlx::query_as(
        "SELECT id, name, prefix, role, permissions, created_by, created_at, expires_at, last_used_at, revoked_at
         FROM api_token ORDER BY created_at DESC",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!({"items": rows})))
}

/// Corpo de `POST /tokens`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateToken {
    name: String,
    role: Role,
    #[serde(default)]
    permissions: Vec<Permission>,
    #[serde(default)]
    expires_at: Option<String>,
}

/// `POST /tokens`: o segredo aparece só nesta resposta.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreateToken>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::TokenManage)?;
    let mut errors = Vec::new();
    let mut err = |f: &str, c: &str, m: String| {
        errors.push(FieldError {
            field: f.into(),
            code: c.into(),
            message: m,
            ..FieldError::default()
        });
    };
    if b.name.trim().is_empty() || b.name.chars().count() > 64 {
        err("name", "INVALID_VALUE", "Nome de 1 a 64 caracteres".into());
    }
    match b.role {
        Role::Integration => {
            if b.permissions.is_empty() {
                err(
                    "permissions",
                    "REQUIRED",
                    "Tokens de integração precisam de permissões explícitas".into(),
                );
            }
            for (i, perm) in b.permissions.iter().enumerate() {
                if !INTEGRATION_ALLOWED.contains(perm) {
                    err(
                        &format!("permissions[{i}]"),
                        "NOT_ALLOWED",
                        "Integrações só recebem channel.read, channel.start_stop e channel.splice"
                            .into(),
                    );
                }
            }
        }
        _ if !b.permissions.is_empty() => {
            err(
                "permissions",
                "NOT_ALLOWED",
                "Permissões explícitas só no perfil integration; os outros perfis seguem a matriz"
                    .into(),
            );
        }
        _ => {}
    }
    let now_t = st.clock.now();
    if let Some(e) = &b.expires_at {
        match parse_iso(e) {
            Some(t) if t > now_t => {}
            Some(_) => err(
                "expires_at",
                "INVALID_VALUE",
                "A validade precisa estar no futuro".into(),
            ),
            None => err(
                "expires_at",
                "INVALID_VALUE",
                "Use o formato 2026-12-31T23:59:59.000Z".into(),
            ),
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }

    let prefix = random_token(6).replace(['-', '_'], "x");
    let secret = format!("{TOKEN_PREFIX}{prefix}_{}", random_token(32));
    let id = new_id();
    let now = st.now_iso();
    let perms = serde_json::to_string(&b.permissions).unwrap_or_else(|_| "[]".into());

    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO api_token (id, name, prefix, secret_hash, role, permissions, created_by, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(b.name.trim())
    .bind(&prefix)
    .bind(sha256_hex(&secret))
    .bind(b.role.as_str())
    .bind(&perms)
    .bind(&p.id)
    .bind(&now)
    .bind(&b.expires_at)
    .execute(&mut *tx)
    .await?;
    audit::record(&mut tx, &now, &p.actor(), Entry {
        action: "token.create",
        object_type: Some("api_token"),
        object_id: Some(&id),
        before: None,
        after: Some(json!({"name": b.name, "role": b.role, "permissions": b.permissions, "prefix": prefix})),
    })
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "prefix": prefix, "token": secret})),
    ))
}

/// `DELETE /tokens/{id}`: revoga na hora.
pub async fn revoke(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    p.require(Permission::TokenManage)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let n = sqlx::query("UPDATE api_token SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "token.revoke",
            object_type: Some("api_token"),
            object_id: Some(&id),
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
