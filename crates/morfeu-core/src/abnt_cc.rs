//! Legenda ABNT NBR 15606-1 (ARIB STD-B24, perfil latino) para o perfil ISDB-Tb (ADR-007).
//!
//! Gera os PES de legenda que a tabela do mux Hitachi declara (PES privado, `stream_type`
//! 0x06, component tag 0x30 no HD e 0x87 no 1SEG):
//! - **gestão** (`data_group_id` 0, a cada 0,5 s): idioma "por", formato e codificação de 8 bits;
//! - **texto** (`data_group_id` 1): limpa a tela e escreve as linhas na base da tela.
//!
//! Caracteres: o conjunto G0 alfanumérico (ASCII) em GL e a extensão latina em GR
//! (acentos do português pelo valor do ISO 8859-1), que são os conjuntos padrão do perfil
//! latino; nenhuma sequência de escape é necessária.

// Empacotamento de campos de bits em bytes: truncar é o objetivo.
#![allow(clippy::cast_possible_truncation)]

/// Tela da legenda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plane {
    /// Full-seg (perfil A), 960 x 540, component tag 0x30.
    FullSeg,
    /// 1SEG (perfil C), 320 x 180, component tag 0x87.
    OneSeg,
}

impl Plane {
    /// Pelo component tag da tabela do mux (0x87 = 1SEG).
    #[must_use]
    pub fn from_component_tag(tag: u8) -> Self {
        if tag == 0x87 {
            Self::OneSeg
        } else {
            Self::FullSeg
        }
    }

    /// Colunas e linhas em meia largura (MSZ), com o espaçamento do perfil latino.
    fn grid(self) -> (usize, usize) {
        match self {
            // 960 / ((36 + 2) / 2) e 540 / (36 + 16)
            Self::FullSeg => (50, 10),
            // 320 / ((18 + 2) / 2) e 180 / (18 + 16)
            Self::OneSeg => (32, 5),
        }
    }
}

/// CRC-16 do grupo de dados: polinômio x^16 + x^12 + x^5 + 1, valor inicial 0.
#[must_use]
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for b in data {
        crc ^= u16::from(*b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            };
        }
    }
    crc
}

/// Byte da extensão latina (GR) para um caractere fora do ASCII; `None` se não houver.
fn latin_extension(c: char) -> Option<u8> {
    // a tabela segue o ISO 8859-1 de 0xA1 a 0xFE, com estas trocas
    let special = [
        ('€', 0xA4),
        ('Š', 0xA6),
        ('š', 0xA8),
        ('ÿ', 0xAD),
        ('Ž', 0xB4),
        ('ž', 0xB8),
        ('Œ', 0xBC),
        ('œ', 0xBD),
        ('Ÿ', 0xBE),
    ];
    if let Some((_, b)) = special.iter().find(|(ch, _)| *ch == c) {
        return Some(*b);
    }
    let cp = u32::from(c);
    let replaced = [0xA4, 0xA6, 0xA8, 0xAD, 0xB4, 0xB8, 0xBC, 0xBD, 0xBE];
    ((0xA1..=0xFE).contains(&cp) && !replaced.contains(&cp)).then_some(cp as u8)
}

/// Texto no código de 8 bits do perfil latino: ASCII em GL, acentos em GR; o resto vira "?".
#[must_use]
pub fn encode_text(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match u32::from(c) {
            0x20..=0x7E => c as u8,
            _ => latin_extension(c).unwrap_or(b'?'),
        })
        .collect()
}

/// Corpo do texto: limpa a tela e escreve cada linha centralizada na base, em meia largura.
#[must_use]
pub fn statement_body(lines: &[String], plane: Plane) -> Vec<u8> {
    let (cols, rows) = plane.grid();
    let mut b = vec![0x0C]; // CS: limpa a tela
    let lines: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let shown = &lines[lines.len().saturating_sub(rows - 1)..];
    let first_row = rows - 1 - shown.len();
    for (i, line) in shown.iter().enumerate() {
        let text = encode_text(line.trim());
        let text = &text[..text.len().min(cols)];
        let col = (cols - text.len()) / 2;
        // APS linha/coluna, MSZ (meia largura), WHF (branco)
        b.extend_from_slice(&[
            0x1C,
            0x40 | (first_row + i) as u8,
            0x40 | col as u8,
            0x89,
            0x87,
        ]);
        b.extend_from_slice(text);
    }
    b
}

fn data_group(data_group_id: u8, data: &[u8]) -> Vec<u8> {
    let mut g = vec![
        data_group_id << 2,
        0,
        0,
        (data.len() >> 8) as u8,
        data.len() as u8,
    ];
    g.extend_from_slice(data);
    let crc = crc16(&g);
    g.extend_from_slice(&crc.to_be_bytes());
    g
}

