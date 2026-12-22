//! Ajuste do TS na saída do multiplexador para o perfil ISDB-Tb (ADR-007): a saída segue a
//! tabela do mux Hitachi.
//!
//! Trabalha pacote a pacote, no lugar, sem mudar a taxa do TS:
//! - **PMT** reescrita: PCR no PID configurado, áudio AAC declarado como LATM (0x11),
//!   `stream_identifier` (component tag) por componente e sem o descritor "HDMV";
//! - **PCR em PID próprio**: onde o vídeo trazia um PCR (a cada 35 ms, ADR-006) entra um
//!   pacote só de PCR com o mesmo valor; o pacote de vídeo, sem o PCR, vai para o próximo
//!   lugar livre (mesma ordem, mesmo contador);
//! - **áudio AAC em LATM**: cada PES de áudio tem os quadros ADTS reescritos em LOAS
//!   (`AudioMuxElement` com `StreamMuxConfig` em todo quadro).
//!
//! Os pacotes novos ocupam o lugar dos pacotes originais de áudio e dos nulos (a validação
//! garante 10 % de folga na taxa do TS, ADR-006).

// Empacotamento de campos de bits em bytes: truncar é o objetivo (cada valor já foi
// limitado ao tamanho do campo antes).
#![allow(clippy::cast_possible_truncation, clippy::many_single_char_names)]

use std::collections::{HashMap, VecDeque};

use crate::scte35::crc32_mpeg;

const NULL_PID: u16 = 0x1FFF;

/// O que ajustar num canal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixConfig {
    /// PID da PMT do serviço.
    pub pmt_pid: u16,
    /// PID de onde vem o PCR (o vídeo, no `mpegtsmux`).
    pub video_pid: u16,
    /// PCR declarado na PMT; diferente do vídeo = pacotes só de PCR nesse PID.
    pub pcr_pid: u16,
    /// PIDs de áudio AAC que saem em LATM.
    pub latm_pids: Vec<u16>,
    /// Component tag de cada PID.
    pub component_tags: Vec<(u16, u8)>,
    /// Taxa constante do TS, em bit/s (para dimensionar e conferir).
    pub bitrate_bps: u64,
    /// PID da legenda ABNT gerada do CC1 do vídeo (tag em `component_tags`).
    pub caption_pid: Option<u16>,
}

/// Estado do ajuste de um canal.
#[derive(Debug)]
pub struct TsFix {
    cfg: FixConfig,
    tags: HashMap<u16, u8>,
    pmt_in: Vec<u8>,
    pmt_out: Option<[u8; 188]>,
    pmt_cc: u8,
    pes: HashMap<u16, Vec<u8>>,
    cc: HashMap<u16, u8>,
    queue: VecDeque<[u8; 188]>,
    video_queue: VecDeque<[u8; 188]>,
    captions: Option<crate::abnt_cc::Generator>,
    video_pes: Vec<u8>,
    /// Pacotes de áudio esperando lugar (para métrica e testes).
    pub max_queue: usize,
}

