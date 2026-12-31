//! CEA-608 sem E/S (marco M10): o mínimo para legenda de TV brasileira e americana
//! passar pelo Morfeu e virar WebVTT.
//!
//! - **Codificação** de legenda de teste em *roll-up* (a emulação não tem VANC).
//! - **Decodificação** do canal CC1 (campo 1): *roll-up* (RU2–RU4), *pop-on*
//!   (RCL/EOC), *paint-on* (RDC), retorno de carro, apagamentos (EDM/ENM) e o conjunto
//!   básico de caracteres, com os acentos do português (tabela 50 da norma).
//!
//! O que a decodificação devolve é a **mudança do texto em tela**, com o instante; a
//! saída WebVTT monta as deixas a partir disso.

/// Bit de paridade ímpar do CEA-608.
#[must_use]
pub fn parity(b: u8) -> u8 {
    let b = b & 0x7F;
    if b.count_ones() % 2 == 0 {
        b | 0x80
    } else {
        b
    }
}

/// `cc_data` de um quadro: um par do campo 1 (`cc_type = 0`, válido).
#[must_use]
pub fn cc_data_triplet(pair: [u8; 2]) -> [u8; 3] {
    [0xFC, parity(pair[0]), parity(pair[1])]
}

/// Como um caractere vira CEA-608: byte do conjunto básico, par especial (0x11) ou
/// estendido (0x12/0x13, que apaga o básico mandado antes como reserva).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    Basic(u8),
    Special(u8),
    Extended(u8, u8, u8),
}

fn glyph(c: char) -> Option<Glyph> {
    use Glyph::{Basic, Extended, Special};
    Some(match c {
        // trocas do conjunto básico (tabela 50)
        'á' => Basic(0x2A),
        'é' => Basic(0x5C),
        'í' => Basic(0x5E),
        'ó' => Basic(0x5F),
        'ú' => Basic(0x60),
        'ç' => Basic(0x7B),
        'Ñ' => Basic(0x7D),
        'ñ' => Basic(0x7E),
        // posições do ASCII que mostram outra coisa no 608
        '*' | '\\' | '^' | '_' | '`' | '{' | '|' | '}' | '~' => Basic(b' '),
        c if c.is_ascii() && !c.is_ascii_control() => Basic(c as u8),
        // especiais
        '°' => Special(0x31),
        '♪' => Special(0x37),
        'à' => Special(0x38),
        'è' => Special(0x3A),
        'â' => Special(0x3B),
        'ê' => Special(0x3C),
        'î' => Special(0x3D),
        'ô' => Special(0x3E),
        'û' => Special(0x3F),
        // estendidos (com a letra sem acento antes, para quem não os mostra)
        'Á' => Extended(b'A', 0x12, 0x20),
        'É' => Extended(b'E', 0x12, 0x21),
        'Ó' => Extended(b'O', 0x12, 0x22),
        'Ú' => Extended(b'U', 0x12, 0x23),
        'Ü' => Extended(b'U', 0x12, 0x24),
        'ü' => Extended(b'u', 0x12, 0x25),
        'À' => Extended(b'A', 0x12, 0x30),
        'Â' => Extended(b'A', 0x12, 0x31),
        'Ç' => Extended(b'C', 0x12, 0x32),
        'È' => Extended(b'E', 0x12, 0x33),
        'Ê' => Extended(b'E', 0x12, 0x34),
        'Î' => Extended(b'I', 0x12, 0x37),
        'Ô' => Extended(b'O', 0x12, 0x3A),
        'Ù' => Extended(b'U', 0x12, 0x3B),
        'ù' => Extended(b'u', 0x12, 0x3C),
        'Û' => Extended(b'U', 0x12, 0x3D),
        'Ã' => Extended(b'A', 0x13, 0x20),
        'ã' => Extended(b'a', 0x13, 0x21),
        'Í' => Extended(b'I', 0x13, 0x22),
        'Ì' => Extended(b'I', 0x13, 0x23),
        'ì' => Extended(b'i', 0x13, 0x24),
        'Ò' => Extended(b'O', 0x13, 0x25),
        'ò' => Extended(b'o', 0x13, 0x26),
        'Õ' => Extended(b'O', 0x13, 0x27),
        'õ' => Extended(b'o', 0x13, 0x28),
        _ => return None,
    })
}

