//! Configuração da `morfeu-api`, lida de variáveis de ambiente (ver `.env.example`).

use std::time::Duration;

/// Parâmetros do Argon2id (`SECURITY_AND_COMPLIANCE.md` §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2Params {
    /// Memória em KiB.
    pub memory_kib: u32,
    /// Iterações.
    pub iterations: u32,
    /// Paralelismo.
    pub parallelism: u32,
}

impl Argon2Params {
    /// Produção: 64 MiB, 3 iterações, paralelismo 1.
    pub const PRODUCTION: Self = Self {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    };
    /// Testes: rápido, **nunca** usar em produção.
    pub const TEST_ONLY: Self = Self {
        memory_kib: 1024,
        iterations: 1,
        parallelism: 1,
    };
}

/// Configuração.
#[derive(Debug, Clone)]
pub struct Config {
    /// Endereço de escuta.
    pub listen: String,
    /// URL do banco (`sqlite://caminho` ou `sqlite::memory:`).
    pub database_url: String,
    /// Cookie com `Secure` (desligar só em desenvolvimento sem HTTPS).
    pub cookie_secure: bool,
    /// Requisições por minuto por sessão ou token (`API_SPEC.md` §7).
    pub rate_limit_per_min: u32,
    /// Tentativas de login por minuto por IP (o nginx também limita).
    pub login_per_ip_per_min: u32,
    /// Sessão expira sem uso.
    pub session_idle: Duration,
    /// Sessão expira de qualquer forma.
    pub session_max: Duration,
    /// Falhas de login que bloqueiam a conta.
    pub lockout_failures: u32,
    /// Janela das falhas.
    pub lockout_window: Duration,
    /// Duração do bloqueio.
    pub lockout_duration: Duration,
    /// Argon2id.
    pub argon2: Argon2Params,
}

impl Config {
    /// Valores padrão de produção.
    #[must_use]
    pub fn production_defaults() -> Self {
        Self {
            listen: "127.0.0.1:8080".into(),
            database_url: "sqlite:///var/lib/morfeu/morfeu.db".into(),
            cookie_secure: true,
            rate_limit_per_min: 300,
            login_per_ip_per_min: 10,
            session_idle: Duration::from_secs(12 * 3600),
            session_max: Duration::from_secs(7 * 24 * 3600),
            lockout_failures: 5,
            lockout_window: Duration::from_secs(10 * 60),
            lockout_duration: Duration::from_secs(15 * 60),
            argon2: Argon2Params::PRODUCTION,
        }
    }

    /// Lê do ambiente, sobre os padrões de produção.
    #[must_use]
    pub fn from_env() -> Self {
        let mut c = Self::production_defaults();
        if let Ok(v) = std::env::var("MORFEU_LISTEN") {
            c.listen = v;
        }
        if let Ok(v) = std::env::var("MORFEU_DB_PATH") {
            c.database_url = format!("sqlite://{v}");
        }
        if std::env::var("MORFEU_INSECURE_COOKIE").is_ok_and(|v| v == "1") {
            c.cookie_secure = false;
        }
        c
    }

    /// Configuração de testes: banco em memória, Argon2 rápido, cookie sem `Secure`.
    #[must_use]
    pub fn for_tests() -> Self {
        Self {
            database_url: "sqlite::memory:".into(),
            cookie_secure: false,
            argon2: Argon2Params::TEST_ONLY,
            ..Self::production_defaults()
        }
    }
}
