//! Re-mux completo do BTS (ADR-009, H2): a transmissão nova (modo, guarda, camadas) define
//! quantos pacotes cada quadro tem e quantos cabem em cada camada; o BTS é remontado com
//! relógio próprio, IIP novo e PCR corrigido pela posição nova de cada pacote.
//!
//! Capacidade (ARIB STD-B31 / ABNT NBR 15601): pacotes por segmento e por quadro no modo 1,
//! dobrando a cada modo; pacotes por quadro: 1280, 1152, 1088 ou 1056 no modo 1 (guarda 1/4,
//! 1/8, 1/16, 1/32), dobrando a cada modo. A taxa do BTS é sempre 512/63 × 4 Mbit/s.
//!
//! Posição das camadas no quadro: cada camada fica espalhada de maneira uniforme, como sai do
//! modelo do receptor (cada camada entrega pacotes em ritmo constante ao longo do quadro); o IIP
//! vai na primeira posição. A posição exata do equipamento de referência é conferida com uma
//! captura do BTS da Hitachi (ver `docs/02-arquitetura/REMUX_BTS.md`).

// Campos de bits e contagens de pacotes: truncar é o objetivo.
#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::collections::VecDeque;

pub use morfeu_proto::remux::{CodeRate, Guard, LayerConfig, Layout, Modulation, TmccInfo};

use crate::bts::{parity, pid, BTS, LAYER_IIP, NULL_PID};

/// Taxa do BTS (bit/s): 512/63 × 4 MHz × 8 bits... com pacotes de 204 bytes.
pub const RATE_BPS: f64 = 512.0 / 63.0 * 4_000_000.0;
/// PCR (27 MHz) por posição de pacote: 27e6 × 1632 / `RATE_BPS` = 2 776 032 / 2048.
const PCR_PER_SLOT_NUM: i128 = 2_776_032;
const PCR_PER_SLOT_DEN: i128 = 2048;
const PCR_WRAP: i128 = (1 << 33) * 300;

/// Pacotes por quadro.
#[must_use]
pub fn slots_per_frame(mode: u8, guard: Guard) -> usize {
    let base = match guard {
        Guard::G1_4 => 1280,
        Guard::G1_8 => 1152,
        Guard::G1_16 => 1088,
        Guard::G1_32 => 1056,
    };
    base << (mode.clamp(1, 3) - 1)
}

/// Duração do quadro (s).
#[must_use]
pub fn frame_seconds(mode: u8, guard: Guard) -> f64 {
    slots_per_frame(mode, guard) as f64 * (BTS * 8) as f64 / RATE_BPS
}

/// Pacotes por quadro de uma camada.
#[must_use]
pub fn layer_tsps(mode: u8, l: &LayerConfig) -> usize {
    let per_seg = match (l.modulation, l.code_rate) {
        (Modulation::Dqpsk | Modulation::Qpsk, r) => [12, 16, 18, 20, 21][rate_index(r)],
        (Modulation::Qam16, r) => [24, 32, 36, 40, 42][rate_index(r)],
        (Modulation::Qam64, r) => [36, 48, 54, 60, 63][rate_index(r)],
    };
    (per_seg << (mode.clamp(1, 3) - 1)) * usize::from(l.segments)
}

fn rate_index(r: CodeRate) -> usize {
    match r {
        CodeRate::R1_2 => 0,
        CodeRate::R2_3 => 1,
        CodeRate::R3_4 => 2,
        CodeRate::R5_6 => 3,
        CodeRate::R7_8 => 4,
    }
}

/// Capacidade de uma camada (Mbit/s, pacotes de 188 bytes).
#[must_use]
pub fn layer_mbps(mode: u8, guard: Guard, l: &LayerConfig) -> f64 {
    layer_tsps(mode, l) as f64 * 188.0 * 8.0 / frame_seconds(mode, guard) / 1e6
}

const NAMES: [&str; 3] = ["A", "B", "C"];

/// Nome da camada de índice `i`.
#[must_use]
pub fn layer_name(i: usize) -> &'static str {
    NAMES.get(i).copied().unwrap_or("?")
}

fn ti_values(mode: u8) -> [u8; 4] {
    match mode {
        1 => [0, 4, 8, 16],
        2 => [0, 2, 4, 8],
        _ => [0, 1, 2, 4],
    }
}

