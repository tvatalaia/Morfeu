//! MPTS simples (US-2.5): junta até 4 TS de um serviço (SPTS) num TS com vários
//! serviços, no nível dos pacotes.
//!
//! Cada membro tem um deslocamento de PID e um Service ID de saída. Os pacotes de
//! áudio, vídeo, SCTE-35 e PCR passam com o PID deslocado (o contador de continuidade
//! segue o do membro, um para um). PAT, PMT, SDT, NIT, EIT e nulos dos membros saem: a
//! PAT é gerada aqui, e a PMT de cada membro é guardada, reescrita e repetida a cada
//! 100 ms com numeração própria — o serviço continua listado mesmo se o membro parar.

use std::collections::BTreeMap;

use crate::scte35::crc32_mpeg;

/// Até 4 serviços (US-2.5).
pub const MAX_MEMBERS: usize = 4;
/// PIDs de PSI/SI que não passam (PAT, CAT, NIT, SDT/BAT, EIT, RST, TDT/TOT).
const DROP_BELOW: u16 = 0x20;
/// PID nulo.
pub const NULL_PID: u16 = 0x1FFF;

/// Um membro do MPTS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    /// Soma aos PIDs do membro.
    pub pid_offset: u16,
    /// Service ID (`program_number`) na saída.
    pub service_id: u16,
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
    tsid: u16,
    members: Vec<Member>,
    state: Vec<State>,
    pat_cc: u8,
}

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

