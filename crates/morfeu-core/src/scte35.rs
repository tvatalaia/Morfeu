//! SCTE-35 (ANSI/SCTE 35 2023) sem E/S (marco M9, T9.1): `splice_info_section` com
//! `splice_null`, `splice_insert` e `time_signal`, montagem em pacotes TS e o relógio
//! de PTS do multiplexador.
//!
//! Os testes conferem byte a byte com os exemplos da própria norma (§14).

use std::fmt;

/// Relógio de 90 kHz.
pub const CLOCK: u64 = 90_000;
/// Os PTS têm 33 bits.
pub const PTS_MASK: u64 = (1 << 33) - 1;
/// O `mpegtsmux` do GStreamer soma 1 hora (3600 s) ao tempo de execução ao gerar o PTS
/// (medido: primeiro quadro em t≈0 sai com PTS 324 000 000).
pub const MUX_PTS_BASE: u64 = 3600 * CLOCK;

/// Tempo de execução do GStreamer (ns) → PTS no TS.
#[must_use]
pub fn running_time_to_pts(rt_ns: u64) -> u64 {
    // ns → 90 kHz sem estourar: (ns / 1e9) * 90000 = ns * 9 / 100000
    let ticks = u128::from(rt_ns) * 9 / 100_000;
    #[allow(clippy::cast_possible_truncation)]
    let ticks = (ticks & u128::from(PTS_MASK)) as u64;
    (ticks + MUX_PTS_BASE) & PTS_MASK
}

/// Milissegundos → ticks de 90 kHz.
#[must_use]
pub fn ms_to_ticks(ms: u64) -> u64 {
    ms * 90
}

/// `break_duration()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakDuration {
    /// O equipamento a jusante volta sozinho ao fim do break.
    pub auto_return: bool,
    /// Duração em ticks de 90 kHz.
    pub duration: u64,
}

/// `splice_insert()` (sempre `program_splice_flag = 1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpliceInsert {
    /// `splice_event_id`.
    pub event_id: u32,
    /// Cancela um evento anterior com o mesmo id.
    pub cancel: bool,
    /// Saída para o break (`true`) ou volta ao programa (`false`).
    pub out_of_network: bool,
    /// `splice_immediate_flag`: sem PTS, vale "agora".
    pub immediate: bool,
    /// PTS do ponto de corte (ignorado se `immediate`).
    pub pts_time: Option<u64>,
    /// Duração do break.
    pub duration: Option<BreakDuration>,
    /// `unique_program_id`.
    pub unique_program_id: u16,
    /// `avail_num`.
    pub avail_num: u8,
    /// `avails_expected`.
    pub avails_expected: u8,
}

/// Comando de uma `splice_info_section`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpliceCommand {
    /// `splice_null` (batimento).
    Null,
    /// `splice_insert`.
    Insert(SpliceInsert),
    /// `time_signal` (PTS opcional).
    TimeSignal(Option<u64>),
}

/// Descritor do laço de descritores (guardado cru: tag e conteúdo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    /// `splice_descriptor_tag`.
    pub tag: u8,
    /// Conteúdo depois do tamanho (começa pelo `identifier` "CUEI").
    pub data: Vec<u8>,
}

impl Descriptor {
    /// `avail_descriptor` com `provider_avail_id`.
    #[must_use]
    pub fn avail(provider_avail_id: u32) -> Self {
        let mut data = b"CUEI".to_vec();
        data.extend_from_slice(&provider_avail_id.to_be_bytes());
        Self { tag: 0x00, data }
    }
}

/// `splice_info_section`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpliceInfo {
    /// `pts_adjustment`.
    pub pts_adjustment: u64,
    /// `tier` (0xFFF = sem restrição).
    pub tier: u16,
    /// Comando.
    pub command: SpliceCommand,
    /// Descritores.
    pub descriptors: Vec<Descriptor>,
}

