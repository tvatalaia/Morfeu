//! Autenticação de cada requisição: cookie de sessão (interface) ou token Bearer
//! (integrações), mais CSRF, troca de senha obrigatória e limite de requisições.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, Method};
use axum_extra::extract::CookieJar;
use sha2::{Digest, Sha256};

use crate::audit::Actor;
use crate::clock::{iso, parse_iso};
use crate::error::ApiError;
use crate::rbac::{permissions_of, Permission, Role};
use crate::state::AppState;

/// Nome do cookie de sessão.
pub const SESSION_COOKIE: &str = "morfeu_session";
/// Cabeçalho do token CSRF.
pub const CSRF_HEADER: &str = "x-morfeu-csrf";
/// Prefixo dos tokens de API.
pub const TOKEN_PREFIX: &str = "mf_";

/// Rotas liberadas enquanto a troca de senha é obrigatória.
const ALLOWED_WHILE_MUST_CHANGE: &[&str] = &[
    "/api/v1/auth/password",
    "/api/v1/auth/logout",
    "/api/v1/auth/me",
];

/// Tipo de credencial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// Cookie de sessão.
    Session,
    /// Token Bearer.
    Token,
}

/// Quem está chamando.
#[derive(Debug, Clone)]
pub struct Principal {
    /// Credencial usada.
    pub via: Via,
    /// Id do usuário ou do token.
    pub id: String,
    /// Nome de exibição.
    pub name: String,
    /// Perfil.
    pub role: Role,
    /// Permissões efetivas.
    pub permissions: BTreeSet<Permission>,
    /// Hash da sessão (cookie).
    pub session_id: Option<String>,
    /// IP de origem.
    pub ip: Option<String>,
}

impl Principal {
    /// Exige uma permissão.
    ///
    /// # Errors
    /// 403 quando falta a permissão.
    pub fn require(&self, p: Permission) -> Result<(), ApiError> {
        if self.permissions.contains(&p) {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }

    /// Ator para a auditoria.
    #[must_use]
    pub fn actor(&self) -> Actor {
        Actor {
            kind: match self.via {
                Via::Session => "user",
                Via::Token => "token",
            },
            id: Some(self.id.clone()),
            name: Some(self.name.clone()),
            ip: self.ip.clone(),
        }
    }
}

/// SHA-256 em hexadecimal.
#[must_use]
pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Comparação em tempo constante.
#[must_use]
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// IP do cliente: o nginx informa em `X-Real-IP`.
#[must_use]
pub fn client_ip(parts: &Parts) -> Option<String> {
    parts
        .headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn add(t: time::OffsetDateTime, d: Duration) -> time::OffsetDateTime {
    t + time::Duration::try_from(d).unwrap_or(time::Duration::MAX)
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, ApiError> {
        let now = st.clock.now();
        let ip = client_ip(parts);
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim);

        let is_read = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        let principal = if let Some(tok) = bearer {
            from_token(st, tok, &now, ip).await?
        } else {
            let jar = CookieJar::from_headers(&parts.headers);
            let cookie = jar
                .get(SESSION_COOKIE)
                .ok_or_else(ApiError::unauthenticated)?;
            let path = parts
                .extensions
                .get::<axum::extract::OriginalUri>()
                .map_or_else(|| parts.uri.path().to_string(), |u| u.path().to_string());
            let p = from_session(st, cookie.value(), now, ip, &path).await?;
            // CSRF em toda requisição que altera estado
            if !is_read {
                let sent = parts
                    .headers
                    .get(CSRF_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let expected: String =
                    sqlx::query_scalar("SELECT csrf_token FROM session WHERE id = ?")
                        .bind(p.session_id.as_deref())
                        .fetch_one(&st.db)
                        .await?;
                if !ct_eq(sent, &expected) {
                    return Err(ApiError::csrf());
                }
            }
            p
        };

        // Leitura do painel (sessão) não conta: o multiview pede uma miniatura por canal por
        // segundo, e uma sala de controle pode usar a mesma conta em várias telas. Escritas e
        // tudo que vem de token de integração contam.
        if bearer.is_some() || !is_read {
            st.limiter
                .hit(
                    &format!("p:{}", principal.id),
                    st.cfg.rate_limit_per_min,
                    now.unix_timestamp(),
                )
                .map_err(ApiError::rate_limited)?;
        }
        Ok(principal)
    }
}

async fn from_session(
    st: &AppState,
    raw: &str,
    now: time::OffsetDateTime,
    ip: Option<String>,
    path: &str,
) -> Result<Principal, ApiError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        user_id: String,
        display_name: String,
        role: String,
        must_change_password: i64,
        last_seen_at: String,
        expires_at: String,
    }
    let sid = sha256_hex(raw);
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.user_id, u.display_name, u.role, u.must_change_password, s.last_seen_at, s.expires_at
         FROM session s JOIN user u ON u.id = s.user_id
         WHERE s.id = ? AND u.deleted_at IS NULL",
    )
    .bind(&sid)
    .fetch_optional(&st.db)
    .await?;
    let r = row.ok_or_else(ApiError::unauthenticated)?;

    let expired = parse_iso(&r.expires_at).is_none_or(|e| now >= e)
        || parse_iso(&r.last_seen_at).is_none_or(|l| now >= add(l, st.cfg.session_idle));
    if expired {
        sqlx::query("DELETE FROM session WHERE id = ?")
            .bind(&sid)
            .execute(&st.db)
            .await?;
        return Err(ApiError::unauthenticated().detail("Sessão expirada; entre novamente"));
    }
    // renova o "visto por último" no máximo uma vez por minuto
    if parse_iso(&r.last_seen_at).is_some_and(|l| now >= add(l, Duration::from_secs(60))) {
        sqlx::query("UPDATE session SET last_seen_at = ? WHERE id = ?")
            .bind(iso(now))
            .bind(&sid)
            .execute(&st.db)
            .await?;
    }
    if r.must_change_password != 0 && !ALLOWED_WHILE_MUST_CHANGE.contains(&path) {
        return Err(ApiError::password_change_required());
    }
    let role =
        Role::parse(&r.role).ok_or_else(|| ApiError::internal(&"perfil inválido no banco"))?;
    Ok(Principal {
        via: Via::Session,
        id: r.user_id,
        name: r.display_name,
        role,
        permissions: permissions_of(role).into_iter().collect(),
        session_id: Some(sid),
        ip,
    })
}

