//! T1.5 — BISS-1 com libdvbcsa: cifra os PIDs elementares de um TS.
//! Uso: poc_biss <entrada.ts> <saida.ts> <palavra_de_sessao_12_hex> <pid,pid,...>
//! Imprime a control word de 16 hex (com os bytes de checagem BISS) para conferência no TSDuck.
use anyhow::{bail, Context, Result};

#[allow(non_camel_case_types)]
type dvbcsa_key_t = libc::c_void;
#[link(name = "dvbcsa")]
extern "C" {
    fn dvbcsa_key_alloc() -> *mut dvbcsa_key_t;
    fn dvbcsa_key_free(key: *mut dvbcsa_key_t);
    fn dvbcsa_key_set(cw: *const u8, key: *mut dvbcsa_key_t);
    fn dvbcsa_encrypt(key: *const dvbcsa_key_t, data: *mut u8, len: libc::c_uint);
}

/// BISS-1: 6 bytes da palavra de sessão + 2 bytes de checagem (soma dos 3 anteriores).
fn biss1_cw(session_word_hex: &str) -> Result<[u8; 8]> {
    if session_word_hex.len() != 12 {
        bail!("a palavra de sessão BISS-1 tem 12 dígitos hexadecimais");
    }
    let s: Vec<u8> = (0..6).map(|i| u8::from_str_radix(&session_word_hex[2 * i..2 * i + 2], 16)).collect::<Result<_, _>>()?;
    Ok([s[0], s[1], s[2], s[0].wrapping_add(s[1]).wrapping_add(s[2]), s[3], s[4], s[5], s[3].wrapping_add(s[4]).wrapping_add(s[5])])
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (inp, out, sw, pids) = (a.get(1).context("entrada")?, a.get(2).context("saída")?, a.get(3).context("palavra")?, a.get(4).context("pids")?);
    let pids: Vec<u16> = pids.split(',').map(|p| p.trim().parse()).collect::<Result<_, _>>()?;
    let cw = biss1_cw(sw)?;
    println!("CW={}", cw.iter().map(|b| format!("{b:02X}")).collect::<String>());

    let mut data = std::fs::read(inp)?;
    let (mut total, mut scrambled, mut short) = (0u64, 0u64, 0u64);
    // SAFETY: chave alocada e liberada aqui; ponteiros de dados válidos durante cada chamada.
    unsafe {
        let key = dvbcsa_key_alloc();
        dvbcsa_key_set(cw.as_ptr(), key);
        for p in data.chunks_exact_mut(188) {
            total += 1;
            let pid = (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]);
            let afc = (p[3] >> 4) & 3;
            if p[0] != 0x47 || !pids.contains(&pid) || afc & 1 == 0 || (p[3] >> 6) != 0 {
                continue;
            }
            let start = if afc & 2 != 0 { 5 + p[4] as usize } else { 4 };
            if start >= 188 {
                continue;
            }
            let len = 188 - start;
            if len < 8 {
                short += 1; // menos de 8 bytes: o CSA não cifra; o pacote segue em claro
                continue;
            }
            dvbcsa_encrypt(key, p[start..].as_mut_ptr(), len as libc::c_uint);
            p[3] = (p[3] & 0x3F) | 0x80; // transport_scrambling_control = 10 (chave par)
            scrambled += 1;
        }
        dvbcsa_key_free(key);
    }
    std::fs::write(out, &data)?;
    println!("pacotes={total} cifrados={scrambled} curtos_em_claro={short}");
    Ok(())
}
