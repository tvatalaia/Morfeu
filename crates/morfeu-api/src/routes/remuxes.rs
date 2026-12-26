//! Re-mux de BTS para retransmissora (ADR-009, `docs/02-arquitetura/REMUX_BTS.md`).
//!
//! H1: recebe o BTS do mux da emissora por UDP e entrega o mesmo BTS com a NIT do novo canal
//! (canal físico, código de área, canal virtual, nome do TS e da rede), sem mexer em camadas,
//! contador nem posição dos pacotes. O processo é o `morfeu-worker remux`, filho da API.
//!
//! H2 (`layout`): além da NIT, monta a transmissão nova (modo, guarda, camadas com modulação,
//! FEC, entrelaçamento e de qual camada da entrada vem o conteúdo), com IIP, PCR e relógio
//! próprios.
//!
//! H3 (`output_srt`, `edge_status_url`): a saída vai por SRT até o Morfeu Edge da
//! retransmissora; a senha AES fica no cofre (como as dos canais) e a vigia
//! (`remux_monitor`) consulta o Edge e cuida dos alarmes `REMUX_*`.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use morfeu_proto::io::{SrtMode, SrtSettings, UdpSettings};
use morfeu_proto::remux::{Layout, NitPatch, RemuxConfig, REMUX_CONFIG_VERSION};
use morfeu_proto::secret::SecretField;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match, new_id};

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    name: String,
    input: String,
    output: String,
    output_rtp: i64,
    patch: String,
    layout: Option<String>,
    output_srt: Option<String>,
    srt_secret_ciphertext: Option<Vec<u8>>,
    srt_secret_nonce: Option<Vec<u8>>,
    srt_secret_last4: Option<String>,
    edge_status_url: Option<String>,
    desired_state: String,
    version: i64,
    created_at: String,
    updated_at: String,
}

impl Row {
    fn input(&self) -> UdpSettings {
        serde_json::from_str(&self.input).unwrap_or_else(|_| empty_udp())
    }
    fn output(&self) -> UdpSettings {
        serde_json::from_str(&self.output).unwrap_or_else(|_| empty_udp())
    }
    fn patch(&self) -> NitPatch {
        serde_json::from_str(&self.patch).unwrap_or_default()
    }
    fn layout(&self) -> Option<Layout> {
        self.layout
            .as_deref()
            .and_then(|l| serde_json::from_str(l).ok())
    }
    /// Saída SRT com a senha mascarada (só "existe" e os 4 últimos caracteres).
    fn output_srt(&self) -> Option<SrtSettings> {
        let mut s: SrtSettings = serde_json::from_str(self.output_srt.as_deref()?).ok()?;
        s.passphrase = self
            .srt_secret_last4
            .as_deref()
            .map(SecretField::stored)
            .unwrap_or_default();
        Some(s)
    }
}

fn srt_aad(id: &str) -> String {
    format!("remux|{id}|srt")
}

/// Senha do SRT decifrada (só para o arquivo do processo).
fn srt_secret(st: &AppState, r: &Row) -> SecretField {
    match (&r.srt_secret_ciphertext, &r.srt_secret_nonce) {
        (Some(c), Some(n)) => st
            .vault
            .open(
                &crate::vault::Sealed {
                    ciphertext: c.clone(),
                    nonce: n.clone(),
                },
                &srt_aad(&r.id),
            )
            .map(SecretField::with_value)
            .unwrap_or_default(),
        _ => SecretField::default(),
    }
}

fn empty_udp() -> UdpSettings {
    UdpSettings {
        address: String::new(),
        port: 0,
        interface: None,
        ttl: 16,
    }
}

async fn load(st: &AppState, id: &str) -> Result<Option<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, input, output, output_rtp, patch, layout, output_srt, srt_secret_ciphertext, srt_secret_nonce, srt_secret_last4, edge_status_url, desired_state, version, created_at, updated_at
         FROM remux WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&st.db)
    .await
}

