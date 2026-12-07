//! Cofre de segredos: AES-256-GCM com a chave mestra fora do banco
//! (`SECURITY_AND_COMPLIANCE.md` §4.2).
//!
//! O texto associado (AAD) amarra cada cifra ao canal e ao campo: copiar a cifra
//! de um canal para outro no banco não produz um segredo válido.

use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, OsRng, Payload};
use aes_gcm::{AeadCore, Aes256Gcm, Key, Nonce};

/// Versão atual da chave mestra.
pub const KEY_VERSION: i64 = 1;

/// Erro do cofre.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// Chave mestra ausente ou com tamanho errado.
    #[error("chave mestra inválida: {0}")]
    Key(String),
    /// Falha ao cifrar ou decifrar (chave errada ou dado adulterado).
    #[error("falha criptográfica (chave errada ou dado adulterado)")]
    Crypto,
}

/// Cofre.
#[derive(Clone)]
pub struct Vault {
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vault(****)")
    }
}

/// Segredo cifrado.
#[derive(Debug, Clone)]
pub struct Sealed {
    /// Cifra + tag.
    pub ciphertext: Vec<u8>,
    /// Nonce de 96 bits.
    pub nonce: Vec<u8>,
}

impl Vault {
    /// Cofre a partir de 32 bytes de chave.
    ///
    /// # Errors
    /// Tamanho de chave diferente de 32 bytes.
    pub fn from_key(bytes: &[u8]) -> Result<Self, VaultError> {
        if bytes.len() != 32 {
            return Err(VaultError::Key(format!(
                "esperados 32 bytes, vieram {}",
                bytes.len()
            )));
        }
        Ok(Self {
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(bytes)),
        })
    }

    /// Lê a chave mestra de um arquivo (32 bytes brutos).
    ///
    /// # Errors
    /// Arquivo ausente, ilegível ou com tamanho errado.
    pub fn from_file(path: &Path) -> Result<Self, VaultError> {
        let bytes =
            std::fs::read(path).map_err(|e| VaultError::Key(format!("{}: {e}", path.display())))?;
        Self::from_key(&bytes)
    }

    /// Cofre com chave aleatória (testes e primeira execução em desenvolvimento).
    #[must_use]
    pub fn random() -> Self {
        Self {
            cipher: Aes256Gcm::new(&Aes256Gcm::generate_key(OsRng)),
        }
    }

    /// Cifra `plain`, amarrado a `aad`.
    ///
    /// # Errors
    /// Falha criptográfica (não ocorre com chave válida).
    pub fn seal(&self, plain: &str, aad: &str) -> Result<Sealed, VaultError> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plain.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::Crypto)?;
        Ok(Sealed {
            ciphertext,
            nonce: nonce.to_vec(),
        })
    }

    /// Decifra.
    ///
    /// # Errors
    /// Chave errada, AAD diferente ou dado adulterado.
    pub fn open(&self, s: &Sealed, aad: &str) -> Result<String, VaultError> {
        if s.nonce.len() != 12 {
            return Err(VaultError::Crypto);
        }
        let plain = self
            .cipher
            .decrypt(
                Nonce::from_slice(&s.nonce),
                Payload {
                    msg: &s.ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| VaultError::Crypto)?;
        String::from_utf8(plain).map_err(|_| VaultError::Crypto)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cifra_e_decifra_com_o_mesmo_aad() {
        let v = Vault::random();
        let s = v
            .seal("senha-de-teste-123", "canal1|input.srt.passphrase")
            .unwrap();
        assert!(!s.ciphertext.windows(5).any(|w| w == b"senha"));
        assert_eq!(
            v.open(&s, "canal1|input.srt.passphrase").unwrap(),
            "senha-de-teste-123"
        );
    }

    #[test]
    fn cifra_copiada_para_outro_canal_nao_abre() {
        let v = Vault::random();
        let s = v.seal("x", "canal1|input.srt.passphrase").unwrap();
        assert!(v.open(&s, "canal2|input.srt.passphrase").is_err());
    }

    #[test]
    fn chave_errada_ou_dado_adulterado_nao_abrem() {
        let v = Vault::random();
        let mut s = v.seal("x", "a").unwrap();
        assert!(Vault::random().open(&s, "a").is_err());
        s.ciphertext[0] ^= 1;
        assert!(v.open(&s, "a").is_err());
    }

    #[test]
    fn nonce_muda_a_cada_cifragem() {
        let v = Vault::random();
        assert_ne!(
            v.seal("x", "a").unwrap().nonce,
            v.seal("x", "a").unwrap().nonce
        );
    }

    #[test]
    fn chave_de_tamanho_errado_e_recusada() {
        assert!(Vault::from_key(&[0u8; 16]).is_err());
        assert!(Vault::from_key(&[7u8; 32]).is_ok());
        assert!(format!("{:?}", Vault::random()).contains("****"));
    }
}
