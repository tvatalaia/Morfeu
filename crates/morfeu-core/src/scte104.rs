//! SCTE-104 (ANSI/SCTE 104 2019) sem E/S (marco M9, T9.2): o que o playout manda no
//! VANC (SMPTE ST 2010) para marcar breaks, e a tradução para `splice_insert`.

use std::fmt;

use crate::scte35::{BreakDuration, SpliceInsert, CLOCK, PTS_MASK};

/// `opID` de `splice_request_data`.
pub const OP_SPLICE_REQUEST: u16 = 0x0101;
/// `opID` de `splice_null_request_data`.
pub const OP_SPLICE_NULL: u16 = 0x0102;

/// `splice_insert_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertType {
    /// Saída para o break no ponto indicado (com pré-rolagem).
    StartNormal,
    /// Saída imediata.
    StartImmediate,
    /// Volta ao programa no ponto indicado.
    EndNormal,
    /// Volta imediata.
    EndImmediate,
    /// Cancela o evento.
    Cancel,
}

/// `splice_request_data()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpliceRequest {
    /// Tipo.
    pub insert_type: InsertType,
    /// `splice_event_id`.
    pub event_id: u32,
    /// `unique_program_id`.
    pub unique_program_id: u16,
    /// Pré-rolagem em ms.
    pub pre_roll_ms: u16,
    /// Duração do break em décimos de segundo (0 = sem duração).
    pub break_duration_ds: u16,
    /// `avail_num`.
    pub avail_num: u8,
    /// `avails_expected`.
    pub avails_expected: u8,
    /// `auto_return_flag`.
    pub auto_return: bool,
}

/// Operação reconhecida numa mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// `splice_request_data`.
    Splice(SpliceRequest),
    /// `splice_null_request_data` (batimento do playout).
    Null,
    /// Outra operação (guardada pelo `opID`, ignorada).
    Other(u16),
}

/// Erro de leitura.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Mensagem menor que o declarado.
    Short,
    /// Tamanho declarado incoerente.
    BadLength,
    /// `splice_insert_type` fora da norma.
    BadInsertType(u8),
    /// `time_type` fora da norma.
    BadTimeType(u8),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => write!(f, "mensagem SCTE-104 incompleta"),
            Self::BadLength => write!(f, "tamanho da mensagem SCTE-104 incoerente"),
            Self::BadInsertType(t) => write!(f, "splice_insert_type {t} inválido"),
            Self::BadTimeType(t) => write!(f, "time_type {t} inválido"),
        }
    }
}

impl std::error::Error for ParseError {}

struct Cur<'a> {
    d: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn u8(&mut self) -> Result<u8, ParseError> {
        let v = *self.d.get(self.i).ok_or(ParseError::Short)?;
        self.i += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, ParseError> {
        Ok(u16::from(self.u8()?) << 8 | u16::from(self.u8()?))
    }
    fn u32(&mut self) -> Result<u32, ParseError> {
        Ok(u32::from(self.u16()?) << 16 | u32::from(self.u16()?))
    }
    fn skip(&mut self, n: usize) -> Result<(), ParseError> {
        if self.i + n > self.d.len() {
            return Err(ParseError::Short);
        }
        self.i += n;
        Ok(())
    }
    fn take(&mut self, n: usize) -> Result<&[u8], ParseError> {
        let s = self.d.get(self.i..self.i + n).ok_or(ParseError::Short)?;
        self.i += n;
        Ok(s)
    }
}

fn splice_request(d: &[u8]) -> Result<SpliceRequest, ParseError> {
    let mut c = Cur { d, i: 0 };
    let t = c.u8()?;
    let insert_type = match t {
        1 => InsertType::StartNormal,
        2 => InsertType::StartImmediate,
        3 => InsertType::EndNormal,
        4 => InsertType::EndImmediate,
        5 => InsertType::Cancel,
        other => return Err(ParseError::BadInsertType(other)),
    };
    Ok(SpliceRequest {
        insert_type,
        event_id: c.u32()?,
        unique_program_id: c.u16()?,
        pre_roll_ms: c.u16()?,
        break_duration_ds: c.u16()?,
        avail_num: c.u8()?,
        avails_expected: c.u8()?,
        auto_return: c.u8()? != 0,
    })
}

