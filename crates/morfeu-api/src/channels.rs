//! Persistência de canais: banco, segredos no cofre, recursos exclusivos e a
//! configuração entregue ao worker (`DATABASE_SCHEMA.md` §3.3).

use std::collections::BTreeMap;
use std::path::PathBuf;

use morfeu_core::conflicts::{usages_of, Binding, ExistingChannel, Resource};
use morfeu_proto::config::{ChannelType, CONFIG_SCHEMA_VERSION};
use morfeu_proto::io::{BissSettings, ChannelSpec, Input, Output, OutputKind};
use morfeu_proto::secret::SecretField;
use morfeu_proto::worker::{WorkerConfig, WORKER_CONFIG_VERSION};
use sqlx::{Sqlite, SqliteConnection, Transaction};

use crate::error::ApiError;
use crate::util::new_id;
use crate::vault::{Sealed, Vault, KEY_VERSION};

/// Canal como está no banco.
#[derive(Debug, Clone)]
pub struct ChannelRecord {
    /// Id.
    pub id: String,
    /// Especificação (segredos só como `set`/`last4`).
    pub spec: ChannelSpec,
    /// `stopped` ou `running`.
    pub desired_state: String,
    /// Slate.
    pub slate_id: Option<String>,
    /// Versão (`ETag`).
    pub version: i64,
    /// Última alteração.
    pub updated_at: String,
    /// Quem alterou por último.
    pub updated_by: Option<String>,
    /// Criação.
    pub created_at: String,
    /// JSON da última especificação que entrou no ar com sucesso.
    pub applied: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    name: String,
    r#type: String,
    desired_state: String,
    protected: i64,
    autostart: i64,
    slate_id: Option<String>,
    input: String,
    config: String,
    applied: Option<String>,
    version: i64,
    updated_at: String,
    updated_by: Option<String>,
    created_at: String,
}

fn bad_json(e: &serde_json::Error) -> ApiError {
    ApiError::internal(&format!("JSON de canal inválido no banco: {e}"))
}

fn channel_type(s: &str) -> ChannelType {
    match s {
        "decoder" => ChannelType::Decoder,
        "transcoder" => ChannelType::Transcoder,
        _ => ChannelType::Encoder,
    }
}

/// Nome do tipo no banco.
#[must_use]
pub fn type_name(t: ChannelType) -> &'static str {
    match t {
        ChannelType::Encoder => "encoder",
        ChannelType::Decoder => "decoder",
        ChannelType::Transcoder => "transcoder",
    }
}

async fn record_from(conn: &mut SqliteConnection, r: Row) -> Result<ChannelRecord, ApiError> {
    let outs: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM channel_output WHERE channel_id = ? ORDER BY position",
    )
    .bind(&r.id)
    .fetch_all(&mut *conn)
    .await?;
    let outputs = outs
        .iter()
        .map(|b| serde_json::from_str::<Output>(b))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| bad_json(&e))?;
    let spec = ChannelSpec {
        name: r.name,
        channel_type: channel_type(&r.r#type),
        protected: r.protected != 0,
        autostart: r.autostart != 0,
        input: serde_json::from_str(&r.input).map_err(|e| bad_json(&e))?,
        config: serde_json::from_str(&r.config).map_err(|e| bad_json(&e))?,
        outputs,
    };
    Ok(ChannelRecord {
        id: r.id,
        spec,
        desired_state: r.desired_state,
        slate_id: r.slate_id,
        version: r.version,
        updated_at: r.updated_at,
        updated_by: r.updated_by,
        created_at: r.created_at,
        applied: r.applied,
    })
}

/// Carrega um canal ativo.
///
/// # Errors
/// Erro do banco ou JSON corrompido.
pub async fn load(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<ChannelRecord>, ApiError> {
    let row: Option<Row> =
        sqlx::query_as("SELECT * FROM channel WHERE id = ? AND deleted_at IS NULL")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    match row {
        Some(r) => Ok(Some(record_from(conn, r).await?)),
        None => Ok(None),
    }
}

/// Todos os canais ativos, em ordem de nome.
///
/// # Errors
/// Erro do banco ou JSON corrompido.
pub async fn load_all(conn: &mut SqliteConnection) -> Result<Vec<ChannelRecord>, ApiError> {
    let rows: Vec<Row> =
        sqlx::query_as("SELECT * FROM channel WHERE deleted_at IS NULL ORDER BY name")
            .fetch_all(&mut *conn)
            .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(record_from(conn, r).await?);
    }
    Ok(out)
}

/// Canais existentes no formato do verificador de conflitos.
#[must_use]
pub fn as_existing(all: &[ChannelRecord]) -> Vec<ExistingChannel> {
    all.iter()
        .map(|c| ExistingChannel {
            id: c.id.clone(),
            name: c.spec.name.clone(),
            usages: usages_of(&c.spec),
        })
        .collect()
}

