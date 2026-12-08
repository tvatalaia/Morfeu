//! MPTS (US-2.5, `API_SPEC.md` §5.7): junta 2 a 4 canais num TS com vários serviços.
//!
//! Cada membro ganha uma saída UDP para 127.0.0.1 (porta reservada a partir de
//! `MPTS_PORT_BASE`), criada pelo mesmo caminho das saídas a quente; o processo do MPTS
//! (`morfeu-worker mpts`) recebe esses TS, desloca os PIDs, refaz PAT e PMTs e completa
//! com nulos até a taxa configurada. PIDs ou Service IDs em conflito: o servidor propõe o
//! remapeamento e só grava com `accept_remap: true` (ou valores escolhidos à mão).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use morfeu_core::mpts::{check, propose, Member, PidSet, MAX_MEMBERS};
use morfeu_proto::config::ChannelType;
use morfeu_proto::io::{ChannelSpec, Output, UdpSettings};
use morfeu_proto::ipc::Command;
use morfeu_proto::mpts::{MptsConfig, MptsMemberConfig, MPTS_CONFIG_VERSION};
use serde::Deserialize;
use serde_json::{json, Value};

use super::channels::find;
use super::outputs::commit;
use crate::audit::{self, Entry};
use crate::error::{ApiError, ApiResult};
use crate::extract::JsonBody;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;
use crate::util::{etag, if_match, new_id};

/// Primeira porta local das entregas dos membros (faixa de 1000 portas).
pub const MPTS_PORT_BASE: u16 = 47_000;

/// PIDs que um canal usa no TS (PMT, PCR, vídeo, áudios, SCTE-35).
#[must_use]
pub fn pids_of(spec: &ChannelSpec) -> PidSet {
    let ts = &spec.config.ts;
    let mut v = vec![ts.pmt_pid, ts.pcr_pid, ts.video_pid];
    v.extend(spec.config.audio.iter().map(|a| a.pid));
    v.extend(ts.scte35_pid);
    v.sort_unstable();
    v.dedup();
    v
}

/// Membro pedido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberIn {
    channel_id: String,
    #[serde(default)]
    service_id: Option<u16>,
    #[serde(default)]
    pid_offset: Option<u16>,
}

/// Corpo de criação.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateMux {
    name: String,
    #[serde(default = "one")]
    tsid: u16,
    #[serde(default = "one")]
    onid: u16,
    mux_rate_kbps: u32,
    output: UdpSettings,
    members: Vec<MemberIn>,
    #[serde(default)]
    accept_remap: bool,
}

const fn one() -> u16 {
    1
}

fn check_output(o: &UdpSettings) -> Result<(), ApiError> {
    if o.address.parse::<std::net::IpAddr>().is_err() || o.port == 0 {
        return Err(ApiError::field(
            "output",
            "INVALID_VALUE",
            "Informe o IP (unicast ou multicast) e a porta do modulador",
        ));
    }
    Ok(())
}

/// Membros validados: (canal, PIDs, escolha final).
struct Plan {
    members: Vec<(ChannelSpec, String, Member)>,
}

async fn plan(st: &AppState, b: &CreateMux, self_id: Option<&str>) -> Result<Plan, ApiError> {
    if !(2..=MAX_MEMBERS).contains(&b.members.len()) {
        return Err(ApiError::field(
            "members",
            "INVALID_VALUE",
            "Um MPTS junta de 2 a 4 canais",
        ));
    }
    let specs = load_members(st, b, self_id).await?;
    let sum: u32 = specs.iter().map(|r| r.spec.config.ts.mux_rate_kbps).sum();
    if sum > b.mux_rate_kbps {
        return Err(ApiError::field(
            "mux_rate_kbps",
            "TOO_LOW",
            format!(
                "A soma das taxas dos canais ({sum} kbit/s) passa da taxa do MPTS ({} kbit/s)",
                b.mux_rate_kbps
            ),
        ));
    }
    let inputs: Vec<(PidSet, u16)> = specs
        .iter()
        .map(|r| (pids_of(&r.spec), r.spec.config.ts.service_id))
        .collect();
    let manual = b
        .members
        .iter()
        .all(|m| m.service_id.is_some() && m.pid_offset.is_some());
    let chosen: Vec<Member> = if manual {
        let c: Vec<Member> = b
            .members
            .iter()
            .map(|m| Member {
                pid_offset: m.pid_offset.unwrap_or(0),
                service_id: m.service_id.unwrap_or(1),
            })
            .collect();
        check(&inputs, &c).map_err(|e| ApiError::field("members", "CONFLICT", e))?;
        c
    } else {
        let proposal = propose(&inputs).ok_or_else(|| {
            ApiError::field(
                "members",
                "CONFLICT",
                "Não há como remapear os PIDs sem sair da faixa",
            )
        })?;
        let changed = inputs
            .iter()
            .zip(&proposal)
            .any(|((_, sid), m)| m.pid_offset != 0 || m.service_id != *sid);
        if changed && !b.accept_remap {
            let items: Vec<Value> = specs
                .iter()
                .zip(&proposal)
                .map(|(r, m)| {
                    json!({"channel_id": r.id, "channel": r.spec.name,
                           "service_id": m.service_id, "original_service_id": r.spec.config.ts.service_id,
                           "pid_offset": m.pid_offset})
                })
                .collect();
            return Err(ApiError::conflict(
                "MPTS_REMAP_REQUIRED",
                "PIDs ou Service IDs dos canais se repetem; confira o remapeamento proposto e reenvie com accept_remap: true",
            )
            .with("proposal", items));
        }
        proposal
    };
    Ok(Plan {
        members: specs
            .into_iter()
            .zip(chosen)
            .map(|(r, m)| (r.spec, r.id, m))
            .collect(),
    })
}