fn pid_of(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

fn payload_offset(p: &[u8]) -> Option<usize> {
    match (p[3] >> 4) & 3 {
        1 => Some(4),
        3 => {
            let off = 5 + usize::from(p[4]);
            (off < 188).then_some(off)
        }
        _ => None,
    }
}

/// PCR (27 MHz) do campo de adaptação, se houver.
fn pcr_of(p: &[u8]) -> Option<u64> {
    if (p[3] >> 4) & 2 == 0 || p[4] < 7 || p[5] & 0x10 == 0 {
        return None;
    }
    let b = &p[6..12];
    let base = (u64::from(b[0]) << 25)
        | (u64::from(b[1]) << 17)
        | (u64::from(b[2]) << 9)
        | (u64::from(b[3]) << 1)
        | (u64::from(b[4]) >> 7);
    let ext = (u64::from(b[4] & 1) << 8) | u64::from(b[5]);
    Some(base * 300 + ext)
}

/// Pacote só com campo de adaptação e PCR.
#[must_use]
pub fn pcr_packet(pid: u16, pcr: u64) -> [u8; 188] {
    let mut p = [0xFFu8; 188];
    p[0] = 0x47;
    p[1] = ((pid >> 8) as u8) & 0x1F;
    p[2] = pid as u8;
    p[3] = 0x20; // só adaptação; o contador não anda
    p[4] = 183;
    p[5] = 0x10;
    let base = (pcr / 300) % (1 << 33);
    let ext = pcr % 300;
    p[6] = (base >> 25) as u8;
    p[7] = (base >> 17) as u8;
    p[8] = (base >> 9) as u8;
    p[9] = (base >> 1) as u8;
    p[10] = (((base & 1) as u8) << 7) | 0x7E | ((ext >> 8) as u8 & 1);
    p[11] = ext as u8;
    p
}

/// Quebra uma seção ou PES em pacotes TS; o último é completado com campo de adaptação.
fn packetize(pid: u16, cc: &mut u8, data: &[u8], pointer_field: bool) -> Vec<[u8; 188]> {
    let mut out = Vec::new();
    let mut body = Vec::with_capacity(data.len() + 1);
    if pointer_field {
        body.push(0);
    }
    body.extend_from_slice(data);
    let mut rest = &body[..];
    let mut first = true;
    while !rest.is_empty() || first {
        let mut p = [0xFFu8; 188];
        p[0] = 0x47;
        p[1] = (if first { 0x40 } else { 0 }) | (((pid >> 8) as u8) & 0x1F);
        p[2] = pid as u8;
        let take = rest.len().min(184);
        if take == 184 {
            p[3] = 0x10 | (*cc & 0x0F);
            p[4..].copy_from_slice(&rest[..184]);
        } else if pointer_field {
            // seção: o resto do pacote fica com 0xFF (preenchimento de seção)
            p[3] = 0x10 | (*cc & 0x0F);
            p[4..4 + take].copy_from_slice(&rest[..take]);
        } else {
            // PES: completa com campo de adaptação
            let af = 184 - take; // bytes de campo de adaptação, incluindo o de tamanho
            p[3] = 0x30 | (*cc & 0x0F);
            p[4] = (af - 1) as u8;
            if af > 1 {
                p[5] = 0x00;
            }
            p[4 + af..].copy_from_slice(&rest[..take]);
        }
        *cc = (*cc + 1) & 0x0F;
        rest = &rest[take..];
        first = false;
        out.push(p);
    }
    out
}

// ------------------------------------------------------------------------- bits

struct BitWriter {
    buf: Vec<u8>,
    bits: u32,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            bits: 0,
        }
    }
    fn put(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            if self.bits % 8 == 0 {
                self.buf.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            let last = self.buf.len() - 1;
            self.buf[last] |= bit << (7 - (self.bits % 8));
            self.bits += 1;
        }
    }
    fn finish(self) -> Vec<u8> {
        self.buf
    }
}

// ------------------------------------------------------------------------- AAC

/// Quadro AAC tirado do ADTS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AacFrame {
    /// audioObjectType (2 = AAC-LC; HE-AAC no ADTS aparece como 2, com SBR implícito).
    pub object_type: u8,
    /// Índice da taxa de amostragem.
    pub sampling_index: u8,
    /// Configuração de canais.
    pub channels: u8,
    /// Dados brutos do quadro (sem cabeçalho ADTS).
    pub raw: Vec<u8>,
}

/// Quadros ADTS de um trecho de áudio; para no primeiro cabeçalho inválido.
#[must_use]
pub fn parse_adts(mut data: &[u8]) -> Vec<AacFrame> {
    let mut out = Vec::new();
    while data.len() >= 7 && data[0] == 0xFF && data[1] & 0xF0 == 0xF0 {
        let protection_absent = data[1] & 1 == 1;
        let object_type = ((data[2] >> 6) & 3) + 1;
        let sampling_index = (data[2] >> 2) & 0x0F;
        let channels = ((data[2] & 1) << 2) | (data[3] >> 6);
        let len = (usize::from(data[3] & 3) << 11)
            | (usize::from(data[4]) << 3)
            | (usize::from(data[5]) >> 5);
        let header = if protection_absent { 7 } else { 9 };
        if len < header || len > data.len() || data[6] & 3 != 0 {
            break; // mais de um bloco por quadro não acontece no fdk/avenc; para por segurança
        }
        out.push(AacFrame {
            object_type,
            sampling_index,
            channels,
            raw: data[header..len].to_vec(),
        });
        data = &data[len..];
    }
    out
}