/// Confere a transmissão nova.
///
/// # Errors
/// Campo (`layout.…`) e mensagem em português.
pub fn check_layout(l: &Layout) -> Result<(), (String, String)> {
    let err = |f: &str, m: &str| Err((format!("layout.{f}"), m.to_string()));
    if !(1..=3).contains(&l.mode) {
        return err("mode", "O modo é 1, 2 ou 3");
    }
    if l.layers.is_empty() || l.layers.len() > 3 {
        return err("layers", "De 1 a 3 camadas (A, B, C)");
    }
    let total: u32 = l.layers.iter().map(|x| u32::from(x.segments)).sum();
    if total != 13 {
        return err(
            "layers",
            &format!("As camadas somam {total} segmentos; precisam somar 13"),
        );
    }
    let mut used = Vec::new();
    for (i, x) in l.layers.iter().enumerate() {
        let f = |k: &str| format!("layers[{i}].{k}");
        if !(1..=13).contains(&x.segments) {
            return Err((
                format!("layout.{}", f("segments")),
                "De 1 a 13 segmentos".into(),
            ));
        }
        if !ti_values(l.mode).contains(&x.interleaving) {
            let v = ti_values(l.mode);
            return Err((
                format!("layout.{}", f("interleaving")),
                format!(
                    "No modo {} o entrelaçamento é {}, {}, {} ou {}",
                    l.mode, v[0], v[1], v[2], v[3]
                ),
            ));
        }
        if let Some(s) = &x.source {
            if !NAMES.contains(&s.as_str()) {
                return Err((
                    format!("layout.{}", f("source")),
                    "Camada de origem A, B ou C".into(),
                ));
            }
            if used.contains(s) {
                return Err((
                    format!("layout.{}", f("source")),
                    format!("A camada {s} da entrada já vai para outra camada"),
                ));
            }
            used.push(s.clone());
        }
    }
    if l.partial && l.layers[0].segments != 1 {
        return err(
            "partial",
            "Com recepção parcial (1SEG), a camada A tem 1 segmento",
        );
    }
    Ok(())
}

// ------------------------------------------------------------------ códigos do TMCC

fn mod_code(m: Modulation) -> u32 {
    match m {
        Modulation::Dqpsk => 0,
        Modulation::Qpsk => 1,
        Modulation::Qam16 => 2,
        Modulation::Qam64 => 3,
    }
}

/// Código do intervalo de guarda (TMCC e descritor de entrega terrestre).
#[must_use]
pub fn guard_code(g: Guard) -> u8 {
    match g {
        Guard::G1_32 => 0,
        Guard::G1_16 => 1,
        Guard::G1_8 => 2,
        Guard::G1_4 => 3,
    }
}

/// Modulação no `transmission_type_info` do `TS_information_descriptor` (bits 5–4).
#[must_use]
pub fn ts_info_modulation(m: Modulation) -> u8 {
    match m {
        Modulation::Qam64 => 0,
        Modulation::Qam16 => 1,
        Modulation::Qpsk => 2,
        Modulation::Dqpsk => 3,
    }
}

struct BitW(u128, u32);
impl BitW {
    fn put(&mut self, v: u32, n: u32) {
        self.0 = (self.0 << n) | u128::from(v & ((1u32 << n) - 1));
        self.1 += n;
    }
}

fn put_config(w: &mut BitW, l: &Layout) {
    w.put(u32::from(l.partial), 1);
    for i in 0..3 {
        if let Some(x) = l.layers.get(i) {
            w.put(mod_code(x.modulation), 3);
            w.put(rate_index(x.code_rate) as u32, 3);
            let ti = ti_values(l.mode)
                .iter()
                .position(|v| *v == x.interleaving)
                .unwrap_or(0);
            w.put(ti as u32, 3);
            w.put(u32::from(x.segments), 4);
        } else {
            // camada sem uso: tudo em 1 (ARIB STD-B31)
            w.put(7, 3);
            w.put(7, 3);
            w.put(7, 3);
            w.put(15, 4);
        }
    }
}