fn view(st: &AppState, r: &Row) -> Value {
    let patch = r.patch();
    let layout = r.layout();
    let capacity: Option<Vec<f64>> = layout.as_ref().map(|l| {
        l.layers
            .iter()
            .map(|x| {
                (morfeu_core::isdb_frame::layer_mbps(l.mode, l.guard, x) * 100.0).round() / 100.0
            })
            .collect()
    });
    json!({
        "id": r.id, "name": r.name, "input": r.input(), "output": r.output(),
        "output_rtp": r.output_rtp != 0, "patch": patch,
        "layout": layout, "capacity_mbps": capacity,
        "output_srt": r.output_srt(), "edge_status_url": r.edge_status_url,
        "edge": st.edges.view(&r.id),
        "frequency_hz": patch.channel.and_then(morfeu_core::bts::channel_frequency_hz),
        "desired_state": r.desired_state, "version": r.version,
        "created_at": r.created_at, "updated_at": r.updated_at,
        "status": st.remuxes.status(&r.id),
    })
}

fn process_config(st: &AppState, r: &Row) -> RemuxConfig {
    RemuxConfig {
        version: REMUX_CONFIG_VERSION,
        remux_id: r.id.clone(),
        input: r.input(),
        output: r.output(),
        output_rtp: r.output_rtp != 0,
        patch: r.patch(),
        layout: r.layout(),
        output_srt: r.output_srt().map(|mut s| {
            s.passphrase = SecretField::default();
            s
        }),
        srt_passphrase: srt_secret(st, r),
    }
}

fn check_udp(field: &str, u: &UdpSettings) -> Result<(), ApiError> {
    if u.address.parse::<std::net::Ipv4Addr>().is_err() || u.port == 0 {
        return Err(ApiError::field(
            field,
            "INVALID_VALUE",
            "Informe o IP (IPv4, unicast ou multicast) e a porta",
        ));
    }
    Ok(())
}

fn check_all(
    name: &str,
    input: &UdpSettings,
    output: &UdpSettings,
    patch: &NitPatch,
    layout: Option<&Layout>,
    srt: Option<&SrtSettings>,
) -> Result<(), ApiError> {
    if name.trim().is_empty() || name.chars().count() > 64 {
        return Err(ApiError::field(
            "name",
            "INVALID_VALUE",
            "Use de 1 a 64 caracteres",
        ));
    }
    check_udp("input", input)?;
    if let Some(s) = srt {
        check_srt(s)?;
    } else {
        check_udp("output", output)?;
    }
    if srt.is_none() && input.address == output.address && input.port == output.port {
        return Err(ApiError::field(
            "output",
            "INVALID_VALUE",
            "A saída não pode ser o mesmo endereço e porta da entrada",
        ));
    }
    morfeu_core::bts::check_patch(patch)
        .map_err(|(f, m)| ApiError::field(&format!("patch.{f}"), "INVALID_VALUE", m))?;
    if let Some(l) = layout {
        morfeu_core::isdb_frame::check_layout(l)
            .map_err(|(f, m)| ApiError::field(&f, "INVALID_VALUE", m))?;
    }
    Ok(())
}

/// Saída SRT: chamada (caller) ou escuta (listener), latência e senha como o `libsrt` aceita.
fn check_srt(s: &SrtSettings) -> Result<(), ApiError> {
    let bad = |f: &str, m: &str| {
        Err(ApiError::field(
            &format!("output_srt.{f}"),
            "INVALID_VALUE",
            m,
        ))
    };
    if s.mode == SrtMode::Rendezvous {
        return bad("mode", "Use chamada (caller) ou escuta (listener)");
    }
    if s.mode == SrtMode::Caller && s.address.trim().is_empty() {
        return bad("address", "Informe o IP ou o nome da retransmissora");
    }
    if s.port == 0 {
        return bad("port", "Informe a porta");
    }
    if !(20..=8000).contains(&s.latency_ms) {
        return bad("latency_ms", "De 20 a 8000 ms");
    }
    if ![16, 24, 32].contains(&s.key_length) {
        return bad("key_length", "Chave de 16, 24 ou 32 bytes");
    }
    if let Some(p) = s.passphrase.value() {
        let n = p.expose().chars().count();
        if !(10..=79).contains(&n) {
            return bad("passphrase", "A senha do SRT tem de 10 a 79 caracteres");
        }
    }
    Ok(())
}

/// Endereço do `GET /status` do Morfeu Edge.
fn check_edge_url(u: Option<&str>) -> Result<(), ApiError> {
    let Some(u) = u.filter(|u| !u.trim().is_empty()) else {
        return Ok(());
    };
    let ok = reqwest::Url::parse(u.trim())
        .is_ok_and(|x| matches!(x.scheme(), "http" | "https") && x.host_str().is_some());
    if ok {
        Ok(())
    } else {
        Err(ApiError::field(
            "edge_status_url",
            "INVALID_VALUE",
            "Use o endereço do status do Edge, ex.: http://10.20.0.5:8090/status",
        ))
    }
}