/// Quadro LOAS (`AudioSyncStream`) com `StreamMuxConfig` em todo quadro, como no ISDB-Tb.
#[must_use]
pub fn loas_frame(f: &AacFrame) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put(0, 1); // useSameStreamMux = 0: a configuração vai junto
                 // StreamMuxConfig
    w.put(0, 1); // audioMuxVersion
    w.put(1, 1); // allStreamsSameTimeFraming
    w.put(0, 6); // numSubFrames
    w.put(0, 4); // numProgram
    w.put(0, 3); // numLayer
                 // AudioSpecificConfig
    w.put(u32::from(f.object_type), 5);
    w.put(u32::from(f.sampling_index), 4);
    w.put(u32::from(f.channels), 4);
    w.put(0, 1); // frameLengthFlag (1024)
    w.put(0, 1); // dependsOnCoreCoder
    w.put(0, 1); // extensionFlag
    w.put(0, 3); // frameLengthType = 0
    w.put(0xFF, 8); // latmBufferFullness
    w.put(0, 1); // otherDataPresent
    w.put(0, 1); // crcCheckPresent
                 // PayloadLengthInfo
    let mut n = f.raw.len();
    while n >= 255 {
        w.put(255, 8);
        n -= 255;
    }
    w.put(n as u32, 8);
    for b in &f.raw {
        w.put(u32::from(*b), 8);
    }
    let element = w.finish();
    let mut out = Vec::with_capacity(element.len() + 3);
    let len = element.len();
    out.push(0x56);
    out.push(0xE0 | ((len >> 8) as u8 & 0x1F));
    out.push(len as u8);
    out.extend_from_slice(&element);
    out
}

/// PES de áudio com o conteúdo ADTS trocado por LOAS; `None` se não for um PES AAC.
#[must_use]
pub fn pes_adts_to_loas(pes: &[u8]) -> Option<Vec<u8>> {
    if pes.len() < 9 || pes[..3] != [0, 0, 1] {
        return None;
    }
    let header_len = 9 + usize::from(pes[8]);
    let frames = parse_adts(pes.get(header_len..)?);
    if frames.is_empty() {
        return None;
    }
    let mut out = pes[..header_len].to_vec();
    for f in &frames {
        out.extend_from_slice(&loas_frame(f));
    }
    let pes_len = out.len() - 6;
    if pes_len > 0xFFFF {
        return None;
    }
    out[4] = (pes_len >> 8) as u8;
    out[5] = pes_len as u8;
    Some(out)
}

// ------------------------------------------------------------------------- PMT