/// Pacote IIP (188 bytes, PID 0x1FF0): TMCC atual e o próximo iguais, sem SFN.
#[must_use]
pub fn iip_packet(l: &Layout, pointer: u16, cc: u8) -> [u8; 188] {
    let mut w = BitW(0, 0);
    w.put(0, 4); // sincronismo do TMCC, posição dos dados AC, reservado
    w.put(15, 4); // sem troca anunciada
    for _ in 0..2 {
        w.put(u32::from(l.mode), 2);
        w.put(u32::from(guard_code(l.guard)), 2);
    }
    w.put(0, 2); // sistema: TV digital terrestre
    w.put(15, 4); // contagem regressiva
    w.put(0, 1); // sem alerta de emergência
    put_config(&mut w, l);
    put_config(&mut w, l);
    // correção de fase (3) + reservado (12) + reservado do MCCI até 128 bits
    while w.1 < 128 {
        let n = (128 - w.1).min(31);
        w.put(0, n);
    }
    let mut info = w.0.to_be_bytes().to_vec();
    let crc = crate_crc(&info);
    info.extend_from_slice(&crc.to_be_bytes());
    let mut p = [0xFFu8; 188];
    p[..4].copy_from_slice(&[0x47, 0x5F, 0xF0, 0x10 | (cc & 0x0F)]);
    p[4..6].copy_from_slice(&pointer.to_be_bytes());
    p[6..26].copy_from_slice(&info);
    p[26] = 0; // número do ramo
    p[27] = 0; // último ramo
    p[28] = 0; // sem informação de SFN
    p
}

fn crate_crc(data: &[u8]) -> u32 {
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

/// TMCC (configuração atual) lido de um pacote IIP; `None` se o CRC não fecha.
#[must_use]
pub fn tmcc_from_iip(p: &[u8]) -> Option<TmccInfo> {
    let info = p.get(6..26)?;
    if crate_crc(info) != 0 || info.iter().all(|b| *b == 0) {
        return None;
    }
    let v = u128::from_be_bytes(info[..16].try_into().ok()?);
    let mut n = 128u32;
    let mut take = |k: u32| -> u32 {
        n -= k;
        ((v >> n) & ((1u128 << k) - 1)) as u32
    };
    take(4);
    take(4);
    let mode = take(2) as u8;
    let guard = match take(2) {
        0 => Guard::G1_32,
        1 => Guard::G1_16,
        2 => Guard::G1_8,
        _ => Guard::G1_4,
    };
    take(4);
    take(2);
    take(4);
    take(1);
    let partial = take(1) == 1;
    let mut layers = Vec::new();
    for i in 0..3 {
        let (m, r, ti, s) = (take(3), take(3), take(3), take(4));
        let modulation = match m {
            0 => Modulation::Dqpsk,
            1 => Modulation::Qpsk,
            2 => Modulation::Qam16,
            3 => Modulation::Qam64,
            _ => continue,
        };
        let code_rate = match r {
            0 => CodeRate::R1_2,
            1 => CodeRate::R2_3,
            2 => CodeRate::R3_4,
            3 => CodeRate::R5_6,
            4 => CodeRate::R7_8,
            _ => continue,
        };
        if !(1..=13).contains(&s) {
            continue;
        }
        layers.push(LayerConfig {
            segments: s as u8,
            modulation,
            code_rate,
            interleaving: ti_values(mode).get(ti as usize).copied().unwrap_or(0),
            source: Some(layer_name(i).to_string()),
        });
    }
    Some(TmccInfo {
        mode,
        guard,
        partial,
        layers,
    })
}

// ------------------------------------------------------------------ quadro

/// Camada de cada posição do quadro (0 nulo, 1 A, 2 B, 3 C, 8 IIP).
#[must_use]
pub fn arrangement(l: &Layout) -> Vec<u8> {
    let n = slots_per_frame(l.mode, l.guard);
    let mut map = vec![0u8; n];
    map[0] = LAYER_IIP;
    for (i, x) in l.layers.iter().enumerate() {
        let k = layer_tsps(l.mode, x);
        for j in 0..k {
            // a j-ésima fica pronta em (j+1)/k do quadro (ritmo constante); colisão: a próxima livre
            let mut s = ((j + 1) * n / k).min(n) % n;
            while map[s] != 0 {
                s = (s + 1) % n;
            }
            map[s] = i as u8 + 1;
        }
    }
    map
}

// ------------------------------------------------------------------ reconstrução

#[derive(Debug)]
struct Queued {
    pkt: [u8; 188],
    in_slot: u64,
}

/// Contagens por camada da saída.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayerCount {
    /// Pacotes de conteúdo que entraram para esta camada.
    pub queued: u64,
    /// Pacotes de conteúdo que saíram.
    pub sent: u64,
    /// Descartados (fila cheia: não coube).
    pub dropped: u64,
    /// Posições preenchidas com nulo (faltou conteúdo).
    pub filled: u64,
}

