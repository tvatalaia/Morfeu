//! Imagens de slate (US-10.4; `API_SPEC.md` §5.7, `SECURITY_AND_COMPLIANCE.md` §6.1).

use std::io::Cursor;

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::new_id;

/// Tamanho máximo do arquivo enviado.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
/// Maior resolução aceita.
pub const MAX_DIM: u32 = 7680;

fn too_large() -> ApiError {
    ApiError::payload_too_large("Arquivo acima de 10 MB").with("max_bytes", MAX_BYTES)
}

/// `GET /slates`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rows: Vec<(String, String, i64, i64, String)> = sqlx::query_as(
        "SELECT id, name, width, height, created_at FROM slate WHERE deleted_at IS NULL ORDER BY name",
    )
    .fetch_all(&st.db)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, w, h, at)| json!({"id": id, "name": name, "width": w, "height": h, "created_at": at}))
        .collect();
    Ok(Json(json!({"items": items})))
}

/// `POST /slates` (multipart: `name` e `file`). A imagem é decodificada e
/// regravada em PNG pelo servidor: metadados e conteúdo embutido não passam.
pub async fn upload(
    State(st): State<AppState>,
    p: Principal,
    mut form: Multipart,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    let mut name = None;
    let mut data: Option<Vec<u8>> = None;
    let multipart_err = |e: axum::extract::multipart::MultipartError| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            too_large()
        } else {
            ApiError::bad_request(e.body_text())
        }
    };
    while let Some(field) = form.next_field().await.map_err(multipart_err)? {
        match field.name() {
            Some("name") => {
                name = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad_request(e.body_text()))?,
                );
            }
            Some("file") => {
                let bytes = field.bytes().await.map_err(multipart_err)?;
                if bytes.len() > MAX_BYTES {
                    return Err(too_large());
                }
                data = Some(bytes.to_vec());
            }
            _ => {}
        }
    }
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && n.chars().count() <= 64)
        .ok_or_else(|| {
            ApiError::field("name", "REQUIRED", "Informe um nome de até 64 caracteres")
        })?;
    let data =
        data.ok_or_else(|| ApiError::field("file", "REQUIRED", "Envie o arquivo no campo file"))?;

    // tipo pelo conteúdo, não pela extensão
    let format = match data.get(..4) {
        Some([0x89, b'P', b'N', b'G']) => image::ImageFormat::Png,
        Some([0xFF, 0xD8, 0xFF, _]) => image::ImageFormat::Jpeg,
        _ => return Err(ApiError::unsupported_media("Use PNG ou JPEG")),
    };
    let img =
        tokio::task::spawn_blocking(move || image::load_from_memory_with_format(&data, format))
            .await
            .map_err(|e| ApiError::internal(&e))?
            .map_err(|_| ApiError::unsupported_media("Imagem corrompida ou ilegível"))?;
    if img.width() > MAX_DIM || img.height() > MAX_DIM {
        return Err(ApiError::field(
            "file",
            "TOO_LARGE",
            format!("Resolução máxima de {MAX_DIM} pixels por lado"),
        ));
    }
    let (w, h) = (img.width(), img.height());
    let png = tokio::task::spawn_blocking(move || {
        let mut out = Cursor::new(Vec::new());
        img.to_rgb8()
            .write_to(&mut out, image::ImageFormat::Png)
            .map(|()| out.into_inner())
    })
    .await
    .map_err(|e| ApiError::internal(&e))?
    .map_err(|e| ApiError::internal(&e))?;

    let id = new_id();
    let file = format!("{id}.png");
    let path = st.cfg.data_dir.join("slates").join(&file);
    tokio::fs::write(&path, &png)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let sha = hex::encode(Sha256::digest(&png));

    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query("INSERT INTO slate (id, name, file, sha256, width, height, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(&id).bind(&name).bind(&file).bind(&sha).bind(i64::from(w)).bind(i64::from(h)).bind(&p.id).bind(&now)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "slate.create",
            object_type: Some("slate"),
            object_id: Some(&id),
            before: None,
            after: Some(json!({"name": name, "width": w, "height": h, "sha256": sha})),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "name": name, "width": w, "height": h, "sha256": sha})),
    ))
}

/// `DELETE /slates/{id}` (recusado se algum canal usa).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    p.require(Permission::PresetWrite)?;
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    let file: Option<String> =
        sqlx::query_scalar("SELECT file FROM slate WHERE id = ? AND deleted_at IS NULL")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
    let file = file.ok_or_else(ApiError::not_found)?;
    let users: Vec<String> =
        sqlx::query_scalar("SELECT name FROM channel WHERE slate_id = ? AND deleted_at IS NULL")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await?;
    if !users.is_empty() {
        return Err(ApiError::conflict(
            "SLATE_IN_USE",
            format!("Slate em uso pelos canais: {}", users.join(", ")),
        ));
    }
    sqlx::query("UPDATE slate SET deleted_at = ? WHERE id = ?")
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "slate.delete",
            object_type: Some("slate"),
            object_id: Some(&id),
            before: None,
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    let _ = tokio::fs::remove_file(st.cfg.data_dir.join("slates").join(file)).await;
    Ok(StatusCode::NO_CONTENT)
}