/// Dá `id` às saídas novas.
pub fn assign_output_ids(spec: &mut ChannelSpec) {
    for o in &mut spec.outputs {
        if o.id.is_none() {
            o.id = Some(new_id());
        }
    }
}

/// Campos secretos de um canal, com o caminho estável usado no cofre:
/// `input.srt.passphrase`, `input.biss.key`, `output:<id>.srt.passphrase`...
#[must_use]
pub fn secret_fields(spec: &ChannelSpec) -> Vec<(String, &SecretField)> {
    fn biss<'a>(base: &str, b: &'a BissSettings, out: &mut Vec<(String, &'a SecretField)>) {
        out.push((format!("{base}.biss.key"), &b.key));
        if let Some(id) = &b.id {
            out.push((format!("{base}.biss.id"), id));
        }
    }
    let mut out = Vec::new();
    match &spec.input {
        Input::Srt { srt, biss: b, .. } => {
            out.push(("input.srt.passphrase".into(), &srt.passphrase));
            if let Some(b) = b {
                biss("input", b, &mut out);
            }
        }
        Input::Udp { biss: Some(b), .. } | Input::Rtp { biss: Some(b), .. } => {
            biss("input", b, &mut out);
        }
        _ => {}
    }
    for o in &spec.outputs {
        let base = format!("output:{}", o.id.as_deref().unwrap_or("?"));
        match &o.kind {
            OutputKind::Srt { srt, biss: b } => {
                out.push((format!("{base}.srt.passphrase"), &srt.passphrase));
                if let Some(b) = b {
                    biss(&base, b, &mut out);
                }
            }
            OutputKind::Udp { biss: Some(b), .. } | OutputKind::Rtp { biss: Some(b), .. } => {
                biss(&base, b, &mut out);
            }
            _ => {}
        }
    }
    out
}

fn claim_key(r: &Resource) -> String {
    match r {
        Resource::Sdi(id) => format!("sdi:{id}"),
        Resource::Net(Binding::Listen { addr, port }) => {
            format!(
                "listen:{}:{port}",
                addr.map_or_else(|| "*".to_string(), |a| a.to_string())
            )
        }
        Resource::Net(Binding::MulticastSend { group, port }) => format!("mcast:{group}:{port}"),
    }
}