impl SpliceInfo {
    /// Seção com o comando, sem ajuste de PTS nem descritores.
    #[must_use]
    pub fn new(command: SpliceCommand) -> Self {
        Self {
            pts_adjustment: 0,
            tier: 0x0FFF,
            command,
            descriptors: Vec::new(),
        }
    }
}

/// Erro ao ler uma seção.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Faltam bytes.
    Short,
    /// `table_id` diferente de 0xFC.
    NotScte35,
    /// CRC não confere.
    Crc,
    /// Cifrada (não suportado).
    Encrypted,
    /// Comando não tratado.
    UnknownCommand(u8),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => write!(f, "seção SCTE-35 incompleta"),
            Self::NotScte35 => write!(f, "não é uma seção SCTE-35"),
            Self::Crc => write!(f, "CRC da seção SCTE-35 não confere"),
            Self::Encrypted => write!(f, "seção SCTE-35 cifrada"),
            Self::UnknownCommand(t) => write!(f, "comando SCTE-35 0x{t:02X} não tratado"),
        }
    }
}

impl std::error::Error for ParseError {}

/// CRC-32 do MPEG-2 (polinômio 0x04C11DB7, sem reflexão).
#[must_use]
pub fn crc32_mpeg(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
    }
    c
}

/// Escreve bits da esquerda para a direita.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                #[allow(clippy::cast_possible_truncation)]
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }
    fn bytes(self) -> Vec<u8> {
        debug_assert_eq!(self.n, 0);
        self.out
    }
}

fn splice_time(b: &mut Bits, pts: Option<u64>) {
    if let Some(p) = pts {
        b.put(1, 1);
        b.put(0x3F, 6);
        b.put(p & PTS_MASK, 33);
    } else {
        b.put(0, 1);
        b.put(0x7F, 7);
    }
}

fn command_bytes(c: &SpliceCommand) -> (u8, Vec<u8>) {
    let mut b = Bits::default();
    match c {
        SpliceCommand::Null => (0x00, Vec::new()),
        SpliceCommand::TimeSignal(pts) => {
            splice_time(&mut b, *pts);
            (0x06, b.bytes())
        }
        SpliceCommand::Insert(s) => {
            b.put(u64::from(s.event_id), 32);
            b.put(u64::from(s.cancel), 1);
            b.put(0x7F, 7);
            if !s.cancel {
                b.put(u64::from(s.out_of_network), 1);
                b.put(1, 1); // program_splice_flag
                b.put(u64::from(s.duration.is_some()), 1);
                b.put(u64::from(s.immediate), 1);
                b.put(1, 1); // event_id_compliance_flag
                b.put(0x7, 3);
                if !s.immediate {
                    splice_time(&mut b, s.pts_time);
                }
                if let Some(d) = s.duration {
                    b.put(u64::from(d.auto_return), 1);
                    b.put(0x3F, 6);
                    b.put(d.duration & PTS_MASK, 33);
                }
                b.put(u64::from(s.unique_program_id), 16);
                b.put(u64::from(s.avail_num), 8);
                b.put(u64::from(s.avails_expected), 8);
            }
            (0x05, b.bytes())
        }
    }
}