/// Remonta o BTS na transmissão nova.
#[derive(Debug)]
pub struct Rebuilder {
    layout: Layout,
    map: Vec<u8>,
    n: usize,
    /// Camada da saída de cada camada da entrada (A, B, C).
    route: [Option<usize>; 3],
    queues: [VecDeque<Queued>; 3],
    queue_max: usize,
    in_slot: u64,
    out_slot: u64,
    frame_slot: usize,
    frames: u64,
    iip_cc: u8,
    parity: bool,
    pcr_base: Option<f64>,
    counts: [LayerCount; 3],
    in_content: [u64; 3],
}

impl Rebuilder {
    /// Novo reconstrutor; `parity`: grava a paridade RS nos 8 últimos bytes.
    #[must_use]
    pub fn new(layout: Layout, parity: bool) -> Self {
        let map = arrangement(&layout);
        let n = map.len();
        let mut route = [None; 3];
        for (i, x) in layout.layers.iter().enumerate() {
            if let Some(src) = x
                .source
                .as_deref()
                .and_then(|s| NAMES.iter().position(|n| *n == s))
            {
                route[src] = Some(i);
            }
        }
        Self {
            // no máximo um quadro de espera (≈ 218 ms no modo 3): o que passa disso não cabe
            queue_max: n,
            layout,
            map,
            n,
            route,
            queues: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
            in_slot: 0,
            out_slot: 0,
            frame_slot: 0,
            frames: 0,
            iip_cc: 0,
            parity,
            pcr_base: None,
            counts: [LayerCount::default(); 3],
            in_content: [0; 3],
        }
    }

    /// Pacotes por quadro da saída.
    #[must_use]
    pub fn slots_per_frame(&self) -> usize {
        self.n
    }

    /// Contagens por camada da saída.
    #[must_use]
    pub fn counts(&self) -> &[LayerCount; 3] {
        &self.counts
    }

    /// Pacotes de conteúdo (sem nulos) que chegaram por camada da entrada.
    #[must_use]
    pub fn input_content(&self) -> [u64; 3] {
        self.in_content
    }

    /// Posições da entrada menos as da saída: quem envia mantém isso constante ajustando o ritmo
    /// (o relógio da saída segue o da entrada).
    #[must_use]
    pub fn lag(&self) -> i64 {
        self.in_slot as i64 - self.out_slot as i64
    }

    /// Recomeça depois de uma falta de sinal: esvazia as filas, põe a distância entre entrada e
    /// saída em `lag` e zera a base do PCR (o atraso mudou).
    pub fn resync(&mut self, lag: i64) {
        for q in &mut self.queues {
            q.clear();
        }
        self.in_slot = (self.out_slot as i64 + lag).max(0) as u64;
        self.pcr_base = None;
    }

    /// Conteúdo esperando para sair (pacotes).
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    /// Pacotes do BTS de entrada (204 bytes, alinhados; a NIT já reescrita).
    pub fn feed(&mut self, data: &[u8]) {
        for p in data.chunks_exact(BTS) {
            let lay = p[189] >> 4;
            if (1..=3).contains(&lay) && pid(p) != NULL_PID {
                let li = usize::from(lay - 1);
                self.in_content[li] += 1;
                if let Some(o) = self.route[li] {
                    if self.queues[o].len() >= self.queue_max {
                        self.counts[o].dropped += 1;
                    } else {
                        let mut pkt = [0u8; 188];
                        pkt.copy_from_slice(&p[..188]);
                        self.queues[o].push_back(Queued {
                            pkt,
                            in_slot: self.in_slot,
                        });
                        self.counts[o].queued += 1;
                    }
                }
            }
            self.in_slot += 1;
        }
    }