/// Senha do SRT para gravar: nova (cifrada), a mesma de antes ou nenhuma.
enum SrtSecret {
    New(crate::vault::Sealed, String),
    Keep,
    Clear,
}

fn srt_secret_change(
    st: &AppState,
    id: &str,
    srt: Option<&SrtSettings>,
) -> Result<SrtSecret, ApiError> {
    let Some(s) = srt else {
        return Ok(SrtSecret::Clear);
    };
    if let Some(v) = s.passphrase.value() {
        let sealed = st
            .vault
            .seal(v.expose(), &srt_aad(id))
            .map_err(|e| ApiError::internal(&e))?;
        return Ok(SrtSecret::New(sealed, v.last4()));
    }
    Ok(if s.passphrase.is_set() {
        SrtSecret::Keep
    } else {
        SrtSecret::Clear
    })
}

/// Grava a mudança de senha do SRT (dentro da transação).
async fn apply_srt_secret(
    conn: &mut sqlx::SqliteConnection,
    id: &str,
    change: SrtSecret,
) -> Result<(), sqlx::Error> {
    match change {
        SrtSecret::Keep => {}
        SrtSecret::Clear => {
            sqlx::query(
                "UPDATE remux SET srt_secret_ciphertext = NULL, srt_secret_nonce = NULL, srt_secret_last4 = NULL WHERE id = ?",
            )
            .bind(id)
            .execute(&mut *conn)
            .await?;
        }
        SrtSecret::New(s, last4) => {
            sqlx::query(
                "UPDATE remux SET srt_secret_ciphertext = ?, srt_secret_nonce = ?, srt_secret_last4 = ? WHERE id = ?",
            )
            .bind(s.ciphertext)
            .bind(s.nonce)
            .bind(last4)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// A senha nunca vai para a coluna nem para a auditoria.
fn srt_json(srt: Option<&SrtSettings>) -> Option<String> {
    srt.map(|s| {
        let mut s = s.clone();
        s.passphrase = SecretField::default();
        serde_json::to_string(&s).unwrap_or_default()
    })
}

/// Com o re-mux no ar, recusa a transmissão nova se o que chega numa camada de origem não cabe
/// na camada de destino (o excesso seria descartado no ar).
fn check_fits(st: &AppState, id: &str, layout: &Layout) -> Result<(), ApiError> {
    let Some(stats) = st.remuxes.status(id).stats else {
        return Ok(());
    };
    for (i, x) in layout.layers.iter().enumerate() {
        let Some(src) = x.source.as_deref() else {
            continue;
        };
        let Some(rate) = stats
            .input_layers
            .iter()
            .find(|u| u.layer == src)
            .map(|u| u.in_mbps)
        else {
            continue;
        };
        let cap = morfeu_core::isdb_frame::layer_mbps(layout.mode, layout.guard, x);
        if rate > cap {
            return Err(ApiError::field(
                &format!("layout.layers[{i}]"),
                "DOES_NOT_FIT",
                format!(
                    "A camada {src} chega com {rate:.2} Mbit/s e a camada {} nova leva {cap:.2} Mbit/s: o excesso seria descartado",
                    morfeu_core::isdb_frame::layer_name(i)
                ),
            )
            .with("in_mbps", rate)
            .with("capacity_mbps", (cap * 100.0).round() / 100.0));
        }
    }
    Ok(())
}

/// Corpo de criação.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRemux {
    name: String,
    input: UdpSettings,
    #[serde(default = "empty_udp")]
    output: UdpSettings,
    #[serde(default)]
    output_rtp: bool,
    #[serde(default)]
    patch: NitPatch,
    #[serde(default)]
    layout: Option<Layout>,
    #[serde(default)]
    output_srt: Option<SrtSettings>,
    #[serde(default)]
    edge_status_url: Option<String>,
}

/// Distingue "não mandou" (`None`) de "mandou null" (`Some(None)`, volta ao H1).
#[allow(clippy::option_option)] // os três casos do JSON: ausente, null e valor
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Corpo de alteração (exige `If-Match`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchRemux {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<UdpSettings>,
    #[serde(default)]
    output: Option<UdpSettings>,
    #[serde(default)]
    output_rtp: Option<bool>,
    #[serde(default)]
    patch: Option<NitPatch>,
    #[serde(default, deserialize_with = "present")]
    #[allow(clippy::option_option)] // ausente = mantém; null = volta a só trocar a NIT
    layout: Option<Option<Layout>>,
    #[serde(default, deserialize_with = "present")]
    #[allow(clippy::option_option)] // ausente = mantém; null = volta à saída UDP
    output_srt: Option<Option<SrtSettings>>,
    #[serde(default, deserialize_with = "present")]
    #[allow(clippy::option_option)] // ausente = mantém; null = sem consulta ao Edge
    edge_status_url: Option<Option<String>>,
}

fn unique(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.message().contains("UNIQUE") => {
            ApiError::field("name", "DUPLICATE", "Já existe um re-mux com esse nome")
        }
        _ => e.into(),
    }
}

/// `GET /remuxes`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, input, output, output_rtp, patch, layout, output_srt, srt_secret_ciphertext, srt_secret_nonce, srt_secret_last4, edge_status_url, desired_state, version, created_at, updated_at
         FROM remux WHERE deleted_at IS NULL ORDER BY name",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(
        json!({"items": rows.iter().map(|r| view(&st, r)).collect::<Vec<_>>()}),
    ))
}

