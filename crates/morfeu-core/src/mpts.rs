//! MPTS (US-2.5 e Lote G): junta até 4 TS de um serviço (SPTS) num TS com vários
//! serviços, no nível dos pacotes.
//!
//! Cada membro tem um Service ID de saída e um de dois modos de PID:
//! - **deslocamento**: todos os PIDs do membro passam somados de um valor;
//! - **tabela de PIDs** (como o filtro e remapeamento do ISMUX): só passam os PIDs
//!   listados, cada um no PID de saída escolhido, com a component tag opcional.
//!
//! O contador de continuidade segue o do membro, um para um. PAT, PMT, SDT, NIT, EIT e
//! nulos dos membros saem: a PAT (e a SDT, quando algum serviço tem nome) é gerada aqui, e
//! a PMT de cada membro é guardada, reescrita e repetida a cada 100 ms com numeração
//! própria — o serviço continua listado mesmo se o membro parar.

// Campos de bits das tabelas: truncar é o objetivo.
#![allow(clippy::cast_possible_truncation)]

use std::collections::BTreeMap;

use crate::scte35::crc32_mpeg;

/// Até 4 serviços (US-2.5).
pub const MAX_MEMBERS: usize = 4;
/// PIDs por membro na tabela de PIDs (como o ISMUX: 40 por entrada).
pub const MAX_ROUTES: usize = 40;
/// PIDs de PSI/SI que não passam (PAT, CAT, NIT, SDT/BAT, EIT, RST, TDT/TOT).
const DROP_BELOW: u16 = 0x20;
/// PID nulo.
pub const NULL_PID: u16 = 0x1FFF;

/// Uma linha da tabela de PIDs: o PID do canal e o PID com que ele sai.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    /// PID no TS do canal.
    pub in_pid: u16,
    /// PID no MPTS.
    pub out_pid: u16,
    /// Component tag na PMT (`None` = a do canal).
    pub component_tag: Option<u8>,
}

/// Um membro do MPTS.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Member {
    /// Soma aos PIDs do membro (modo deslocamento).
    pub pid_offset: u16,
    /// Service ID (`program_number`) na saída.
    pub service_id: u16,
    /// Tabela de PIDs: só os listados passam (`None` = modo deslocamento).
    pub routes: Option<Vec<Route>>,
    /// Nome do serviço na SDT.
    pub service_name: Option<String>,
    /// `service_type` na SDT (0x01 TV, 0xC0 dados/1SEG).
    pub service_type: u8,
    /// Versão da PMT na saída (`None` = a do canal).
    pub pmt_version: Option<u8>,
}

impl Member {
    /// Membro no modo deslocamento.
    #[must_use]
    pub fn offset(pid_offset: u16, service_id: u16) -> Self {
        Self {
            pid_offset,
            service_id,
            service_type: 0x01,
            ..Self::default()
        }
    }

    /// PID de saída de um PID do canal (`None` = não passa).
    #[must_use]
    pub fn map(&self, pid: u16) -> Option<u16> {
        match &self.routes {
            Some(r) => r.iter().find(|r| r.in_pid == pid).map(|r| r.out_pid),
            None => pid.checked_add(self.pid_offset).filter(|n| *n < NULL_PID),
        }
    }

    fn tag(&self, pid: u16) -> Option<u8> {
        self.routes
            .as_ref()?
            .iter()
            .find(|r| r.in_pid == pid)?
            .component_tag
    }

    /// PID de saída da PMT: a da tabela, ou o mesmo do canal quando ela não está listada.
    #[must_use]
    pub fn map_pmt(&self, pid: u16) -> Option<u16> {
        self.map(pid).or_else(|| self.routes.as_ref().map(|_| pid))
    }
}

/// Parâmetros das tabelas do MPTS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tables {
    /// `transport_stream_id`.
    pub tsid: u16,
    /// `original_network_id` (SDT).
    pub onid: u16,
    /// Versão da PAT (0 a 31).
    pub pat_version: u8,
    /// Versão da SDT (0 a 31).
    pub sdt_version: u8,
}

impl Tables {
    /// Só o TSID; o resto como antes do Lote G.
    #[must_use]
    pub fn tsid(tsid: u16) -> Self {
        Self {
            tsid,
            onid: 1,
            pat_version: 0,
            sdt_version: 0,
        }
    }
}

#[derive(Debug, Default)]
struct State {
    /// PID da PMT no TS do membro.
    pid_in: Option<u16>,
    /// PMT reescrita para a saída.
    section: Option<Vec<u8>>,
    /// Contador de continuidade da PMT na saída.
    cc: u8,
}