async fn from_token(
    st: &AppState,
    tok: &str,
    now: &time::OffsetDateTime,
    ip: Option<String>,
) -> Result<Principal, ApiError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: String,
        name: String,
        secret_hash: String,
        role: String,
        permissions: String,
        expires_at: Option<String>,
        revoked_at: Option<String>,
    }
    let prefix = tok
        .strip_prefix(TOKEN_PREFIX)
        .and_then(|rest| rest.split_once('_'))
        .map(|(p, _)| p)
        .ok_or_else(ApiError::unauthenticated)?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, name, secret_hash, role, permissions, expires_at, revoked_at FROM api_token WHERE prefix = ?",
    )
    .bind(prefix)
    .fetch_optional(&st.db)
    .await?;
    let r = row.ok_or_else(ApiError::unauthenticated)?;
    if !ct_eq(&sha256_hex(tok), &r.secret_hash) || r.revoked_at.is_some() {
        return Err(ApiError::unauthenticated());
    }
    if r.expires_at
        .as_deref()
        .and_then(parse_iso)
        .is_some_and(|e| *now >= e)
    {
        return Err(ApiError::unauthenticated().detail("Token expirado"));
    }
    sqlx::query("UPDATE api_token SET last_used_at = ? WHERE id = ?")
        .bind(iso(*now))
        .bind(&r.id)
        .execute(&st.db)
        .await?;
    let role =
        Role::parse(&r.role).ok_or_else(|| ApiError::internal(&"perfil inválido no banco"))?;
    let permissions = if role == Role::Integration {
        serde_json::from_str::<Vec<Permission>>(&r.permissions)
            .unwrap_or_default()
            .into_iter()
            .collect()
    } else {
        permissions_of(role).into_iter().collect()
    };
    Ok(Principal {
        via: Via::Token,
        id: r.id,
        name: r.name,
        role,
        permissions,
        session_id: None,
        ip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparacao_em_tempo_constante() {
        assert!(ct_eq("abc", "abc"));
        assert!(!ct_eq("abc", "abd"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(ct_eq("", ""));
    }
}
