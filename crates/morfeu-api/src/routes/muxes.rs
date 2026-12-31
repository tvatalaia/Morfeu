//! MPTS (US-2.5, `API_SPEC.md` §5.7): junta 2 a 4 canais num TS com vários serviços.
//!
//! Cada membro ganha uma saída UDP para 127.0.0.1 (porta reservada a partir de
//! `MPTS_PORT_BASE`), criada pelo mesmo caminho das saídas a quente; o processo do MPTS
//! (`morfeu-worker mpts`) recebe esses TS, desloca os PIDs, refaz PAT e PMTs e completa
//! com nulos até a taxa configurada. PIDs ou Service IDs em conflito: o servidor propõe o
//! remapeamento e só grava com `accept_remap: true` (ou valores escolhidos à mão).
//!
//! Lote G (como o ISMUX): cada membro pode ter uma tabela de PIDs (filtro e remapeamento,
//! até 40 PIDs, com component tag), nome e tipo de serviço (SDT) e versão da PMT; o MPTS
//! tem TSID, ONID e versões da PAT e da SDT. `POST /muxes/preview` mostra a tabela final
//! sem gravar e `POST /muxes/import-backup` lê o backup do mux Hitachi.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use morfeu_core::mpts::{check, propose, Input, Member, PidSet, Route, MAX_MEMBERS};
use morfeu_proto::config::ChannelType;
use morfeu_proto::io::{ChannelSpec, Output, TsProgram, UdpSettings};
use morfeu_proto::ipc::Command;
use morfeu_proto::mpts::{MptsConfig, MptsMemberConfig, MptsRoute, MPTS_CONFIG_VERSION};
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

/// O programa pedido do canal visto como um canal à parte (para os PIDs, a taxa e as
/// tabelas do MPTS): o principal é o próprio canal; o 1seg vira um canal com o TS dele.
/// `None` quando o canal não tem 1seg.
#[must_use]
pub fn program_spec(spec: &ChannelSpec, program: TsProgram) -> Option<ChannelSpec> {
    if program == TsProgram::Main {
        return Some(spec.clone());
    }
    let o = spec.config.oneseg.as_ref()?;
    let mut s = spec.clone();
    s.name = format!("{} (1seg)", spec.name);
    let ts = &mut s.config.ts;
    ts.service_id = o.service_id;
    ts.service_name.clone_from(&o.service_name);
    ts.pmt_pid = o.pmt_pid;
    ts.video_pid = o.video_pid;
    ts.pcr_pid = o.pcr_pid.unwrap_or(o.video_pid);
    ts.mux_rate_kbps = o.mux_rate_kbps;
    ts.scte35_pid = None;
    ts.video_component_tag = Some(0x81);
    ts.caption_pid = o.caption_pid;
    ts.caption_component_tag = Some(0x87);
    s.config.audio = vec![morfeu_proto::config::AudioTrack {
        pairs: vec![1],
        codec: o.audio_codec,
        bitrate_kbps: Some(o.audio_bitrate_kbps),
        lang: None,
        pid: o.audio_pid,
        component_tag: Some(0x83),
    }];
    s.config.oneseg = None;
    Some(s)
}

/// PIDs que um canal usa no TS, com o nome e a component tag do canal (PMT, PCR,
/// vídeo, áudios, SCTE-35 e, no perfil ISDB-Tb, a legenda ABNT).
#[must_use]
pub fn labeled_pids(spec: &ChannelSpec) -> Vec<(u16, String, Option<u8>)> {
    let c = &spec.config;
    let ts = &c.ts;
    let isdb = |t: Option<u8>| t.filter(|_| ts.isdb_tb);
    let mut v = vec![
        (ts.pmt_pid, "PMT".to_string(), None),
        (
            ts.video_pid,
            "Vídeo".to_string(),
            isdb(ts.video_component_tag),
        ),
    ];
    if ts.pcr_pid != ts.video_pid {
        v.push((ts.pcr_pid, "PCR".into(), None));
    }
    for (i, a) in c.audio.iter().enumerate() {
        v.push((a.pid, format!("Áudio {}", i + 1), isdb(a.component_tag)));
    }
    if let Some(p) = ts.scte35_pid {
        v.push((p, "SCTE-35".into(), None));
    }
    if let (true, true, Some(p)) = (ts.isdb_tb, c.captions_in_video(), ts.caption_pid) {
        v.push((p, "Legenda ABNT".into(), ts.caption_component_tag));
    }
    v
}

