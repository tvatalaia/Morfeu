//! Re-mux de BTS do ISDB-Tb para retransmissora (ADR-009, `docs/02-arquitetura/REMUX_BTS.md`).
//!
//! H1, re-mux leve: no BTS que chega (pacotes de 204 bytes), troca só a NIT do novo canal
//! (frequência pelo canal físico, código de área, canal virtual, nome do TS e da rede), sem
//! mudar a quantidade, a ordem, a camada nem o contador dos pacotes. O IIP e as outras tabelas
//! passam iguais. A paridade Reed-Solomon (204,196) é recalculada onde houve mudança, quando a
//! entrada a traz.

// Campos de bits das tabelas e do BTS: truncar é o objetivo.
#![allow(clippy::cast_possible_truncation)]

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

/// Tamanho do pacote do BTS.
pub const BTS: usize = 204;
/// PID da NIT.
pub const NIT_PID: u16 = 0x0010;
/// PID dos pacotes nulos.
pub const NULL_PID: u16 = 0x1FFF;
/// Camada no `layer_indicator`: 0 nulo (não vai ao ar), 1 A, 2 B, 3 C, 4 dados AC, 8 IIP.
pub const LAYER_IIP: u8 = 8;

// ------------------------------------------------------------------ campos do pacote

/// PID de um pacote.
#[must_use]
pub fn pid(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

/// Camada (`layer_indicator`) de um pacote de 204 bytes.
#[must_use]
pub fn layer(p: &[u8]) -> u8 {
    p[189] >> 4
}

/// Contador TSP (13 bits) de um pacote de 204 bytes.
#[must_use]
pub fn tsp_counter(p: &[u8]) -> u16 {
    (u16::from(p[190] & 0x1F) << 8) | u16::from(p[191])
}

/// Primeiro pacote do quadro.
#[must_use]
pub fn frame_head(p: &[u8]) -> bool {
    p[188] & 0x02 != 0
}

// ------------------------------------------------------------------ Reed-Solomon (204,196)

struct Gf {
    exp: [u8; 512],
    log: [u8; 256],
}

fn gf() -> &'static Gf {
    static T: std::sync::OnceLock<Gf> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for (i, e) in exp.iter_mut().take(255).enumerate() {
            *e = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11D;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        Gf { exp, log }
    })
}

fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let t = gf();
    t.exp[usize::from(t.log[usize::from(a)]) + usize::from(t.log[usize::from(b)])]
}

/// Polinômio gerador g(x) = (x − α⁰)…(x − α⁷), do termo de maior grau ao menor.
fn generator() -> &'static [u8; 9] {
    static G: std::sync::OnceLock<[u8; 9]> = std::sync::OnceLock::new();
    G.get_or_init(|| {
        let mut g = vec![1u8];
        for i in 0..8 {
            let root = gf().exp[i];
            let mut next = vec![0u8; g.len() + 1];
            for (k, c) in g.iter().enumerate() {
                next[k] ^= *c;
                next[k + 1] ^= mul(*c, root);
            }
            g = next;
        }
        let mut a = [0u8; 9];
        a.copy_from_slice(&g);
        a
    })
}

/// Paridade (8 bytes) dos 196 primeiros bytes do pacote.
#[must_use]
pub fn parity(first196: &[u8]) -> [u8; 8] {
    let g = generator();
    let mut r = [0u8; 8];
    for &b in &first196[..196] {
        let f = b ^ r[0];
        r.copy_within(1.., 0);
        r[7] = 0;
        if f != 0 {
            for k in 0..8 {
                r[k] ^= mul(f, g[k + 1]);
            }
        }
    }
    r
}

/// Os 8 últimos bytes fecham o Reed-Solomon com os 196 primeiros.
#[must_use]
pub fn parity_ok(p: &[u8]) -> bool {
    p.len() >= BTS && parity(&p[..196]) == p[196..204]
}

// ------------------------------------------------------------------ canal e frequência

/// Frequência central do canal físico, em Hz (canais de 6 MHz, +1/7 MHz). VHF alto 7 a 13 e
/// UHF 14 a 51; outro canal dá `None`.
#[must_use]
pub fn channel_frequency_hz(channel: u8) -> Option<u64> {
    let base_mhz = match channel {
        7..=13 => 177 + 6 * (u64::from(channel) - 7),
        14..=51 => 473 + 6 * (u64::from(channel) - 14),
        _ => return None,
    };
    Some(base_mhz * 1_000_000 + 1_000_000 / 7)
}

/// O mesmo, na unidade do descritor de entrega terrestre (1/7 MHz).
#[must_use]
pub fn channel_frequency_units(channel: u8) -> Option<u16> {
    let base_mhz = match channel {
        7..=13 => 177 + 6 * (u16::from(channel) - 7),
        14..=51 => 473 + 6 * (u16::from(channel) - 14),
        _ => return None,
    };
    Some(base_mhz * 7 + 1)
}

/// Canal físico de uma frequência do descritor (1/7 MHz), se for de um canal.
#[must_use]
pub fn units_channel(units: u16) -> Option<u8> {
    (7..=51).find(|c| channel_frequency_units(*c) == Some(units))
}

// ------------------------------------------------------------------ NIT

