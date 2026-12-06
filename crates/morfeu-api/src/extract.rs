//! Extratores que devolvem erros no formato Problem Details.

use axum::extract::FromRequest;

use crate::error::ApiError;

/// Corpo JSON; erros de leitura viram 400/415/422 no formato da API.
#[derive(Debug, FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct JsonBody<T>(pub T);