/// `GET /remuxes/{id}`.
pub async fn get(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::ChannelRead)?;
    let r = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    Ok(([etag(r.version)], Json(view(&st, &r))))
}

/// `POST /remuxes`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreateRemux>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    check_all(
        &b.name,
        &b.input,
        &b.output,
        &b.patch,
        b.layout.as_ref(),
        b.output_srt.as_ref(),
    )?;
    check_edge_url(b.edge_status_url.as_deref())?;
    let id = new_id();
    let secret = srt_secret_change(&st, &id, b.output_srt.as_ref())?;
    if matches!(secret, SrtSecret::Keep) {
        return Err(ApiError::field(
            "output_srt.passphrase",
            "REQUIRED",
            "Informe a senha: não há senha salva para este re-mux",
        ));
    }
    let edge_url = b
        .edge_status_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query(
            "INSERT INTO remux (id, name, input, output, output_rtp, patch, layout, output_srt, edge_status_url, created_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(b.name.trim())
        .bind(serde_json::to_string(&b.input).unwrap_or_default())
        .bind(serde_json::to_string(&b.output).unwrap_or_default())
        .bind(i64::from(b.output_rtp))
        .bind(serde_json::to_string(&b.patch).unwrap_or_default())
        .bind(b.layout.as_ref().and_then(|l| serde_json::to_string(l).ok()))
        .bind(srt_json(b.output_srt.as_ref()))
        .bind(&edge_url)
        .bind((p.via == crate::principal::Via::Session).then(|| p.id.clone()))
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(unique)?;
        apply_srt_secret(&mut tx, &id, secret).await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "remux.create",
                object_type: Some("remux"),
                object_id: Some(&id),
                before: None,
                after: Some(
                    json!({"name": b.name.trim(), "input": b.input, "output": b.output,
                                   "output_rtp": b.output_rtp, "patch": b.patch, "layout": b.layout,
                                   "output_srt": b.output_srt, "edge_status_url": edge_url}),
                ),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let r = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    Ok((StatusCode::CREATED, [etag(r.version)], Json(view(&st, &r))))
}