    /// A próxima posição do BTS de saída.
    pub fn next_slot(&mut self) -> [u8; BTS] {
        let s = self.frame_slot;
        let code = self.map[s];
        let mut b = [0xFFu8; BTS];
        match code {
            LAYER_IIP => {
                b[..188].copy_from_slice(&iip_packet(&self.layout, 0, self.iip_cc));
                self.iip_cc = (self.iip_cc + 1) & 0x0F;
            }
            1..=3 => {
                let li = usize::from(code - 1);
                if let Some(q) = self.queues[li].pop_front() {
                    b[..188].copy_from_slice(&q.pkt);
                    self.restamp(&mut b, q.in_slot);
                    self.counts[li].sent += 1;
                } else {
                    null_188(&mut b);
                    self.counts[li].filled += 1;
                }
            }
            _ => null_188(&mut b),
        }
        b[188] = 0x80 | if s == 0 { 0x02 } else { 0 } | (self.frames & 1) as u8;
        b[189] = (code << 4) | 0x0F;
        b[190] = 0x80 | ((s >> 8) as u8 & 0x1F);
        b[191] = s as u8;
        b[192..196].fill(0xFF);
        if self.parity {
            let r = parity(&b[..196]);
            b[196..].copy_from_slice(&r);
        } else {
            b[196..].fill(0xFF);
        }
        self.out_slot += 1;
        self.frame_slot += 1;
        if self.frame_slot == self.n {
            self.frame_slot = 0;
            self.frames += 1;
        }
        b
    }

    /// Corrige o PCR pelo deslocamento do pacote. O atraso do primeiro PCR (que só desloca o
    /// programa inteiro) fica de fora; o que muda depois entra no PCR. O relógio da saída
    /// acompanha o da entrada (quem envia ajusta o ritmo pela `lag`), então a base não muda.
    fn restamp(&mut self, b: &mut [u8], in_slot: u64) {
        if b[3] & 0x20 == 0 || b[4] < 7 || b[5] & 0x10 == 0 {
            return;
        }
        let d = self.out_slot as f64 - in_slot as f64;
        let base = *self.pcr_base.get_or_insert(d);
        let delta_slots = d - base;
        let base33 = (u64::from(b[6]) << 25)
            | (u64::from(b[7]) << 17)
            | (u64::from(b[8]) << 9)
            | (u64::from(b[9]) << 1)
            | u64::from(b[10] >> 7);
        let ext = (u64::from(b[10] & 1) << 8) | u64::from(b[11]);
        let pcr = i128::from(base33) * 300 + i128::from(ext);
        let delta =
            (delta_slots * PCR_PER_SLOT_NUM as f64 / PCR_PER_SLOT_DEN as f64).round() as i128;
        let v = (pcr + delta).rem_euclid(PCR_WRAP);
        let (nb, ne) = ((v / 300) as u64, (v % 300) as u64);
        b[6] = (nb >> 25) as u8;
        b[7] = (nb >> 17) as u8;
        b[8] = (nb >> 9) as u8;
        b[9] = (nb >> 1) as u8;
        b[10] = (((nb & 1) as u8) << 7) | 0x7E | ((ne >> 8) as u8 & 1);
        b[11] = ne as u8;
    }
}

fn null_188(b: &mut [u8]) {
    b[0] = 0x47;
    b[1] = 0x1F;
    b[2] = 0xFF;
    b[3] = 0x10;
    b[4..188].fill(0xFF);
}

/// A transmissão de hoje do mux da emissora (backup da Hitachi): modo 3, guarda 1/16,
/// recepção parcial, A 1 segmento QPSK 2/3 (TI 2), B 12 segmentos 16QAM 3/4 (TI 2).
#[must_use]
pub fn hitachi_layout() -> Layout {
    Layout {
        mode: 3,
        guard: Guard::G1_16,
        partial: true,
        layers: vec![
            LayerConfig {
                segments: 1,
                modulation: Modulation::Qpsk,
                code_rate: CodeRate::R2_3,
                interleaving: 2,
                source: Some("A".into()),
            },
            LayerConfig {
                segments: 12,
                modulation: Modulation::Qam16,
                code_rate: CodeRate::R3_4,
                interleaving: 2,
                source: Some("B".into()),
            },
        ],
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::naive_bytecount)]
mod tests {
    use super::*;
    use crate::bts::{layer, test_signal, tsp_counter};

