//! Usuários (US-11.1, `API_SPEC.md` §5.2).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult, FieldError};
use crate::extract::JsonBody;
use crate::password;
use crate::principal::Principal;
use crate::rbac::{Permission, Role};
use crate::state::AppState;
use crate::util::{etag, if_match, new_id, valid_username};

/// Linha de usuário.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserRow {
    /// Id.
    pub id: String,
    /// Login.
    pub username: String,
    /// Nome.
    pub display_name: String,
    /// E-mail.
    pub email: Option<String>,
    /// Perfil.
    pub role: String,
    /// Hash da senha.
    pub password_hash: String,
    /// Troca obrigatória.
    pub must_change_password: i64,
    /// Falhas de login na janela.
    pub failed_logins: i64,
    /// Início da janela de falhas.
    pub first_failed_at: Option<String>,
    /// Bloqueado até.
    pub locked_until: Option<String>,
    /// Último login.
    pub last_login_at: Option<String>,
    /// Versão.
    pub version: i64,
    /// Criação.
    pub created_at: String,
    /// Atualização.
    pub updated_at: String,
}

/// Usuário como sai na API (sem hash de senha).
#[derive(Debug, Clone, Serialize)]
pub struct UserView {
    /// Id.
    pub id: String,
    /// Login.
    pub username: String,
    /// Nome.
    pub display_name: String,
    /// E-mail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Perfil.
    pub role: String,
    /// Troca obrigatória.
    pub must_change_password: bool,
    /// Bloqueado agora.
    pub locked: bool,
    /// Bloqueado até.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_until: Option<String>,
    /// Último login.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_login_at: Option<String>,
    /// Versão.
    pub version: i64,
    /// Criação.
    pub created_at: String,
    /// Atualização.
    pub updated_at: String,
}

impl UserRow {
    /// Converte para a visão da API.
    #[must_use]
    pub fn view(&self, now_iso: &str) -> UserView {
        let locked = self.locked_until.as_deref().is_some_and(|u| u > now_iso);
        UserView {
            id: self.id.clone(),
            username: self.username.clone(),
            display_name: self.display_name.clone(),
            email: self.email.clone(),
            role: self.role.clone(),
            must_change_password: self.must_change_password != 0,
            locked,
            locked_until: if locked {
                self.locked_until.clone()
            } else {
                None
            },
            last_login_at: self.last_login_at.clone(),
            version: self.version,
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }

    fn audit_view(&self) -> serde_json::Value {
        json!({"username": self.username, "display_name": self.display_name, "email": self.email, "role": self.role})
    }
}

/// Busca um usuário ativo.
///
/// # Errors
/// Erro do banco.
pub async fn find<'e, E: sqlx::SqliteExecutor<'e>>(
    db: E,
    id: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM user WHERE id = ? AND deleted_at IS NULL")
        .bind(id)
        .fetch_optional(db)
        .await
}

async fn admins_left<'e, E: sqlx::SqliteExecutor<'e>>(
    db: E,
    except: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM user WHERE role = 'admin' AND deleted_at IS NULL AND id <> ?",
    )
    .bind(except)
    .fetch_one(db)
    .await
}

/// Valida os campos comuns de criação e alteração.
fn check_profile(display_name: Option<&str>, email: Option<&str>, errors: &mut Vec<FieldError>) {
    let mut e = |f: &str, c: &str, m: &str| {
        errors.push(FieldError {
            field: f.into(),
            code: c.into(),
            message: m.into(),
            ..FieldError::default()
        });
    };
    if let Some(n) = display_name {
        if n.trim().is_empty() {
            e("display_name", "REQUIRED", "Informe o nome");
        } else if n.chars().count() > 64 {
            e("display_name", "TOO_LONG", "Até 64 caracteres");
        }
    }
    if let Some(m) = email {
        if !m.is_empty()
            && (m.len() > 254 || !m.contains('@') || m.starts_with('@') || m.ends_with('@'))
        {
            e("email", "INVALID_VALUE", "E-mail inválido");
        }
    }
}

/// `GET /users`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<serde_json::Value>> {
    p.require(Permission::UserManage)?;
    let rows: Vec<UserRow> =
        sqlx::query_as("SELECT * FROM user WHERE deleted_at IS NULL ORDER BY username")
            .fetch_all(&st.db)
            .await?;
    let now = st.now_iso();
    Ok(Json(
        json!({"items": rows.iter().map(|r| r.view(&now)).collect::<Vec<_>>()}),
    ))
}

/// Corpo de `POST /users`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateUser {
    username: String,
    display_name: String,
    #[serde(default)]
    email: Option<String>,
    role: Role,
}

