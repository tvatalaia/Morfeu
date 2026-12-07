//! Utilitários das rotas.

use axum::http::{header, HeaderMap, HeaderValue};
use base64::Engine;
use rand::RngCore;

use crate::error::ApiError;

/// Novo identificador (UUID v7, ordenável pelo tempo).
#[must_use]
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Texto aleatório seguro em base64url, com `bytes` bytes de entropia.
#[must_use]
pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

/// Bytes aleatórios seguros.
#[must_use]
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    buf
}

/// Cabeçalho `ETag` para uma versão.
#[must_use]
pub fn etag(version: i64) -> (header::HeaderName, HeaderValue) {
    (
        header::ETAG,
        HeaderValue::from_str(&format!("\"{version}\""))
            .unwrap_or(HeaderValue::from_static("\"0\"")),
    )
}

/// Lê o `If-Match` (aceita `"3"`, `3` e `W/"3"`).
///
/// # Errors
/// 428 quando ausente; 400 quando ilegível.
pub fn if_match(h: &HeaderMap) -> Result<i64, ApiError> {
    let v = h
        .get(header::IF_MATCH)
        .ok_or_else(ApiError::precondition_required)?;
    v.to_str()
        .ok()
        .map(|s| s.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::bad_request("If-Match inválido"))
}

/// Valida o nome de usuário: 3 a 32 caracteres `a-z 0-9 . _ -`.
#[must_use]
pub fn valid_username(u: &str) -> bool {
    (3..=32).contains(&u.len())
        && u.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}