/// Grupo de dados de gestão: um idioma ("por"), exibição automática, 960 x 540 horizontal,
/// código de 8 bits, sem roll-up.
#[must_use]
pub fn management_group() -> Vec<u8> {
    let mut d = vec![0x3F]; // TMD = 00 (livre) + reservados
    d.push(1); // num_languages
    d.push(0x00); // language_tag 0, DMF 0000 (exibição automática)
    d.extend_from_slice(b"por");
    d.push(0b1000_0000); // format 1000 (960 x 540 horizontal), TCS 00, rollup_mode 00
    d.extend_from_slice(&[0, 0, 0]); // sem unidades de dados
    data_group(0x00, &d)
}

/// Grupo de dados de texto (idioma 1) com o corpo dado.
#[must_use]
pub fn statement_group(body: &[u8]) -> Vec<u8> {
    let mut unit = vec![0x1F, 0x20]; // separador e "texto"
    unit.extend_from_slice(&[
        (body.len() >> 16) as u8,
        (body.len() >> 8) as u8,
        body.len() as u8,
    ]);
    unit.extend_from_slice(body);
    let mut d = vec![0x3F]; // TMD = 00
    d.extend_from_slice(&[
        (unit.len() >> 16) as u8,
        (unit.len() >> 8) as u8,
        unit.len() as u8,
    ]);
    d.extend_from_slice(&unit);
    data_group(0x01, &d)
}

/// PES sincronizado (`stream_id` 0xBD, com PTS) com um grupo de dados de legenda.
#[must_use]
pub fn pes(group: &[u8], pts: u64) -> Vec<u8> {
    let mut payload = vec![0x80, 0xFF, 0xF0]; // data_identifier, private_stream_id, cabeçalho 0
    payload.extend_from_slice(group);
    let len = 3 + 5 + payload.len();
    let pts = pts & ((1 << 33) - 1);
    let mut p = vec![0, 0, 1, 0xBD, (len >> 8) as u8, len as u8, 0x81, 0x80, 5];
    p.push(0x21 | (((pts >> 30) as u8) << 1));
    p.push((pts >> 22) as u8);
    p.push((((pts >> 15) as u8) << 1) | 1);
    p.push((pts >> 7) as u8);
    p.push(((pts as u8) << 1) | 1);
    p.extend_from_slice(&payload);
    p
}

// ------------------------------------------------------------------ CEA-608 -> ABNT

/// PTS (90 kHz) do cabeçalho de um PES, se houver.
#[must_use]
pub fn pes_pts(pes: &[u8]) -> Option<u64> {
    if pes.len() < 14 || pes[..3] != [0, 0, 1] || pes[7] & 0x80 == 0 {
        return None;
    }
    let b = &pes[9..14];
    Some(
        (u64::from(b[0] >> 1 & 7) << 30)
            | (u64::from(b[1]) << 22)
            | (u64::from(b[2] >> 1) << 15)
            | (u64::from(b[3]) << 7)
            | u64::from(b[4] >> 1),
    )
}

/// `cc_data` (triplas CEA-708) das SEI A/53 ("GA94") de um PES de vídeo H.264.
#[must_use]
pub fn a53_cc_data(pes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if pes.len() < 9 {
        return out;
    }
    let es = &pes[(9 + usize::from(pes[8])).min(pes.len())..];
    // NALs: separados por 00 00 01
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    for (k, &s) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map_or(es.len(), |n| n - 3);
        if s >= end || es[s] & 0x1F != 6 {
            continue;
        }
        // tira os bytes de prevenção de emulação (00 00 03)
        let mut rbsp = Vec::with_capacity(end - s);
        let mut zeros = 0;
        for &b in &es[s + 1..end] {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            rbsp.push(b);
        }
        sei_cc(&rbsp, &mut out);
    }
    out
}

fn sei_cc(mut r: &[u8], out: &mut Vec<u8>) {
    while r.len() >= 2 && r[0] != 0x80 {
        let read = |r: &mut &[u8]| {
            let mut v = 0usize;
            while let Some((&b, rest)) = r.split_first() {
                *r = rest;
                v += usize::from(b);
                if b != 0xFF {
                    break;
                }
            }
            v
        };
        let kind = read(&mut r);
        let size = read(&mut r);
        if size > r.len() {
            return;
        }
        let (msg, rest) = r.split_at(size);
        r = rest;
        // user_data_registered_itu_t_t35: EUA (0xB5), ATSC (0x0031), "GA94", cc_data (3)
        if kind == 4 && msg.len() >= 10 && msg[..8] == [0xB5, 0, 0x31, b'G', b'A', b'9', b'4', 3] {
            let count = usize::from(msg[8] & 0x1F);
            let data = &msg[10..];
            out.extend_from_slice(&data[..(count * 3).min(data.len() / 3 * 3)]);
        }
    }
}