/// O remultiplexador.
#[derive(Debug)]
pub struct Remuxer {
    tables: Tables,
    members: Vec<Member>,
    state: Vec<State>,
    pat_cc: u8,
    sdt_cc: u8,
    /// Chamadas de `psi` (100 ms cada) desde o início.
    psi_calls: u32,
    /// Programas da última PAT enviada e a versão em uso.
    pat_sent: Option<(BTreeMap<u16, u16>, u8)>,
}

/// Quanto a PAT espera pelos serviços que ainda não chegaram (chamadas de 100 ms).
const PAT_WAIT_CALLS: u32 = 30;

fn pid_of(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

fn set_pid(p: &mut [u8], pid: u16) {
    p[1] = (p[1] & 0xE0) | u8::try_from(pid >> 8).unwrap_or(0) & 0x1F;
    p[2] = u8::try_from(pid & 0xFF).unwrap_or(0);
}

fn payload(p: &[u8]) -> Option<&[u8]> {
    match (p[3] >> 4) & 3 {
        1 => Some(&p[4..]),
        3 => p.get(5 + usize::from(p[4])..),
        _ => None,
    }
}

/// Uma seção PSI em pacotes (`pointer_field` = 0 no primeiro), completada com 0xFF.
fn packetize(pid: u16, cc: &mut u8, section: &[u8]) -> Vec<[u8; 188]> {
    let mut data = vec![0u8];
    data.extend_from_slice(section);
    data.chunks(184)
        .enumerate()
        .map(|(i, chunk)| {
            let mut p = [0xFFu8; 188];
            p[0] = 0x47;
            p[1] = if i == 0 { 0x40 } else { 0 };
            set_pid(&mut p, pid);
            p[3] = 0x10 | *cc;
            *cc = (*cc + 1) & 0x0F;
            p[4..4 + chunk.len()].copy_from_slice(chunk);
            p
        })
        .collect()
}

fn finish_section(mut s: Vec<u8>) -> Vec<u8> {
    let len = s.len() - 3 + 4;
    s[1] = (s[1] & 0xF0) | u8::try_from(len >> 8).unwrap_or(0) & 0x0F;
    s[2] = u8::try_from(len & 0xFF).unwrap_or(0);
    let crc = crc32_mpeg(&s);
    s.extend_from_slice(&crc.to_be_bytes());
    s
}

/// Seção completa no início do payload, conferida pelo CRC.
fn section_at(pl: &[u8]) -> Option<&[u8]> {
    let s = pl.get(1 + usize::from(*pl.first()?)..)?;
    let len = 3 + ((usize::from(*s.get(1)? & 0x0F) << 8) | usize::from(*s.get(2)?));
    let sec = s.get(..len)?;
    (len >= 16 && crc32_mpeg(sec) == 0).then_some(sec)
}

impl Remuxer {
    /// Novo MPTS.
    #[must_use]
    pub fn new(tables: Tables, members: Vec<Member>) -> Self {
        let state = members.iter().map(|_| State::default()).collect();
        Self {
            tables,
            members,
            state,
            pat_cc: 0,
            sdt_cc: 0,
            psi_calls: 0,
            pat_sent: None,
        }
    }

    /// Pacotes de um membro (qualquer tamanho múltiplo de 188); os que passam vão para
    /// `out` já com o PID deslocado.
    pub fn feed(&mut self, member: usize, data: &[u8], out: &mut Vec<[u8; 188]>) {
        if member >= self.members.len() {
            return;
        }
        for p in data.chunks_exact(188) {
            if p[0] != 0x47 {
                continue;
            }
            let pid = pid_of(p);
            if pid == 0 {
                self.member_pat(member, p);
                continue;
            }
            if pid == NULL_PID || pid < DROP_BELOW {
                continue;
            }
            if Some(pid) == self.state[member].pid_in {
                self.member_pmt(member, p);
                continue;
            }
            let Some(new) = self.members[member].map(pid) else {
                continue;
            };
            let mut q: [u8; 188] = p.try_into().unwrap_or([0; 188]);
            set_pid(&mut q, new);
            out.push(q);
        }
    }

    fn member_pat(&mut self, member: usize, p: &[u8]) {
        let Some(sec) = payload(p).and_then(section_at) else {
            return;
        };
        if sec[0] != 0 {
            return;
        }
        for e in sec[8..sec.len() - 4].chunks_exact(4) {
            let num = u16::from_be_bytes([e[0], e[1]]);
            if num != 0 {
                self.state[member].pid_in = Some((u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]));
                return;
            }
        }
    }

    fn member_pmt(&mut self, member: usize, p: &[u8]) {
        let Some(sec) = payload(p).and_then(section_at) else {
            return;
        };
        if sec[0] != 2 {
            return;
        }
        let mb = &self.members[member];
        let pid_at = |b: &[u8]| (u16::from(b[0] & 0x1F) << 8) | u16::from(b[1]);
        let put_pid =
            |pid: u16, hi: u8| -> [u8; 2] { [(hi & 0xE0) | (pid >> 8) as u8 & 0x1F, pid as u8] };
        let body_end = sec.len() - 4;
        let mut out_sec = sec[..12].to_vec();
        out_sec[3..5].copy_from_slice(&mb.service_id.to_be_bytes());
        if let Some(v) = mb.pmt_version {
            out_sec[5] = (out_sec[5] & 0xC1) | ((v & 0x1F) << 1);
        }
        let pcr = mb.map(pid_at(&sec[8..10])).unwrap_or(NULL_PID);
        out_sec[8..10].copy_from_slice(&put_pid(pcr, sec[8]));
        let info = (usize::from(sec[10] & 0x0F) << 8) | usize::from(sec[11]);
        out_sec.extend_from_slice(&sec[12..(12 + info).min(body_end)]);
        let mut j = 12 + info;
        while j + 5 <= body_end {
            let len = (usize::from(sec[j + 3] & 0x0F) << 8) | usize::from(sec[j + 4]);
            let descs = &sec[j + 5..(j + 5 + len).min(body_end)];
            let pid = pid_at(&sec[j + 1..j + 3]);
            j += 5 + len;
            // fora da tabela de PIDs: sai da PMT também
            let Some(out) = mb.map(pid) else { continue };
            let mut descs_out = Vec::new();
            match mb.tag(pid) {
                Some(tag) => {
                    // troca a stream_identifier (0x52) pela da tabela
                    let mut at = 0;
                    while at + 2 <= descs.len() {
                        let dl = 2 + usize::from(descs[at + 1]);
                        if descs[at] != 0x52 {
                            descs_out.extend_from_slice(&descs[at..(at + dl).min(descs.len())]);
                        }
                        at += dl;
                    }
                    descs_out.extend_from_slice(&[0x52, 1, tag]);
                }
                None => descs_out.extend_from_slice(descs),
            }
            out_sec.push(sec[j - 5 - len]);
            out_sec.extend_from_slice(&put_pid(out, sec[j - 4 - len]));
            out_sec.push(0xF0 | (descs_out.len() >> 8) as u8 & 0x0F);
            out_sec.push(descs_out.len() as u8);
            out_sec.extend_from_slice(&descs_out);
        }
        self.state[member].section = Some(finish_section(out_sec));
    }

    /// PID de saída da PMT de um membro.
    fn pmt_pid_out(&self, member: usize) -> Option<u16> {
        self.state[member]
            .pid_in
            .and_then(|p| self.members[member].map_pmt(p))
    }

    /// PAT e PMTs conhecidas (chamar a cada ~100 ms).
    pub fn psi(&mut self) -> Vec<[u8; 188]> {
        let mut out = Vec::new();
        self.psi_calls = self.psi_calls.saturating_add(1);
        let mut programs: BTreeMap<u16, u16> = BTreeMap::new();
        for i in 0..self.members.len() {
            if let Some(pid) = self.pmt_pid_out(i) {
                programs.insert(self.members[i].service_id, pid);
            }
        }
        // a PAT não sai incompleta com a versão da tabela: espera todos (ou 3 s), e se a
        // lista mudar depois, a versão sobe
        let all = programs.len() == self.members.len();
        let version = match &self.pat_sent {
            None if !all && self.psi_calls < PAT_WAIT_CALLS => None,
            None => Some(self.tables.pat_version & 0x1F),
            Some((sent, v)) if *sent == programs => Some(*v),
            Some((_, v)) => Some((v + 1) & 0x1F),
        };
        if let Some(v) = version {
            let mut pat = vec![0x00, 0xB0, 0, 0, 0, 0xC1 | (v << 1), 0, 0];
            pat[3..5].copy_from_slice(&self.tables.tsid.to_be_bytes());
            for (sid, pid) in &programs {
                pat.extend_from_slice(&sid.to_be_bytes());
                pat.extend_from_slice(&(0xE000 | pid).to_be_bytes());
            }
            out.extend(packetize(0, &mut self.pat_cc, &finish_section(pat)));
            self.pat_sent = Some((programs, v));
        }
        for i in 0..self.members.len() {
            let (Some(pid), Some(sec)) = (self.pmt_pid_out(i), self.state[i].section.clone())
            else {
                continue;
            };
            out.extend(packetize(pid, &mut self.state[i].cc, &sec));
        }
        if let Some(sdt) = self.sdt() {
            out.extend(packetize(0x11, &mut self.sdt_cc, &sdt));
        }
        out
    }

    /// SDT atual (`table_id` 0x42) com o nome de cada serviço; `None` se nenhum tiver nome.
    fn sdt(&self) -> Option<Vec<u8>> {
        if self.members.iter().all(|m| m.service_name.is_none()) {
            return None;
        }
        let t = &self.tables;
        let mut s = vec![
            0x42,
            0xF0,
            0,
            0,
            0,
            0xC1 | ((t.sdt_version & 0x1F) << 1),
            0,
            0,
        ];
        s[3..5].copy_from_slice(&t.tsid.to_be_bytes());
        s.extend_from_slice(&t.onid.to_be_bytes());
        s.push(0xFF);
        let mut members: Vec<&Member> = self.members.iter().collect();
        members.sort_by_key(|m| m.service_id);
        for m in members {
            let name = crate::abnt_cc::encode_text(m.service_name.as_deref().unwrap_or(""));
            let name = &name[..name.len().min(64)];
            // service_descriptor: tipo, provedor vazio, nome
            let mut d = vec![
                0x48,
                (3 + name.len()) as u8,
                m.service_type,
                0,
                name.len() as u8,
            ];
            d.extend_from_slice(name);
            s.extend_from_slice(&m.service_id.to_be_bytes());
            s.push(0xFC); // EIT schedule e p/f: não (a EIT é do mux da emissora)
                          // running_status 4 (no ar), free_CA 0
            s.push(0x80 | (d.len() >> 8) as u8 & 0x0F);
            s.push(d.len() as u8);
            s.extend_from_slice(&d);
        }
        Some(finish_section(s))
    }
}