/// Texto em pares CEA-608 do CC1, com os acentos do português: o básico vai dois por
/// par; especiais e estendidos vão dobrados, como os códigos de controle.
/// Caractere sem representação vira espaço.
#[must_use]
pub fn encode_text(text: &str) -> Vec<[u8; 2]> {
    let mut out = Vec::new();
    let mut pending: Option<u8> = None;
    let flush = |out: &mut Vec<[u8; 2]>, pending: &mut Option<u8>| {
        if let Some(b) = pending.take() {
            out.push([b, 0x00]);
        }
    };
    for c in text.chars() {
        match glyph(c).unwrap_or(Glyph::Basic(b' ')) {
            Glyph::Basic(b) => match pending.take() {
                Some(p) => out.push([p, b]),
                None => pending = Some(b),
            },
            Glyph::Special(b) => {
                flush(&mut out, &mut pending);
                out.extend([[0x11, b], [0x11, b]]);
            }
            Glyph::Extended(base, b1, b2) => {
                match pending.take() {
                    Some(p) => out.push([p, base]),
                    None => out.push([base, 0x00]),
                }
                out.extend([[b1, b2], [b1, b2]]);
            }
        }
    }
    flush(&mut out, &mut pending);
    out
}

/// Uma linha em *roll-up* de `rows` linhas (2 a 4): modo, retorno de carro, posição na
/// última linha e o texto.
#[must_use]
pub fn rollup_text(rows: u8, text: &str) -> Vec<[u8; 2]> {
    let ru = [0x14, 0x23 + rows.clamp(2, 4)];
    let mut out = vec![ru, ru, CR, CR, PAC_ROW15, PAC_ROW15];
    out.extend(encode_text(text));
    out
}

/// Quebra o texto em linhas de até `width` colunas (32 no CEA-608), sem cortar palavra
/// (uma palavra maior que a linha é cortada).
#[must_use]
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut w: Vec<char> = word.chars().collect();
        while w.len() > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            lines.push(w.drain(..width).collect());
        }
        let w: String = w.into_iter().collect();
        if w.is_empty() {
            continue;
        }
        let need = cur.chars().count() + usize::from(!cur.is_empty()) + w.chars().count();
        if need > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Par nulo (preenchimento de quadro sem legenda).
pub const NULL_PAIR: [u8; 2] = [0x00, 0x00];

const RU2: [u8; 2] = [0x14, 0x25];
const CR: [u8; 2] = [0x14, 0x2D];
const PAC_ROW15: [u8; 2] = [0x14, 0x70];

/// Uma linha de legenda em *roll-up* de 2 linhas: comandos dobrados (como manda a
/// norma) e o texto em pares. Caracteres fora do ASCII básico viram espaço.
#[must_use]
pub fn rollup_line(text: &str) -> Vec<[u8; 2]> {
    let mut out = vec![RU2, RU2, CR, CR, PAC_ROW15, PAC_ROW15];
    let bytes: Vec<u8> = text
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b' '
            }
        })
        .collect();
    for ch in bytes.chunks(2) {
        out.push([ch[0], ch.get(1).copied().unwrap_or(0)]);
    }
    out
}

/// Caractere do conjunto básico (0x20–0x7F), com as trocas da tabela 50.
fn basic_char(b: u8) -> Option<char> {
    Some(match b {
        0x2A => 'á',
        0x5C => 'é',
        0x5E => 'í',
        0x5F => 'ó',
        0x60 => 'ú',
        0x7B => 'ç',
        0x7C => '÷',
        0x7D => 'Ñ',
        0x7E => 'ñ',
        0x7F => '█',
        0x20..=0x7A => char::from(b),
        _ => return None,
    })
}

