//! DVB-CSA pela libdvbcsa (T11.1). Único módulo do projeto com `unsafe`: a ligação com
//! a biblioteca em C fica aqui, isolada atrás de um tipo seguro.
//!
//! Revisão do `unsafe`:
//! - a chave é alocada por `dvbcsa_key_alloc` e liberada uma vez só, no `Drop`;
//! - `dvbcsa_encrypt`/`dvbcsa_decrypt` recebem um ponteiro e o tamanho de uma fatia
//!   Rust válida durante a chamada; a biblioteca não guarda o ponteiro;
//! - a chave só é lida depois de configurada, então pode ser usada por várias threads
//!   ao mesmo tempo (a libdvbcsa não altera a chave ao cifrar).
#![allow(unsafe_code)]

use std::ffi::{c_uint, c_void};
use std::ptr::NonNull;

use morfeu_core::biss::ControlWord;

#[link(name = "dvbcsa")]
extern "C" {
    fn dvbcsa_key_alloc() -> *mut c_void;
    fn dvbcsa_key_free(key: *mut c_void);
    fn dvbcsa_key_set(cw: *const u8, key: *mut c_void);
    fn dvbcsa_encrypt(key: *const c_void, data: *mut u8, len: c_uint);
    fn dvbcsa_decrypt(key: *const c_void, data: *mut u8, len: c_uint);
}

/// Chave DVB-CSA pronta para uso.
#[derive(Debug)]
pub struct CsaKey(NonNull<c_void>);

// SAFETY: a chave é imutável depois de `new` (ver a revisão no topo do módulo).
unsafe impl Send for CsaKey {}
// SAFETY: idem; cifrar e decifrar só leem a chave.
unsafe impl Sync for CsaKey {}

impl CsaKey {
    /// Chave a partir da palavra de controle (mesma para par e ímpar, como no BISS).
    /// `None` se a libdvbcsa não conseguir alocar a chave (sem memória).
    #[must_use]
    pub fn new(cw: &ControlWord) -> Option<Self> {
        // SAFETY: alocação da biblioteca; `cw` tem os 8 bytes esperados.
        let key = NonNull::new(unsafe { dvbcsa_key_alloc() })?;
        // SAFETY: `key` acabou de ser alocada; `cw` vive durante a chamada.
        unsafe { dvbcsa_key_set(cw.as_ptr(), key.as_ptr()) };
        Some(Self(key))
    }

    /// Cifra a carga útil no lugar.
    pub fn encrypt(&self, data: &mut [u8]) {
        let len = c_uint::try_from(data.len()).unwrap_or(0);
        // SAFETY: fatia válida e exclusiva durante a chamada; chave configurada.
        unsafe { dvbcsa_encrypt(self.0.as_ptr(), data.as_mut_ptr(), len) };
    }

    /// Decifra a carga útil no lugar.
    pub fn decrypt(&self, data: &mut [u8]) {
        let len = c_uint::try_from(data.len()).unwrap_or(0);
        // SAFETY: idem.
        unsafe { dvbcsa_decrypt(self.0.as_ptr(), data.as_mut_ptr(), len) };
    }
}

impl Drop for CsaKey {
    fn drop(&mut self) {
        // SAFETY: liberada uma vez só; ninguém mais usa a chave depois do `Drop`.
        unsafe { dvbcsa_key_free(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_core::biss::control_word;

    /// Carga de 184 bytes 0..=183 cifrada com a palavra de sessão BISS-1 `1122334455AA`.
    /// O vetor protege a ligação (FFI) contra regressão; a interoperabilidade da
    /// libdvbcsa com o TSDuck foi conferida na PoC (T1.5) e é conferida de novo no teste
    /// de ponta a ponta `tests/biss.rs`, quando o `tsp` está instalado.
    #[test]
    fn ida_e_volta_e_vetor_conhecido() {
        let cw = control_word(false, "1122334455AA", None).unwrap();
        let k = CsaKey::new(&cw).unwrap();
        let orig: Vec<u8> = (0..184u8).collect();
        let mut d = orig.clone();
        k.encrypt(&mut d);
        assert_ne!(d, orig);
        let enc = d.clone();
        k.decrypt(&mut d);
        assert_eq!(d, orig);
        // determinístico e dependente da chave
        let mut again = orig.clone();
        k.encrypt(&mut again);
        assert_eq!(again, enc);
        let other = CsaKey::new(&control_word(false, "1122334455AB", None).unwrap()).unwrap();
        let mut d2 = orig.clone();
        other.encrypt(&mut d2);
        assert_ne!(d2, enc);
        assert_eq!(&enc[..8], &KNOWN_HEAD);
    }

    const KNOWN_HEAD: [u8; 8] = [137, 44, 143, 243, 219, 77, 181, 175];
}