/// Pacote nulo (enchimento até a taxa do MPTS).
#[must_use]
pub fn null_packet() -> [u8; 188] {
    let mut p = [0xFFu8; 188];
    p[0] = 0x47;
    p[1] = 0x1F;
    p[2] = 0xFF;
    p[3] = 0x10;
    p
}

/// PIDs usados por um membro (PMT, PCR, vídeo, áudios, SCTE-35).
pub type PidSet = Vec<u16>;

/// Propõe deslocamentos de PID sem colisão (múltiplos de 0x100, o primeiro em 0) e
/// Service IDs únicos (mantém o original quando não colide). `None` quando não cabe.
#[must_use]
pub fn propose(members: &[(PidSet, u16)]) -> Option<Vec<Member>> {
    let mut used: Vec<u16> = Vec::new();
    let mut sids: Vec<u16> = Vec::new();
    let mut out = Vec::new();
    for (pids, sid) in members {
        let mut offset = 0u16;
        loop {
            let shifted: Option<Vec<u16>> = pids
                .iter()
                .map(|p| {
                    p.checked_add(offset)
                        .filter(|n| *n < NULL_PID && *n >= DROP_BELOW)
                })
                .collect();
            match shifted {
                Some(s) if s.iter().all(|p| !used.contains(p)) => {
                    used.extend(s);
                    break;
                }
                Some(_) => {}
                None => return None,
            }
            offset = offset.checked_add(0x100)?;
        }
        let mut new_sid = *sid;
        while sids.contains(&new_sid) || new_sid == 0 {
            new_sid = new_sid.checked_add(1)?;
        }
        sids.push(new_sid);
        out.push(Member::offset(offset, new_sid));
    }
    Some(out)
}