/// PIDs que um canal usa no TS.
#[must_use]
pub fn pids_of(spec: &ChannelSpec) -> PidSet {
    let mut v: PidSet = labeled_pids(spec).into_iter().map(|(p, _, _)| p).collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn input_of(spec: &ChannelSpec) -> Input {
    Input {
        pids: pids_of(spec),
        pmt: spec.config.ts.pmt_pid,
        pcr: spec.config.ts.pcr_pid,
    }
}

/// Membro pedido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberIn {
    channel_id: String,
    /// Programa do canal: o principal ou o 1seg.
    #[serde(default)]
    program: TsProgram,
    #[serde(default)]
    service_id: Option<u16>,
    #[serde(default)]
    pid_offset: Option<u16>,
    /// Tabela de PIDs (filtro e remapeamento).
    #[serde(default)]
    routes: Option<Vec<MptsRoute>>,
    #[serde(default)]
    service_name: Option<String>,
    #[serde(default)]
    service_type: Option<u8>,
    #[serde(default)]
    pmt_version: Option<u8>,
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
    #[serde(default)]
    pat_version: u8,
    #[serde(default)]
    sdt_version: u8,
}

fn check_versions(pat: Option<u8>, sdt: Option<u8>) -> Result<(), ApiError> {
    for (f, v) in [("pat_version", pat), ("sdt_version", sdt)] {
        if v.is_some_and(|v| v > 31) {
            return Err(ApiError::field(f, "OUT_OF_RANGE", "A versão vai de 0 a 31"));
        }
    }
    Ok(())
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
    /// Programa de cada membro, na mesma ordem.
    programs: Vec<TsProgram>,
}

async fn plan(
    st: &AppState,
    members: &[MemberIn],
    self_id: Option<&str>,
    accept_remap: bool,
) -> Result<Plan, ApiError> {
    if !(2..=MAX_MEMBERS).contains(&members.len()) {
        return Err(ApiError::field(
            "members",
            "INVALID_VALUE",
            "Um MPTS junta de 2 a 4 canais",
        ));
    }
    let specs = load_members(st, members, self_id).await?;
    for (i, m) in members.iter().enumerate() {
        if m.service_name
            .as_ref()
            .is_some_and(|n| n.trim().chars().count() > 64)
        {
            return Err(ApiError::field(
                &format!("members[{i}].service_name"),
                "INVALID_VALUE",
                "Use até 64 caracteres",
            ));
        }
    }
    let inputs: Vec<Input> = specs.iter().map(|r| input_of(&r.spec)).collect();
    let manual = members.iter().any(|m| m.routes.is_some())
        || members
            .iter()
            .all(|m| m.service_id.is_some() && m.pid_offset.is_some());
    let chosen: Vec<Member> = if manual {
        members
            .iter()
            .zip(&specs)
            .map(|(m, r)| {
                with_tables(
                    m,
                    m.pid_offset.unwrap_or(0),
                    m.service_id.unwrap_or(r.spec.config.ts.service_id),
                )
            })
            .collect()
    } else {
        auto_plan(members, &specs, accept_remap)?
    };
    check(&inputs, &chosen).map_err(|e| ApiError::field("members", "CONFLICT", e))?;
    Ok(Plan {
        programs: members.iter().map(|m| m.program).collect(),
        members: specs
            .into_iter()
            .zip(chosen)
            .map(|(r, m)| (r.spec, r.id, m))
            .collect(),
    })
}

/// Membro com a tabela de PIDs, o nome, o tipo e a versão pedidos.
fn with_tables(m: &MemberIn, pid_offset: u16, service_id: u16) -> Member {
    Member {
        pid_offset,
        service_id,
        routes: m.routes.as_ref().map(|r| {
            r.iter()
                .map(|r| Route {
                    in_pid: r.in_pid,
                    out_pid: r.out_pid,
                    component_tag: r.component_tag,
                })
                .collect()
        }),
        service_name: m
            .service_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string),
        // SDT: 0x01 TV; o 1seg vai como 0xC0 (dados), como na tabela da Hitachi
        service_type: m.service_type.unwrap_or(match m.program {
            TsProgram::Main => 1,
            TsProgram::Oneseg => 0xC0,
        }),
        pmt_version: m.pmt_version,
    }
}

