//! BISS sem E/S (marco M11): palavra de controle do BISS-1 e do BISS-E (EBU Tech 3292)
//! e a seleção de pacotes TS para cifrar e decifrar. A cifra DVB-CSA em si fica no
//! worker (libdvbcsa); aqui ela entra como função.

use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockDecrypt, KeyInit};
use des::Des;

/// Palavra de controle DVB-CSA (8 bytes).
pub type ControlWord = [u8; 8];

/// Hexadecimal com exatamente `N` bytes.
///
/// # Errors
/// Texto com tamanho errado ou dígito inválido.
pub fn hex<const N: usize>(s: &str) -> Result<[u8; N], String> {
    let s = s.trim();
    if s.len() != 2 * N || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("esperados {} dígitos hexadecimais", 2 * N));
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// BISS-1: 6 bytes da palavra de sessão + 2 bytes de checagem (soma dos 3 anteriores).
#[must_use]
pub fn cw_from_session_word(s: [u8; 6]) -> ControlWord {
    [
        s[0],
        s[1],
        s[2],
        s[0].wrapping_add(s[1]).wrapping_add(s[2]),
        s[3],
        s[4],
        s[5],
        s[3].wrapping_add(s[4]).wrapping_add(s[5]),
    ]
}

/// "Mapped Active ID": os 56 bits do Injected ID em 8 grupos de 7, cada um nos bits
/// altos de um byte, com paridade ímpar no bit baixo (EBU Tech 3292 rev. 2, §3.2).
#[must_use]
pub fn mapped_id(id: [u8; 7]) -> [u8; 8] {
    let v = id.iter().fold(0u64, |a, &b| (a << 8) | u64::from(b));
    let mut out = [0u8; 8];
    for (i, o) in out.iter_mut().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        let g = ((v >> (56 - 7 * (i + 1))) & 0x7F) as u8;
        let b = g << 1;
        *o = b | u8::from(b.count_ones() % 2 == 0);
    }
    out
}

/// BISS-E com Injected ID: decifra a palavra cifrada (DES, ECB) com o ID mapeado e tira
/// o bit mais e o menos significativo de cada byte → palavra de sessão de 48 bits.
#[must_use]
pub fn session_word_from_esw(esw: [u8; 8], id: [u8; 7]) -> [u8; 6] {
    let key = mapped_id(id);
    let cipher = Des::new(GenericArray::from_slice(&key));
    let mut block = GenericArray::clone_from_slice(&esw);
    cipher.decrypt_block(&mut block);
    let v = block
        .iter()
        .fold(0u64, |a, &b| (a << 6) | u64::from((b >> 1) & 0x3F));
    let mut out = [0u8; 6];
    for (i, o) in out.iter_mut().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        {
            *o = (v >> (40 - 8 * i)) as u8;
        }
    }
    out
}

/// Palavra de controle a partir da configuração (textos já decifrados do cofre).
///
/// # Errors
/// Chave ou ID fora do formato.
pub fn control_word(mode_e: bool, key: &str, id: Option<&str>) -> Result<ControlWord, String> {
    if mode_e {
        let esw = hex::<8>(key).map_err(|e| format!("palavra cifrada BISS-E: {e}"))?;
        let id = hex::<7>(id.ok_or("BISS-E sem ID")?).map_err(|e| format!("ID BISS-E: {e}"))?;
        Ok(cw_from_session_word(session_word_from_esw(esw, id)))
    } else {
        let sw = hex::<6>(key).map_err(|e| format!("palavra de sessão BISS-1: {e}"))?;
        Ok(cw_from_session_word(sw))
    }
}

/// Onde começa a carga útil de um pacote TS (`None` = sem carga).
fn payload_start(p: &[u8]) -> Option<usize> {
    let afc = (p[3] >> 4) & 3;
    if afc & 1 == 0 {
        return None;
    }
    let start = if afc & 2 != 0 {
        5 + usize::from(p[4])
    } else {
        4
    };
    (start < 188).then_some(start)
}

fn pid_of(p: &[u8]) -> u16 {
    u16::from(p[1] & 0x1F) << 8 | u16::from(p[2])
}

/// Cifra, no lugar, a carga útil dos pacotes dos PIDs dados e marca
/// `transport_scrambling_control = 10` (chave par). Pacotes com menos de 8 bytes de
/// carga também são marcados, como no TSDuck (achado A4): o CSA deixa o resto em claro.
pub fn scramble(data: &mut [u8], pids: &[u16], encrypt: &mut dyn FnMut(&mut [u8])) {
    for p in data.chunks_exact_mut(188) {
        if p[0] != 0x47 || p[3] >> 6 != 0 || !pids.contains(&pid_of(p)) {
            continue;
        }
        let Some(start) = payload_start(p) else {
            continue;
        };
        if 188 - start >= 8 {
            encrypt(&mut p[start..]);
        }
        p[3] = (p[3] & 0x3F) | 0x80;
    }
}