/// Gestão repetida a cada 0,5 s: quem sintoniza começa a mostrar logo, e o PID nunca passa
/// 700 ms sem PTS (TR 101 290, 2.5).
const MANAGEMENT_EVERY: u64 = 45_000;
/// Roll-up "digitando": a tela que só ganha letras sai no máximo a cada 300 ms.
const TYPING_EVERY: u64 = 27_000;
/// Quadros guardados para pôr o CC na ordem de exibição (quadros B).
const REORDER: usize = 8;

/// Converte o CC1 (CEA-608) que vem no vídeo em legenda ABNT, com o PTS do quadro.
#[derive(Debug)]
pub struct Generator {
    plane: Plane,
    dec: crate::cea608::Decoder,
    frames: std::collections::BTreeMap<u64, Vec<u8>>,
    last_management: Option<u64>,
    shown: String,
    shown_at: u64,
    pending: Option<String>,
}

impl Generator {
    /// Gerador para a tela dada.
    #[must_use]
    pub fn new(plane: Plane) -> Self {
        Self {
            plane,
            dec: crate::cea608::Decoder::default(),
            frames: std::collections::BTreeMap::new(),
            last_management: None,
            shown: String::new(),
            shown_at: 0,
            pending: None,
        }
    }

    /// Um PES de vídeo inteiro; devolve os PES de legenda a transmitir.
    pub fn video_pes(&mut self, pes: &[u8]) -> Vec<Vec<u8>> {
        let Some(pts) = pes_pts(pes) else {
            return Vec::new();
        };
        self.frames.insert(pts, a53_cc_data(pes));
        let mut out = Vec::new();
        while self.frames.len() > REORDER {
            if let Some((pts, cc)) = self.frames.pop_first() {
                self.frame(pts, &cc, &mut out);
            }
        }
        out
    }

    fn frame(&mut self, pts: u64, cc: &[u8], out: &mut Vec<Vec<u8>>) {
        if self
            .last_management
            .is_none_or(|t| pts.wrapping_sub(t) & ((1 << 33) - 1) >= MANAGEMENT_EVERY)
        {
            out.push(pes(&management_group(), pts));
            self.last_management = Some(pts);
        }
        for pair in crate::cea608::field1_pairs(cc) {
            if let Some(text) = self.dec.feed(pair) {
                self.pending = Some(text);
            }
        }
        let Some(text) = self.pending.take() else {
            return;
        };
        let typing = !self.shown.is_empty() && text.starts_with(self.shown.as_str());
        let elapsed = pts.wrapping_sub(self.shown_at) & ((1 << 33) - 1);
        if text == self.shown {
            return;
        }
        if typing && elapsed < TYPING_EVERY {
            self.pending = Some(text);
            return;
        }
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        out.push(pes(
            &statement_group(&statement_body(&lines, self.plane)),
            pts,
        ));
        self.shown = text;
        self.shown_at = pts;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;

    /// PES de vídeo H.264 com uma SEI A/53 levando os pares dados (com prevenção de emulação).
    pub(crate) fn video_pes_with_cc(pts: u64, pairs: &[[u8; 2]]) -> Vec<u8> {
        let mut sei = vec![
            0xB5,
            0,
            0x31,
            b'G',
            b'A',
            b'9',
            b'4',
            3,
            0x40 | pairs.len() as u8,
            0xFF,
        ];
        for p in pairs {
            sei.extend_from_slice(&[0xFC, p[0], p[1]]);
        }
        sei.push(0xFF);
        let mut rbsp = vec![4, sei.len() as u8];
        rbsp.extend_from_slice(&sei);
        rbsp.push(0x80);
        let mut nal = vec![0, 0, 0, 1, 0x06];
        let mut zeros = 0;
        for b in rbsp {
            if zeros >= 2 && b <= 3 {
                nal.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            nal.push(b);
        }
        nal.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00]);
        let mut p = pes(&[], pts);
        p[3] = 0xE0;
        p.truncate(14);
        p.extend_from_slice(&nal);
        p[4] = 0;
        p[5] = 0;
        p
    }

