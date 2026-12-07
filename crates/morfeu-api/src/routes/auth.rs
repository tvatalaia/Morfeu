//! Login, logout, sessão e troca de senha (US-11.1, `API_SPEC.md` §5.1).

use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use axum_extra::extract::cookie::{Cookie, SameSite};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use serde_json::json;

use crate::audit::{self, Actor, Entry};
use crate::clock::iso;
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::password;
use crate::principal::{sha256_hex, Principal, SESSION_COOKIE};
use crate::rbac::permissions_of;
use crate::routes::users::{self, UserRow};
use crate::state::AppState;
use crate::util::random_token;

fn plus(t: time::OffsetDateTime, d: Duration) -> time::OffsetDateTime {
    t + time::Duration::try_from(d).unwrap_or(time::Duration::MAX)
}

fn header_ip(h: &HeaderMap) -> Option<String> {
    h.get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// Corpo do login.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginIn {
    username: String,
    password: String,
}

/// `POST /auth/login`.
#[allow(clippy::too_many_lines)]
pub async fn login(
    State(st): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    JsonBody(b): JsonBody<LoginIn>,
) -> ApiResult<impl IntoResponse> {
    let ip = header_ip(&headers);
    let now_t = st.clock.now();
    st.limiter
        .hit(
            &format!("login:{}", ip.as_deref().unwrap_or("?")),
            st.cfg.login_per_ip_per_min,
            now_t.unix_timestamp(),
        )
        .map_err(ApiError::rate_limited)?;
    let now = iso(now_t);

    let user: Option<UserRow> =
        sqlx::query_as("SELECT * FROM user WHERE username = ? AND deleted_at IS NULL")
            .bind(&b.username)
            .fetch_optional(&st.db)
            .await?;
    let Some(u) = user else {
        password::burn_time(&b.password, st.cfg.argon2);
        record_anonymous(&st, &now, "auth.login_failed", &b.username, ip).await?;
        return Err(ApiError::invalid_credentials());
    };

    if let Some(until) = u
        .locked_until
        .as_deref()
        .filter(|until| *until > now.as_str())
    {
        record_anonymous(&st, &now, "auth.login_blocked", &b.username, ip).await?;
        return Err(ApiError::locked(until));
    }

    if !password::verify(&b.password, &u.password_hash, st.cfg.argon2) {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        let window_start =
            iso(now_t
                - time::Duration::try_from(st.cfg.lockout_window).unwrap_or(time::Duration::ZERO));
        let in_window = u
            .first_failed_at
            .as_deref()
            .is_some_and(|f| f > window_start.as_str());
        let failures = if in_window { u.failed_logins + 1 } else { 1 };
        let first = if in_window {
            u.first_failed_at.clone()
        } else {
            Some(now.clone())
        };
        let lock = failures >= i64::from(st.cfg.lockout_failures);
        let locked_until = lock.then(|| iso(plus(now_t, st.cfg.lockout_duration)));
        sqlx::query(
            "UPDATE user SET failed_logins = ?, first_failed_at = ?, locked_until = ? WHERE id = ?",
        )
        .bind(if lock { 0 } else { failures })
        .bind(if lock { None } else { first })
        .bind(&locked_until)
        .bind(&u.id)
        .execute(&mut *tx)
        .await?;
        let actor = Actor::anonymous(Some(b.username.clone()), ip);
        audit::record(
            &mut tx,
            &now,
            &actor,
            Entry {
                action: if lock {
                    "auth.account_locked"
                } else {
                    "auth.login_failed"
                },
                object_type: Some("user"),
                object_id: Some(&u.id),
                before: None,
                after: Some(json!({"failures": failures})),
            },
        )
        .await?;
        tx.commit().await?;
        return Err(match locked_until {
            Some(until) => ApiError::locked(&until),
            None => ApiError::invalid_credentials(),
        });
    }

    // sucesso
    let token = random_token(32);
    let sid = sha256_hex(&token);
    let csrf = random_token(24);
    let expires = iso(plus(now_t, st.cfg.session_max));
    let user_agent = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(256).collect::<String>());
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query("UPDATE user SET failed_logins = 0, first_failed_at = NULL, locked_until = NULL, last_login_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&u.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO session (id, user_id, csrf_token, created_at, last_seen_at, expires_at, ip, user_agent)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&sid)
        .bind(&u.id)
        .bind(&csrf)
        .bind(&now)
        .bind(&now)
        .bind(&expires)
        .bind(&ip)
        .bind(&user_agent)
        .execute(&mut *tx)
        .await?;
        let actor = Actor {
            kind: "user",
            id: Some(u.id.clone()),
            name: Some(u.display_name.clone()),
            ip,
        };
        audit::record(
            &mut tx,
            &now,
            &actor,
            Entry {
                action: "auth.login",
                object_type: Some("session"),
                object_id: None,
                before: None,
                after: None,
            },
        )
        .await?;
        tx.commit().await?;
    }

    let cookie = Cookie::build((SESSION_COOKIE, token))
        .http_only(true)
        .secure(st.cfg.cookie_secure)
        .same_site(SameSite::Strict)
        .path("/")
        .max_age(time::Duration::try_from(st.cfg.session_max).unwrap_or(time::Duration::days(7)))
        .build();
    let fresh = users::find(&st.db, &u.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok((
        jar.add(cookie),
        Json(json!({
            "user": fresh.view(&now),
            "csrf_token": csrf,
            "permissions": permissions_of(crate::rbac::Role::parse(&fresh.role).unwrap_or(crate::rbac::Role::Viewer)),
        })),
    ))
}

