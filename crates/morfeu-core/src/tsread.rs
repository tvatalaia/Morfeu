//! Leitura de TS recebido: acha o PID do vídeo e o do SCTE-35 pela PAT/PMT, acompanha o
//! PTS do vídeo e remonta as seções SCTE-35 (canal transcoder, US-12.1).

use crate::scte35::{decode, SpliceInfo};

/// Tipos de fluxo de vídeo na PMT (MPEG-2, H.264, HEVC).
const VIDEO_TYPES: [u8; 4] = [0x02, 0x10, 0x1B, 0x24];
/// Tipo de fluxo do SCTE-35.
const SCTE35_TYPE: u8 = 0x86;
/// PTS de 33 bits.
const PTS_MASK: u64 = (1 << 33) - 1;

/// Seção SCTE-35 lida, com o último PTS de vídeo visto antes dela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// Seção decodificada.
    pub info: SpliceInfo,
    /// Último PTS de vídeo (90 kHz) antes da seção.
    pub video_pts: Option<u64>,
}

/// Acompanha um TS de entrada.
#[derive(Debug, Default)]
pub struct ScteWatcher {
    program: Option<u16>,
    pmt_pid: Option<u16>,
    video_pid: Option<u16>,
    scte_pid: Option<u16>,
    last_pts: Option<u64>,
    section: Vec<u8>,
    rest: Vec<u8>,
}

/// Milissegundos de `from` até `to`, em PTS de 33 bits (volta do contador incluída);
/// negativo quando `to` já passou.
#[must_use]
pub fn pts_delta_ms(from: u64, to: u64) -> i64 {
    let d = to.wrapping_sub(from) & PTS_MASK;
    // mais de meia volta = no passado
    let signed = if d > PTS_MASK / 2 {
        i64::try_from(d).unwrap_or(0) - i64::try_from(PTS_MASK + 1).unwrap_or(0)
    } else {
        i64::try_from(d).unwrap_or(0)
    };
    signed / 90
}