/// Grava canal, saídas, recursos e segredos dentro da transação do chamador.
///
/// Segredos: valor novo → cifra e grava; só `set` → mantém o que existe; ausente → apaga.
///
/// # Errors
/// Erro do banco, do cofre ou violação de recurso exclusivo (409).
#[allow(clippy::too_many_arguments)]
pub async fn save(
    tx: &mut Transaction<'_, Sqlite>,
    vault: &Vault,
    id: &str,
    spec: &ChannelSpec,
    slate_id: Option<&str>,
    actor: &str,
    now: &str,
    create: bool,
) -> Result<(), ApiError> {
    let input = serde_json::to_string(&spec.input).map_err(|e| bad_json(&e))?;
    let config = serde_json::to_string(&spec.config).map_err(|e| bad_json(&e))?;
    if create {
        sqlx::query(
            "INSERT INTO channel (id, name, type, protected, autostart, slate_id, input, config,
                                  config_schema_version, created_by, updated_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(&spec.name)
        .bind(type_name(spec.channel_type))
        .bind(spec.protected)
        .bind(spec.autostart)
        .bind(slate_id)
        .bind(&input)
        .bind(&config)
        .bind(i64::from(CONFIG_SCHEMA_VERSION))
        .bind(actor)
        .bind(actor)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await
        .map_err(unique_violation)?;
    } else {
        sqlx::query(
            "UPDATE channel SET name = ?, protected = ?, autostart = ?, slate_id = ?, input = ?, config = ?,
                                version = version + 1, updated_by = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&spec.name)
        .bind(spec.protected)
        .bind(spec.autostart)
        .bind(slate_id)
        .bind(&input)
        .bind(&config)
        .bind(actor)
        .bind(now)
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(unique_violation)?;
    }

    sqlx::query("DELETE FROM channel_output WHERE channel_id = ?")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    for (i, o) in spec.outputs.iter().enumerate() {
        sqlx::query(
            "INSERT INTO channel_output (id, channel_id, position, body) VALUES (?, ?, ?, ?)",
        )
        .bind(o.id.as_deref().unwrap_or_default())
        .bind(id)
        .bind(i64::try_from(i).unwrap_or(0))
        .bind(serde_json::to_string(o).map_err(|e| bad_json(&e))?)
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query("DELETE FROM resource_claim WHERE channel_id = ?")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    for u in usages_of(spec) {
        sqlx::query("INSERT INTO resource_claim (channel_id, field, key) VALUES (?, ?, ?)")
            .bind(id)
            .bind(&u.field)
            .bind(claim_key(&u.resource))
            .execute(&mut **tx)
            .await
            .map_err(|e| match e {
                sqlx::Error::Database(d) if d.is_unique_violation() => ApiError::conflict(
                    "CONFLICT_BINDING",
                    format!("Recurso de {} já está em uso por outro canal", u.field),
                ),
                other => other.into(),
            })?;
    }

    sync_secrets(tx, vault, id, spec, now).await
}

/// Cifra os segredos novos, mantém os só `set` e apaga os que saíram.
async fn sync_secrets(
    tx: &mut Transaction<'_, Sqlite>,
    vault: &Vault,
    id: &str,
    spec: &ChannelSpec,
    now: &str,
) -> Result<(), ApiError> {
    let fields = secret_fields(spec);
    let keep: Vec<&str> = fields
        .iter()
        .filter(|(_, f)| f.is_set())
        .map(|(k, _)| k.as_str())
        .collect();
    let existing: Vec<String> = sqlx::query_scalar("SELECT field FROM secret WHERE channel_id = ?")
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
    for old in existing.iter().filter(|f| !keep.contains(&f.as_str())) {
        sqlx::query("DELETE FROM secret WHERE channel_id = ? AND field = ?")
            .bind(id)
            .bind(old)
            .execute(&mut **tx)
            .await?;
    }
    for (field, f) in fields {
        let Some(value) = f.value() else { continue };
        let sealed = vault
            .seal(value.expose(), &format!("{id}|{field}"))
            .map_err(|e| ApiError::internal(&e))?;
        sqlx::query(
            "INSERT INTO secret (id, channel_id, field, ciphertext, nonce, key_version, last4, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (channel_id, field) DO UPDATE SET
               ciphertext = excluded.ciphertext, nonce = excluded.nonce, key_version = excluded.key_version,
               last4 = excluded.last4, updated_at = excluded.updated_at",
        )
        .bind(new_id())
        .bind(id)
        .bind(&field)
        .bind(&sealed.ciphertext)
        .bind(&sealed.nonce)
        .bind(KEY_VERSION)
        .bind(value.last4())
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn unique_violation(e: sqlx::Error) -> ApiError {
    match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::field("name", "DUPLICATE", "Já existe um canal com esse nome")
        }
        other => other.into(),
    }
}

/// Mantém o segredo já salvo quando o cliente devolve só `{"set": true}`.
///
/// # Errors
/// Erro do banco.
pub async fn fill_stored_last4(
    conn: &mut SqliteConnection,
    id: &str,
    spec: &mut ChannelSpec,
) -> Result<(), ApiError> {
    let stored: Vec<(String, String)> =
        sqlx::query_as("SELECT field, last4 FROM secret WHERE channel_id = ?")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
    let map: BTreeMap<String, String> = stored.into_iter().collect();
    let missing: Vec<String> = secret_fields(spec)
        .into_iter()
        .filter(|(k, f)| f.is_set() && f.value().is_none() && !map.contains_key(k))
        .map(|(k, _)| k)
        .collect();
    if let Some(k) = missing.first() {
        return Err(ApiError::field(
            k,
            "REQUIRED",
            "Informe o valor: não há segredo salvo para este campo",
        ));
    }
    Ok(())
}

/// Monta a configuração do worker, com os segredos decifrados.
///
/// # Errors
/// Erro do banco ou do cofre.
pub async fn worker_config(
    conn: &mut SqliteConnection,
    vault: &Vault,
    rec: &ChannelRecord,
    run_dir: PathBuf,
    emulation: bool,
    slate_image: Option<PathBuf>,
) -> Result<WorkerConfig, ApiError> {
    let rows: Vec<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT field, ciphertext, nonce FROM secret WHERE channel_id = ?")
            .bind(&rec.id)
            .fetch_all(&mut *conn)
            .await?;
    let mut secrets = BTreeMap::new();
    for (field, ciphertext, nonce) in rows {
        let plain = vault
            .open(
                &Sealed { ciphertext, nonce },
                &format!("{}|{field}", rec.id),
            )
            .map_err(|e| ApiError::internal(&e))?;
        secrets.insert(field, plain);
    }
    Ok(WorkerConfig {
        v: WORKER_CONFIG_VERSION,
        channel_id: rec.id.clone(),
        emulation,
        spec: rec.spec.clone(),
        secrets,
        slate_image,
        run_dir,
        hls_dir: None,
        sdi_persistent: BTreeMap::new(),
        auto_captions: None,
    })
}