/// PIDs de um canal membro, para conferir a escolha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Todos os PIDs do canal (PMT, PCR, vídeo, áudios, SCTE-35, legenda).
    pub pids: PidSet,
    /// PID da PMT.
    pub pmt: u16,
    /// PID do PCR.
    pub pcr: u16,
}

/// PIDs que o membro ocupa na saída (a PMT primeiro).
fn out_pids(i: usize, input: &Input, m: &Member) -> Result<Vec<u16>, String> {
    let n = i + 1;
    let ok = |p: u16| (DROP_BELOW..NULL_PID).contains(&p);
    let Some(routes) = &m.routes else {
        return input
            .pids
            .iter()
            .map(|p| {
                p.checked_add(m.pid_offset)
                    .filter(|x| ok(*x))
                    .ok_or_else(|| format!("membro {n}: PID {p} + {} sai da faixa", m.pid_offset))
            })
            .collect();
    };
    if routes.len() > MAX_ROUTES {
        return Err(format!("membro {n}: no máximo {MAX_ROUTES} PIDs na tabela"));
    }
    let mut seen_in = Vec::new();
    let mut tags: BTreeMap<u8, u16> = BTreeMap::new();
    for r in routes {
        if !input.pids.contains(&r.in_pid) {
            return Err(format!("membro {n}: o canal não tem o PID {}", r.in_pid));
        }
        if seen_in.contains(&r.in_pid) {
            return Err(format!("membro {n}: o PID {} aparece duas vezes", r.in_pid));
        }
        seen_in.push(r.in_pid);
        if !ok(r.out_pid) {
            return Err(format!(
                "membro {n}: PID de saída {} fora da faixa (32 a 8190)",
                r.out_pid
            ));
        }
        if let Some(tag) = r.component_tag {
            if let Some(other) = tags.insert(tag, r.in_pid) {
                return Err(format!(
                    "membro {n}: PIDs {other} e {} com a mesma component tag {tag}",
                    r.in_pid
                ));
            }
        }
    }
    if m.map(input.pcr).is_none() {
        return Err(format!(
            "membro {n}: o PCR (PID {}) precisa estar na tabela",
            input.pcr
        ));
    }
    let mut v = vec![m.map_pmt(input.pmt).unwrap_or(input.pmt)];
    v.extend(
        routes
            .iter()
            .filter(|r| r.in_pid != input.pmt)
            .map(|r| r.out_pid),
    );
    Ok(v)
}

