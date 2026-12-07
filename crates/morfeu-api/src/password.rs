//! Senhas: Argon2id, política e geração de senhas temporárias (`SECURITY_AND_COMPLIANCE.md` §2).

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::Rng;

use crate::config::Argon2Params;
use crate::error::FieldError;

/// Tamanho mínimo padrão.
pub const MIN_LENGTH: usize = 12;

/// Senhas muito comuns (lista local; a comparação ignora maiúsculas).
const COMMON: &[&str] = &[
    "123456789012",
    "1234567890ab",
    "senha1234567",
    "senhasenha12",
    "password1234",
    "qwertyuiop12",
    "admin1234567",
    "administrador",
    "atalaia12345",
    "tvatalaia123",
    "morfeu123456",
    "aracaju12345",
    "sergipe12345",
    "brasil123456",
    "mudar@123456",
    "trocar@12345",
    "senha@123456",
    "admin@123456",
    "password@123",
    "qwerty@12345",
    "abc@12345678",
    "p@ssw0rd1234",
    "welcome@1234",
    "letmein@1234",
];

fn argon(p: Argon2Params) -> Argon2<'static> {
    let params = Params::new(p.memory_kib, p.iterations, p.parallelism, None)
        .unwrap_or_else(|_| Params::default());
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// Gera o hash no formato PHC.
///
/// # Errors
/// Falha interna do Argon2.
pub fn hash(password: &str, p: Argon2Params) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(argon(p)
        .hash_password(password.as_bytes(), &salt)?
        .to_string())
}

/// Confere a senha. Hash malformado conta como senha errada.
#[must_use]
pub fn verify(password: &str, phc: &str, p: Argon2Params) -> bool {
    PasswordHash::new(phc).is_ok_and(|h| argon(p).verify_password(password.as_bytes(), &h).is_ok())
}

/// Gasta o mesmo tempo de uma verificação real (login de usuário inexistente),
/// para não revelar pelo tempo de resposta se o usuário existe.
pub fn burn_time(password: &str, p: Argon2Params) {
    let _ = hash(password, p);
}

/// Confere a política de senha.
#[must_use]
pub fn check_policy(password: &str, username: &str, field: &str) -> Vec<FieldError> {
    let mut out = Vec::new();
    let mut add = |code: &str, msg: &str| {
        out.push(FieldError {
            field: field.into(),
            code: code.into(),
            message: msg.into(),
            ..FieldError::default()
        });
    };
    if password.chars().count() < MIN_LENGTH {
        add("TOO_SHORT", "A senha precisa de pelo menos 12 caracteres");
    }
    if password.chars().count() > 256 {
        add("TOO_LONG", "A senha pode ter até 256 caracteres");
    }
    if !password.chars().any(char::is_alphabetic) {
        add("MISSING_LETTER", "Use pelo menos uma letra");
    }
    if !password.chars().any(|c| c.is_ascii_digit()) {
        add("MISSING_DIGIT", "Use pelo menos um número");
    }
    if !password
        .chars()
        .any(|c| !c.is_alphanumeric() && !c.is_whitespace())
    {
        add("MISSING_SYMBOL", "Use pelo menos um símbolo");
    }
    let lower = password.to_lowercase();
    if !username.is_empty() && lower.contains(&username.to_lowercase()) {
        add(
            "CONTAINS_USERNAME",
            "A senha não pode conter o nome de usuário",
        );
    }
    if COMMON.iter().any(|c| lower == *c) {
        add("TOO_COMMON", "Essa senha é muito comum; escolha outra");
    }
    out
}

/// Senha temporária de 16 caracteres que cumpre a política.
#[must_use]
pub fn temporary() -> String {
    const LETTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGITS: &[u8] = b"23456789";
    const SYMBOLS: &[u8] = b"@#%+=!?";
    let mut rng = rand::thread_rng();
    let mut pick = |set: &[u8]| char::from(set[rng.gen_range(0..set.len())]);
    let mut chars: Vec<char> = (0..13).map(|_| pick(LETTERS)).collect();
    chars.push(pick(DIGITS));
    chars.push(pick(DIGITS));
    chars.push(pick(SYMBOLS));
    // embaralha para o número e o símbolo não ficarem sempre no fim
    for i in (1..chars.len()).rev() {
        let j = rng.gen_range(0..=i);
        chars.swap(i, j);
    }
    chars.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Argon2Params = Argon2Params::TEST_ONLY;

    #[test]
    fn hash_e_verificacao() {
        let h = hash("Correta#Cavalo9", P).unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify("Correta#Cavalo9", &h, P));
        assert!(!verify("correta#cavalo9", &h, P));
        assert!(!verify("x", "hash-quebrado", P));
    }

    #[test]
    fn parametros_de_producao_sao_os_documentados() {
        let h = hash("Correta#Cavalo9", Argon2Params::PRODUCTION).unwrap();
        assert!(h.contains("m=65536,t=3,p=1"), "{h}");
    }

    #[test]
    fn politica_recusa_senhas_fracas() {
        let codes = |pw: &str| -> Vec<String> {
            check_policy(pw, "joao", "password")
                .into_iter()
                .map(|e| e.code)
                .collect()
        };
        assert!(codes("curta1!").contains(&"TOO_SHORT".to_string()));
        assert!(codes("semnumerosnemsimbolos").contains(&"MISSING_DIGIT".to_string()));
        assert!(codes("semsimbolo12345").contains(&"MISSING_SYMBOL".to_string()));
        assert!(codes("123456789012!").contains(&"MISSING_LETTER".to_string()));
        assert!(codes("Joao@Senha2026").contains(&"CONTAINS_USERNAME".to_string()));
        assert!(codes("Atalaia12345").contains(&"TOO_COMMON".to_string()));
        assert!(codes("p@ssw0rd1234").contains(&"TOO_COMMON".to_string()));
        assert!(codes("Correta#Cavalo9").is_empty());
    }

    #[test]
    fn senha_temporaria_cumpre_a_politica_e_varia() {
        let a = temporary();
        let b = temporary();
        assert_eq!(a.chars().count(), 16);
        assert!(check_policy(&a, "joao", "p").is_empty(), "{a}");
        assert_ne!(a, b);
    }
}