fn operation(op: u16, data: &[u8]) -> Result<Operation, ParseError> {
    Ok(match op {
        OP_SPLICE_REQUEST => Operation::Splice(splice_request(data)?),
        OP_SPLICE_NULL => Operation::Null,
        other => Operation::Other(other),
    })
}

/// Lê uma mensagem SCTE-104 (`single_operation_message` ou `multiple_operation_message`).
///
/// # Errors
/// [`ParseError`] para mensagem malformada.
pub fn parse(msg: &[u8]) -> Result<Vec<Operation>, ParseError> {
    let mut c = Cur { d: msg, i: 0 };
    let op = c.u16()?;
    let size = usize::from(c.u16()?);
    if size < 4 || size > msg.len() {
        return Err(if size > msg.len() {
            ParseError::Short
        } else {
            ParseError::BadLength
        });
    }
    let mut c = Cur {
        d: &msg[..size],
        i: 4,
    };
    if op != 0xFFFF {
        // single_operation_message
        c.skip(2 + 2 + 1 + 1 + 1 + 2)?; // result, result_extension, protocol, AS, msg_no, DPI
        let len = usize::from(c.u16()?);
        let data = c.take(len)?;
        return Ok(vec![operation(op, data)?]);
    }
    c.skip(1 + 1 + 1 + 2 + 1)?; // protocol, AS, message_number, DPI_PID_index, SCTE35_protocol
    let time_type = c.u8()?;
    match time_type {
        0 => {}
        1 => c.skip(6)?, // UTC
        2 => c.skip(4)?, // VITC
        3 => c.skip(2)?, // GPI
        other => return Err(ParseError::BadTimeType(other)),
    }
    let n = c.u8()?;
    let mut ops = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        let op = c.u16()?;
        let len = usize::from(c.u16()?);
        let data = c.take(len)?;
        ops.push(operation(op, data)?);
    }
    Ok(ops)
}

/// Mensagem dentro de um pacote VANC SMPTE ST 2010 (DID 0x41, SDID 0x07): o primeiro
/// byte é o `payload_descriptor`. Só mensagens num pacote único (o caso dos playouts).
///
/// # Errors
/// [`ParseError`] para pacote vazio ou mensagem malformada.
pub fn parse_st2010(payload: &[u8]) -> Result<Vec<Operation>, ParseError> {
    let rest = payload.get(1..).ok_or(ParseError::Short)?;
    parse(rest)
}