/// `POST /users`: cria com senha temporária (exibida uma vez; troca no 1º acesso).
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreateUser>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::UserManage)?;
    let mut errors = Vec::new();
    if !valid_username(&b.username) {
        errors.push(FieldError {
            field: "username".into(),
            code: "INVALID_VALUE".into(),
            message:
                "Use de 3 a 32 caracteres: letras minúsculas, números, ponto, hífen ou sublinhado"
                    .into(),
            ..FieldError::default()
        });
    }
    if b.role == Role::Integration {
        errors.push(FieldError {
            field: "role".into(),
            code: "NOT_ALLOWED".into(),
            message: "O perfil integração é só para tokens de API".into(),
            ..FieldError::default()
        });
    }
    check_profile(Some(&b.display_name), b.email.as_deref(), &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }

    let temp = password::temporary();
    let hash = password::hash(&temp, st.cfg.argon2).map_err(|e| ApiError::internal(&e))?;
    let id = new_id();
    let now = st.now_iso();

    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let taken: Option<String> =
        sqlx::query_scalar("SELECT id FROM user WHERE username = ? AND deleted_at IS NULL")
            .bind(&b.username)
            .fetch_optional(&mut *tx)
            .await?;
    if taken.is_some() {
        return Err(ApiError::field(
            "username",
            "DUPLICATE",
            "Já existe um usuário com esse login",
        ));
    }
    sqlx::query(
        "INSERT INTO user (id, username, display_name, email, role, password_hash, must_change_password, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(&b.username)
    .bind(b.display_name.trim())
    .bind(b.email.as_deref().filter(|e| !e.is_empty()))
    .bind(b.role.as_str())
    .bind(&hash)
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
            action: "user.create",
            object_type: Some("user"),
            object_id: Some(&id),
            before: None,
            after: Some(row.audit_view()),
        },
    )
    .await?;
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        [etag(row.version)],
        Json(json!({"user": row.view(&now), "temporary_password": temp})),
    ))
}

/// `GET /users/{id}`.
pub async fn get(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::UserManage)?;
    let row = find(&st.db, &id).await?.ok_or_else(ApiError::not_found)?;
    Ok(([etag(row.version)], Json(row.view(&st.now_iso()))))
}

/// Corpo de `PATCH /users/{id}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchUser {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    role: Option<Role>,
}

/// `PATCH /users/{id}` (exige `If-Match`).
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchUser>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::UserManage)?;
    let expected = if_match(&headers)?;
    let mut errors = Vec::new();
    check_profile(b.display_name.as_deref(), b.email.as_deref(), &mut errors);
    if b.role == Some(Role::Integration) {
        errors.push(FieldError {
            field: "role".into(),
            code: "NOT_ALLOWED".into(),
            message: "O perfil integração é só para tokens de API".into(),
            ..FieldError::default()
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }

    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    if let Some(r) = b.role {
        if cur.role == "admin" && r != Role::Admin && admins_left(&mut *tx, &id).await? == 0 {
            return Err(ApiError::conflict(
                "LAST_ADMIN",
                "Não é possível tirar o perfil do último administrador",
            ));
        }
    }
    sqlx::query(
        "UPDATE user SET display_name = COALESCE(?, display_name), email = CASE WHEN ? THEN ? ELSE email END,
                         role = COALESCE(?, role), version = version + 1, updated_at = ?
         WHERE id = ?",
    )
    .bind(b.display_name.as_deref().map(str::trim))
    .bind(b.email.is_some())
    .bind(b.email.as_deref().filter(|e| !e.is_empty()))
    .bind(b.role.map(Role::as_str))
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    if b.role.is_some_and(|r| r.as_str() != cur.role) {
        // mudança de perfil vale na próxima requisição: derruba as sessões abertas
        sqlx::query("DELETE FROM session WHERE user_id = ?")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    let row = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "user.update",
            object_type: Some("user"),
            object_id: Some(&id),
            before: Some(cur.audit_view()),
            after: Some(row.audit_view()),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(([etag(row.version)], Json(row.view(&now))))
}

/// `DELETE /users/{id}` (exclusão lógica; exige `If-Match`).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::UserManage)?;
    let expected = if_match(&headers)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let cur = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    if cur.role == "admin" && admins_left(&mut *tx, &id).await? == 0 {
        return Err(ApiError::conflict(
            "LAST_ADMIN",
            "Não é possível excluir o último administrador",
        ));
    }
    sqlx::query(
        "UPDATE user SET deleted_at = ?, updated_at = ?, version = version + 1 WHERE id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM session WHERE user_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "user.delete",
            object_type: Some("user"),
            object_id: Some(&id),
            before: Some(cur.audit_view()),
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /users/{id}/actions/unlock`.
pub async fn unlock(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<UserView>> {
    p.require(Permission::UserManage)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    sqlx::query("UPDATE user SET locked_until = NULL, failed_logins = 0, first_failed_at = NULL, updated_at = ?, version = version + 1 WHERE id = ?")
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "user.unlock",
            object_type: Some("user"),
            object_id: Some(&id),
            before: None,
            after: None,
        },
    )
    .await?;
    let row = find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    tx.commit().await?;
    Ok(Json(row.view(&now)))
}

/// `POST /users/{id}/actions/reset-password`: senha temporária exibida uma vez.
pub async fn reset_password(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    p.require(Permission::UserManage)?;
    let temp = password::temporary();
    let hash = password::hash(&temp, st.cfg.argon2).map_err(|e| ApiError::internal(&e))?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    find(&mut *tx, &id).await?.ok_or_else(ApiError::not_found)?;
    sqlx::query("UPDATE user SET password_hash = ?, must_change_password = 1, locked_until = NULL, failed_logins = 0, updated_at = ?, version = version + 1 WHERE id = ?")
        .bind(&hash)
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM session WHERE user_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "user.reset_password",
            object_type: Some("user"),
            object_id: Some(&id),
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"temporary_password": temp})))
}