/// Deslocamento proposto pelo servidor; com mudança e sem `accept_remap`, 409 com a proposta.
fn auto_plan(
    members: &[MemberIn],
    specs: &[crate::channels::ChannelRecord],
    accept_remap: bool,
) -> Result<Vec<Member>, ApiError> {
    let simple: Vec<(PidSet, u16)> = specs
        .iter()
        .map(|r| (pids_of(&r.spec), r.spec.config.ts.service_id))
        .collect();
    let proposal = propose(&simple).ok_or_else(|| {
        ApiError::field(
            "members",
            "CONFLICT",
            "Não há como remapear os PIDs sem sair da faixa",
        )
    })?;
    let changed = simple
        .iter()
        .zip(&proposal)
        .any(|((_, sid), m)| m.pid_offset != 0 || m.service_id != *sid);
    if changed && !accept_remap {
        let items: Vec<Value> = specs
            .iter()
            .zip(&proposal)
            .zip(members)
            .map(|((r, m), mi)| {
                json!({"channel_id": r.id, "program": mi.program, "channel": r.spec.name,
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
    // Service ID digitado vale mesmo com o deslocamento automático
    Ok(members
        .iter()
        .zip(proposal)
        .map(|(m, p)| with_tables(m, p.pid_offset, m.service_id.unwrap_or(p.service_id)))
        .collect())
}

fn rate_check(plan: &Plan, rate: u32) -> Result<(), ApiError> {
    let sum: u32 = plan
        .members
        .iter()
        .map(|(s, _, _)| s.config.ts.mux_rate_kbps)
        .sum();
    if sum > rate {
        return Err(ApiError::field(
            "mux_rate_kbps",
            "TOO_LOW",
            format!(
                "A soma das taxas dos canais ({sum} kbit/s) passa da taxa do MPTS ({rate} kbit/s)"
            ),
        ));
    }
    Ok(())
}

/// Canais pedidos, conferidos: existem, não são decoder e não estão em outro MPTS.
async fn load_members(
    st: &AppState,
    members: &[MemberIn],
    self_id: Option<&str>,
) -> Result<Vec<crate::channels::ChannelRecord>, ApiError> {
    let mut specs = Vec::new();
    for (i, m) in members.iter().enumerate() {
        if members[..i]
            .iter()
            .any(|x| x.channel_id == m.channel_id && x.program == m.program)
        {
            return Err(ApiError::field(
                "members",
                "DUPLICATE",
                "O mesmo programa do canal aparece duas vezes",
            ));
        }
        let mut rec = find(st, &m.channel_id).await.map_err(|_| {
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
             WHERE x.channel_id = ? AND x.program = ? AND m.deleted_at IS NULL
               AND m.id <> IFNULL(?, '')",
        )
        .bind(&rec.id)
        .bind(program_name(m.program))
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
        rec.spec = program_spec(&rec.spec, m.program).ok_or_else(|| {
            ApiError::field(
                &format!("members[{i}].program"),
                "NOT_ALLOWED",
                format!("O canal \"{}\" não tem programa 1seg ligado", rec.spec.name),
            )
        })?;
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

/// Chave do membro nas estatísticas do MPTS: o id do canal, com `:oneseg` no 1seg.
fn member_key(channel_id: &str, p: TsProgram) -> String {
    match p {
        TsProgram::Main => channel_id.to_string(),
        TsProgram::Oneseg => format!("{channel_id}:oneseg"),
    }
}

/// Nome do programa no banco.
const fn program_name(p: TsProgram) -> &'static str {
    match p {
        TsProgram::Main => "main",
        TsProgram::Oneseg => "oneseg",
    }
}

/// Saída que leva o TS do canal (o principal ou o 1seg) ao MPTS.
fn feed_output(mux_name: &str, port: u16, program: TsProgram) -> Result<Output, ApiError> {
    let name = match program {
        TsProgram::Main => format!("MPTS: {mux_name}"),
        TsProgram::Oneseg => format!("MPTS 1seg: {mux_name}"),
    };
    serde_json::from_value(json!({
        "name": name,
        "kind": "udp",
        "program": program,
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
    pat_version: i64,
    sdt_version: i64,
    version: i64,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, sqlx::FromRow)]
struct MemberRow {
    channel_id: String,
    program: String,
    channel_name: Option<String>,
    pid_offset: i64,
    service_id: i64,
    port: i64,
    output_id: String,
    routes: Option<String>,
    service_name: Option<String>,
    service_type: i64,
    pmt_version: Option<i64>,
}

impl MemberRow {
    fn program(&self) -> TsProgram {
        if self.program == "oneseg" {
            TsProgram::Oneseg
        } else {
            TsProgram::Main
        }
    }

    fn routes(&self) -> Option<Vec<MptsRoute>> {
        self.routes
            .as_deref()
            .and_then(|r| serde_json::from_str(r).ok())
    }
}

async fn load(st: &AppState, id: &str) -> Result<Option<(MuxRow, Vec<MemberRow>)>, sqlx::Error> {
    let row: Option<MuxRow> = sqlx::query_as(
        "SELECT id, name, tsid, onid, mux_rate_kbps, output, desired_state, pat_version, sdt_version,
                version, created_at, updated_at
         FROM mpts_mux WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&st.db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let members: Vec<MemberRow> = sqlx::query_as(
        "SELECT x.channel_id, x.program, c.name AS channel_name, x.pid_offset, x.service_id, x.port, x.output_id,
                x.routes, x.service_name, x.service_type, x.pmt_version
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
        "pat_version": row.pat_version,
        "sdt_version": row.sdt_version,
        "members": members.iter().map(|m| json!({
            "channel_id": m.channel_id, "program": m.program(), "channel_name": m.channel_name,
            "service_id": m.service_id,
            "pid_offset": m.pid_offset, "port": m.port, "output_id": m.output_id,
            "routes": m.routes(), "service_name": m.service_name, "service_type": m.service_type,
            "pmt_version": m.pmt_version,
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
        onid: u16::try_from(row.onid).unwrap_or(1),
        pat_version: u8::try_from(row.pat_version).unwrap_or(0),
        sdt_version: u8::try_from(row.sdt_version).unwrap_or(0),
        mux_rate_kbps: u32::try_from(row.mux_rate_kbps).unwrap_or(0),
        members: members
            .iter()
            .map(|m| MptsMemberConfig {
                // chave do membro nas estatísticas (o 1seg do mesmo canal é outro membro)
                channel_id: member_key(&m.channel_id, m.program()),
                port: u16::try_from(m.port).unwrap_or(0),
                pid_offset: u16::try_from(m.pid_offset).unwrap_or(0),
                service_id: u16::try_from(m.service_id).unwrap_or(1),
                routes: m.routes(),
                service_name: m.service_name.clone(),
                service_type: u8::try_from(m.service_type).unwrap_or(1),
                pmt_version: m.pmt_version.and_then(|v| u8::try_from(v).ok()),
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
    check_versions(Some(b.pat_version), Some(b.sdt_version))?;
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
    let plan = plan(&st, &b.members, None, b.accept_remap).await?;
    rate_check(&plan, b.mux_rate_kbps)?;
    let ports = free_ports(&st, plan.members.len()).await?;

    // saídas nos canais (a quente, se no ar); falhou uma, desfaz as anteriores
    let mut added: Vec<(String, String)> = Vec::new();
    for (((_, cid, _), port), prog) in plan.members.iter().zip(&ports).zip(&plan.programs) {
        match add_feed(&st, &p, cid, feed_output(b.name.trim(), *port, *prog)?).await {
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

fn routes_json(m: &Member) -> Option<String> {
    m.routes.as_ref().map(|r| {
        let v: Vec<MptsRoute> = r
            .iter()
            .map(|r| MptsRoute {
                in_pid: r.in_pid,
                out_pid: r.out_pid,
                component_tag: r.component_tag,
            })
            .collect();
        serde_json::to_string(&v).unwrap_or_default()
    })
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
        "INSERT INTO mpts_mux (id, name, tsid, onid, mux_rate_kbps, output, created_by, created_at, updated_at,
                               pat_version, sdt_version)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
    .bind(i64::from(b.pat_version))
    .bind(i64::from(b.sdt_version))
    .execute(&mut *tx)
    .await?;
    for (i, ((((_, cid, m), port), (_, oid)), prog)) in plan
        .members
        .iter()
        .zip(ports)
        .zip(added)
        .zip(&plan.programs)
        .enumerate()
    {
        sqlx::query(
            "INSERT INTO mpts_member (mpts_mux_id, channel_id, program, position, pid_offset, service_id, port,
                                      output_id, routes, service_name, service_type, pmt_version)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(cid)
        .bind(program_name(*prog))
        .bind(i64::try_from(i).unwrap_or(0))
        .bind(i64::from(m.pid_offset))
        .bind(i64::from(m.service_id))
        .bind(i64::from(*port))
        .bind(oid)
        .bind(routes_json(m))
        .bind(m.service_name.clone())
        .bind(i64::from(m.service_type))
        .bind(m.pmt_version.map(i64::from))
        .execute(&mut *tx)
        .await?;
    }
    let members: Vec<Value> = plan
        .members
        .iter()
        .map(|(s, _, m)| {
            json!({"channel": s.name, "service_id": m.service_id, "pid_offset": m.pid_offset,
                                 "routes": routes_json(m), "service_name": m.service_name})
        })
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

/// Corpo de alteração. `members` muda a tabela de cada canal, mas não quais canais nem a
/// ordem (para trocar os canais, exclua e crie de novo).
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
    #[serde(default)]
    onid: Option<u16>,
    #[serde(default)]
    pat_version: Option<u8>,
    #[serde(default)]
    sdt_version: Option<u8>,
    #[serde(default)]
    members: Option<Vec<MemberIn>>,
    #[serde(default)]
    accept_remap: bool,
}

/// Novas tabelas dos mesmos canais, na mesma ordem.
async fn replan(
    st: &AppState,
    id: &str,
    ms: &[MemberIn],
    current: &[MemberRow],
    accept_remap: bool,
) -> Result<Plan, ApiError> {
    let same = ms.len() == current.len()
        && ms
            .iter()
            .zip(current)
            .all(|(a, m)| a.channel_id == m.channel_id && program_name(a.program) == m.program);
    if !same {
        return Err(ApiError::field(
            "members",
            "NOT_ALLOWED",
            "Aqui só mudam as tabelas; para trocar os canais, exclua o MPTS e crie de novo",
        ));
    }
    plan(st, ms, Some(id), accept_remap).await
}

async fn update_members(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
    np: &Plan,
) -> Result<(), sqlx::Error> {
    for ((_, cid, m), prog) in np.members.iter().zip(&np.programs) {
        sqlx::query(
            "UPDATE mpts_member SET pid_offset = ?, service_id = ?, routes = ?, service_name = ?,
                 service_type = ?, pmt_version = ?
             WHERE mpts_mux_id = ? AND channel_id = ? AND program = ?",
        )
        .bind(i64::from(m.pid_offset))
        .bind(i64::from(m.service_id))
        .bind(routes_json(m))
        .bind(m.service_name.clone())
        .bind(i64::from(m.service_type))
        .bind(m.pmt_version.map(i64::from))
        .bind(id)
        .bind(cid)
        .bind(program_name(*prog))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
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
    check_versions(b.pat_version, b.sdt_version)?;
    let new_plan = match &b.members {
        Some(ms) => Some(replan(&st, &id, ms, &members, b.accept_remap).await?),
        None => None,
    };
    if let Some(r) = b.mux_rate_kbps {
        let mut sum = 0;
        for m in &members {
            let spec = find(&st, &m.channel_id).await?.spec;
            sum += program_spec(&spec, m.program()).map_or(0, |s| s.config.ts.mux_rate_kbps);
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
                 output = COALESCE(?, output), tsid = COALESCE(?, tsid), onid = COALESCE(?, onid),
                 pat_version = COALESCE(?, pat_version), sdt_version = COALESCE(?, sdt_version),
                 version = version + 1, updated_at = ?
             WHERE id = ?",
        )
        .bind(b.name.as_deref().map(str::trim))
        .bind(b.mux_rate_kbps.map(i64::from))
        .bind(b.output.as_ref().map(|o| serde_json::to_string(o).unwrap_or_default()))
        .bind(b.tsid.map(i64::from))
        .bind(b.onid.map(i64::from))
        .bind(b.pat_version.map(i64::from))
        .bind(b.sdt_version.map(i64::from))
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
        if let Some(np) = &new_plan {
            update_members(&mut tx, &id, np).await?;
        }
        audit::record(
            &mut tx,
            &now,
            &p.actor(),
            Entry {
                action: "mpts.update",
                object_type: Some("mpts"),
                object_id: Some(&id),
                before: Some(view(&st, &cur, &members)),
                after: Some(json!({"name": b.name, "mux_rate_kbps": b.mux_rate_kbps, "output": b.output,
                    "tsid": b.tsid, "onid": b.onid, "pat_version": b.pat_version, "sdt_version": b.sdt_version,
                    "members": new_plan.as_ref().map(|p| p.members.iter().map(|(s, _, m)| json!({
                        "channel": s.name, "service_id": m.service_id, "pid_offset": m.pid_offset,
                        "routes": routes_json(m), "service_name": m.service_name,
                    })).collect::<Vec<_>>())})),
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

/// Corpo da prévia.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewMux {
    /// MPTS em edição (os canais dele não contam como "em outro MPTS").
    #[serde(default)]
    mux_id: Option<String>,
    members: Vec<MemberIn>,
}

/// `POST /muxes/preview`: a tabela final (PAT, PMTs e SDT) sem gravar; um conflito vem
/// como `ok: false` com o campo e a mensagem, para o painel mostrar enquanto se digita.
pub async fn preview(
    State(st): State<AppState>,
    p: Principal,
    JsonBody(b): JsonBody<PreviewMux>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    // os PIDs de cada canal saem sempre: é deles que o painel monta a tabela
    let mut channels = Vec::new();
    for m in &b.members {
        let Ok(r) = find(&st, &m.channel_id).await else {
            continue;
        };
        let Some(spec) = program_spec(&r.spec, m.program) else {
            continue;
        };
        let pids: Vec<Value> = labeled_pids(&spec)
            .into_iter()
            .map(|(pid, label, tag)| json!({"label": label, "pid": pid, "component_tag": tag}))
            .collect();
        channels.push(
            json!({"channel_id": r.id, "program": m.program, "name": spec.name,
                             "service_id": spec.config.ts.service_id,
                             "pcr_with_video": spec.config.ts.pcr_pid == spec.config.ts.video_pid,
                             "pids": pids}),
        );
    }
    let plan = match plan(&st, &b.members, b.mux_id.as_deref(), true).await {
        Ok(plan) => plan,
        Err(e) => {
            let (field, message) = e.first_field();
            return Ok(Json(
                json!({"ok": false, "field": field, "message": message,
                                  "channels": channels}),
            ));
        }
    };
    let services: Vec<Value> = plan
        .members
        .iter()
        .zip(&plan.programs)
        .map(|((spec, cid, m), prog)| {
            let ts = &spec.config.ts;
            let streams: Vec<Value> = labeled_pids(spec)
                .into_iter()
                .map(|(pid, label, tag)| {
                    let out = if pid == ts.pmt_pid {
                        m.map_pmt(pid)
                    } else {
                        m.map(pid)
                    };
                    let route_tag = m
                        .routes
                        .as_ref()
                        .and_then(|r| r.iter().find(|r| r.in_pid == pid))
                        .and_then(|r| r.component_tag);
                    json!({"label": label, "in_pid": pid, "out_pid": out,
                           "component_tag": route_tag.or(tag)})
                })
                .collect();
            json!({
                "channel_id": cid, "program": prog, "channel": spec.name, "service_id": m.service_id,
                "service_name": m.service_name, "service_type": m.service_type,
                "pmt_pid": m.map_pmt(ts.pmt_pid), "pcr_pid": m.map(ts.pcr_pid),
                "streams": streams,
            })
        })
        .collect();
    Ok(Json(
        json!({"ok": true, "services": services, "channels": channels}),
    ))
}

/// Corpo da importação.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportBackup {
    xml: String,
}

/// `POST /muxes/import-backup`: lê o backup do mux Hitachi / Linear (XML do
/// `TableGenerator`) e devolve a tabela (serviços, PIDs, tags, Network ID e versões).
pub async fn import_backup(
    p: Principal,
    JsonBody(b): JsonBody<ImportBackup>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let table = morfeu_core::hitachi::parse(&b.xml)
        .map_err(|e| ApiError::field("xml", "INVALID_VALUE", e))?;
    Ok(Json(json!(table)))
}
