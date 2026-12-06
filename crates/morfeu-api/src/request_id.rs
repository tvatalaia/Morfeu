//! Identificador por requisição (`X-Request-Id`), log de acesso e inclusão do
//! `request_id` no corpo dos erros Problem Details.

use std::time::Instant;

use axum::body::{to_bytes, Body};
use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

use crate::error::PROBLEM_JSON;

/// Cabeçalho do identificador.
pub const REQUEST_ID: &str = "x-request-id";

/// Identificador guardado nas extensões da requisição.
#[derive(Debug, Clone)]
pub struct RequestId(pub String);

/// Middleware: gera o id, registra o acesso e injeta o id nos erros.
pub async fn layer(mut req: Request, next: Next) -> Response {
    let id = uuid::Uuid::now_v7().to_string();
    req.extensions_mut().insert(RequestId(id.clone()));
    let (method, path) = (req.method().clone(), req.uri().path().to_string());
    let start = Instant::now();

    let mut res = next.run(req).await;

    let status = res.status();
    tracing::info!(request_id = %id, %method, %path, status = status.as_u16(),
        ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX), "requisição");

    let is_problem = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes() == PROBLEM_JSON.as_bytes());
    if is_problem {
        let (mut parts, body) = res.into_parts();
        let bytes = to_bytes(body, 64 * 1024).await.unwrap_or_default();
        let new_body = match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(serde_json::Value::Object(mut m)) => {
                m.insert("request_id".into(), serde_json::Value::String(id.clone()));
                serde_json::to_vec(&m).unwrap_or_else(|_| bytes.to_vec())
            }
            _ => bytes.to_vec(),
        };
        parts.headers.remove(header::CONTENT_LENGTH);
        res = Response::from_parts(parts, Body::from(new_body));
    }
    if let Ok(v) = HeaderValue::from_str(&id) {
        res.headers_mut().insert(REQUEST_ID, v);
    }
    res
}