    #[test]
    fn capacidade_pela_norma_bate_com_o_sinal_de_hoje() {
        let l = hitachi_layout();
        assert_eq!(slots_per_frame(3, Guard::G1_16), 4352);
        assert_eq!(slots_per_frame(1, Guard::G1_4), 1280);
        assert_eq!(slots_per_frame(2, Guard::G1_32), 2112);
        assert_eq!(layer_tsps(3, &l.layers[0]), 64);
        assert_eq!(layer_tsps(3, &l.layers[1]), 1728);
        // os mesmos números que o Chronos calcula: 0,441 e 11,895 Mbit/s
        assert!((layer_mbps(3, Guard::G1_16, &l.layers[0]) - 0.441).abs() < 0.001);
        assert!((layer_mbps(3, Guard::G1_16, &l.layers[1]) - 11.895).abs() < 0.001);
        // 13 segmentos de 64QAM 7/8 no modo 3, guarda 1/32: o máximo do ISDB-Tb (≈ 23,2 Mbit/s)
        let max = LayerConfig {
            segments: 13,
            modulation: Modulation::Qam64,
            code_rate: CodeRate::R7_8,
            interleaving: 0,
            source: None,
        };
        assert!((layer_mbps(3, Guard::G1_32, &max) - 23.23).abs() < 0.01);
    }

    #[test]
    fn conferencia_da_transmissao() {
        assert!(check_layout(&hitachi_layout()).is_ok());
        let bad = |f: &dyn Fn(&mut Layout)| {
            let mut l = hitachi_layout();
            f(&mut l);
            check_layout(&l).unwrap_err()
        };
        assert!(bad(&|l| l.layers[1].segments = 11).1.contains("somam 12"));
        assert_eq!(bad(&|l| l.mode = 4).0, "layout.mode");
        assert_eq!(
            bad(&|l| l.layers[0].interleaving = 3).0,
            "layout.layers[0].interleaving"
        );
        assert!(bad(&|l| l.layers[1].source = Some("A".into()))
            .1
            .contains("já vai"));
        assert!(bad(&|l| {
            l.layers[0].segments = 2;
            l.layers[1].segments = 11;
        })
        .1
        .contains("1SEG"));
    }

    #[test]
    fn quadro_tem_a_capacidade_de_cada_camada_e_o_iip() {
        let l = hitachi_layout();
        let m = arrangement(&l);
        assert_eq!(m.len(), 4352);
        assert_eq!(m[0], LAYER_IIP);
        assert_eq!(m.iter().filter(|c| **c == 1).count(), 64);
        assert_eq!(m.iter().filter(|c| **c == 2).count(), 1728);
        // espalhadas: a maior distância entre dois pacotes de B fica perto da média
        let pos: Vec<usize> = (0..m.len()).filter(|i| m[*i] == 2).collect();
        let gap = pos.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        assert!(gap <= 4, "distância máxima {gap}");
    }

    #[test]
    fn iip_gerado_e_lido_de_volta() {
        let mut l = hitachi_layout();
        l.layers[1].modulation = Modulation::Qam64;
        let p = iip_packet(&l, 0, 3);
        let t = tmcc_from_iip(&p).unwrap();
        assert_eq!((t.mode, t.guard, t.partial), (3, Guard::G1_16, true));
        assert_eq!(t.layers.len(), 2);
        assert_eq!(t.layers[1].modulation, Modulation::Qam64);
        assert_eq!(t.layers[1].segments, 12);
        assert_eq!(t.layers[0].interleaving, 2);
        assert_eq!(p[3] & 0x0F, 3);
    }

    fn content(data: &[u8], lay: u8) -> Vec<Vec<u8>> {
        data.chunks_exact(BTS)
            .filter(|p| layer(p) == lay && pid(p) != NULL_PID)
            .map(|p| {
                let mut x = p[..188].to_vec();
                if x[3] & 0x20 != 0 && x[4] >= 7 && x[5] & 0x10 != 0 {
                    x[6..12].fill(0); // o PCR muda de propósito
                }
                x
            })
            .collect()
    }

    fn rebuild(input: &[u8], l: Layout, frames: usize) -> (Vec<u8>, Rebuilder) {
        let mut r = Rebuilder::new(l, true);
        r.feed(&input[..input.len().min(4352 * BTS)]);
        let mut out = Vec::new();
        let mut fed = 4352 * BTS;
        for _ in 0..frames * r.slots_per_frame() {
            if fed < input.len() && r.out_slot % 64 == 0 {
                let end = (fed + 64 * BTS).min(input.len());
                r.feed(&input[fed..end]);
                fed = end;
            }
            out.extend_from_slice(&r.next_slot());
        }
        (out, r)
    }