    fn texts(out: &[Vec<u8>]) -> Vec<String> {
        out.iter()
            .filter(|p| p[17] >> 2 == 1)
            .map(|p| {
                let body = &p[17 + 5 + 4 + 5..p.len() - 2];
                body.iter()
                    .filter(|b| (0x20..0x7F).contains(*b))
                    .map(|b| *b as char)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn cc_da_sei_a53_sai_com_o_pts_do_quadro() {
        use crate::cea608::{parity, rollup_line};
        let mut g = Generator::new(Plane::FullSeg);
        let mut out = Vec::new();
        let mut pts = 900_000;
        // a SEI tem pares com bytes zero: a prevenção de emulação tem de ser desfeita
        assert_eq!(
            a53_cc_data(&video_pes_with_cc(1, &[[0, 0]])),
            vec![0xFC, 0, 0]
        );
        for pair in rollup_line("BOA NOITE") {
            out.extend(g.video_pes(&video_pes_with_cc(pts, &[pair])));
            pts += 3003;
        }
        // 2 s parado: a "digitação" termina, sai a tela inteira
        for _ in 0..60 {
            out.extend(g.video_pes(&video_pes_with_cc(pts, &[[parity(0), parity(0)]])));
            pts += 3003;
        }
        let mgmt = out.iter().filter(|p| p[17] >> 2 == 0).count();
        assert!((4..=6).contains(&mgmt), "gestão a cada 0,5 s: {mgmt}");
        let t = texts(&out);
        assert!(t.len() < 9, "não sai uma legenda por letra: {t:?}");
        assert!(t.last().unwrap().ends_with("BOA NOITE"), "{t:?}");
        // o PTS é o de um quadro de vídeo
        assert!(out
            .iter()
            .all(|p| (pes_pts(p).unwrap() - 900_000) % 3003 == 0));
    }

    #[test]
    fn crc_do_grupo_bate_com_o_ccitt_de_valor_inicial_zero() {
        // CRC-16/XMODEM de "123456789" = 0x31C3
        assert_eq!(crc16(b"123456789"), 0x31C3);
        let g = management_group();
        assert_eq!(crc16(&g), 0, "CRC no fim zera o resto");
    }

    #[test]
    fn acentos_do_portugues_vao_pela_extensao_latina() {
        assert_eq!(encode_text("Ação!"), vec![b'A', 0xE7, 0xE3, b'o', b'!']);
        assert_eq!(
            encode_text("É só €5"),
            vec![0xC9, b' ', b's', 0xF3, b' ', 0xA4, b'5']
        );
        assert_eq!(encode_text("日"), vec![b'?']);
    }

    #[test]
    fn texto_limpa_a_tela_e_escreve_na_base_centralizado() {
        let b = statement_body(&["Bom dia".into(), "Aracaju".into()], Plane::FullSeg);
        assert_eq!(b[0], 0x0C);
        // a última linha da tela (9) fica de margem: linhas 7 e 8, coluna (50 - 7) / 2 = 21
        assert_eq!(&b[1..6], &[0x1C, 0x47, 0x40 | 0x15, 0x89, 0x87]);
        assert_eq!(&b[6..13], b"Bom dia");
        assert_eq!(&b[13..16], &[0x1C, 0x48, 0x40 | 0x15]);
        // vazio: só limpa
        assert_eq!(statement_body(&[], Plane::OneSeg), vec![0x0C]);
    }

    #[test]
    fn no_1seg_cabem_32_colunas_e_4_linhas() {
        let lines: Vec<String> = (0..6).map(|_| "x".repeat(40)).collect();
        let b = statement_body(&lines, Plane::OneSeg);
        let aps: Vec<&[u8]> = b.windows(3).filter(|w| w[0] == 0x1C).collect();
        assert_eq!(aps.len(), 4, "só as 4 últimas linhas");
        assert_eq!(aps[0][1], 0x40, "a primeira na linha 0");
        assert_eq!(aps[0][2], 0x40, "linha cheia começa na coluna 0");
        assert!(b.windows(32).any(|w| w.iter().all(|c| *c == b'x')));
        assert!(
            !b.windows(33).any(|w| w.iter().all(|c| *c == b'x')),
            "cortada em 32"
        );
    }

    #[test]
    fn pes_leva_pts_e_o_cabecalho_de_dados_da_legenda() {
        let g = statement_group(&[0x0C]);
        let p = pes(&g, 0x1_2345_6789);
        assert_eq!(&p[..4], &[0, 0, 1, 0xBD]);
        assert_eq!(usize::from(p[4]) << 8 | usize::from(p[5]), p.len() - 6);
        let pts = (u64::from(p[9] >> 1 & 7) << 30)
            | (u64::from(p[10]) << 22)
            | (u64::from(p[11] >> 1) << 15)
            | (u64::from(p[12]) << 7)
            | u64::from(p[13] >> 1);
        assert_eq!(pts, 0x1_2345_6789);
        assert_eq!(&p[14..17], &[0x80, 0xFF, 0xF0]);
        assert_eq!(&p[17..], &g[..]);
        // grupo de texto: id 1, tamanho, TMD, laço de unidades, unidade 0x1F 0x20
        assert_eq!(g[0] >> 2, 1);
        assert_eq!(&g[5..9], &[0x3F, 0, 0, 6]);
        assert_eq!(&g[9..14], &[0x1F, 0x20, 0, 0, 1]);
        assert_eq!(crc16(&g), 0);
    }
}