async fn record_anonymous(
    st: &AppState,
    now: &str,
    action: &str,
    username: &str,
    ip: Option<String>,
) -> Result<(), sqlx::Error> {
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let actor = Actor::anonymous(Some(username.chars().take(64).collect()), ip);
    audit::record(
        &mut tx,
        now,
        &actor,
        Entry {
            action,
            object_type: None,
            object_id: None,
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await
}

/// `POST /auth/logout`.
pub async fn logout(
    State(st): State<AppState>,
    p: Principal,
    jar: CookieJar,
) -> ApiResult<impl IntoResponse> {
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    if let Some(sid) = &p.session_id {
        sqlx::query("DELETE FROM session WHERE id = ?")
            .bind(sid)
            .execute(&mut *tx)
            .await?;
    }
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "auth.logout",
            object_type: None,
            object_id: None,
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok((
        jar.remove(Cookie::build(SESSION_COOKIE).path("/")),
        StatusCode::NO_CONTENT,
    ))
}

/// `GET /auth/me`.
pub async fn me(State(st): State<AppState>, p: Principal) -> ApiResult<Json<serde_json::Value>> {
    let perms: Vec<_> = p.permissions.iter().collect();
    match p.via {
        crate::principal::Via::Session => {
            let u = users::find(&st.db, &p.id)
                .await?
                .ok_or_else(ApiError::unauthenticated)?;
            // o painel recarregado recupera o token CSRF da sessão (o cookie é HttpOnly)
            let csrf: Option<String> =
                sqlx::query_scalar("SELECT csrf_token FROM session WHERE id = ?")
                    .bind(p.session_id.as_deref())
                    .fetch_optional(&st.db)
                    .await?;
            Ok(Json(
                json!({"kind": "user", "user": u.view(&st.now_iso()), "permissions": perms,
                       "csrf_token": csrf}),
            ))
        }
        crate::principal::Via::Token => Ok(Json(
            json!({"kind": "token", "token": {"id": p.id, "name": p.name, "role": p.role}, "permissions": perms}),
        )),
    }
}

/// Corpo da troca de senha.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordIn {
    current_password: String,
    new_password: String,
}

/// `POST /auth/password`: troca a própria senha e encerra as outras sessões.
pub async fn change_password(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<PasswordIn>,
) -> ApiResult<StatusCode> {
    let u = users::find(&st.db, &p.id)
        .await?
        .ok_or_else(ApiError::forbidden)?;
    if !password::verify(&b.current_password, &u.password_hash, st.cfg.argon2) {
        return Err(ApiError::field(
            "current_password",
            "INVALID_VALUE",
            "Senha atual incorreta",
        ));
    }
    let mut errors = password::check_policy(&b.new_password, &u.username, "new_password");
    if b.new_password == b.current_password {
        errors.push(crate::error::FieldError {
            field: "new_password".into(),
            code: "SAME_AS_CURRENT".into(),
            message: "A nova senha precisa ser diferente da atual".into(),
            ..crate::error::FieldError::default()
        });
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }
    let hash =
        password::hash(&b.new_password, st.cfg.argon2).map_err(|e| ApiError::internal(&e))?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE user SET password_hash = ?, must_change_password = 0, updated_at = ?, version = version + 1 WHERE id = ?")
        .bind(&hash)
        .bind(&now)
        .bind(&u.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM session WHERE user_id = ? AND id <> ?")
        .bind(&u.id)
        .bind(p.session_id.as_deref().unwrap_or(""))
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "auth.password_changed",
            object_type: Some("user"),
            object_id: Some(&u.id),
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