/// Traduz um pedido do playout em `splice_insert`, com o PTS do quadro atual.
#[must_use]
pub fn to_splice_insert(r: &SpliceRequest, now_pts: u64) -> SpliceInsert {
    let start = matches!(
        r.insert_type,
        InsertType::StartNormal | InsertType::StartImmediate
    );
    let immediate = matches!(
        r.insert_type,
        InsertType::StartImmediate | InsertType::EndImmediate
    );
    let pts_time =
        (!immediate).then(|| (now_pts + u64::from(r.pre_roll_ms) * CLOCK / 1000) & PTS_MASK);
    let duration = (start && r.break_duration_ds > 0).then(|| BreakDuration {
        auto_return: r.auto_return,
        duration: u64::from(r.break_duration_ds) * CLOCK / 10,
    });
    SpliceInsert {
        event_id: r.event_id,
        cancel: r.insert_type == InsertType::Cancel,
        out_of_network: start,
        immediate,
        pts_time,
        duration,
        unique_program_id: r.unique_program_id,
        avail_num: r.avail_num,
        avails_expected: r.avails_expected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `multiple_operation_message` com um `splice_request_data` (início normal, evento
    /// 0x1234, pré-rolagem de 4 s, break de 30 s, volta automática).
    fn multi(time_type: u8, req: &[u8]) -> Vec<u8> {
        let mut body = vec![0, 0, 1, 0, 0, 0]; // protocol, AS, msg_no, DPI (2), SCTE35 proto
        body.push(time_type);
        body.extend(match time_type {
            1 => vec![0; 6],
            2 => vec![0; 4],
            3 => vec![0; 2],
            _ => vec![],
        });
        body.push(1);
        body.extend_from_slice(&OP_SPLICE_REQUEST.to_be_bytes());
        body.extend_from_slice(&u16::try_from(req.len()).unwrap().to_be_bytes());
        body.extend_from_slice(req);
        let size = u16::try_from(body.len() + 4).unwrap();
        let mut m = vec![0xFF, 0xFF];
        m.extend_from_slice(&size.to_be_bytes());
        m.extend(body);
        m
    }

    const REQ_START: [u8; 14] = [
        1, 0x00, 0x00, 0x12, 0x34, 0x00, 0x01, 0x0F, 0xA0, 0x01, 0x2C, 0, 0, 1,
    ];

    #[test]
    fn pedido_de_break_em_mensagem_multipla() {
        for tt in 0..=3 {
            let ops = parse(&multi(tt, &REQ_START)).unwrap();
            assert_eq!(
                ops,
                [Operation::Splice(SpliceRequest {
                    insert_type: InsertType::StartNormal,
                    event_id: 0x1234,
                    unique_program_id: 1,
                    pre_roll_ms: 4000,
                    break_duration_ds: 300,
                    avail_num: 0,
                    avails_expected: 0,
                    auto_return: true,
                })],
                "time_type {tt}"
            );
        }
    }

    #[test]
    fn traducao_para_splice_insert() {
        let Operation::Splice(r) = parse(&multi(0, &REQ_START)).unwrap().remove(0) else {
            unreachable!()
        };
        let s = to_splice_insert(&r, 1_000_000);
        assert!(s.out_of_network && !s.immediate && !s.cancel);
        assert_eq!(s.pts_time, Some(1_000_000 + 4 * 90_000));
        assert_eq!(
            s.duration,
            Some(BreakDuration {
                auto_return: true,
                duration: 30 * 90_000
            })
        );
        let mut end = r.clone();
        end.insert_type = InsertType::EndImmediate;
        let s = to_splice_insert(&end, 5);
        assert!(!s.out_of_network && s.immediate && s.pts_time.is_none() && s.duration.is_none());
        end.insert_type = InsertType::Cancel;
        assert!(to_splice_insert(&end, 5).cancel);
    }

    #[test]
    fn mensagem_simples_e_vanc() {
        // single_operation_message com splice_null
        let mut m = OP_SPLICE_NULL.to_be_bytes().to_vec();
        m.extend_from_slice(&[0, 15, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parse(&m).unwrap(), [Operation::Null]);
        let mut vanc = vec![0x08]; // payload_descriptor: pacote único
        vanc.extend(multi(2, &REQ_START));
        assert!(matches!(
            parse_st2010(&vanc).unwrap()[0],
            Operation::Splice(_)
        ));
    }

    #[test]
    fn mensagens_malformadas() {
        let good = multi(0, &REQ_START);
        assert_eq!(parse(&good[..good.len() - 3]), Err(ParseError::Short));
        let mut bad = good.clone();
        let n = bad.len() - 14;
        bad[n] = 9; // splice_insert_type inválido
        assert_eq!(parse(&bad), Err(ParseError::BadInsertType(9)));
        let mut bad = good.clone();
        bad[10] = 7; // time_type inválido
        assert_eq!(parse(&bad), Err(ParseError::BadTimeType(7)));
        assert_eq!(parse(&[0xFF, 0xFF, 0, 2]), Err(ParseError::BadLength));
        assert_eq!(parse(&[0xFF]), Err(ParseError::Short));
        assert_eq!(parse_st2010(&[]), Err(ParseError::Short));
        // pedido truncado dentro de um tamanho coerente
        assert_eq!(parse(&multi(0, &REQ_START[..5])), Err(ParseError::Short));
        // operação desconhecida é ignorada, não é erro
        let mut other = good;
        let at = 12;
        other[at] = 0x01;
        other[at + 1] = 0x05;
        assert_eq!(parse(&other).unwrap(), [Operation::Other(0x0105)]);
    }
}