/// Caracteres especiais (0x11/0x19 + 0x30–0x3F).
fn special_char(b: u8) -> Option<char> {
    const T: [char; 16] = [
        '®', '°', '½', '¿', '™', '¢', '£', '♪', 'à', ' ', 'è', 'â', 'ê', 'î', 'ô', 'û',
    ];
    (0x30..=0x3F).contains(&b).then(|| T[usize::from(b - 0x30)])
}

/// Estendidos (0x12/0x13 + 0x20–0x3F): só os que aparecem em português e espanhol.
/// Posições da tabela da norma (CEA-608-E, conjuntos espanhol/francês e
/// português/alemão). Até 30/12/2026 Ô, Ò, ò, Õ e õ estavam uma posição fora.
fn extended_char(b1: u8, b2: u8) -> Option<char> {
    let c = match (b1 & 0x17, b2) {
        (0x12, 0x20) => 'Á',
        (0x12, 0x21) => 'É',
        (0x12, 0x22) => 'Ó',
        (0x12, 0x23) => 'Ú',
        (0x12, 0x24) => 'Ü',
        (0x12, 0x25) => 'ü',
        (0x12, 0x2A) => '¡',
        (0x12, 0x30) => 'À',
        (0x12, 0x31) => 'Â',
        (0x12, 0x32) => 'Ç',
        (0x12, 0x33) => 'È',
        (0x12, 0x34) => 'Ê',
        (0x12, 0x37) => 'Î',
        (0x12, 0x3A) => 'Ô',
        (0x12, 0x3B) => 'Ù',
        (0x12, 0x3C) => 'ù',
        (0x12, 0x3D) => 'Û',
        (0x13, 0x20) => 'Ã',
        (0x13, 0x21) => 'ã',
        (0x13, 0x22) => 'Í',
        (0x13, 0x23) => 'Ì',
        (0x13, 0x24) => 'ì',
        (0x13, 0x25) => 'Ò',
        (0x13, 0x26) => 'ò',
        (0x13, 0x27) => 'Õ',
        (0x13, 0x28) => 'õ',
        _ => return None,
    };
    Some(c)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    PopOn,
    RollUp(usize),
    PaintOn,
}

/// Decodificador do CC1.
#[derive(Debug, Clone)]
pub struct Decoder {
    mode: Mode,
    displayed: Vec<String>,
    buffer: Vec<String>,
    last_control: Option<[u8; 2]>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            mode: Mode::PopOn,
            displayed: Vec::new(),
            buffer: Vec::new(),
            last_control: None,
        }
    }
}