/// `PATCH /remuxes/{id}` (exige `If-Match`); no ar, o processo reinicia com a configuração nova.
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchRemux>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let cur = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    let name = b.name.clone().unwrap_or_else(|| cur.name.clone());
    let input = b.input.clone().unwrap_or_else(|| cur.input());
    let output = b.output.clone().unwrap_or_else(|| cur.output());
    let patch = b.patch.clone().unwrap_or_else(|| cur.patch());
    let rtp = b.output_rtp.unwrap_or(cur.output_rtp != 0);
    let layout = b.layout.clone().unwrap_or_else(|| cur.layout());
    let srt = b.output_srt.clone().unwrap_or_else(|| cur.output_srt());
    let edge_url = b
        .edge_status_url
        .clone()
        .unwrap_or_else(|| cur.edge_status_url.clone())
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    check_all(
        &name,
        &input,
        &output,
        &patch,
        layout.as_ref(),
        srt.as_ref(),
    )?;
    check_edge_url(edge_url.as_deref())?;
    let secret = srt_secret_change(&st, &id, srt.as_ref())?;
    if matches!(secret, SrtSecret::Keep) && cur.srt_secret_last4.is_none() {
        return Err(ApiError::field(
            "output_srt.passphrase",
            "REQUIRED",
            "Informe a senha: não há senha salva para este re-mux",
        ));
    }
    if let (Some(l), true) = (&layout, cur.desired_state == "running") {
        check_fits(&st, &id, l)?;
    }
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query(
            "UPDATE remux SET name = ?, input = ?, output = ?, output_rtp = ?, patch = ?, layout = ?,
                 output_srt = ?, edge_status_url = ?, version = version + 1, updated_at = ? WHERE id = ?",
        )
        .bind(name.trim())
        .bind(serde_json::to_string(&input).unwrap_or_default())
        .bind(serde_json::to_string(&output).unwrap_or_default())
        .bind(i64::from(rtp))
        .bind(serde_json::to_string(&patch).unwrap_or_default())
        .bind(layout.as_ref().and_then(|l| serde_json::to_string(l).ok()))
        .bind(srt_json(srt.as_ref()))
        .bind(&edge_url)
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(unique)?;
        apply_srt_secret(&mut tx, &id, secret).await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "remux.update",
                object_type: Some("remux"),
                object_id: Some(&id),
                before: Some(view(&st, &cur)),
                after: Some(
                    json!({"name": name.trim(), "input": input, "output": output,
                                   "output_rtp": rtp, "patch": patch, "layout": layout,
                                   "output_srt": srt, "edge_status_url": edge_url}),
                ),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let r = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if r.desired_state == "running" {
        st.remuxes
            .start(process_config(&st, &r))
            .await
            .map_err(|e| ApiError::internal(&e))?;
    }
    Ok(([etag(r.version)], Json(view(&st, &r))))
}

/// `DELETE /remuxes/{id}` (exige `If-Match`).
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let cur = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    st.remuxes.stop(&id).await;
    crate::remux_monitor::clear(&st, &id);
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE remux SET deleted_at = ?, desired_state = 'stopped', updated_at = ?, version = version + 1 WHERE id = ?",
    )
    .bind(&now)
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "remux.delete",
            object_type: Some("remux"),
            object_id: Some(&id),
            before: Some(view(&st, &cur)),
            after: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_desired(
    st: &AppState,
    p: &Principal,
    id: &str,
    running: bool,
) -> Result<Value, ApiError> {
    let r = load(st, id).await?.ok_or_else(ApiError::not_found)?;
    if running {
        st.remuxes
            .start(process_config(st, &r))
            .await
            .map_err(|e| ApiError::internal(&e))?;
    } else {
        st.remuxes.stop(id).await;
        crate::remux_monitor::clear(st, id);
    }
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query("UPDATE remux SET desired_state = ?, updated_at = ? WHERE id = ?")
            .bind(if running { "running" } else { "stopped" })
            .bind(&now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: if running { "remux.start" } else { "remux.stop" },
                object_type: Some("remux"),
                object_id: Some(id),
                before: None,
                after: Some(json!({"name": r.name})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let r = load(st, id).await?.ok_or_else(ApiError::not_found)?;
    Ok(view(st, &r))
}

/// `POST /remuxes/{id}/actions/start`.
pub async fn start(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelStartStop)?;
    Ok(Json(set_desired(&st, &p, &id, true).await?))
}

/// `POST /remuxes/{id}/actions/stop`.
pub async fn stop(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelStartStop)?;
    Ok(Json(set_desired(&st, &p, &id, false).await?))
}

/// Retoma os re-mux que estavam no ar (boot da API).
///
/// # Errors
/// Erro do banco.
pub async fn resume_on_boot(st: &AppState) -> Result<usize, ApiError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM remux WHERE deleted_at IS NULL AND desired_state = 'running'",
    )
    .fetch_all(&st.db)
    .await?;
    let mut n = 0;
    for id in ids {
        if let Some(r) = load(st, &id).await? {
            if st.remuxes.start(process_config(st, &r)).await.is_ok() {
                n += 1;
            }
        }
    }
    Ok(n)
}