/// Canais pedidos, conferidos: existem, não são decoder e não estão em outro MPTS.
async fn load_members(
    st: &AppState,
    b: &CreateMux,
    self_id: Option<&str>,
) -> Result<Vec<crate::channels::ChannelRecord>, ApiError> {
    let mut specs = Vec::new();
    for (i, m) in b.members.iter().enumerate() {
        if b.members[..i].iter().any(|x| x.channel_id == m.channel_id) {
            return Err(ApiError::field(
                "members",
                "DUPLICATE",
                "O mesmo canal aparece duas vezes",
            ));
        }
        let rec = find(st, &m.channel_id).await.map_err(|_| {
            ApiError::field(
                &format!("members[{i}].channel_id"),
                "NOT_FOUND",
                "Canal não encontrado",
            )
        })?;
        if rec.spec.channel_type == ChannelType::Decoder {
            return Err(ApiError::field(
                &format!("members[{i}].channel_id"),
                "NOT_ALLOWED",
                "Só canais encoder ou transcoder entram num MPTS",
            ));
        }
        let other: Option<String> = sqlx::query_scalar(
            "SELECT m.name FROM mpts_member x JOIN mpts_mux m ON m.id = x.mpts_mux_id
             WHERE x.channel_id = ? AND m.deleted_at IS NULL AND m.id <> IFNULL(?, '')",
        )
        .bind(&rec.id)
        .bind(self_id)
        .fetch_optional(&st.db)
        .await?;
        if let Some(n) = other {
            return Err(ApiError::field(
                &format!("members[{i}].channel_id"),
                "IN_USE",
                format!("O canal \"{}\" já está no MPTS \"{n}\"", rec.spec.name),
            ));
        }
        specs.push(rec);
    }
    Ok(specs)
}

async fn free_ports(st: &AppState, n: usize) -> Result<Vec<u16>, ApiError> {
    let used: Vec<i64> = sqlx::query_scalar("SELECT port FROM mpts_member")
        .fetch_all(&st.db)
        .await?;
    let ports: Vec<u16> = (MPTS_PORT_BASE..MPTS_PORT_BASE + 1000)
        .filter(|p| !used.contains(&i64::from(*p)))
        .take(n)
        .collect();
    if ports.len() < n {
        return Err(ApiError::conflict(
            "MPTS_NO_PORTS",
            "Sem portas livres para o MPTS",
        ));
    }
    Ok(ports)
}

/// Saída que leva o TS do canal ao MPTS.
fn feed_output(mux_name: &str, port: u16) -> Result<Output, ApiError> {
    serde_json::from_value(json!({
        "name": format!("MPTS: {mux_name}"),
        "kind": "udp",
        "udp": {"address": "127.0.0.1", "port": port}
    }))
    .map_err(|e| ApiError::internal(&e))
}

async fn add_feed(
    st: &AppState,
    p: &Principal,
    channel_id: &str,
    out: Output,
) -> Result<String, ApiError> {
    let cur = find(st, channel_id).await?;
    let mut spec = cur.spec.clone();
    spec.outputs.push(out);
    let rec = commit(
        st,
        p,
        &cur,
        spec,
        None,
        |s| Command::AddOutput {
            output: s.outputs.last().cloned().unwrap_or_else(|| unreachable!()),
            secrets: std::collections::BTreeMap::new(),
        },
        "channel.output_add",
    )
    .await?;
    rec.spec
        .outputs
        .last()
        .and_then(|o| o.id.clone())
        .ok_or_else(ApiError::not_found)
}