/// Monta a seção completa, com CRC.
#[must_use]
pub fn encode(s: &SpliceInfo) -> Vec<u8> {
    let (cmd_type, cmd) = command_bytes(&s.command);
    let mut desc = Vec::new();
    for d in &s.descriptors {
        desc.push(d.tag);
        desc.push(u8::try_from(d.data.len()).unwrap_or(u8::MAX));
        desc.extend_from_slice(&d.data);
    }
    // do protocol_version ao CRC: 11 bytes fixos + comando + 2 + descritores + 4
    let section_length = 11 + cmd.len() + 2 + desc.len() + 4;
    let mut b = Bits::default();
    b.put(0xFC, 8);
    b.put(0, 1); // section_syntax_indicator
    b.put(0, 1); // private_indicator
    b.put(0x3, 2); // sap_type: não especificado
    b.put(section_length as u64, 12);
    b.put(0, 8); // protocol_version
    b.put(0, 1); // encrypted_packet
    b.put(0, 6); // encryption_algorithm
    b.put(s.pts_adjustment & PTS_MASK, 33);
    b.put(0xFF, 8); // cw_index (sem cifra; a norma usa 0xFF nos exemplos)
    b.put(u64::from(s.tier & 0x0FFF), 12);
    b.put(cmd.len() as u64, 12);
    b.put(u64::from(cmd_type), 8);
    let mut out = b.bytes();
    out.extend_from_slice(&cmd);
    out.extend_from_slice(&u16::try_from(desc.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(&desc);
    let crc = crc32_mpeg(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

/// Lê bits da esquerda para a direita.
struct Reader<'a> {
    d: &'a [u8],
    pos: usize, // em bits
}

impl Reader<'_> {
    fn get(&mut self, bits: usize) -> Result<u64, ParseError> {
        if self.pos + bits > self.d.len() * 8 {
            return Err(ParseError::Short);
        }
        let mut v = 0u64;
        for _ in 0..bits {
            let byte = self.d[self.pos / 8];
            v = (v << 1) | u64::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(v)
    }
    fn flag(&mut self) -> Result<bool, ParseError> {
        Ok(self.get(1)? == 1)
    }
    fn splice_time(&mut self) -> Result<Option<u64>, ParseError> {
        if self.flag()? {
            self.get(6)?;
            Ok(Some(self.get(33)?))
        } else {
            self.get(7)?;
            Ok(None)
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn parse_insert(r: &mut Reader<'_>) -> Result<SpliceInsert, ParseError> {
    let event_id = r.get(32)? as u32;
    let cancel = r.flag()?;
    r.get(7)?;
    let mut s = SpliceInsert {
        event_id,
        cancel,
        out_of_network: false,
        immediate: false,
        pts_time: None,
        duration: None,
        unique_program_id: 0,
        avail_num: 0,
        avails_expected: 0,
    };
    if cancel {
        return Ok(s);
    }
    s.out_of_network = r.flag()?;
    let program = r.flag()?;
    let has_duration = r.flag()?;
    s.immediate = r.flag()?;
    r.get(4)?; // event_id_compliance_flag + reservados
    if program && !s.immediate {
        s.pts_time = r.splice_time()?;
    }
    if !program {
        let n = r.get(8)?;
        for _ in 0..n {
            r.get(8)?; // component_tag
            if !s.immediate {
                r.splice_time()?;
            }
        }
    }
    if has_duration {
        let auto_return = r.flag()?;
        r.get(6)?;
        s.duration = Some(BreakDuration {
            auto_return,
            duration: r.get(33)?,
        });
    }
    s.unique_program_id = r.get(16)? as u16;
    s.avail_num = r.get(8)? as u8;
    s.avails_expected = r.get(8)? as u8;
    Ok(s)
}

/// Lê uma seção (confere o CRC).
///
/// # Errors
/// [`ParseError`].
#[allow(clippy::cast_possible_truncation)]
pub fn decode(d: &[u8]) -> Result<SpliceInfo, ParseError> {
    if d.len() < 3 {
        return Err(ParseError::Short);
    }
    if d[0] != 0xFC {
        return Err(ParseError::NotScte35);
    }
    let len = (usize::from(d[1] & 0x0F) << 8 | usize::from(d[2])) + 3;
    if d.len() < len || len < 18 {
        return Err(ParseError::Short);
    }
    let d = &d[..len];
    if crc32_mpeg(d) != 0 {
        return Err(ParseError::Crc);
    }
    let mut r = Reader { d, pos: 24 };
    r.get(8)?; // protocol_version
    if r.flag()? {
        return Err(ParseError::Encrypted);
    }
    r.get(6)?;
    let pts_adjustment = r.get(33)?;
    r.get(8)?;
    let tier = r.get(12)? as u16;
    let cmd_len = r.get(12)? as usize;
    let cmd_type = r.get(8)? as u8;
    let cmd_start = r.pos / 8;
    let command = match cmd_type {
        0x00 => SpliceCommand::Null,
        0x05 => SpliceCommand::Insert(parse_insert(&mut r)?),
        0x06 => SpliceCommand::TimeSignal(r.splice_time()?),
        t => return Err(ParseError::UnknownCommand(t)),
    };
    // o tamanho declarado manda (0xFFF = antigo "não informado")
    let mut pos = if cmd_len == 0xFFF {
        r.pos / 8
    } else {
        cmd_start + cmd_len
    };
    if pos + 2 > len - 4 {
        return Err(ParseError::Short);
    }
    let dl = usize::from(u16::from_be_bytes([d[pos], d[pos + 1]]));
    pos += 2;
    let end = pos + dl;
    if end > len - 4 {
        return Err(ParseError::Short);
    }
    let mut descriptors = Vec::new();
    while pos + 2 <= end {
        let tag = d[pos];
        let l = usize::from(d[pos + 1]);
        if pos + 2 + l > end {
            return Err(ParseError::Short);
        }
        descriptors.push(Descriptor {
            tag,
            data: d[pos + 2..pos + 2 + l].to_vec(),
        });
        pos += 2 + l;
    }
    Ok(SpliceInfo {
        pts_adjustment,
        tier,
        command,
        descriptors,
    })
}

/// Coloca a seção em pacotes TS no PID dado (`pointer_field` no primeiro), preenchendo
/// com 0xFF. `cc` é o contador de continuidade, que avança a cada pacote.
#[must_use]
pub fn packetize(section: &[u8], pid: u16, cc: &mut u8) -> Vec<[u8; 188]> {
    let mut payload = Vec::with_capacity(section.len() + 1);
    payload.push(0); // pointer_field
    payload.extend_from_slice(section);
    let mut out = Vec::new();
    for (i, chunk) in payload.chunks(184).enumerate() {
        let mut p = [0xFFu8; 188];
        p[0] = 0x47;
        let pusi = if i == 0 { 0x40 } else { 0 };
        #[allow(clippy::cast_possible_truncation)]
        {
            p[1] = pusi | ((pid >> 8) as u8 & 0x1F);
            p[2] = (pid & 0xFF) as u8;
        }
        p[3] = 0x10 | (*cc & 0x0F);
        *cc = (*cc + 1) & 0x0F;
        p[4..4 + chunk.len()].copy_from_slice(chunk);
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> Vec<u8> {
        // decodificador mínimo de base64 (só para os exemplos da norma)
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut acc = 0u32;
        let mut n = 0;
        for c in s.bytes().filter(|&c| c != b'=') {
            let v = u32::try_from(T.iter().position(|&x| x == c).unwrap()).unwrap();
            acc = (acc << 6) | v;
            n += 6;
            if n >= 8 {
                n -= 8;
                out.push(u8::try_from((acc >> n) & 0xFF).unwrap());
            }
        }
        out
    }

    /// SCTE 35 2023 §14.2: `splice_insert` com `avail_descriptor`.
    const INSERT_EXAMPLE: &str =
        "/DAvAAAAAAAA///wFAVIAACPf+/+c2nALv4AUsz1AAAAAAAKAAhDVUVJAAABNWLbowo=";

    #[test]
    fn exemplo_splice_insert_da_norma_ida_e_volta() {
        let raw = b64(INSERT_EXAMPLE);
        let s = decode(&raw).unwrap();
        assert_eq!(s.pts_adjustment, 0);
        assert_eq!(s.tier, 0x0FFF);
        let SpliceCommand::Insert(i) = &s.command else {
            panic!("{s:?}")
        };
        assert_eq!(i.event_id, 0x4800_008F);
        assert!(i.out_of_network && !i.immediate && !i.cancel);
        assert_eq!(i.pts_time, Some(0x0_7369_C02E));
        assert_eq!(
            i.duration,
            Some(BreakDuration {
                auto_return: true,
                duration: 0x0052_CCF5
            })
        );
        assert_eq!(s.descriptors, [Descriptor::avail(0x135)]);
        // montado de novo, sai igual byte a byte
        assert_eq!(encode(&s), raw);
    }

    #[test]
    fn exemplo_time_signal_da_norma() {
        let raw =
            b64("/DA0AAAAAAAA///wBQb+cr0AUAAeAhxDVUVJSAAAjn/PAAGlmbAICAAAAAAsoKGKNAIAmsnRfg==");
        let s = decode(&raw).unwrap();
        assert_eq!(s.command, SpliceCommand::TimeSignal(Some(0x0_72BD_0050)));
        assert_eq!(s.descriptors.len(), 1);
        assert_eq!(s.descriptors[0].tag, 0x02); // segmentation_descriptor
        assert_eq!(&s.descriptors[0].data[..4], b"CUEI");
        assert_eq!(encode(&s), raw);
    }

    #[test]
    fn retorno_imediato_cancelamento_e_null() {
        for cmd in [
            SpliceCommand::Null,
            SpliceCommand::TimeSignal(None),
            SpliceCommand::Insert(SpliceInsert {
                event_id: 7,
                cancel: false,
                out_of_network: false,
                immediate: true,
                pts_time: None,
                duration: None,
                unique_program_id: 1,
                avail_num: 0,
                avails_expected: 0,
            }),
            SpliceCommand::Insert(SpliceInsert {
                event_id: 7,
                cancel: true,
                out_of_network: false,
                immediate: false,
                pts_time: None,
                duration: None,
                unique_program_id: 0,
                avail_num: 0,
                avails_expected: 0,
            }),
        ] {
            let s = SpliceInfo::new(cmd);
            let raw = encode(&s);
            assert_eq!(crc32_mpeg(&raw), 0);
            assert_eq!(decode(&raw).unwrap(), s);
        }
    }

    #[test]
    fn erros_de_leitura() {
        let mut raw = b64(INSERT_EXAMPLE);
        assert_eq!(decode(&raw[..10]), Err(ParseError::Short));
        raw[20] ^= 1;
        assert_eq!(decode(&raw), Err(ParseError::Crc));
        assert_eq!(decode(&[0x00, 0x30, 0x2F]), Err(ParseError::NotScte35));
    }

    #[test]
    fn relogio_do_mux() {
        assert_eq!(running_time_to_pts(0), 324_000_000);
        assert_eq!(running_time_to_pts(1_000_000_000), 324_090_000);
        // dá a volta nos 33 bits
        let wrap = (PTS_MASK + 1 - MUX_PTS_BASE) * 100_000 / 9 + 1_000_000;
        assert!(
            running_time_to_pts(wrap) < 100,
            "{}",
            running_time_to_pts(wrap)
        );
        assert_eq!(ms_to_ticks(30_000), 2_700_000);
    }

    #[test]
    fn pacotes_ts_com_ponteiro_e_continuidade() {
        let raw = b64(INSERT_EXAMPLE);
        let mut cc = 14;
        let pkts = packetize(&raw, 500, &mut cc);
        assert_eq!(pkts.len(), 1);
        let p = pkts[0];
        assert_eq!(p[0], 0x47);
        assert_eq!(u16::from(p[1] & 0x1F) << 8 | u16::from(p[2]), 500);
        assert_eq!(p[1] & 0x40, 0x40);
        assert_eq!(p[3], 0x1E);
        assert_eq!(cc, 15);
        assert_eq!(p[4], 0);
        assert_eq!(&p[5..5 + raw.len()], &raw[..]);
        assert!(p[5 + raw.len()..].iter().all(|&b| b == 0xFF));
        // seção grande ocupa vários pacotes
        let big = vec![0xAB; 400];
        let pk = packetize(&big, 500, &mut cc);
        assert_eq!(pk.len(), 3);
        assert_eq!(pk[1][1] & 0x40, 0);
        assert_eq!(cc, 2);
    }
}