/// Resultado da decifração de um trecho.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DescrambleStats {
    /// Pacotes decifrados.
    pub packets: u64,
    /// Pacotes com início de PES que, decifrados, começam por `00 00 01`.
    pub pes_ok: u64,
    /// Pacotes com início de PES que, decifrados, não começam (chave errada).
    pub pes_bad: u64,
}

/// Decifra, no lugar, os pacotes marcados como cifrados e limpa a marca.
pub fn descramble(data: &mut [u8], decrypt: &mut dyn FnMut(&mut [u8])) -> DescrambleStats {
    let mut st = DescrambleStats::default();
    for p in data.chunks_exact_mut(188) {
        if p[0] != 0x47 || p[3] >> 6 == 0 {
            continue;
        }
        let Some(start) = payload_start(p) else {
            p[3] &= 0x3F;
            continue;
        };
        if 188 - start >= 8 {
            decrypt(&mut p[start..]);
        }
        p[3] &= 0x3F;
        st.packets += 1;
        if p[1] & 0x40 != 0 && 188 - start >= 3 {
            if p[start..start + 3] == [0, 0, 1] {
                st.pes_ok += 1;
            } else {
                st.pes_bad += 1;
            }
        }
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    /// EBU Tech 3292 rev. 2, Apêndice A, exemplo 1 (Injected ID).
    #[test]
    fn biss_e_exemplo_da_norma() {
        let id = hex::<7>("FB5F9C585DD359").unwrap();
        assert_eq!(mapped_id(id), hex::<8>("FBAEE68A85EF4CB3").unwrap());
        let sw = session_word_from_esw(hex::<8>("E81816B87E5CF9C4").unwrap(), id);
        assert_eq!(sw, hex::<6>("6651DC93B1FC").unwrap());
        let cw = control_word(true, "E81816B87E5CF9C4", Some("FB5F9C585DD359")).unwrap();
        assert_eq!(cw, cw_from_session_word(sw));
    }

    #[test]
    fn biss_1_com_bytes_de_checagem() {
        let cw = control_word(false, "1122334455AA", None).unwrap();
        assert_eq!(cw, [0x11, 0x22, 0x33, 0x66, 0x44, 0x55, 0xAA, 0x43]);
        assert!(control_word(false, "1122", None).is_err());
        assert!(control_word(true, "E81816B87E5CF9C4", None).is_err());
        assert!(control_word(true, "E81816B87E5CF9C4", Some("FB5F9C585DD3")).is_err());
        assert!(hex::<2>("zz11").is_err());
    }

    fn pkt(pid: u16, pusi: bool, afc: u8, fill: u8) -> [u8; 188] {
        let mut p = [fill; 188];
        p[0] = 0x47;
        p[1] = (if pusi { 0x40 } else { 0 }) | u8::try_from(pid >> 8).unwrap();
        p[2] = u8::try_from(pid & 0xFF).unwrap();
        p[3] = (afc << 4) | 3;
        if afc == 3 {
            p[4] = 182; // sobram 1 byte de carga: pacote curto
        }
        if pusi {
            p[4..7].copy_from_slice(&[0, 0, 1]);
        }
        p
    }

    #[test]
    fn cifra_so_os_pids_pedidos_e_volta_igual() {
        let mut ts: Vec<u8> = [
            pkt(0, true, 1, 0xAA),    // PAT: fica em claro
            pkt(257, true, 1, 0x55),  // vídeo com início de PES
            pkt(257, false, 1, 0x56), // continuação
            pkt(258, false, 3, 0x57), // áudio, pacote curto (A4)
        ]
        .concat();
        let orig = ts.clone();
        // "cifra" de teste: inverte os bits (é a própria inversa)
        let mut flip = |d: &mut [u8]| d.iter_mut().for_each(|b| *b = !*b);
        scramble(&mut ts, &[257, 258], &mut flip);
        assert_eq!(ts[..188], orig[..188], "PAT intacta");
        assert_eq!(ts[188 + 3] >> 6, 2, "marcado como cifrado (chave par)");
        assert_ne!(ts[188 + 4..376], orig[188 + 4..376]);
        assert_eq!(
            ts[3 * 188 + 3] >> 6,
            2,
            "pacote curto marcado como no TSDuck"
        );
        assert_eq!(
            ts[3 * 188 + 187],
            orig[3 * 188 + 187],
            "pacote curto segue em claro"
        );

        let st = descramble(&mut ts, &mut flip);
        assert_eq!(ts, orig);
        assert_eq!(
            st,
            DescrambleStats {
                packets: 3,
                pes_ok: 1,
                pes_bad: 0
            }
        );
    }

    #[test]
    fn chave_errada_aparece_no_inicio_de_pes() {
        let mut ts: Vec<u8> = [pkt(257, true, 1, 0x55), pkt(257, false, 1, 0x56)].concat();
        let mut flip = |d: &mut [u8]| d.iter_mut().for_each(|b| *b = !*b);
        scramble(&mut ts, &[257], &mut flip);
        let mut wrong = |d: &mut [u8]| d.iter_mut().for_each(|b| *b ^= 0x0F);
        let st = descramble(&mut ts, &mut wrong);
        assert_eq!(st.pes_bad, 1);
        assert_eq!(st.pes_ok, 0);
    }
}