fn rewrite_pmt(section: &[u8], cfg: &FixConfig, tags: &HashMap<u16, u8>) -> Option<Vec<u8>> {
    if section.len() < 16 || section[0] != 0x02 {
        return None;
    }
    let sec_len = (usize::from(section[1] & 0x0F) << 8) | usize::from(section[2]);
    let end = 3 + sec_len - 4; // sem o CRC
    if section.len() < end + 4 {
        return None;
    }
    let prog_info_len = (usize::from(section[10] & 0x0F) << 8) | usize::from(section[11]);
    // 0 tabela · 1-2 tamanho · 3-4 programa · 5 versão · 6-7 seções · 8-9 PCR · 10-11 info
    let mut out = section[..8].to_vec();
    out.push(0xE0 | (((cfg.pcr_pid >> 8) as u8) & 0x1F));
    out.push(cfg.pcr_pid as u8);
    out.extend_from_slice(&section[10..12 + prog_info_len]);
    let mut i = 12 + prog_info_len;
    while i + 5 <= end {
        let mut stream_type = section[i];
        let pid = (u16::from(section[i + 1] & 0x1F) << 8) | u16::from(section[i + 2]);
        let es_len = (usize::from(section[i + 3] & 0x0F) << 8) | usize::from(section[i + 4]);
        let descs = &section[i + 5..(i + 5 + es_len).min(end)];
        if Some(pid) == cfg.caption_pid {
            i += 5 + es_len;
            continue;
        }
        if cfg.latm_pids.contains(&pid) {
            stream_type = 0x11;
        }
        let mut new_descs = Vec::new();
        if let Some(tag) = tags.get(&pid) {
            new_descs.extend_from_slice(&[0x52, 1, *tag]);
        }
        let mut j = 0;
        while j + 2 <= descs.len() {
            let (t, l) = (descs[j], usize::from(descs[j + 1]));
            let d = &descs[j..(j + 2 + l).min(descs.len())];
            let hdmv = t == 0x05 && d.len() >= 6 && &d[2..6] == b"HDMV";
            let tag_replaced = t == 0x52 && tags.contains_key(&pid);
            if !hdmv && !tag_replaced {
                new_descs.extend_from_slice(d);
            }
            j += 2 + l;
        }
        out.push(stream_type);
        out.push(0xE0 | (((pid >> 8) as u8) & 0x1F));
        out.push(pid as u8);
        out.push(0xF0 | ((new_descs.len() >> 8) as u8 & 0x0F));
        out.push(new_descs.len() as u8);
        out.extend_from_slice(&new_descs);
        i += 5 + es_len;
    }
    if let Some(cc) = cfg.caption_pid {
        // legenda: PES privado com o component tag, como na tabela da Hitachi
        if !out.is_empty() {
            out.extend_from_slice(&[0x06, 0xE0 | ((cc >> 8) as u8 & 0x1F), cc as u8, 0xF0]);
            match tags.get(&cc) {
                Some(tag) => out.extend_from_slice(&[3, 0x52, 1, *tag]),
                None => out.push(0),
            }
        }
    }
    let new_len = out.len() - 3 + 4;
    out[1] = (out[1] & 0xF0) | ((new_len >> 8) as u8 & 0x0F);
    out[2] = new_len as u8;
    let crc = crc32_mpeg(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    Some(out)
}

// ------------------------------------------------------------------------- TsFix

impl TsFix {
    /// Ajuste novo.
    #[must_use]
    pub fn new(cfg: FixConfig) -> Self {
        let tags: HashMap<u16, u8> = cfg.component_tags.iter().copied().collect();
        let captions = cfg.caption_pid.map(|pid| {
            let tag = tags.get(&pid).copied().unwrap_or(0x30);
            crate::abnt_cc::Generator::new(crate::abnt_cc::Plane::from_component_tag(tag))
        });
        let mut fix = Self {
            cfg,
            tags,
            pmt_in: Vec::new(),
            pmt_out: None,
            pmt_cc: 0,
            pes: HashMap::new(),
            cc: HashMap::new(),
            queue: VecDeque::new(),
            video_queue: VecDeque::new(),
            captions: None,
            video_pes: Vec::new(),
            max_queue: 0,
        };
        fix.captions = captions;
        fix
    }

    /// Junta o PES de vídeo; no início do próximo, tira dele a legenda.
    fn video_for_captions(&mut self, p: &[u8]) {
        let Some(off) = payload_offset(p) else {
            return;
        };
        if p[1] & 0x40 != 0 {
            let done = std::mem::take(&mut self.video_pes);
            if let (Some(g), Some(pid)) = (self.captions.as_mut(), self.cfg.caption_pid) {
                for pes in g.video_pes(&done) {
                    let cc = self.cc.entry(pid).or_insert(0);
                    self.queue.extend(packetize(pid, cc, &pes, false));
                }
            }
        }
        // só o começo do PES interessa (a SEI vem antes da imagem)
        if self.video_pes.len() < 4096 && (p[1] & 0x40 != 0 || !self.video_pes.is_empty()) {
            self.video_pes.extend_from_slice(&p[off..]);
        }
    }

    fn dedicated_pcr(&self) -> bool {
        self.cfg.pcr_pid != self.cfg.video_pid
    }

    /// Lugar livre (nulo ou áudio original): vídeo atrasado, senão áudio, senão nulo.
    fn fill_slot(&mut self, p: &mut [u8]) {
        if let Some(v) = self.video_queue.pop_front() {
            p.copy_from_slice(&v);
        } else if let Some(a) = self.queue.pop_front() {
            p.copy_from_slice(&a);
        } else {
            p.copy_from_slice(&crate::mpts::null_packet());
        }
    }

    /// Vídeo com PCR dedicado: o lugar do pacote com PCR fica com o pacote só de PCR.
    fn video_packet(&mut self, p: &mut [u8]) {
        let mut v: [u8; 188] = [0; 188];
        v.copy_from_slice(p);
        if let Some(pcr) = pcr_of(&v) {
            v[5] &= !0x10; // sem PCR; os 6 bytes viram preenchimento
            v[6..12].fill(0xFF);
            self.video_queue.push_back(v);
            p.copy_from_slice(&pcr_packet(self.cfg.pcr_pid, pcr));
        } else if !self.video_queue.is_empty() {
            self.video_queue.push_back(v);
            if let Some(front) = self.video_queue.pop_front() {
                p.copy_from_slice(&front);
            }
        }
        self.max_queue = self
            .max_queue
            .max(self.video_queue.len() + self.queue.len());
    }

    fn flush_pes(&mut self, pid: u16) {
        let Some(pes) = self.pes.remove(&pid) else {
            return;
        };
        let data = pes_adts_to_loas(&pes).unwrap_or(pes);
        let cc = self.cc.entry(pid).or_insert(0);
        self.queue.extend(packetize(pid, cc, &data, false));
        self.max_queue = self.max_queue.max(self.queue.len());
    }

    fn audio_packet(&mut self, pid: u16, p: &[u8]) {
        let Some(off) = payload_offset(p) else {
            return;
        };
        if p[1] & 0x40 != 0 {
            self.flush_pes(pid);
            self.pes.insert(pid, p[off..].to_vec());
        } else if let Some(buf) = self.pes.get_mut(&pid) {
            buf.extend_from_slice(&p[off..]);
        }
    }

    fn pmt_packet(&mut self, p: &mut [u8]) {
        let Some(off) = payload_offset(p) else {
            return;
        };
        if p[1] & 0x40 != 0 {
            let pointer = usize::from(p[off]);
            let start = off + 1 + pointer;
            if start >= 188 {
                return;
            }
            let sec = &p[start..];
            let len = 3 + ((usize::from(sec[1] & 0x0F) << 8) | usize::from(sec[2]));
            if len <= sec.len() && crc32_mpeg(&sec[..len]) == 0 && sec[..len] != self.pmt_in[..] {
                self.pmt_in = sec[..len].to_vec();
                self.pmt_out = rewrite_pmt(&self.pmt_in, &self.cfg, &self.tags).and_then(|s| {
                    let mut cc = 0;
                    let pk = packetize(self.cfg.pmt_pid, &mut cc, &s, true);
                    (pk.len() == 1).then(|| pk[0])
                });
            }
        }
        if let Some(mut out) = self.pmt_out {
            out[3] = (out[3] & 0xF0) | self.pmt_cc;
            self.pmt_cc = (self.pmt_cc + 1) & 0x0F;
            p.copy_from_slice(&out);
        }
    }

    /// Ajusta um trecho do TS no lugar; o tamanho tem de ser múltiplo de 188.
    pub fn process(&mut self, data: &mut [u8]) {
        for p in data.chunks_exact_mut(188) {
            if p[0] != 0x47 {
                continue;
            }
            let pid = pid_of(p);
            if pid == NULL_PID {
                self.fill_slot(p);
            } else if self.cfg.latm_pids.contains(&pid) {
                let original = p.to_vec();
                self.audio_packet(pid, &original);
                self.fill_slot(p);
            } else if pid == self.cfg.pmt_pid {
                self.pmt_packet(p);
            } else if pid == self.cfg.video_pid {
                if self.captions.is_some() {
                    self.video_for_captions(p);
                }
                if self.dedicated_pcr() {
                    self.video_packet(p);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn pmt_section(pcr: u16, es: &[(u8, u16, &[u8])]) -> Vec<u8> {
        let mut s = vec![0x02, 0, 0, 0x20, 0x20, 0xC1, 0, 0];
        s.push(0xE0 | (pcr >> 8) as u8);
        s.push(pcr as u8);
        s.extend_from_slice(&[0xF0, 0]);
        for (t, pid, d) in es {
            s.push(*t);
            s.push(0xE0 | (pid >> 8) as u8);
            s.push(*pid as u8);
            s.push(0xF0);
            s.push(d.len() as u8);
            s.extend_from_slice(d);
        }
        let len = s.len() - 3 + 4;
        s[1] = 0xB0 | (len >> 8) as u8;
        s[2] = len as u8;
        let crc = crc32_mpeg(&s);
        s.extend_from_slice(&crc.to_be_bytes());
        s
    }

    fn hd() -> FixConfig {
        FixConfig {
            pmt_pid: 257,
            video_pid: 273,
            pcr_pid: 768,
            latm_pids: vec![274, 275],
            component_tags: vec![(273, 0x00), (274, 0x10), (275, 0x11)],
            bitrate_bps: 2_000_000,
            caption_pid: None,
        }
    }

    fn adts(raw: &[u8]) -> Vec<u8> {
        // AAC-LC, 48 kHz (3), estéreo, sem CRC
        let len = raw.len() + 7;
        let mut h = vec![
            0xFF,
            0xF1,
            (1 << 6) | (3 << 2),
            (2 << 6) | ((len >> 11) as u8 & 3),
        ];
        h.push((len >> 3) as u8);
        h.push(((len as u8 & 7) << 5) | 0x1F);
        h.push(0xFC);
        h.extend_from_slice(raw);
        h
    }

    /// Lê o quadro LOAS de volta (o que um receptor faz).
    fn read_loas(f: &[u8]) -> (u8, u8, u8, Vec<u8>) {
        assert_eq!(
            (u16::from(f[0]) << 3) | u16::from(f[1] >> 5),
            0x2B7,
            "sincronismo LOAS"
        );
        let len = (usize::from(f[1] & 0x1F) << 8) | usize::from(f[2]);
        let e = &f[3..3 + len];
        let mut pos = 0usize;
        let mut get = |n: u32| {
            let mut v = 0u32;
            for _ in 0..n {
                v = (v << 1) | u32::from((e[pos / 8] >> (7 - pos % 8)) & 1);
                pos += 1;
            }
            v
        };
        assert_eq!(get(1), 0, "useSameStreamMux");
        assert_eq!(get(1), 0, "audioMuxVersion");
        assert_eq!(get(1), 1);
        assert_eq!(get(6), 0);
        assert_eq!(get(4), 0);
        assert_eq!(get(3), 0);
        let aot = get(5) as u8;
        let sf = get(4) as u8;
        let ch = get(4) as u8;
        get(3);
        assert_eq!(get(3), 0, "frameLengthType");
        get(8);
        get(2);
        let mut n = 0usize;
        loop {
            let b = get(8) as usize;
            n += b;
            if b != 255 {
                break;
            }
        }
        let raw = (0..n).map(|_| get(8) as u8).collect();
        (aot, sf, ch, raw)
    }

    #[test]
    fn adts_vira_loas_com_a_mesma_configuracao_e_os_mesmos_dados() {
        let raw: Vec<u8> = (0..300u32).map(|i| (i * 7) as u8).collect();
        let frames = parse_adts(&[adts(&raw), adts(&raw[..40])].concat());
        assert_eq!(frames.len(), 2);
        assert_eq!(
            (
                frames[0].object_type,
                frames[0].sampling_index,
                frames[0].channels
            ),
            (2, 3, 2)
        );
        let (aot, sf, ch, back) = read_loas(&loas_frame(&frames[0]));
        assert_eq!((aot, sf, ch), (2, 3, 2));
        assert_eq!(
            back, raw,
            "quadro de 300 bytes passa pelo tamanho em dois bytes (255 + 45)"
        );
        assert_eq!(read_loas(&loas_frame(&frames[1])).3, raw[..40]);
    }

    #[test]
    fn pes_de_audio_troca_o_conteudo_e_acerta_o_tamanho() {
        let raw = vec![0x21u8; 100];
        let mut pes = vec![0, 0, 1, 0xC0, 0, 0, 0x81, 0x80, 5, 0x21, 0, 1, 0, 1];
        pes.extend_from_slice(&adts(&raw));
        pes[4] = ((pes.len() - 6) >> 8) as u8;
        pes[5] = (pes.len() - 6) as u8;
        let out = pes_adts_to_loas(&pes).unwrap();
        assert_eq!(out[..4], pes[..4]);
        assert_eq!(out[6..14], pes[6..14], "cabeçalho e PTS iguais");
        assert_eq!(
            usize::from(out[4]) << 8 | usize::from(out[5]),
            out.len() - 6
        );
        assert_eq!(read_loas(&out[14..]).3, raw);
    }

    #[test]
    fn pmt_segue_a_tabela_da_hitachi() {
        let hdmv: &[u8] = &[0x05, 0x08, b'H', b'D', b'M', b'V', 0xFF, 0x1B, 0x44, 0x3F];
        let sec = pmt_section(
            273,
            &[
                (0x1B, 273, hdmv),
                (0x0F, 274, &[]),
                (0x0F, 275, &[]),
                (0x86, 500, &[]),
            ],
        );
        let cfg = hd();
        let tags = cfg.component_tags.iter().copied().collect();
        let out = rewrite_pmt(&sec, &cfg, &tags).unwrap();
        assert_eq!(crc32_mpeg(&out), 0, "CRC certo");
        assert_eq!(
            (u16::from(out[8] & 0x1F) << 8) | u16::from(out[9]),
            768,
            "PCR no PID próprio"
        );
        let es = &out[12..out.len() - 4];
        // vídeo: só o stream_identifier 0x00, sem HDMV
        assert_eq!(&es[..8], &[0x1B, 0xE1, 0x11, 0xF0, 3, 0x52, 1, 0x00]);
        // áudios: LATM (0x11) e tags 0x10 e 0x11
        assert_eq!(&es[8..16], &[0x11, 0xE1, 0x12, 0xF0, 3, 0x52, 1, 0x10]);
        assert_eq!(&es[16..24], &[0x11, 0xE1, 0x13, 0xF0, 3, 0x52, 1, 0x11]);
        // componente que a configuração não cita fica como veio
        assert_eq!(&es[24..29], &[0x86, 0xE1, 0xF4, 0xF0, 0]);
    }

    fn ts_packet(pid: u16, pusi: bool, cc: u8, payload: &[u8]) -> [u8; 188] {
        let mut p = [0xFFu8; 188];
        p[0] = 0x47;
        p[1] = (if pusi { 0x40 } else { 0 }) | (pid >> 8) as u8;
        p[2] = pid as u8;
        p[3] = 0x10 | cc;
        p[4..4 + payload.len()].copy_from_slice(payload);
        p
    }

    #[test]
    fn pcr_sai_no_pid_proprio_no_lugar_e_com_o_valor_do_pcr_do_video() {
        let mut fix = TsFix::new(hd());
        // vídeo: pacote com PCR a cada 10 pacotes, entre eles vídeo comum e um nulo
        let mut ts = Vec::new();
        let mut expected = Vec::new();
        for k in 0..5u64 {
            let mut v = pcr_packet(273, 1_000_000 + k * 945_000); // 35 ms
            v[3] = 0x30 | ((k as u8 * 9) & 0x0F);
            expected.push((ts.len() / 188, 1_000_000 + k * 945_000));
            ts.extend_from_slice(&v);
            for i in 0..8u8 {
                ts.extend_from_slice(&ts_packet(
                    273,
                    false,
                    (k as u8 * 9 + 1 + i) & 0x0F,
                    &[k as u8, i],
                ));
            }
            ts.extend_from_slice(&crate::mpts::null_packet());
        }
        let before = ts.len();
        fix.process(&mut ts);
        assert_eq!(ts.len(), before);
        let pcrs: Vec<(usize, u64)> = ts
            .chunks(188)
            .enumerate()
            .filter(|(_, p)| pid_of(p) == 768)
            .map(|(i, p)| (i, pcr_of(p).unwrap()))
            .collect();
        assert_eq!(
            pcrs, expected,
            "mesma posição e mesmo valor do PCR do vídeo"
        );
        // todo o vídeo continua lá, na ordem, sem PCR (o PCR agora é do PID 768)
        let video: Vec<&[u8]> = ts.chunks(188).filter(|p| pid_of(p) == 273).collect();
        assert_eq!(video.len(), 5 * 9);
        assert!(video.iter().all(|p| pcr_of(p).is_none()));
        for w in video.windows(2) {
            assert_eq!(
                w[1][3] & 0x0F,
                (w[0][3] + 1) & 0x0F,
                "contador de continuidade em ordem"
            );
        }
        // o campo de adaptação que tinha o PCR virou preenchimento válido (0xFF)
        assert!(video[0][6..12].iter().all(|b| *b == 0xFF));
    }

    #[test]
    fn audio_sai_em_latm_sem_mudar_o_tamanho_do_ts() {
        let mut fix = TsFix::new(FixConfig {
            pcr_pid: 273,
            ..hd()
        });
        let raw = vec![0x55u8; 150];
        let mut pes = vec![0, 0, 1, 0xC0, 0, 0, 0x81, 0x80, 5, 0x21, 0, 1, 0, 1];
        for _ in 0..3 {
            pes.extend_from_slice(&adts(&raw));
        }
        let l = pes.len() - 6;
        pes[4] = (l >> 8) as u8;
        pes[5] = l as u8;
        let mut cc = 0;
        let mut ts: Vec<u8> = Vec::new();
        for round in 0..2 {
            for p in packetize(274, &mut cc, &pes, false) {
                ts.extend_from_slice(&p);
            }
            for _ in 0..6 {
                ts.extend_from_slice(&crate::mpts::null_packet());
            }
            let _ = round;
        }
        let before = ts.len();
        fix.process(&mut ts);
        assert_eq!(ts.len(), before);
        // junta o primeiro PES que saiu no PID 274
        let mut out = Vec::new();
        for p in ts.chunks(188).filter(|p| pid_of(p) == 274) {
            let off = payload_offset(p).unwrap();
            if p[1] & 0x40 != 0 && !out.is_empty() {
                break;
            }
            out.extend_from_slice(&p[off..]);
        }
        assert_eq!(&out[..3], &[0, 0, 1]);
        let mut pos = 14;
        for _ in 0..3 {
            let len = 3 + ((usize::from(out[pos + 1] & 0x1F) << 8) | usize::from(out[pos + 2]));
            assert_eq!(read_loas(&out[pos..pos + len]).3, raw);
            pos += len;
        }
        // contador de continuidade sem saltos no PID de áudio
        let ccs: Vec<u8> = ts
            .chunks(188)
            .filter(|p| pid_of(p) == 274)
            .map(|p| p[3] & 0x0F)
            .collect();
        for w in ccs.windows(2) {
            assert_eq!(w[1], (w[0] + 1) & 0x0F);
        }
    }

    #[test]
    fn pmt_no_ts_e_trocada_pela_reescrita() {
        let mut fix = TsFix::new(hd());
        let sec = pmt_section(273, &[(0x1B, 273, &[]), (0x0F, 274, &[])]);
        let mut payload = vec![0u8];
        payload.extend_from_slice(&sec);
        let mut ts = ts_packet(257, true, 5, &payload).to_vec();
        fix.process(&mut ts);
        let out = &ts[5..];
        let len = 3 + ((usize::from(out[1] & 0x0F) << 8) | usize::from(out[2]));
        assert_eq!(crc32_mpeg(&out[..len]), 0);
        assert_eq!((u16::from(out[8] & 0x1F) << 8) | u16::from(out[9]), 768);
        assert!(out[12..len].windows(3).any(|w| w == [0x52, 1, 0x10]));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod caption_tests {
    use super::*;
    use crate::abnt_cc::tests::video_pes_with_cc;
    use crate::cea608::rollup_line;

    fn ts(pid: u16, data: &[u8], cc: &mut u8, section: bool) -> Vec<[u8; 188]> {
        packetize(pid, cc, data, section)
    }

    #[test]
    fn legenda_abnt_sai_no_pid_proprio_e_entra_na_pmt() {
        let cfg = FixConfig {
            pmt_pid: 257,
            video_pid: 273,
            pcr_pid: 273,
            latm_pids: vec![],
            component_tags: vec![(278, 0x30)],
            bitrate_bps: 2_000_000,
            caption_pid: Some(278),
        };
        let mut fix = TsFix::new(cfg);
        // PMT do mpegtsmux: só o vídeo
        let mut s = vec![
            0x02, 0, 0, 0x20, 0x20, 0xC1, 0, 0, 0xE1, 0x11, 0xF0, 0, 0x1B, 0xE1, 0x11, 0xF0, 0,
        ];
        let l = s.len() - 3 + 4;
        s[2] = l as u8;
        let crc = crc32_mpeg(&s);
        s.extend_from_slice(&crc.to_be_bytes());
        let (mut ccv, mut ccp) = (0, 0);
        let mut stream: Vec<[u8; 188]> = ts(257, &s, &mut ccp, true);
        let mut pts = 90_000;
        let mut line = rollup_line("OLA");
        line.extend(std::iter::repeat_n([0x80, 0x80], 40));
        for pair in line {
            stream.extend(ts(273, &video_pes_with_cc(pts, &[pair]), &mut ccv, false));
            stream.extend(std::iter::repeat_n(crate::mpts::null_packet(), 3));
            pts += 3003;
        }
        stream.extend(ts(257, &s, &mut ccp, true));
        let mut data: Vec<u8> = stream.concat();
        let before = data.len();
        fix.process(&mut data);
        assert_eq!(data.len(), before, "o tamanho do TS não muda");

        let packets: Vec<&[u8]> = data.chunks(188).collect();
        // PMT nova: legenda com stream_type 6 e tag 0x30
        let pmt = packets.iter().rev().find(|p| pid_of(p) == 257).unwrap();
        let sec = &pmt[5..];
        let len = 3 + ((usize::from(sec[1] & 0x0F) << 8) | usize::from(sec[2]));
        assert_eq!(crc32_mpeg(&sec[..len]), 0);
        assert!(sec[..len]
            .windows(9)
            .any(|w| w == [0x06, 0xE1, 0x16, 0xF0, 3, 0x52, 1, 0x30, w[8]]));
        // PES de legenda: contínuos e completos
        let cap: Vec<&&[u8]> = packets.iter().filter(|p| pid_of(p) == 278).collect();
        assert!(!cap.is_empty(), "saiu legenda");
        let mut pes_list: Vec<Vec<u8>> = Vec::new();
        for (i, p) in cap.iter().enumerate() {
            assert_eq!(p[3] & 0x0F, (i & 0x0F) as u8, "contador de continuidade");
            let off = payload_offset(p).unwrap();
            if p[1] & 0x40 != 0 {
                pes_list.push(Vec::new());
            }
            pes_list.last_mut().unwrap().extend_from_slice(&p[off..]);
        }
        let groups: Vec<u8> = pes_list.iter().map(|p| p[17] >> 2).collect();
        assert_eq!(groups[0], 0, "primeiro a gestão");
        assert!(groups.contains(&1), "e depois o texto");
        for p in &pes_list {
            assert_eq!(usize::from(p[4]) << 8 | usize::from(p[5]), p.len() - 6);
            assert_eq!(crate::abnt_cc::crc16(&p[17..]), 0);
        }
        let last = pes_list.iter().rev().find(|p| p[17] >> 2 == 1).unwrap();
        assert!(last.windows(3).any(|w| w == b"OLA"));
    }
}