/// Uma seção PSI num pacote (`pointer_field` = 0); seções maiores que 183 bytes não
/// cabem (as PMTs do Morfeu têm bem menos).
fn packetize(pid: u16, cc: &mut u8, section: &[u8]) -> Option<[u8; 188]> {
    if section.len() > 183 {
        return None;
    }
    let mut p = [0xFFu8; 188];
    p[0] = 0x47;
    p[1] = 0x40;
    set_pid(&mut p, pid);
    p[3] = 0x10 | *cc;
    *cc = (*cc + 1) & 0x0F;
    p[4] = 0;
    p[5..5 + section.len()].copy_from_slice(section);
    Some(p)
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
    pub fn new(tsid: u16, members: Vec<Member>) -> Self {
        let state = members.iter().map(|_| State::default()).collect();
        Self {
            tsid,
            members,
            state,
            pat_cc: 0,
        }
    }

    /// Pacotes de um membro (qualquer tamanho múltiplo de 188); os que passam vão para
    /// `out` já com o PID deslocado.
    pub fn feed(&mut self, member: usize, data: &[u8], out: &mut Vec<[u8; 188]>) {
        let Some(m) = self.members.get(member).copied() else {
            return;
        };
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
                self.member_pmt(member, m, p);
                continue;
            }
            let Some(new) = pid.checked_add(m.pid_offset).filter(|n| *n < NULL_PID) else {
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

    fn member_pmt(&mut self, member: usize, m: Member, p: &[u8]) {
        let Some(sec) = payload(p).and_then(section_at) else {
            return;
        };
        if sec[0] != 2 {
            return;
        }
        let shift = |hi: u8, lo: u8| -> [u8; 2] {
            let pid = ((u16::from(hi & 0x1F) << 8) | u16::from(lo)).saturating_add(m.pid_offset);
            [
                (hi & 0xE0) | u8::try_from(pid >> 8).unwrap_or(0),
                u8::try_from(pid & 0xFF).unwrap_or(0),
            ]
        };
        let body_end = sec.len() - 4;
        let mut s = sec[..body_end].to_vec();
        s[3..5].copy_from_slice(&m.service_id.to_be_bytes());
        let pcr = shift(s[8], s[9]);
        s[8..10].copy_from_slice(&pcr);
        let info = (usize::from(s[10] & 0x0F) << 8) | usize::from(s[11]);
        let mut j = 12 + info;
        while j + 5 <= body_end {
            let es = shift(s[j + 1], s[j + 2]);
            s[j + 1..j + 3].copy_from_slice(&es);
            j += 5 + ((usize::from(s[j + 3] & 0x0F) << 8) | usize::from(s[j + 4]));
        }
        self.state[member].section = Some(finish_section(s));
    }

    /// PID de saída da PMT de um membro.
    fn pmt_pid_out(&self, member: usize) -> Option<u16> {
        self.state[member]
            .pid_in
            .and_then(|p| p.checked_add(self.members[member].pid_offset))
    }

    /// PAT e PMTs conhecidas (chamar a cada ~100 ms).
    pub fn psi(&mut self) -> Vec<[u8; 188]> {
        let mut out = Vec::new();
        let mut pat = vec![0x00, 0xB0, 0, 0, 0, 0xC1, 0, 0];
        pat[3..5].copy_from_slice(&self.tsid.to_be_bytes());
        let mut programs: BTreeMap<u16, u16> = BTreeMap::new();
        for i in 0..self.members.len() {
            if let Some(pid) = self.pmt_pid_out(i) {
                programs.insert(self.members[i].service_id, pid);
            }
        }
        for (sid, pid) in &programs {
            pat.extend_from_slice(&sid.to_be_bytes());
            pat.extend_from_slice(&(0xE000 | pid).to_be_bytes());
        }
        if let Some(p) = packetize(0, &mut self.pat_cc, &finish_section(pat)) {
            out.push(p);
        }
        for i in 0..self.members.len() {
            let (Some(pid), Some(sec)) = (self.pmt_pid_out(i), self.state[i].section.clone())
            else {
                continue;
            };
            if let Some(p) = packetize(pid, &mut self.state[i].cc, &sec) {
                out.push(p);
            }
        }
        out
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
        out.push(Member {
            pid_offset: offset,
            service_id: new_sid,
        });
    }
    Some(out)
}

/// Confere uma escolha manual: PIDs deslocados sem colisão e Service IDs únicos.
///
/// # Errors
/// Texto explicando o conflito.
pub fn check(members: &[(PidSet, u16)], chosen: &[Member]) -> Result<(), String> {
    let mut used: BTreeMap<u16, usize> = BTreeMap::new();
    let mut sids: BTreeMap<u16, usize> = BTreeMap::new();
    for (i, ((pids, _), m)) in members.iter().zip(chosen).enumerate() {
        if m.service_id == 0 {
            return Err(format!("membro {}: Service ID 0 é reservado", i + 1));
        }
        if let Some(j) = sids.insert(m.service_id, i) {
            return Err(format!(
                "membros {} e {} com o Service ID {}",
                j + 1,
                i + 1,
                m.service_id
            ));
        }
        for p in pids {
            let n = p
                .checked_add(m.pid_offset)
                .filter(|n| *n < NULL_PID && *n >= DROP_BELOW)
                .ok_or_else(|| {
                    format!("membro {}: PID {p} + {} sai da faixa", i + 1, m.pid_offset)
                })?;
            if let Some(j) = used.insert(n, i) {
                return Err(format!("membros {} e {} usam o PID {n}", j + 1, i + 1));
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
        packetize(pid, &mut cc, &finish_section(table.to_vec()))
            .unwrap()
            .to_vec()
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
        assert_eq!(
            members[0],
            Member {
                pid_offset: 0,
                service_id: 1
            }
        );
        assert_eq!(
            members[1],
            Member {
                pid_offset: 0x100,
                service_id: 2
            }
        );
        let mut r = Remuxer::new(0x0A0A, members);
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
        let mut r = Remuxer::new(1, members);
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
        // sem colisão: ninguém se mexe
        assert_eq!(
            m,
            [
                Member {
                    pid_offset: 0,
                    service_id: 1
                },
                Member {
                    pid_offset: 0,
                    service_id: 5
                }
            ]
        );
        assert!(check(&[a.clone(), b.clone()], &m).is_ok());
        let e = check(
            &[a.clone(), a.clone()],
            &[
                Member {
                    pid_offset: 0,
                    service_id: 1,
                },
                Member {
                    pid_offset: 0,
                    service_id: 2,
                },
            ],
        );
        assert!(e.unwrap_err().contains("PID 256"));
        let e = check(
            &[a.clone(), b],
            &[
                Member {
                    pid_offset: 0,
                    service_id: 3,
                },
                Member {
                    pid_offset: 0,
                    service_id: 3,
                },
            ],
        );
        assert!(e.unwrap_err().contains("Service ID 3"));
        assert!(propose(&[(vec![0x1FF0], 1), (vec![0x1FF0], 1)]).is_none());
    }
}
