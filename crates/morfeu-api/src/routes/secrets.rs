//! Revelação de segredos (T11.5, US-8.1): só Admin e Engenharia veem uma chave BISS ou
//! uma passphrase SRT em claro, e cada revelação fica na auditoria (quem, qual campo,
//! de qual canal; nunca o valor). Fora daqui, os segredos aparecem só como
//! `{"set": true, "last4": "…"}`.

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::channels::find;
use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::vault::Sealed;

/// `POST /channels/{id}/secrets/{field}/actions/reveal`.
pub async fn reveal(
    State(st): State<AppState>,
    p: Principal,
    Path((id, field)): Path<(String, String)>,
) -> ApiResult<Response> {
    p.require(Permission::SecretReveal)?;
    let rec = find(&st, &id).await?;
    let row: Option<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT ciphertext, nonce FROM secret WHERE channel_id = ? AND field = ?")
            .bind(&id)
            .bind(&field)
            .fetch_optional(&st.db)
            .await?;
    let (ciphertext, nonce) = row.ok_or_else(ApiError::not_found)?;
    let value = st
        .vault
        .open(&Sealed { ciphertext, nonce }, &format!("{id}|{field}"))
        .map_err(|e| ApiError::internal(&e))?;
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "secret.reveal",
                object_type: Some("channel"),
                object_id: Some(&id),
                before: None,
                after: Some(json!({"channel": rec.spec.name, "field": field})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    // a resposta não pode ficar em cache em lugar nenhum
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"field": field, "value": value})),
    )
        .into_response())
}