    #[test]
    fn mesma_transmissao_remontada_leva_todo_o_conteudo_e_o_pcr_bate() {
        let input = test_signal(12, true);
        let (out, r) = rebuild(&input, hitachi_layout(), 10);
        let pk: Vec<&[u8]> = out.chunks_exact(BTS).collect();
        assert_eq!(pk.len(), 43_520);
        assert!(crate::bts::frame_head(pk[0]) && crate::bts::frame_head(pk[4352]));
        assert_eq!((tsp_counter(pk[4351]), tsp_counter(pk[4352])), (4351, 0));
        assert!(pk.iter().all(|p| crate::bts::parity_ok(p)));
        // o conteúdo de cada camada sai inteiro e na ordem
        let (ia, ib) = (content(&input, 1), content(&input, 2));
        let (oa, ob) = (content(&out, 1), content(&out, 2));
        assert_eq!(oa[..], ia[..oa.len()]);
        assert_eq!(ob[..], ib[..ob.len()]);
        assert!(ob.len() > 9 * 1296, "conteúdo de B saiu: {}", ob.len());
        assert_eq!(r.counts()[1].dropped, 0);
        // o IIP da saída descreve a transmissão
        let t = tmcc_from_iip(&pk[0][..188]).unwrap();
        assert_eq!(t.layers[1].segments, 12);
        // PCR: igual ao relógio da posição de saída, a menos de 1 µs (27 tiques)
        let pcrs: Vec<(usize, i128)> = pk
            .iter()
            .enumerate()
            .filter(|(_, p)| p[3] & 0x20 != 0 && p[4] >= 7 && p[5] & 0x10 != 0)
            .map(|(i, p)| {
                let b = (u64::from(p[6]) << 25)
                    | (u64::from(p[7]) << 17)
                    | (u64::from(p[8]) << 9)
                    | (u64::from(p[9]) << 1)
                    | u64::from(p[10] >> 7);
                (
                    i,
                    i128::from(b) * 300 + ((i128::from(p[10] & 1) << 8) | i128::from(p[11])),
                )
            })
            .collect();
        assert!(pcrs.len() > 50, "PCRs: {}", pcrs.len());
        let off: Vec<f64> = pcrs
            .iter()
            .map(|(i, v)| *v as f64 - *i as f64 * PCR_PER_SLOT_NUM as f64 / PCR_PER_SLOT_DEN as f64)
            .collect();
        let mean = off.iter().sum::<f64>() / off.len() as f64;
        let worst = off.iter().map(|o| (o - mean).abs()).fold(0.0, f64::max);
        assert!(worst < 27.0 * 2.0, "PCR fora: {worst} tiques");
    }

    #[test]
    fn modulacao_maior_cabe_e_menor_descarta_e_avisa() {
        let input = test_signal(12, true);
        // B em 64QAM 3/4: cabe com folga, o resto vira nulo
        let mut up = hitachi_layout();
        up.layers[1].modulation = Modulation::Qam64;
        let (out, r) = rebuild(&input, up, 10);
        assert_eq!(
            out.chunks_exact(BTS).filter(|p| layer(p) == 2).count(),
            10 * 2592
        );
        assert_eq!(r.counts()[1].dropped, 0);
        assert!(r.counts()[1].filled > 0);
        // B em QPSK 1/2: 576 por quadro, menos que o conteúdo (≈ 1296): descarta e conta
        let mut down = hitachi_layout();
        down.layers[1].modulation = Modulation::Qpsk;
        down.layers[1].code_rate = CodeRate::R1_2;
        let (_, r) = rebuild(&input, down, 10);
        assert!(r.counts()[1].dropped > 0, "{:?}", r.counts());
    }

    #[test]
    fn camada_da_entrada_pode_ir_para_outra_ou_ficar_de_fora() {
        let input = test_signal(6, false);
        // uma camada só, 13 segmentos 64QAM 3/4, levando o B; o 1SEG (A) fica de fora
        let one = Layout {
            mode: 3,
            guard: Guard::G1_16,
            partial: false,
            layers: vec![LayerConfig {
                segments: 13,
                modulation: Modulation::Qam64,
                code_rate: CodeRate::R3_4,
                interleaving: 2,
                source: Some("B".into()),
            }],
        };
        assert!(check_layout(&one).is_ok());
        let (out, _) = rebuild(&input, one, 4);
        assert_eq!(content(&out, 2).len(), 0);
        assert!(
            !content(&out, 1).is_empty(),
            "o B da entrada sai na camada A"
        );
        assert_eq!(content(&out, 1)[..20], content(&input, 2)[..20]);
    }
}