pub use morfeu_proto::remux::{NitInfo, NitPatch};

/// Confere o pedido.
///
/// # Errors
/// Campo e mensagem em português.
pub fn check_patch(patch: &NitPatch) -> Result<(), (&'static str, String)> {
    if let Some(c) = patch.channel {
        if channel_frequency_units(c).is_none() {
            return Err((
                "channel",
                "Canal físico de 7 a 13 (VHF) ou de 14 a 51 (UHF)".into(),
            ));
        }
    }
    if patch.area_code.is_some_and(|a| a > 0x0FFF) {
        return Err(("area_code", "O código de área vai de 0 a 4095".into()));
    }
    if patch.remote_control_key.is_some_and(|k| k == 0) {
        return Err((
            "remote_control_key",
            "O canal virtual vai de 1 a 255".into(),
        ));
    }
    for (f, n, max) in [
        ("ts_name", &patch.ts_name, 63),
        ("network_name", &patch.network_name, 64),
    ] {
        if let Some(n) = n {
            if n.trim().is_empty() || crate::abnt_cc::encode_text(n.trim()).len() > max {
                return Err((f, format!("Use de 1 a {max} caracteres")));
            }
        }
    }
    Ok(())
}

fn crc32_mpeg(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for b in data {
        crc ^= u32::from(*b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn latin(b: &[u8]) -> String {
    b.iter()
        .filter(|c| **c >= 0x20)
        .map(|c| char::from(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

fn len12(hi: u8, lo: u8) -> usize {
    (usize::from(hi & 0x0F) << 8) | usize::from(lo)
}

/// Descritores, um a um (tag, corpo).
fn descriptors(d: &[u8]) -> Vec<(u8, &[u8])> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 2 <= d.len() {
        let l = usize::from(d[i + 1]);
        let end = (i + 2 + l).min(d.len());
        v.push((d[i], &d[i + 2..end]));
        i = end;
    }
    v
}

fn push_descriptor(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    out.push(body.len().min(255) as u8);
    out.extend_from_slice(&body[..body.len().min(255)]);
}

fn push_loop(out: &mut Vec<u8>, data: &[u8]) {
    out.push(0xF0 | ((data.len() >> 8) as u8 & 0x0F));
    out.push(data.len() as u8);
    out.extend_from_slice(data);
}

/// Lê o que a NIT (`table_id` 0x40, com CRC) diz do canal.
#[must_use]
pub fn nit_info(sec: &[u8]) -> Option<NitInfo> {
    if sec.len() < 16 || sec[0] != 0x40 || crc32_mpeg(sec) != 0 {
        return None;
    }
    let end = sec.len() - 4;
    let mut info = NitInfo {
        network_id: u16::from_be_bytes([sec[3], sec[4]]),
        version: (sec[5] >> 1) & 0x1F,
        ..NitInfo::default()
    };
    let nl = len12(sec[8], sec[9]);
    for (tag, body) in descriptors(&sec[10..(10 + nl).min(end)]) {
        if tag == 0x40 {
            info.network_name = Some(latin(body));
        }
    }
    let mut i = 10 + nl + 2;
    while i + 6 <= end {
        let tl = len12(sec[i + 4], sec[i + 5]);
        for (tag, body) in descriptors(&sec[i + 6..(i + 6 + tl).min(end)]) {
            match tag {
                0xFA if body.len() >= 4 => {
                    info.area_code = Some((u16::from(body[0]) << 4) | u16::from(body[1] >> 4));
                    let units = u16::from_be_bytes([body[2], body[3]]);
                    info.frequency_hz = Some(u64::from(units) * 1_000_000 / 7);
                    info.channel = units_channel(units);
                }
                0xCD if body.len() >= 2 => {
                    info.remote_control_key = Some(body[0]);
                    let n = usize::from(body[1] >> 2);
                    info.ts_name = Some(latin(&body[2..(2 + n).min(body.len())]));
                }
                _ => {}
            }
        }
        i += 6 + tl;
    }
    Some(info)
}

/// Parâmetros da transmissão nova que a NIT repete (H2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxParams {
    /// Código do intervalo de guarda (0 1/32, 1 1/16, 2 1/8, 3 1/4).
    pub guard: u8,
    /// Código do modo no descritor de entrega terrestre (0 modo 1, 1 modo 2, 2 modo 3).
    pub mode: u8,
    /// Modulação de cada camada no `transmission_type_info` (bits 5–4), A, B e C.
    pub modulation: [Option<u8>; 3],
}

impl TxParams {
    /// A partir da transmissão nova.
    #[must_use]
    pub fn from_layout(l: &crate::isdb_frame::Layout) -> Self {
        let mut modulation = [None; 3];
        for (i, x) in l.layers.iter().enumerate().take(3) {
            modulation[i] = Some(crate::isdb_frame::ts_info_modulation(x.modulation));
        }
        Self {
            guard: crate::isdb_frame::guard_code(l.guard),
            mode: l.mode.clamp(1, 3) - 1,
            modulation,
        }
    }
}

/// Reescreve uma seção da NIT com os campos do novo canal (CRC novo). `None` se não for NIT
/// válida.
#[must_use]
pub fn rewrite_nit(sec: &[u8], patch: &NitPatch) -> Option<Vec<u8>> {
    rewrite_nit_tx(sec, patch, None)
}

/// O mesmo, com a transmissão nova (modo, guarda e modulação de cada camada).
#[must_use]
#[allow(clippy::many_single_char_names)]
pub fn rewrite_nit_tx(sec: &[u8], patch: &NitPatch, tx: Option<&TxParams>) -> Option<Vec<u8>> {
    nit_info(sec)?;
    let end = sec.len() - 4;
    let mut out = sec[..8].to_vec();
    // descritores da rede
    let nl = len12(sec[8], sec[9]);
    let mut net = Vec::new();
    for (tag, body) in descriptors(&sec[10..(10 + nl).min(end)]) {
        match (tag, &patch.network_name) {
            (0x40, Some(n)) => {
                push_descriptor(&mut net, 0x40, &crate::abnt_cc::encode_text(n.trim()));
            }
            _ => push_descriptor(&mut net, tag, body),
        }
    }
    push_loop(&mut out, &net);
    // laço dos TS
    let mut ts_loop = Vec::new();
    let mut i = 10 + nl + 2;
    while i + 6 <= end {
        let tl = len12(sec[i + 4], sec[i + 5]);
        ts_loop.extend_from_slice(&sec[i..i + 4]);
        let mut d = Vec::new();
        for (tag, body) in descriptors(&sec[i + 6..(i + 6 + tl).min(end)]) {
            match tag {
                0xFA if body.len() >= 2 => {
                    let mut b = body[..2].to_vec();
                    if let Some(a) = patch.area_code {
                        b[0] = (a >> 4) as u8;
                        b[1] = ((a as u8 & 0x0F) << 4) | (b[1] & 0x0F);
                    }
                    if let Some(t) = tx {
                        b[1] = (b[1] & 0xF0) | ((t.guard & 3) << 2) | (t.mode & 3);
                    }
                    match patch.channel.and_then(channel_frequency_units) {
                        // a retransmissora tem uma frequência só
                        Some(units) => b.extend_from_slice(&units.to_be_bytes()),
                        None => b.extend_from_slice(&body[2..]),
                    }
                    push_descriptor(&mut d, 0xFA, &b);
                }
                0xCD if body.len() >= 2 => {
                    let n = usize::from(body[1] >> 2).min(body.len() - 2);
                    let name = patch.ts_name.as_ref().map_or_else(
                        || body[2..2 + n].to_vec(),
                        |s| crate::abnt_cc::encode_text(s.trim()),
                    );
                    let name = &name[..name.len().min(63)];
                    let mut b = vec![
                        patch.remote_control_key.unwrap_or(body[0]),
                        ((name.len() as u8) << 2) | (body[1] & 0x03),
                    ];
                    b.extend_from_slice(name);
                    let mut rest = body[2 + n..].to_vec();
                    if let Some(t) = tx {
                        // tipos de transmissão: tipo (bits 7-6: a, b, c = camadas A, B, C) e
                        // modulação (bits 5-4); depois, os serviços daquele tipo
                        let mut k = 0;
                        while k + 2 <= rest.len() {
                            let layer = usize::from(rest[k] >> 6);
                            if let Some(Some(m)) = t.modulation.get(layer) {
                                rest[k] = (rest[k] & 0xCF) | ((m & 3) << 4);
                            }
                            k += 2 + 2 * usize::from(rest[k + 1]);
                        }
                    }
                    b.extend_from_slice(&rest);
                    push_descriptor(&mut d, 0xCD, &b);
                }
                _ => push_descriptor(&mut d, tag, body),
            }
        }
        ts_loop.push(0xF0 | ((d.len() >> 8) as u8 & 0x0F));
        ts_loop.push(d.len() as u8);
        ts_loop.extend_from_slice(&d);
        i += 6 + tl;
    }
    push_loop(&mut out, &ts_loop);
    let len = out.len() - 3 + 4;
    out[1] = (out[1] & 0xF0) | ((len >> 8) as u8 & 0x0F);
    out[2] = len as u8;
    let crc = crc32_mpeg(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    (out.len() <= 1024).then_some(out)
}

// ------------------------------------------------------------------ re-mux

/// Contadores do re-mux.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemuxCounters {
    /// Pacotes de 204 bytes processados.
    pub packets: u64,
    /// Seções da NIT reescritas que saíram.
    pub nit_sections: u64,
    /// Pacotes nulos da camada da NIT usados para a NIT maior.
    pub nit_overflow: u64,
    /// Seções que não couberam (fila cheia) e ficaram para a próxima repetição.
    pub nit_dropped: u64,
    /// Paridade da entrada: `Some(true)` RS de verdade, `Some(false)` enchimento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parity: Option<bool>,
}

/// Re-mux leve: troca a NIT no próprio BTS (H1).
#[derive(Debug)]
pub struct Remux {
    patch: NitPatch,
    counters: RemuxCounters,
    /// Seção da NIT em montagem (entrada).
    asm: Vec<u8>,
    /// A seção em montagem já foi posta na fila pelo cache.
    asm_queued: bool,
    /// Reescritas guardadas por (número da seção, versão).
    cache: HashMap<(u8, u8), Vec<u8>>,
    /// Seções a transmitir; a da frente, a partir de `cursor`.
    queue: VecDeque<Vec<u8>>,
    cursor: usize,
    cc: u8,
    /// Camada dos pacotes da NIT na entrada.
    nit_layer: Option<u8>,
    parity_votes: (u32, u32),
    /// NIT da entrada e da saída (última lida).
    original: Option<NitInfo>,
    rewritten: Option<NitInfo>,
    tx: Option<TxParams>,
}

const QUEUE_MAX: usize = 16;

fn null_into(p: &mut [u8]) {
    p[0] = 0x47;
    p[1] = 0x1F;
    p[2] = 0xFF;
    p[3] = 0x10;
    p[4..188].fill(0xFF);
}

impl Remux {
    /// Novo re-mux.
    #[must_use]
    pub fn new(patch: NitPatch) -> Self {
        Self::with_tx(patch, None)
    }

    /// Novo re-mux que também põe na NIT a transmissão nova (H2).
    #[must_use]
    pub fn with_tx(patch: NitPatch, tx: Option<TxParams>) -> Self {
        Self {
            tx,
            patch,
            counters: RemuxCounters::default(),
            asm: Vec::new(),
            asm_queued: false,
            cache: HashMap::new(),
            queue: VecDeque::new(),
            cursor: 0,
            cc: 0,
            nit_layer: None,
            parity_votes: (0, 0),
            original: None,
            rewritten: None,
        }
    }

    /// Contadores.
    #[must_use]
    pub fn counters(&self) -> &RemuxCounters {
        &self.counters
    }

    /// O que a NIT da entrada e a da saída dizem do canal.
    #[must_use]
    pub fn nit(&self) -> (Option<&NitInfo>, Option<&NitInfo>) {
        (self.original.as_ref(), self.rewritten.as_ref())
    }

    /// Processa pacotes de 204 bytes, no lugar. O tamanho tem de ser múltiplo de 204 e cada
    /// pacote começar com 0x47 (quem chama alinha).
    pub fn process(&mut self, data: &mut [u8]) {
        for p in data.chunks_exact_mut(BTS) {
            self.counters.packets += 1;
            if self.counters.parity.is_none() {
                let ok = parity_ok(p);
                self.parity_votes.0 += u32::from(ok);
                self.parity_votes.1 += 1;
                if self.parity_votes.1 >= 64 {
                    self.counters.parity =
                        Some(self.parity_votes.0 * 10 >= self.parity_votes.1 * 9);
                }
            }
            let id = pid(p);
            if id == NIT_PID {
                self.nit_layer = Some(layer(p));
                self.read_nit(p);
                let rs = parity_ok(p);
                self.emit(p, rs);
            } else if id == NULL_PID
                && Some(layer(p)) == self.nit_layer
                && !self.queue.is_empty()
                && layer(p) != 0
            {
                // a NIT nova ficou maior: usa o nulo da mesma camada
                self.counters.nit_overflow += 1;
                let rs = parity_ok(p);
                self.emit(p, rs);
            }
        }
    }

    /// Monta as seções da NIT que chegam; põe a reescrita na fila.
    fn read_nit(&mut self, p: &[u8]) {
        let Some(off) = payload_offset(p) else { return };
        let mut pay = &p[off..188];
        if p[1] & 0x40 != 0 {
            let ptr = usize::from(pay[0]);
            pay = &pay[1..];
            if ptr <= pay.len() {
                // fim da seção anterior
                let (tail, rest) = pay.split_at(ptr);
                self.asm.extend_from_slice(tail);
                self.finish_section();
                self.asm.clear();
                self.asm_queued = false;
                pay = rest;
                // a seção nova: já reescrita antes? sai na mesma posição
                if pay.len() >= 8 && pay[0] == 0x40 {
                    let key = (pay[6], (pay[5] >> 1) & 0x1F);
                    if let Some(r) = self.cache.get(&key) {
                        let r = r.clone();
                        self.enqueue(r);
                        self.asm_queued = true;
                    }
                }
            }
        }
        if pay.first() == Some(&0xFF) && self.asm.is_empty() {
            return;
        }
        self.asm.extend_from_slice(pay);
        self.finish_section();
    }

    fn finish_section(&mut self) {
        if self.asm.len() < 3 || self.asm[0] == 0xFF {
            return;
        }
        let need = 3 + len12(self.asm[1], self.asm[2]);
        if self.asm.len() < need {
            return;
        }
        let sec: Vec<u8> = self.asm.drain(..need).collect();
        let queued = std::mem::replace(&mut self.asm_queued, false);
        if let Some(info) = nit_info(&sec) {
            self.original = Some(info);
            if !queued {
                if let Some(r) = rewrite_nit_tx(&sec, &self.patch, self.tx.as_ref()) {
                    self.rewritten = nit_info(&r);
                    self.cache.insert((sec[6], (sec[5] >> 1) & 0x1F), r.clone());
                    self.enqueue(r);
                }
            }
        }
    }

    fn enqueue(&mut self, sec: Vec<u8>) {
        if self.queue.len() >= QUEUE_MAX {
            self.counters.nit_dropped += 1;
            return;
        }
        self.queue.push_back(sec);
    }

    /// Ocupa a posição com o próximo pedaço da NIT nova, ou com um nulo da mesma camada.
    /// `rs`: o pacote original fechava o Reed-Solomon (então o novo também tem de fechar).
    fn emit(&mut self, p: &mut [u8], rs: bool) {
        let Some(front) = self.queue.front() else {
            null_into(p);
            fix_parity(p, rs);
            return;
        };
        let start = self.cursor == 0;
        p[0] = 0x47;
        p[1] = if start { 0x40 } else { 0x00 } | (NIT_PID >> 8) as u8;
        p[2] = NIT_PID as u8;
        p[3] = 0x10 | self.cc;
        self.cc = (self.cc + 1) & 0x0F;
        let mut at = 4;
        if start {
            p[4] = 0;
            at = 5;
        }
        let n = (188 - at).min(front.len() - self.cursor);
        p[at..at + n].copy_from_slice(&front[self.cursor..self.cursor + n]);
        p[at + n..188].fill(0xFF);
        self.cursor += n;
        if self.cursor >= front.len() {
            self.queue.pop_front();
            self.cursor = 0;
            self.counters.nit_sections += 1;
        }
        fix_parity(p, rs);
    }
}

fn fix_parity(p: &mut [u8], rs: bool) {
    if rs {
        let r = parity(&p[..196]);
        p[196..204].copy_from_slice(&r);
    }
}

fn payload_offset(p: &[u8]) -> Option<usize> {
    match (p[3] >> 4) & 3 {
        1 => Some(4),
        3 => {
            let o = 5 + usize::from(p[4]);
            (o < 188).then_some(o)
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ sinal de teste

/// Gera um BTS de teste montado como o da emissora: modo 3, guarda 1/16 (4352 pacotes por
/// quadro), camada A (1 segmento, QPSK) com o 1SEG, camada B (12 segmentos, 16QAM) com o HD,
/// IIP a cada quadro e a NIT do backup da Hitachi (canal 35, área 1803, canal virtual 8).
/// `with_parity`: paridade RS de verdade ou enchimento (0xFF).
#[must_use]
pub fn test_signal(frames: usize, with_parity: bool) -> Vec<u8> {
    const PER_FRAME: usize = 4352;
    // capacidade do TMCC por quadro (modo 3, guarda 1/16): A 1 seg QPSK 2/3 = 64 pacotes,
    // B 12 seg 16QAM 3/4 = 1728; o resto é nulo de camada 0 (não vai ao ar)
    const A_PER_FRAME: usize = 64;
    const B_PER_FRAME: usize = 1728;
    let nit = hitachi_nit();
    let mut out = Vec::with_capacity(frames * PER_FRAME * BTS);
    let mut cc: HashMap<u16, u8> = HashMap::new();
    let mut ts = |pid: u16, payload: &[u8], pusi: bool| {
        let c = cc.entry(pid).or_insert(0);
        let mut p = [0xFFu8; 188];
        p[0] = 0x47;
        p[1] = (if pusi { 0x40 } else { 0 }) | (pid >> 8) as u8;
        p[2] = pid as u8;
        p[3] = 0x10 | *c;
        if pid != NULL_PID {
            *c = (*c + 1) & 0x0F;
        }
        p[4..4 + payload.len().min(184)].copy_from_slice(&payload[..payload.len().min(184)]);
        p
    };
    let mut nit_payload = vec![0u8];
    nit_payload.extend_from_slice(&nit);
    let iip = test_iip();
    let mut iip_cc = 0u8;
    for frame in 0..frames {
        let (mut acc_a, mut acc_b, mut nb) = (0usize, 0usize, 0usize);
        for i in 0..PER_FRAME {
            acc_a += A_PER_FRAME;
            acc_b += B_PER_FRAME;
            let is_a = acc_a >= PER_FRAME;
            let is_b = !is_a && acc_b >= PER_FRAME;
            if is_a {
                acc_a -= PER_FRAME;
            }
            if is_b {
                acc_b -= PER_FRAME;
                nb += 1;
            }
            let (lay, p) = if i == 0 {
                let mut x = iip;
                x[3] = 0x10 | iip_cc;
                iip_cc = (iip_cc + 1) & 0x0F;
                (LAYER_IIP, x)
            } else if is_a {
                (
                    1,
                    ts(if i % 2 == 0 { 641 } else { NULL_PID }, &[0x55; 184], false),
                )
            } else if is_b {
                match nb {
                    2 => (2, ts(NIT_PID, &nit_payload, true)),
                    4 => (
                        2,
                        ts(
                            0,
                            &[
                                0, 0, 0xB0, 0x0D, 0x09, 0x01, 0xC1, 0, 0, 0x20, 0x20, 0xE1, 0x01,
                            ],
                            true,
                        ),
                    ),
                    _ if nb % 40 == 1 => (
                        2,
                        with_pcr(ts(273, &[0xAA; 184], false), frame * PER_FRAME + i),
                    ),
                    _ => (
                        2,
                        ts(
                            if nb % 4 == 0 { NULL_PID } else { 273 },
                            &[0xAA; 184],
                            false,
                        ),
                    ),
                }
            } else {
                (0, ts(NULL_PID, &[], false))
            };
            let mut b = [0u8; BTS];
            b[..188].copy_from_slice(&p);
            b[188] = 0x80 | if i == 0 { 0x02 } else { 0 };
            b[189] = (lay << 4) | 0x0F;
            b[190] = 0x80 | ((i >> 8) as u8 & 0x1F);
            b[191] = i as u8;
            b[192..196].fill(0xFF);
            if with_parity {
                let r = parity(&b[..196]);
                b[196..].copy_from_slice(&r);
            } else {
                b[196..].fill(0xFF);
            }
            out.extend_from_slice(&b);
        }
    }
    out
}

/// Põe no pacote um PCR igual ao relógio da posição `slot` no BTS (sinal de teste).
fn with_pcr(mut p: [u8; 188], slot: usize) -> [u8; 188] {
    let v = (slot as u128 * 2_776_032 / 2048) % ((1u128 << 33) * 300);
    let (b, e) = ((v / 300) as u64, (v % 300) as u64);
    p[3] = (p[3] & 0x0F) | 0x30;
    p[4] = 7;
    p[5] = 0x10;
    p[6] = (b >> 25) as u8;
    p[7] = (b >> 17) as u8;
    p[8] = (b >> 9) as u8;
    p[9] = (b >> 1) as u8;
    p[10] = (((b & 1) as u8) << 7) | 0x7E | ((e >> 8) as u8 & 1);
    p[11] = e as u8;
    p
}

/// A NIT do backup da Hitachi (versão 8, Network ID 2305, canal 35, área 1803).
#[must_use]
pub fn hitachi_nit() -> Vec<u8> {
    let mut net = Vec::new();
    push_descriptor(&mut net, 0x40, b"TV ATALAIA");
    push_descriptor(&mut net, 0xFE, &[0x03, 0x00]);
    let mut d = Vec::new();
    push_descriptor(&mut d, 0x41, &[0x20, 0x38, 0xC0, 0x20, 0x20, 0x01]);
    let units = channel_frequency_units(35).unwrap_or(0);
    let area: u16 = 1803;
    // guarda 1/16 (01), modo 3 (10)
    push_descriptor(
        &mut d,
        0xFA,
        &[
            (area >> 4) as u8,
            ((area as u8 & 0x0F) << 4) | 0b0110,
            (units >> 8) as u8,
            units as u8,
        ],
    );
    push_descriptor(&mut d, 0xFB, &[0x20, 0x38]);
    let mut ti = vec![8, (10 << 2) | 2];
    ti.extend_from_slice(b"TV ATALAIA");
    ti.extend_from_slice(&[0x2F, 1, 0x20, 0x38, 0x5F, 1, 0x20, 0x20]);
    push_descriptor(&mut d, 0xCD, &ti);
    let mut s = vec![0x40, 0xF0, 0, 0x09, 0x01, 0xC1 | (8 << 1), 0, 0];
    push_loop(&mut s, &net);
    let mut ts_loop = vec![0x09, 0x01, 0x09, 0x01];
    push_loop(&mut ts_loop, &d);
    push_loop(&mut s, &ts_loop);
    let len = s.len() - 3 + 4;
    s[1] = 0xF0 | ((len >> 8) as u8 & 0x0F);
    s[2] = len as u8;
    let crc = crc32_mpeg(&s);
    s.extend_from_slice(&crc.to_be_bytes());
    s
}

/// IIP de teste: TMCC modo 3, guarda 1/16, recepção parcial, A 1 segmento QPSK 2/3,
/// B 12 segmentos 16QAM 3/4, C sem uso; sem SFN.
fn test_iip() -> [u8; 188] {
    struct W(u128, u32);
    impl W {
        fn put(&mut self, v: u32, n: u32) {
            self.0 = (self.0 << n) | u128::from(v & ((1 << n) - 1));
            self.1 += n;
        }
    }
    let mut w = W(0, 0);
    w.put(0, 4);
    w.put(15, 4); // sem troca anunciada
    for _ in 0..2 {
        w.put(3, 2); // modo 3
        w.put(1, 2); // guarda 1/16
    }
    w.put(0, 2);
    w.put(15, 4);
    w.put(0, 1);
    for _ in 0..2 {
        w.put(1, 1); // recepção parcial
        w.put(1, 3); // A: QPSK
        w.put(1, 3); // 2/3
        w.put(2, 3); // TI
        w.put(1, 4);
        w.put(2, 3); // B: 16QAM
        w.put(2, 3); // 3/4
        w.put(2, 3);
        w.put(12, 4);
        w.put(7, 3); // C sem uso
        w.put(7, 3);
        w.put(7, 3);
        w.put(15, 4);
    }
    let rest = 128 - w.1;
    w.put(0, rest.min(31));
    if w.1 < 128 {
        let r = 128 - w.1;
        w.put(0, r);
    }
    let mut info = w.0.to_be_bytes().to_vec();
    let crc = crc32_mpeg(&info);
    info.extend_from_slice(&crc.to_be_bytes());
    let mut p = [0xFFu8; 188];
    p[..4].copy_from_slice(&[0x47, 0x5F, 0xF0, 0x10]);
    p[4] = 0;
    p[5] = 0;
    p[6..26].copy_from_slice(&info);
    p[26] = 0;
    p[27] = 0;
    p[28] = 0;
    p
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn frequencia_do_canal_como_na_nit_da_hitachi() {
        assert_eq!(channel_frequency_hz(35), Some(599_142_857));
        assert_eq!(channel_frequency_units(35), Some(4194));
        assert_eq!(channel_frequency_units(14), Some(3312));
        assert_eq!(channel_frequency_hz(7), Some(177_142_857));
        assert_eq!(units_channel(4194), Some(35));
        assert!(channel_frequency_units(6).is_none() && channel_frequency_units(52).is_none());
    }

    #[test]
    fn paridade_rs_fecha_as_sindromes() {
        // a mesma conta do Chronos: c(αⁱ) = 0 para i de 0 a 7
        let mut p = [0u8; BTS];
        for (i, b) in p.iter_mut().take(196).enumerate() {
            *b = (i * 7 + 3) as u8;
        }
        let r = parity(&p[..196]);
        p[196..].copy_from_slice(&r);
        for i in 0..8 {
            let root = gf().exp[i];
            let s = p.iter().fold(0u8, |s, b| mul(s, root) ^ b);
            assert_eq!(s, 0, "síndrome {i}");
        }
        assert!(parity_ok(&p));
        p[10] ^= 1;
        assert!(!parity_ok(&p));
    }

    #[test]
    fn le_a_nit_do_backup() {
        let i = nit_info(&hitachi_nit()).unwrap();
        assert_eq!(
            (
                i.network_id,
                i.version,
                i.channel,
                i.area_code,
                i.remote_control_key
            ),
            (2305, 8, Some(35), Some(1803), Some(8))
        );
        assert_eq!(i.frequency_hz, Some(599_142_857));
        assert_eq!(i.ts_name.as_deref(), Some("TV ATALAIA"));
        assert_eq!(i.network_name.as_deref(), Some("TV ATALAIA"));
    }

    #[test]
    fn nit_do_novo_canal_muda_so_o_pedido() {
        let orig = hitachi_nit();
        let patch = NitPatch {
            channel: Some(22),
            area_code: Some(1802),
            remote_control_key: None,
            ts_name: Some("TV ATALAIA ITABAIANA".into()),
            network_name: None,
        };
        let r = rewrite_nit(&orig, &patch).unwrap();
        let i = nit_info(&r).unwrap();
        assert_eq!(i.channel, Some(22));
        assert_eq!(i.frequency_hz, Some(521_142_857));
        assert_eq!(i.area_code, Some(1802));
        assert_eq!(i.remote_control_key, Some(8), "o canal virtual fica");
        assert_eq!(i.ts_name.as_deref(), Some("TV ATALAIA ITABAIANA"));
        assert_eq!(i.network_name.as_deref(), Some("TV ATALAIA"));
        assert_eq!((i.network_id, i.version), (2305, 8));
        // modo e guarda continuam no descritor; o resto da NIT fica igual
        let fa = r.windows(2).position(|w| w == [0xFA, 4]).unwrap();
        assert_eq!(r[fa + 3] & 0x0F, 0b0110);
        assert!(r
            .windows(8)
            .any(|w| w == [0x2F, 1, 0x20, 0x38, 0x5F, 1, 0x20, 0x20]));
        assert!(r.windows(4).any(|w| w == [0xFB, 2, 0x20, 0x38]));
        // sem mudança nenhuma, a seção sai idêntica
        assert_eq!(rewrite_nit(&orig, &NitPatch::default()).unwrap(), orig);
    }

    #[test]
    fn conferencia_dos_campos() {
        let bad = |p: NitPatch| check_patch(&p).unwrap_err().0;
        assert_eq!(
            bad(NitPatch {
                channel: Some(60),
                ..NitPatch::default()
            }),
            "channel"
        );
        assert_eq!(
            bad(NitPatch {
                area_code: Some(5000),
                ..NitPatch::default()
            }),
            "area_code"
        );
        assert_eq!(
            bad(NitPatch {
                ts_name: Some(" ".into()),
                ..NitPatch::default()
            }),
            "ts_name"
        );
        assert_eq!(
            bad(NitPatch {
                remote_control_key: Some(0),
                ..NitPatch::default()
            }),
            "remote_control_key"
        );
        assert!(check_patch(&NitPatch {
            channel: Some(13),
            ..NitPatch::default()
        })
        .is_ok());
    }

    fn sections(data: &[u8], want: u16) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut cur: Vec<u8> = Vec::new();
        for p in data.chunks_exact(BTS) {
            if pid(p) != want {
                continue;
            }
            if p[1] & 0x40 != 0 {
                cur = p[5 + usize::from(p[4])..188].to_vec();
            } else {
                cur.extend_from_slice(&p[4..188]);
            }
            if cur.len() >= 3 && cur[0] != 0xFF {
                let need = 3 + len12(cur[1], cur[2]);
                if cur.len() >= need {
                    out.push(cur[..need].to_vec());
                    cur.clear();
                }
            }
        }
        out
    }

    fn run(input: &[u8], patch: NitPatch) -> (Vec<u8>, Remux) {
        let mut out = input.to_vec();
        let mut r = Remux::new(patch);
        // em pedaços de 7 pacotes, como chega pela rede
        for chunk in out.chunks_mut(7 * BTS) {
            r.process(chunk);
        }
        (out, r)
    }

    #[test]
    fn remux_troca_a_nit_e_nao_mexe_em_mais_nada() {
        let input = test_signal(4, true);
        let patch = NitPatch {
            channel: Some(22),
            area_code: Some(1802),
            ..NitPatch::default()
        };
        let (out, r) = run(&input, patch);
        assert_eq!(out.len(), input.len());
        let mut changed = 0;
        for (a, b) in input.chunks_exact(BTS).zip(out.chunks_exact(BTS)) {
            // camada, contador TSP e flags de cada posição iguais
            assert_eq!(a[188..196], b[188..196]);
            assert!(parity_ok(b), "paridade de todos os pacotes de saída");
            if a != b {
                changed += 1;
                assert_eq!(pid(a), NIT_PID, "só a NIT muda");
            }
        }
        assert_eq!(changed, 4, "uma NIT por quadro");
        let nits = sections(&out, NIT_PID);
        assert_eq!(
            nits.len(),
            4,
            "a primeira repetição sai já na mesma posição"
        );
        let i = nit_info(&nits[3]).unwrap();
        assert_eq!((i.channel, i.area_code), (Some(22), Some(1802)));
        assert_eq!(r.counters().nit_sections, 4);
        assert_eq!(r.counters().nit_overflow, 0);
        assert_eq!(r.counters().parity, Some(true));
        let (o, n) = r.nit();
        assert_eq!(o.unwrap().channel, Some(35));
        assert_eq!(n.unwrap().channel, Some(22));
        // contador de continuidade do PID 16 em sequência
        let ccs: Vec<u8> = out
            .chunks_exact(BTS)
            .filter(|p| pid(p) == NIT_PID)
            .map(|p| p[3] & 0x0F)
            .collect();
        assert!(ccs.windows(2).all(|w| w[1] == (w[0] + 1) & 0x0F));
    }

    #[test]
    fn nit_maior_usa_os_nulos_da_mesma_camada_e_nunca_os_de_camada_zero() {
        let input = test_signal(3, false);
        let long = "TV ATALAIA - RETRANSMISSORA DE ITABAIANA E REGIAO DO AGRESTE SE.";
        assert_eq!(long.len(), 64);
        let patch = NitPatch {
            network_name: Some(long.into()),
            ts_name: Some(long[..63].into()),
            ..NitPatch::default()
        };
        assert!(
            rewrite_nit(&hitachi_nit(), &patch).unwrap().len() > 183,
            "não cabe num pacote"
        );
        let (out, r) = run(&input, patch);
        let nits = sections(&out, NIT_PID);
        assert_eq!(nits.len(), 3);
        assert!(nit_info(&nits[2])
            .unwrap()
            .ts_name
            .unwrap()
            .starts_with("TV ATALAIA - RETRANS"));
        assert!(r.counters().nit_overflow >= 3, "{:?}", r.counters());
        for (a, b) in input.chunks_exact(BTS).zip(out.chunks_exact(BTS)) {
            assert_eq!(a[188..], b[188..], "enchimento continua enchimento");
            if a != b {
                assert!(pid(a) == NIT_PID || (pid(a) == NULL_PID && layer(a) == 2));
            }
            if layer(a) == 0 {
                assert_eq!(a, b);
            }
        }
        assert_eq!(r.counters().parity, Some(false));
    }

    #[test]
    fn sinal_de_teste_tem_quadros_camadas_e_iip() {
        let s = test_signal(2, true);
        let p: Vec<&[u8]> = s.chunks_exact(BTS).collect();
        assert_eq!(p.len(), 8704);
        assert!(frame_head(p[0]) && frame_head(p[4352]) && !frame_head(p[1]));
        assert_eq!((tsp_counter(p[4351]), tsp_counter(p[4352])), (4351, 0));
        assert_eq!(layer(p[0]), LAYER_IIP);
        assert_eq!(crc32_mpeg(&p[0][6..26]), 0, "CRC do IIP");
        assert!(p.iter().all(|x| parity_ok(x)));
    }

    #[test]
    fn nit_leva_modo_guarda_e_modulacao_da_transmissao_nova() {
        let mut l = crate::isdb_frame::hitachi_layout();
        l.guard = crate::isdb_frame::Guard::G1_8;
        l.layers[1].modulation = crate::isdb_frame::Modulation::Qam64;
        let tx = TxParams::from_layout(&l);
        let r = rewrite_nit_tx(&hitachi_nit(), &NitPatch::default(), Some(&tx)).unwrap();
        let fa = r.windows(2).position(|w| w == [0xFA, 4]).unwrap();
        assert_eq!(r[fa + 3] & 0x0F, (2 << 2) | 2, "guarda 1/8, modo 3");
        // A continua QPSK (0x2F); B vira 64QAM (0x5F -> 0x4F)
        assert!(r
            .windows(8)
            .any(|w| w == [0x2F, 1, 0x20, 0x38, 0x4F, 1, 0x20, 0x20]));
        assert_eq!(nit_info(&r).unwrap().channel, Some(35));
    }
}