async fn remove_feed(st: &AppState, p: &Principal, channel_id: &str, output_id: &str) {
    let Ok(cur) = find(st, channel_id).await else {
        return;
    };
    let mut spec = cur.spec.clone();
    spec.outputs.retain(|o| o.id.as_deref() != Some(output_id));
    if spec.outputs.len() == cur.spec.outputs.len() {
        return;
    }
    let oid = output_id.to_string();
    if let Err(e) = commit(
        st,
        p,
        &cur,
        spec,
        None,
        |_| Command::RemoveOutput { output_id: oid },
        "channel.output_remove",
    )
    .await
    {
        tracing::warn!(%channel_id, "saída do MPTS não removida: {:?}", e.code());
    }
}

#[derive(Debug, sqlx::FromRow)]
struct MuxRow {
    id: String,
    name: String,
    tsid: i64,
    onid: i64,
    mux_rate_kbps: i64,
    output: String,
    desired_state: String,
    version: i64,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct MemberRow {
    channel_id: String,
    channel_name: Option<String>,
    pid_offset: i64,
    service_id: i64,
    port: i64,
    output_id: String,
}

async fn load(st: &AppState, id: &str) -> Result<Option<(MuxRow, Vec<MemberRow>)>, sqlx::Error> {
    let row: Option<MuxRow> = sqlx::query_as(
        "SELECT id, name, tsid, onid, mux_rate_kbps, output, desired_state, version, created_at, updated_at
         FROM mpts_mux WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&st.db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let members: Vec<MemberRow> = sqlx::query_as(
        "SELECT x.channel_id, c.name AS channel_name, x.pid_offset, x.service_id, x.port, x.output_id
         FROM mpts_member x LEFT JOIN channel c ON c.id = x.channel_id
         WHERE x.mpts_mux_id = ? ORDER BY x.position",
    )
    .bind(id)
    .fetch_all(&st.db)
    .await?;
    Ok(Some((row, members)))
}

fn view(st: &AppState, row: &MuxRow, members: &[MemberRow]) -> Value {
    json!({
        "id": row.id,
        "name": row.name,
        "tsid": row.tsid,
        "onid": row.onid,
        "mux_rate_kbps": row.mux_rate_kbps,
        "output": serde_json::from_str::<Value>(&row.output).unwrap_or_default(),
        "desired_state": row.desired_state,
        "members": members.iter().map(|m| json!({
            "channel_id": m.channel_id, "channel_name": m.channel_name, "service_id": m.service_id,
            "pid_offset": m.pid_offset, "port": m.port, "output_id": m.output_id,
        })).collect::<Vec<_>>(),
        "status": st.muxes.status(&row.id),
        "version": row.version,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
    })
}

/// Configuração do processo.
fn process_config(row: &MuxRow, members: &[MemberRow]) -> Result<MptsConfig, ApiError> {
    Ok(MptsConfig {
        v: MPTS_CONFIG_VERSION,
        mux_id: row.id.clone(),
        tsid: u16::try_from(row.tsid).unwrap_or(1),
        mux_rate_kbps: u32::try_from(row.mux_rate_kbps).unwrap_or(0),
        members: members
            .iter()
            .map(|m| MptsMemberConfig {
                channel_id: m.channel_id.clone(),
                port: u16::try_from(m.port).unwrap_or(0),
                pid_offset: u16::try_from(m.pid_offset).unwrap_or(0),
                service_id: u16::try_from(m.service_id).unwrap_or(1),
            })
            .collect(),
        output: serde_json::from_str(&row.output).map_err(|e| ApiError::internal(&e))?,
    })
}

/// `GET /muxes`.
pub async fn list(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM mpts_mux WHERE deleted_at IS NULL ORDER BY name")
            .fetch_all(&st.db)
            .await?;
    let mut items = Vec::new();
    for id in ids {
        if let Some((r, m)) = load(&st, &id).await? {
            items.push(view(&st, &r, &m));
        }
    }
    Ok(Json(json!({"items": items})))
}

/// `GET /muxes/{id}`.
pub async fn get(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::ChannelRead)?;
    let (r, m) = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    Ok(([etag(r.version)], Json(view(&st, &r, &m))))
}

/// `POST /muxes`.
pub async fn create(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<CreateMux>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    if b.name.trim().is_empty() || b.name.chars().count() > 64 {
        return Err(ApiError::field(
            "name",
            "INVALID_VALUE",
            "Use de 1 a 64 caracteres",
        ));
    }
    if !(1000..=200_000).contains(&b.mux_rate_kbps) {
        return Err(ApiError::field(
            "mux_rate_kbps",
            "OUT_OF_RANGE",
            "Use de 1 000 a 200 000 kbit/s",
        ));
    }
    check_output(&b.output)?;
    let dup: Option<String> =
        sqlx::query_scalar("SELECT id FROM mpts_mux WHERE name = ? AND deleted_at IS NULL")
            .bind(b.name.trim())
            .fetch_optional(&st.db)
            .await?;
    if dup.is_some() {
        return Err(ApiError::field(
            "name",
            "DUPLICATE",
            "Já existe um MPTS com esse nome",
        ));
    }
    let plan = plan(&st, &b, None).await?;
    let ports = free_ports(&st, plan.members.len()).await?;

    // saídas nos canais (a quente, se no ar); falhou uma, desfaz as anteriores
    let mut added: Vec<(String, String)> = Vec::new();
    for ((_, cid, _), port) in plan.members.iter().zip(&ports) {
        match add_feed(&st, &p, cid, feed_output(b.name.trim(), *port)?).await {
            Ok(oid) => added.push((cid.clone(), oid)),
            Err(e) => {
                for (c, o) in &added {
                    remove_feed(&st, &p, c, o).await;
                }
                return Err(e);
            }
        }
    }

    let id = insert_mux(&st, &p, &b, &plan, &ports, &added).await?;

    let (r, m) = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    Ok((
        StatusCode::CREATED,
        [etag(r.version)],
        Json(view(&st, &r, &m)),
    ))
}

/// Grava o MPTS e os membros (as saídas dos canais já existem).
async fn insert_mux(
    st: &AppState,
    p: &Principal,
    b: &CreateMux,
    plan: &Plan,
    ports: &[u16],
    added: &[(String, String)],
) -> Result<String, ApiError> {
    let id = new_id();
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO mpts_mux (id, name, tsid, onid, mux_rate_kbps, output, created_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(b.name.trim())
    .bind(i64::from(b.tsid))
    .bind(i64::from(b.onid))
    .bind(i64::from(b.mux_rate_kbps))
    .bind(serde_json::to_string(&b.output).unwrap_or_default())
    .bind((p.via == crate::principal::Via::Session).then(|| p.id.clone()))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    for (i, (((_, cid, m), port), (_, oid))) in
        plan.members.iter().zip(ports).zip(added).enumerate()
    {
        sqlx::query(
            "INSERT INTO mpts_member (mpts_mux_id, channel_id, position, pid_offset, service_id, port, output_id)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(cid)
        .bind(i64::try_from(i).unwrap_or(0))
        .bind(i64::from(m.pid_offset))
        .bind(i64::from(m.service_id))
        .bind(i64::from(*port))
        .bind(oid)
        .execute(&mut *tx)
        .await?;
    }
    let members: Vec<Value> = plan
        .members
        .iter()
        .map(|(s, _, m)| json!({"channel": s.name, "service_id": m.service_id, "pid_offset": m.pid_offset}))
        .collect();
    audit::record(
        &mut tx,
        &now,
        &p.actor(),
        Entry {
            action: "mpts.create",
            object_type: Some("mpts"),
            object_id: Some(&id),
            before: None,
            after: Some(json!({"name": b.name.trim(), "members": members})),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Corpo de alteração (membros não mudam: exclua e crie de novo).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchMux {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mux_rate_kbps: Option<u32>,
    #[serde(default)]
    output: Option<UdpSettings>,
    #[serde(default)]
    tsid: Option<u16>,
}

/// `PATCH /muxes/{id}` (exige `If-Match`); no ar, o processo reinicia com o novo.
pub async fn patch(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
    JsonBody(b): JsonBody<PatchMux>,
) -> ApiResult<impl IntoResponse> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let (cur, members) = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    if let Some(o) = &b.output {
        check_output(o)?;
    }
    if let Some(r) = b.mux_rate_kbps {
        let mut sum = 0;
        for m in &members {
            sum += find(&st, &m.channel_id).await?.spec.config.ts.mux_rate_kbps;
        }
        if !(1000..=200_000).contains(&r) || sum > r {
            return Err(ApiError::field(
                "mux_rate_kbps",
                "TOO_LOW",
                format!(
                    "Use de 1 000 a 200 000 kbit/s e pelo menos a soma dos canais ({sum} kbit/s)"
                ),
            ));
        }
    }
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query(
            "UPDATE mpts_mux SET name = COALESCE(?, name), mux_rate_kbps = COALESCE(?, mux_rate_kbps),
                 output = COALESCE(?, output), tsid = COALESCE(?, tsid), version = version + 1, updated_at = ?
             WHERE id = ?",
        )
        .bind(b.name.as_deref().map(str::trim))
        .bind(b.mux_rate_kbps.map(i64::from))
        .bind(b.output.as_ref().map(|o| serde_json::to_string(o).unwrap_or_default()))
        .bind(b.tsid.map(i64::from))
        .bind(&now)
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| match e {
            sqlx::Error::Database(d) if d.is_unique_violation() => {
                ApiError::field("name", "DUPLICATE", "Já existe um MPTS com esse nome")
            }
            e => e.into(),
        })?;
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "mpts.update",
                object_type: Some("mpts"),
                object_id: Some(&id),
                before: Some(view(&st, &cur, &members)),
                after: Some(json!({"name": b.name, "mux_rate_kbps": b.mux_rate_kbps, "output": b.output, "tsid": b.tsid})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let (r, m) = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if r.desired_state == "running" {
        st.muxes
            .start(process_config(&r, &m)?)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    }
    Ok(([etag(r.version)], Json(view(&st, &r, &m))))
}

/// `DELETE /muxes/{id}` (exige `If-Match`): tira do ar, remove as saídas dos canais e
/// libera os canais.
pub async fn delete(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    p.require(Permission::PresetWrite)?;
    let expected = if_match(&headers)?;
    let (cur, members) = load(&st, &id).await?.ok_or_else(ApiError::not_found)?;
    if cur.version != expected {
        return Err(ApiError::version_mismatch(cur.version, &cur.updated_at));
    }
    st.muxes.stop(&id).await;
    // os membros saem primeiro: a saída do canal deixa de estar "presa" ao MPTS
    sqlx::query("DELETE FROM mpts_member WHERE mpts_mux_id = ?")
        .bind(&id)
        .execute(&st.db)
        .await?;
    for m in &members {
        remove_feed(&st, &p, &m.channel_id, &m.output_id).await;
    }
    let now = st.now_iso();
    let _g = st.write_lock.lock().await;
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "UPDATE mpts_mux SET deleted_at = ?, desired_state = 'stopped', updated_at = ?, version = version + 1 WHERE id = ?",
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
            action: "mpts.delete",
            object_type: Some("mpts"),
            object_id: Some(&id),
            before: Some(view(&st, &cur, &members)),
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
    let (r, m) = load(st, id).await?.ok_or_else(ApiError::not_found)?;
    if running {
        st.muxes
            .start(process_config(&r, &m)?)
            .await
            .map_err(|e| ApiError::internal(&e))?;
    } else {
        st.muxes.stop(id).await;
    }
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        sqlx::query("UPDATE mpts_mux SET desired_state = ?, updated_at = ? WHERE id = ?")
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
                action: if running { "mpts.start" } else { "mpts.stop" },
                object_type: Some("mpts"),
                object_id: Some(id),
                before: None,
                after: Some(json!({"name": r.name})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    let (r, m) = load(st, id).await?.ok_or_else(ApiError::not_found)?;
    Ok(view(st, &r, &m))
}

/// `POST /muxes/{id}/actions/start`.
pub async fn start(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelStartStop)?;
    Ok(Json(set_desired(&st, &p, &id, true).await?))
}

/// `POST /muxes/{id}/actions/stop`.
pub async fn stop(
    State(st): State<AppState>,
    p: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelStartStop)?;
    Ok(Json(set_desired(&st, &p, &id, false).await?))
}

/// Retoma os MPTS que estavam no ar (boot da API).
///
/// # Errors
/// Erro do banco.
pub async fn resume_on_boot(st: &AppState) -> Result<usize, ApiError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM mpts_mux WHERE deleted_at IS NULL AND desired_state = 'running'",
    )
    .fetch_all(&st.db)
    .await?;
    let mut n = 0;
    for id in ids {
        if let Some((r, m)) = load(st, &id).await? {
            if st.muxes.start(process_config(&r, &m)?).await.is_ok() {
                n += 1;
            }
        }
    }
    Ok(n)
}

/// O canal é membro de um MPTS (não pode ser excluído).
///
/// # Errors
/// Erro do banco.
pub async fn mux_of(st: &AppState, channel_id: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT m.name FROM mpts_member x JOIN mpts_mux m ON m.id = x.mpts_mux_id
         WHERE x.channel_id = ? AND m.deleted_at IS NULL",
    )
    .bind(channel_id)
    .fetch_optional(&st.db)
    .await
}