fn pid_of(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

fn payload(p: &[u8]) -> Option<&[u8]> {
    let afc = (p[3] >> 4) & 3;
    match afc {
        1 => Some(&p[4..]),
        3 => p.get(5 + usize::from(p[4])..),
        _ => None,
    }
}

fn section_len(s: &[u8]) -> Option<usize> {
    (s.len() >= 3).then(|| 3 + ((usize::from(s[1] & 0x0F) << 8) | usize::from(s[2])))
}

fn pes_pts(pl: &[u8]) -> Option<u64> {
    if pl.len() < 14 || pl[..3] != [0, 0, 1] || pl[7] & 0x80 == 0 {
        return None;
    }
    let b = &pl[9..14];
    Some(
        (u64::from(b[0] >> 1) & 0x07) << 30
            | u64::from(b[1]) << 22
            | (u64::from(b[2]) >> 1) << 15
            | u64::from(b[3]) << 7
            | u64::from(b[4]) >> 1,
    )
}

impl ScteWatcher {
    /// Acompanha o programa `program` (ou o primeiro da PAT).
    #[must_use]
    pub fn new(program: Option<u16>) -> Self {
        Self {
            program,
            ..Self::default()
        }
    }

    /// PID do SCTE-35 encontrado na PMT.
    #[must_use]
    pub fn scte_pid(&self) -> Option<u16> {
        self.scte_pid
    }

    /// Último PTS de vídeo visto.
    #[must_use]
    pub fn video_pts(&self) -> Option<u64> {
        self.last_pts
    }

    /// Lê mais bytes do TS (qualquer tamanho; sobras ficam para a próxima chamada).
    pub fn feed(&mut self, data: &[u8]) -> Vec<Cue> {
        let mut out = Vec::new();
        let mut buf = std::mem::take(&mut self.rest);
        buf.extend_from_slice(data);
        let mut i = 0;
        while i + 188 <= buf.len() {
            if buf[i] != 0x47 {
                i += 1;
                continue;
            }
            let p: [u8; 188] = buf[i..i + 188].try_into().unwrap_or([0; 188]);
            self.packet(&p, &mut out);
            i += 188;
        }
        self.rest = buf[i..].to_vec();
        out
    }

    fn packet(&mut self, p: &[u8; 188], out: &mut Vec<Cue>) {
        let pid = pid_of(p);
        let start = p[1] & 0x40 != 0;
        let Some(pl) = payload(p) else { return };
        if pid == 0 && start {
            self.pat(pl);
        } else if Some(pid) == self.pmt_pid && start {
            self.pmt(pl);
        } else if Some(pid) == self.video_pid && start {
            if let Some(pts) = pes_pts(pl) {
                self.last_pts = Some(pts);
            }
        } else if Some(pid) == self.scte_pid {
            self.scte(pl, start, out);
        }
    }

    fn pat(&mut self, pl: &[u8]) {
        let Some(s) = pl.get(1 + usize::from(*pl.first().unwrap_or(&0))..) else {
            return;
        };
        let Some(len) = section_len(s) else { return };
        if s[0] != 0 || s.len() < len || len < 12 {
            return;
        }
        for e in s[8..len - 4].chunks_exact(4) {
            let num = u16::from_be_bytes([e[0], e[1]]);
            let pid = (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]);
            if num != 0 && self.program.is_none_or(|p| p == num) {
                self.pmt_pid = Some(pid);
                return;
            }
        }
    }

    fn pmt(&mut self, pl: &[u8]) {
        let Some(s) = pl.get(1 + usize::from(*pl.first().unwrap_or(&0))..) else {
            return;
        };
        let Some(len) = section_len(s) else { return };
        if s[0] != 2 || s.len() < len || len < 16 {
            return;
        }
        let info_len = (usize::from(s[10] & 0x0F) << 8) | usize::from(s[11]);
        let mut j = 12 + info_len;
        let (mut video, mut scte) = (None, None);
        while j + 5 <= len - 4 {
            let st = s[j];
            let pid = (u16::from(s[j + 1] & 0x1F) << 8) | u16::from(s[j + 2]);
            let es_len = (usize::from(s[j + 3] & 0x0F) << 8) | usize::from(s[j + 4]);
            if VIDEO_TYPES.contains(&st) && video.is_none() {
                video = Some(pid);
            }
            if st == SCTE35_TYPE && scte.is_none() {
                scte = Some(pid);
            }
            j += 5 + es_len;
        }
        self.video_pid = video;
        self.scte_pid = scte;
    }

    fn scte(&mut self, pl: &[u8], start: bool, out: &mut Vec<Cue>) {
        if start {
            let ptr = usize::from(*pl.first().unwrap_or(&0));
            self.section = pl.get(1 + ptr..).map(<[u8]>::to_vec).unwrap_or_default();
        } else if !self.section.is_empty() {
            self.section.extend_from_slice(pl);
        }
        let Some(len) = section_len(&self.section) else {
            return;
        };
        if self.section.len() < len {
            return;
        }
        let sec = std::mem::take(&mut self.section);
        if sec[0] != 0xFC {
            return;
        }
        if let Ok(info) = decode(&sec[..len]) {
            out.push(Cue {
                info,
                video_pts: self.last_pts,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scte35::{encode, packetize, BreakDuration, SpliceCommand, SpliceInsert};

    fn section(table: u8, body: &[u8]) -> Vec<u8> {
        let len = body.len() + 4;
        let mut s = vec![
            table,
            0xB0 | u8::try_from(len >> 8).unwrap(),
            u8::try_from(len & 0xFF).unwrap(),
        ];
        s.extend_from_slice(body);
        let crc = crate::scte35::crc32_mpeg(&s);
        s.extend_from_slice(&crc.to_be_bytes());
        s
    }

    fn psi_packet(pid: u16, sec: &[u8]) -> Vec<u8> {
        let mut p = vec![
            0x47,
            0x40 | u8::try_from(pid >> 8).unwrap(),
            u8::try_from(pid & 0xFF).unwrap(),
            0x10,
            0x00,
        ];
        p.extend_from_slice(sec);
        p.resize(188, 0xFF);
        p
    }

    fn pes_packet(pid: u16, pts: u64) -> Vec<u8> {
        let mut p = vec![
            0x47,
            0x40 | u8::try_from(pid >> 8).unwrap(),
            u8::try_from(pid & 0xFF).unwrap(),
            0x10,
        ];
        p.extend_from_slice(&[0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5]);
        p.push(0x21 | u8::try_from((pts >> 29) & 0x0E).unwrap());
        p.push(u8::try_from((pts >> 22) & 0xFF).unwrap());
        p.push(u8::try_from(((pts >> 14) & 0xFE) | 1).unwrap());
        p.push(u8::try_from((pts >> 7) & 0xFF).unwrap());
        p.push(u8::try_from(((pts << 1) & 0xFE) | 1).unwrap());
        p.resize(188, 0xFF);
        p
    }

    fn stream() -> Vec<u8> {
        // PAT: programa 1 → PMT 0x100
        let pat = section(0x00, &[0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00]);
        // PMT: PCR 0x101; vídeo H.264 0x101, AAC 0x102, SCTE-35 0x1F4
        let pmt = section(
            0x02,
            &[
                0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0x00, 0x1B, 0xE1, 0x01, 0xF0, 0x00, 0x0F, 0xE1,
                0x02, 0xF0, 0x00, 0x86, 0xE1, 0xF4, 0xF0, 0x00,
            ],
        );
        let mut ts = psi_packet(0, &pat);
        ts.extend(psi_packet(0x100, &pmt));
        ts
    }

    #[test]
    fn acha_os_pids_e_le_o_splice_com_o_pts_do_video() {
        let mut w = ScteWatcher::new(None);
        let mut ts = stream();
        ts.extend(pes_packet(0x101, 900_000));
        let info = crate::scte35::SpliceInfo::new(SpliceCommand::Insert(SpliceInsert {
            event_id: 42,
            cancel: false,
            out_of_network: true,
            immediate: false,
            pts_time: Some(1_260_000),
            duration: Some(BreakDuration {
                auto_return: true,
                duration: 30 * 90_000,
            }),
            unique_program_id: 1,
            avail_num: 0,
            avails_expected: 0,
        }));
        let mut cc = 0;
        for pkt in packetize(&encode(&info), 0x1F4, &mut cc) {
            ts.extend_from_slice(&pkt);
        }
        // em pedaços de tamanho qualquer
        let mut cues = Vec::new();
        for part in ts.chunks(100) {
            cues.extend(w.feed(part));
        }
        assert_eq!(w.scte_pid(), Some(0x1F4));
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].info, info);
        assert_eq!(cues[0].video_pts, Some(900_000));
        assert_eq!(pts_delta_ms(900_000, 1_260_000), 4000);
    }

    #[test]
    fn delta_de_pts_com_volta_do_contador() {
        let max = (1u64 << 33) - 1;
        assert_eq!(pts_delta_ms(max - 90 * 999, 90), 1000);
        assert_eq!(pts_delta_ms(1_260_000, 900_000), -4000);
    }

    #[test]
    fn programa_escolhido_e_lixo_ignorado() {
        let mut w = ScteWatcher::new(Some(7));
        let mut ts = vec![0x00, 0x13];
        ts.extend(stream());
        assert!(w.feed(&ts).is_empty());
        // programa 7 não existe: não segue a PMT do programa 1
        assert_eq!(w.scte_pid(), None);
    }
}