impl Decoder {
    /// Texto em tela (linhas unidas por `\n`); vazio = nada em tela.
    #[must_use]
    pub fn screen(&self) -> String {
        self.displayed
            .iter()
            .map(|l| l.trim_end())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn target(&mut self) -> &mut Vec<String> {
        match self.mode {
            Mode::PopOn => &mut self.buffer,
            Mode::RollUp(_) | Mode::PaintOn => &mut self.displayed,
        }
    }

    fn push_char(&mut self, c: char) {
        let t = self.target();
        if t.is_empty() {
            t.push(String::new());
        }
        if let Some(l) = t.last_mut() {
            l.push(c);
        }
    }

    fn backspace(&mut self) {
        if let Some(l) = self.target().last_mut() {
            l.pop();
        }
    }

    /// Processa um par (com paridade). Devolve `Some(texto)` quando a tela muda.
    pub fn feed(&mut self, pair: [u8; 2]) -> Option<String> {
        let (b1, b2) = (pair[0] & 0x7F, pair[1] & 0x7F);
        if b1 == 0 && b2 == 0 {
            return None;
        }
        let before = self.screen();
        if (0x10..=0x1F).contains(&b1) && (0x20..=0x7F).contains(&b2) {
            // códigos de controle vêm dobrados: o repetido em seguida é ignorado
            if self.last_control == Some([b1, b2]) {
                self.last_control = None;
                return None;
            }
            self.last_control = Some([b1, b2]);
            // só o canal CC1 (bit 3 do primeiro byte desligado)
            if b1 & 0x08 != 0 {
                return None;
            }
            self.control(b1, b2);
        } else {
            self.last_control = None;
            for b in [b1, b2] {
                if let Some(c) = basic_char(b) {
                    self.push_char(c);
                }
            }
        }
        let after = self.screen();
        (after != before).then_some(after)
    }

    fn control(&mut self, b1: u8, b2: u8) {
        match (b1 & 0x17, b2) {
            (0x14, 0x20) => self.mode = Mode::PopOn, // RCL
            (0x14, 0x21) => self.backspace(),        // BS
            (0x14, 0x25..=0x27) => {
                let rows = usize::from(b2 - 0x23); // RU2, RU3, RU4
                if !matches!(self.mode, Mode::RollUp(_)) {
                    self.displayed.clear();
                }
                self.mode = Mode::RollUp(rows);
            }
            (0x14, 0x29) => self.mode = Mode::PaintOn, // RDC
            (0x14, 0x2C) => self.displayed.clear(),    // EDM
            (0x14, 0x2D) => {
                // CR
                if let Mode::RollUp(rows) = self.mode {
                    self.displayed.push(String::new());
                    while self.displayed.len() > rows {
                        self.displayed.remove(0);
                    }
                }
            }
            (0x14, 0x2E) => self.buffer.clear(), // ENM
            (0x14, 0x2F) => {
                // EOC
                std::mem::swap(&mut self.displayed, &mut self.buffer);
                self.mode = Mode::PopOn;
            }
            (0x11 | 0x19, b) if special_char(b).is_some() => {
                if let Some(c) = special_char(b) {
                    self.push_char(c);
                }
            }
            (0x12 | 0x13, b) if (0x20..=0x3F).contains(&b) => {
                // o estendido substitui o caractere básico mandado antes
                self.backspace();
                if let Some(c) = extended_char(b1, b) {
                    self.push_char(c);
                }
            }
            // PAC (posição): no pop-on e no paint-on, linha nova; no roll-up, nada
            (_, 0x40..=0x7F) if !matches!(self.mode, Mode::RollUp(_)) => {
                let t = self.target();
                if t.last().is_some_and(|l| !l.is_empty()) {
                    t.push(String::new());
                }
            }
            // DER, códigos de meio de linha, tabulação etc.: sem efeito no texto
            _ => {}
        }
    }
}

/// Pares do campo 1 (CC1/CC2) num `cc_data` CEA-708 (triplas).
#[must_use]
pub fn field1_pairs(cc_data: &[u8]) -> Vec<[u8; 2]> {
    cc_data
        .chunks_exact(3)
        // cc_valid ligado e cc_type 0 (campo 1)
        .filter(|t| t[0] & 0x07 == 0x04)
        .map(|t| [t[1], t[2]])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(d: &mut Decoder, pairs: &[[u8; 2]]) -> Vec<String> {
        pairs
            .iter()
            .filter_map(|p| d.feed([parity(p[0]), parity(p[1])]))
            .collect()
    }

    #[test]
    fn paridade_impar() {
        assert_eq!(parity(0x00), 0x80);
        assert_eq!(parity(0x14), 0x94);
        assert_eq!(parity(0x25), 0x25);
        assert!((0..128u8).all(|b| parity(b).count_ones() % 2 == 1));
        assert_eq!(cc_data_triplet([0x14, 0x25]), [0xFC, 0x94, 0x25]);
    }

    #[test]
    fn roll_up_ida_e_volta() {
        let mut d = Decoder::default();
        feed_all(&mut d, &rollup_line("MORFEU OK"));
        assert_eq!(d.screen(), "MORFEU OK");
        feed_all(&mut d, &rollup_line("SEGUNDA"));
        assert_eq!(d.screen(), "MORFEU OK\nSEGUNDA");
        feed_all(&mut d, &rollup_line("TERCEIRA"));
        // roll-up de 2 linhas: a primeira sobe e sai
        assert_eq!(d.screen(), "SEGUNDA\nTERCEIRA");
    }

    #[test]
    fn pop_on_aparece_so_no_eoc_e_some_no_edm() {
        let mut d = Decoder::default();
        let mut pairs = vec![[0x14, 0x20], [0x14, 0x20], [0x14, 0x70], [0x14, 0x70]];
        pairs.push(*b"BO");
        pairs.push(*b"M ");
        pairs.push(*b"DI");
        pairs.push([b'A', 0]);
        let changes = feed_all(&mut d, &pairs);
        assert!(changes.is_empty(), "pop-on não aparece antes do EOC");
        let changes = feed_all(&mut d, &[[0x14, 0x2F], [0x14, 0x2F]]);
        assert_eq!(changes, ["BOM DIA"]);
        let changes = feed_all(&mut d, &[[0x14, 0x2C], [0x14, 0x2C]]);
        assert_eq!(changes, [""]);
    }

    #[test]
    fn acentos_do_portugues() {
        let mut d = Decoder::default();
        // "Ação": A, ç (0x7B), ã (estendido 0x13 0x21 depois de 'a'), o
        let mut p = rollup_line("A");
        p.push([0x7B, b'a']);
        p.push([0x13, 0x21]);
        p.push([b'o', 0]);
        feed_all(&mut d, &p);
        assert_eq!(d.screen(), "Ação");
        let mut d = Decoder::default();
        let mut p = rollup_line("");
        p.push([0x5C, 0x2A]); // é á
        p.push([0x11, 0x37]); // ♪
        feed_all(&mut d, &p);
        assert_eq!(d.screen(), "éá♪");
    }

    #[test]
    fn controle_dobrado_vale_uma_vez_e_cc2_e_ignorado() {
        let mut d = Decoder::default();
        feed_all(&mut d, &rollup_line("UM"));
        // CR dobrado: sobe uma linha só
        feed_all(&mut d, &[[0x14, 0x2D], [0x14, 0x2D], *b"DO", *b"IS"]);
        assert_eq!(d.screen(), "UM\nDOIS");
        // comando do CC2 (0x1C) não mexe no CC1
        feed_all(&mut d, &[[0x1C, 0x2C], [0x1C, 0x2C]]);
        assert_eq!(d.screen(), "UM\nDOIS");
    }

    #[test]
    fn pares_do_campo_1_no_cc_data() {
        let cc = [
            0xFC, 0x94, 0x25, 0xFD, 0x80, 0x80, 0xFA, 0, 0, 0xF8, 0x94, 0x2C,
        ];
        // só o primeiro é campo 1 válido (0xFD = campo 2; 0xFA/0xF8 = inválido)
        assert_eq!(field1_pairs(&cc), [[0x94, 0x25]]);
    }

    #[test]
    fn texto_com_acentos_ida_e_volta() {
        let frase = "Ação em São Paulo: ônibus à noite, pé, açaí, ÓTIMO, CÔRTE, Ônix e õ";
        let mut d = Decoder::default();
        let mut last = String::new();
        for p in rollup_text(3, frase) {
            if let Some(s) = d.feed(p) {
                last = s;
            }
        }
        assert_eq!(last, frase);
    }

    #[test]
    fn quebra_em_linhas_de_32() {
        let l = wrap(
            "O governo de Sergipe anunciou nesta terça-feira um novo pacote de obras",
            32,
        );
        assert!(l.iter().all(|x| x.chars().count() <= 32), "{l:?}");
        assert_eq!(
            l.join(" "),
            "O governo de Sergipe anunciou nesta terça-feira um novo pacote de obras"
        );
        assert_eq!(wrap("", 32), Vec::<String>::new());
        assert_eq!(wrap(&"a".repeat(40), 32).len(), 2);
    }
}