/// Confere uma escolha manual: PIDs de saída sem colisão (deslocamento ou tabela de PIDs),
/// Service IDs únicos e versões válidas.
///
/// # Errors
/// Texto explicando o conflito.
pub fn check(inputs: &[Input], chosen: &[Member]) -> Result<(), String> {
    let mut used: BTreeMap<u16, usize> = BTreeMap::new();
    let mut sids: BTreeMap<u16, usize> = BTreeMap::new();
    for (i, (input, m)) in inputs.iter().zip(chosen).enumerate() {
        if m.service_id == 0 {
            return Err(format!("membro {}: Service ID 0 é reservado", i + 1));
        }
        if m.pmt_version.is_some_and(|v| v > 31) {
            return Err(format!("membro {}: versão da PMT vai de 0 a 31", i + 1));
        }
        if let Some(j) = sids.insert(m.service_id, i) {
            return Err(format!(
                "membros {} e {} com o Service ID {}",
                j + 1,
                i + 1,
                m.service_id
            ));
        }
        for n in out_pids(i, input, m)? {
            match used.insert(n, i) {
                Some(j) if j != i => {
                    return Err(format!("membros {} e {} usam o PID {n}", j + 1, i + 1));
                }
                Some(_) => return Err(format!("membro {}: dois PIDs saem no PID {n}", i + 1)),
                None => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn psi(pid: u16, table: &[u8]) -> Vec<u8> {
        let mut cc = 0;
        packetize(pid, &mut cc, &finish_section(table.to_vec()))[0].to_vec()
    }

    /// SPTS mínimo: PAT (programa `sid` na PMT 0x100), PMT (vídeo 0x101 = PCR, áudio
    /// 0x102, SCTE 0x1F4), um pacote de vídeo, um nulo e uma SDT.
    fn spts(sid: u16) -> Vec<u8> {
        let s = sid.to_be_bytes();
        let mut ts = psi(
            0,
            &[0x00, 0xB0, 0, 0, 1, 0xC1, 0, 0, s[0], s[1], 0xE1, 0x00],
        );
        ts.extend(psi(
            0x100,
            &[
                0x02, 0xB0, 0, s[0], s[1], 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0x00, 0x1B, 0xE1, 0x01,
                0xF0, 0x00, 0x0F, 0xE1, 0x02, 0xF0, 0x00, 0x86, 0xE1, 0xF4, 0xF0, 0x00,
            ],
        ));
        let mut v = null_packet();
        set_pid(&mut v, 0x101);
        v[3] = 0x17;
        ts.extend_from_slice(&v);
        ts.extend_from_slice(&null_packet());
        let mut sdt = null_packet();
        set_pid(&mut sdt, 0x11);
        ts.extend_from_slice(&sdt);
        ts
    }

    fn sec(p: &[u8; 188]) -> &[u8] {
        section_at(&p[4..]).unwrap()
    }

    #[test]
    fn junta_dois_servicos_com_pids_deslocados() {
        let members = propose(&[
            (vec![0x100, 0x101, 0x102, 0x1F4], 1),
            (vec![0x100, 0x101, 0x102, 0x1F4], 1),
        ])
        .unwrap();
        assert_eq!(members[0], Member::offset(0, 1));
        assert_eq!(members[1], Member::offset(0x100, 2));
        let mut r = Remuxer::new(Tables::tsid(0x0A0A), members);
        let mut out = Vec::new();
        r.feed(0, &spts(1), &mut out);
        r.feed(1, &spts(1), &mut out);
        // só o vídeo passa (PAT, PMT, nulo e SDT ficam), com o PID e o CC do membro
        assert_eq!(out.len(), 2);
        assert_eq!(pid_of(&out[0]), 0x101);
        assert_eq!(pid_of(&out[1]), 0x201);
        assert_eq!(out[1][3] & 0x0F, 7);

        let psi = r.psi();
        assert_eq!(psi.len(), 3);
        let pat = sec(&psi[0]);
        assert_eq!(&pat[3..5], &[0x0A, 0x0A]);
        assert_eq!(&pat[8..16], &[0, 1, 0xE1, 0x00, 0, 2, 0xE2, 0x00]);
        let pmt2 = sec(&psi[2]);
        assert_eq!(pid_of(&psi[2]), 0x200);
        assert_eq!(&pmt2[3..5], &[0, 2]);
        // PCR 0x201, vídeo 0x201, áudio 0x202, SCTE 0x2F4
        assert_eq!(&pmt2[8..10], &[0xE2, 0x01]);
        assert_eq!(&pmt2[13..15], &[0xE2, 0x01]);
        assert_eq!(&pmt2[18..20], &[0xE2, 0x02]);
        assert_eq!(&pmt2[23..25], &[0xE2, 0xF4]);
        // a próxima rodada numera em sequência
        let again = r.psi();
        assert_eq!(again[0][3] & 0x0F, 1);
    }

    #[test]
    fn membro_parado_continua_listado() {
        let members = propose(&[(vec![0x100, 0x101], 7), (vec![0x100, 0x101], 8)]).unwrap();
        let mut r = Remuxer::new(Tables::tsid(1), members);
        let mut out = Vec::new();
        r.feed(0, &spts(7), &mut out);
        r.feed(1, &spts(8), &mut out);
        // sem mais nada dos membros, a PAT e as PMTs seguem saindo
        for _ in 0..3 {
            assert_eq!(r.psi().len(), 3);
        }
    }

    #[test]
    fn proposta_e_conferencia() {
        let a = (vec![0x100, 0x101, 0x102], 1);
        let b = (vec![0x1000, 0x1001], 5);
        let m = propose(&[a.clone(), b.clone()]).unwrap();
        let input = |x: &(PidSet, u16)| Input {
            pids: x.0.clone(),
            pmt: x.0[0],
            pcr: x.0[1],
        };
        let (ia, ib) = (input(&a), input(&b));
        // sem colisão: ninguém se mexe
        assert_eq!(m, [Member::offset(0, 1), Member::offset(0, 5)]);
        assert!(check(&[ia.clone(), ib.clone()], &m).is_ok());
        let e = check(
            &[ia.clone(), ia.clone()],
            &[Member::offset(0, 1), Member::offset(0, 2)],
        );
        assert!(e.unwrap_err().contains("PID 256"));
        let e = check(
            &[ia.clone(), ib],
            &[Member::offset(0, 3), Member::offset(0, 3)],
        );
        assert!(e.unwrap_err().contains("Service ID 3"));
        assert!(propose(&[(vec![0x1FF0], 1), (vec![0x1FF0], 1)]).is_none());
    }

    /// Tabela de PIDs do membro: PMT 0x100 -> 257, vídeo 0x101 -> 273 (PCR junto),
    /// áudio 0x102 -> 274 com tag 0x10; o SCTE 0x1F4 fica de fora.
    fn routed(sid: u16) -> Member {
        Member {
            service_id: sid,
            service_type: 0x01,
            service_name: Some("TV Atalaia HD".into()),
            pmt_version: Some(8),
            routes: Some(vec![
                Route {
                    in_pid: 0x100,
                    out_pid: 257,
                    component_tag: None,
                },
                Route {
                    in_pid: 0x101,
                    out_pid: 273,
                    component_tag: Some(0),
                },
                Route {
                    in_pid: 0x102,
                    out_pid: 274,
                    component_tag: Some(0x10),
                },
            ]),
            ..Member::default()
        }
    }

    #[test]
    fn tabela_de_pids_filtra_remapeia_e_poe_as_tags() {
        let mut one = routed(8248);
        one.service_name = Some("TV Atalaia 1SEG".into());
        one.service_type = 0xC0;
        one.routes = Some(vec![
            Route {
                in_pid: 0x100,
                out_pid: 8136,
                component_tag: None,
            },
            Route {
                in_pid: 0x101,
                out_pid: 641,
                component_tag: Some(0x81),
            },
        ]);
        let tables = Tables {
            tsid: 2305,
            onid: 2305,
            pat_version: 8,
            sdt_version: 8,
        };
        let mut r = Remuxer::new(tables, vec![routed(8224), one]);
        let mut out = Vec::new();
        r.feed(0, &spts(1), &mut out);
        r.feed(1, &spts(1), &mut out);
        let pids: Vec<u16> = out.iter().map(|p| pid_of(p)).collect();
        assert_eq!(pids, [273, 641], "só o vídeo do SPTS de teste tem dados");

        let psi = r.psi();
        let pat = sec(&psi[0]);
        assert_eq!(
            &pat[3..6],
            &[0x09, 0x01, 0xC1 | (8 << 1)],
            "TSID e versão da PAT"
        );
        // serviços em ordem de Service ID: 8224 -> PMT 257, 8248 -> PMT 8136
        assert_eq!(
            &pat[8..16],
            &[0x20, 0x20, 0xE1, 0x01, 0x20, 0x38, 0xFF, 0xC8]
        );

        let pmt = sec(&psi[1]);
        assert_eq!(pid_of(&psi[1]), 257);
        assert_eq!(
            &pmt[3..6],
            &[0x20, 0x20, 0xC1 | (8 << 1)],
            "Service ID e versão"
        );
        assert_eq!(&pmt[8..10], &[0xE1, 0x11], "PCR no vídeo remapeado");
        // vídeo 273 tag 0, áudio 274 tag 0x10; o SCTE (fora da tabela) sumiu
        let es = &pmt[12..pmt.len() - 4];
        assert_eq!(
            es,
            &[0x1B, 0xE1, 0x11, 0xF0, 3, 0x52, 1, 0, 0x0F, 0xE1, 0x12, 0xF0, 3, 0x52, 1, 0x10]
        );
        let pmt1seg = sec(&psi[2]);
        assert_eq!(pid_of(&psi[2]), 8136);
        assert_eq!(
            &pmt1seg[12..pmt1seg.len() - 4],
            &[0x1B, 0xE2, 0x81, 0xF0, 3, 0x52, 1, 0x81]
        );

        // SDT com os nomes, tipo de serviço e versão
        let sdt = sec(&psi[3]);
        assert_eq!(pid_of(&psi[3]), 0x11);
        assert_eq!(&sdt[..1], &[0x42]);
        assert_eq!(&sdt[3..6], &[0x09, 0x01, 0xC1 | (8 << 1)]);
        assert_eq!(&sdt[8..10], &[0x09, 0x01], "original_network_id");
        assert_eq!(&sdt[11..13], &[0x20, 0x20]);
        assert!(sdt.windows(13).any(|w| w == b"TV Atalaia HD"));
        let i = sdt
            .windows(15)
            .position(|w| w == b"TV Atalaia 1SEG")
            .unwrap();
        assert_eq!(&sdt[i - 3..i], &[0xC0, 0, 15], "1SEG como serviço de dados");
    }

    #[test]
    fn sem_nome_de_servico_nao_sai_sdt() {
        let mut r = Remuxer::new(
            Tables::tsid(1),
            vec![Member::offset(0, 1), Member::offset(0x100, 2)],
        );
        let mut out = Vec::new();
        r.feed(0, &spts(1), &mut out);
        r.feed(1, &spts(1), &mut out);
        assert!(r.psi().iter().all(|p| pid_of(p) != 0x11));
    }

    #[test]
    fn conferencia_da_tabela_de_pids() {
        let input = Input {
            pids: vec![0x100, 0x101, 0x102, 0x1F4],
            pmt: 0x100,
            pcr: 0x101,
        };
        let two = [input.clone(), input.clone()];
        let mut one = routed(8248);
        one.routes = Some(vec![
            Route {
                in_pid: 0x100,
                out_pid: 8136,
                component_tag: None,
            },
            Route {
                in_pid: 0x101,
                out_pid: 641,
                component_tag: None,
            },
        ]);
        assert!(check(&two, &[routed(8224), one.clone()]).is_ok());
        // a PMT fora da tabela continua saindo no próprio PID
        let mut no_pmt = one.clone();
        no_pmt.routes.as_mut().unwrap().remove(0);
        assert!(check(&two, &[routed(8224), no_pmt]).is_ok());

        let err = |m: Member| check(&two, &[routed(8224), m]).unwrap_err();
        let mut m = one.clone();
        m.routes.as_mut().unwrap()[1].out_pid = 273;
        assert!(err(m).contains("membros 1 e 2 usam o PID 273"));
        let mut m = one.clone();
        m.routes.as_mut().unwrap()[1].in_pid = 0x999;
        assert!(err(m).contains("não tem o PID 2457"));
        let mut m = one.clone();
        m.routes.as_mut().unwrap().remove(1);
        assert!(err(m).contains("o PCR (PID 257) precisa estar na tabela"));
        let mut m = one.clone();
        m.routes.as_mut().unwrap()[1].out_pid = 8191;
        assert!(err(m).contains("fora da faixa"));
        let mut m = one.clone();
        m.routes.as_mut().unwrap()[0].out_pid = 641;
        assert!(err(m).contains("dois PIDs saem no PID 641"));
        let mut m = one.clone();
        m.routes = Some(
            (0..41)
                .map(|k| Route {
                    in_pid: 0x101,
                    out_pid: 600 + k,
                    component_tag: None,
                })
                .collect(),
        );
        assert!(err(m).contains("no máximo 40"));
        let mut m = routed(8248);
        m.routes.as_mut().unwrap()[0].out_pid = 8136;
        m.routes.as_mut().unwrap()[1].out_pid = 641;
        m.routes.as_mut().unwrap()[2].out_pid = 643;
        m.routes.as_mut().unwrap()[2].component_tag = Some(0);
        assert!(err(m).contains("mesma component tag 0"));
        let mut m = one;
        m.pmt_version = Some(32);
        assert!(err(m).contains("versão da PMT"));
    }

    #[test]
    fn pmt_grande_ocupa_mais_de_um_pacote() {
        let big: Vec<u8> = (0..400u16).map(|k| k as u8).collect();
        let mut cc = 0;
        let pkts = packetize(0x100, &mut cc, &big);
        assert_eq!(pkts.len(), 3);
        assert_eq!(pkts[0][1] & 0x40, 0x40);
        assert_eq!(pkts[1][1] & 0x40, 0);
        assert_eq!(cc, 3);
        let mut back: Vec<u8> = pkts.iter().flat_map(|p| p[4..].to_vec()).collect();
        back.remove(0);
        assert_eq!(&back[..400], &big[..]);
    }

    #[test]
    fn pat_espera_os_servicos_e_muda_de_versao_se_a_lista_mudar() {
        let tables = Tables {
            tsid: 1,
            onid: 1,
            pat_version: 8,
            sdt_version: 0,
        };
        let mut r = Remuxer::new(tables, vec![Member::offset(0, 1), Member::offset(0x100, 2)]);
        let mut out = Vec::new();
        r.feed(0, &spts(1), &mut out);
        // só um dos dois conhecido: a PAT ainda não sai (não pode sair incompleta na versão 8)
        for _ in 0..5 {
            assert!(r.psi().iter().all(|p| pid_of(p) != 0));
        }
        r.feed(1, &spts(1), &mut out);
        let pat = r.psi().into_iter().find(|p| pid_of(p) == 0).unwrap();
        let s = sec(&pat);
        assert_eq!(s[5], 0xC1 | (8 << 1));
        assert_eq!(&s[8..16], &[0, 1, 0xE1, 0x00, 0, 2, 0xE2, 0x00]);

        // um canal fora do ar: depois de 3 s sai só o outro; quando ele chega, versão 9
        let mut r = Remuxer::new(tables, vec![Member::offset(0, 1), Member::offset(0x100, 2)]);
        r.feed(0, &spts(1), &mut out);
        let mut first = None;
        for _ in 0..40 {
            if let Some(p) = r.psi().into_iter().find(|p| pid_of(p) == 0) {
                first.get_or_insert(p);
            }
        }
        let s = sec(first.as_ref().unwrap()).to_vec();
        assert_eq!(s[5], 0xC1 | (8 << 1));
        assert_eq!(s.len(), 16, "só um serviço");
        r.feed(1, &spts(1), &mut out);
        let pat = r.psi().into_iter().find(|p| pid_of(p) == 0).unwrap();
        let s = sec(&pat);
        assert_eq!(s[5], 0xC1 | (9 << 1), "a lista mudou: versão nova");
        assert_eq!(s.len(), 20);
        // e fica na 9
        let again = r.psi().into_iter().find(|p| pid_of(p) == 0).unwrap();
        assert_eq!(sec(&again)[5], 0xC1 | (9 << 1));
    }
}
