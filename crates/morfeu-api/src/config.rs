//! Configuração da `morfeu-api`, lida de variáveis de ambiente (ver `.env.example`).

use std::path::PathBuf;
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
#[allow(clippy::struct_excessive_bools)] // chaves de liga/desliga da configuração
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
    /// Modo emulação: workers com fontes de teste, supervisor de processos filhos.
    pub emulation: bool,
    /// Canais como unidades `morfeu-worker@` do systemd (ADR-004); `false` = processos
    /// filhos da API. Se o systemd recusar, o canal cai sozinho para processo filho.
    pub systemd: bool,
    /// `systemctl` usado para as unidades dos canais.
    pub systemctl_bin: PathBuf,
    /// `journalctl` (motivo da queda de um canal).
    pub journalctl_bin: PathBuf,
    /// Versões e melhorias (gerado pelo pacote; o menu Melhorias mostra).
    pub versions_file: PathBuf,
    /// Ambiente Python do Calíope (`morfeuctl legenda instalar`).
    pub caliope_dir: PathBuf,
    /// Script do motor da legenda automática.
    pub caliope_script: PathBuf,
    /// Modelo (`auto`: `large-v3-turbo` com GPU NVIDIA, `medium` no processador).
    pub caliope_model: String,
    /// Núcleos do processador para o reconhecimento (0 = todos).
    pub caliope_threads: u32,
    /// Binário do worker.
    pub worker_bin: PathBuf,
    /// Diretório-base em `/run` (um subdiretório por canal).
    pub run_dir: PathBuf,
    /// Dados persistentes (slates).
    pub data_dir: PathBuf,
    /// Arquivo da chave mestra; `None` = chave aleatória em memória (testes).
    pub master_key_path: Option<PathBuf>,
    /// Núcleos de CPU considerados na capacidade.
    pub cpu_cores: f64,
    /// Espera antes de reiniciar um worker que caiu.
    pub restart_delay: Duration,
    /// Intervalo entre canais na retomada do boot (US-10.3).
    pub boot_spacing: Duration,
    /// Falhas em `failure_window` que levam a `failed`.
    pub max_failures: usize,
    /// Janela das falhas.
    pub failure_window: Duration,
    /// Worker sem resposta por este tempo é considerado travado.
    pub hang_timeout: Duration,
    /// Base pública das URLs HLS (o nginx serve `<data_dir>/hls` nesse caminho).
    pub hls_public_base: String,
    /// Nome ou IP público do servidor, para as URLs `srt://` das saídas listener.
    pub public_host: Option<String>,
    /// Aceita webhooks em loopback (desenvolvimento e emulação; produção bloqueia, A10).
    pub webhook_allow_loopback: bool,
    /// IPs que leem o `/metrics` sem token (ex.: o Prometheus da TI).
    pub metrics_allow_ips: Vec<std::net::IpAddr>,
    /// Onde ler as interfaces de rede (US-1.2). Em teste, uma pasta de mentira.
    pub sysfs_net: PathBuf,
}

fn cores() -> f64 {
    std::thread::available_parallelism()
        .map_or(1.0, |n| f64::from(u32::try_from(n.get()).unwrap_or(1)))
}

impl Config {
    /// Valores padrão de produção.
    #[must_use]
    pub fn production_defaults() -> Self {
        Self {
            listen: "127.0.0.1:8080".into(),
            database_url: "sqlite:///var/lib/morfeu/db/morfeu.db".into(),
            cookie_secure: true,
            rate_limit_per_min: 300,
            login_per_ip_per_min: 10,
            session_idle: Duration::from_secs(12 * 3600),
            session_max: Duration::from_secs(7 * 24 * 3600),
            lockout_failures: 5,
            lockout_window: Duration::from_secs(10 * 60),
            lockout_duration: Duration::from_secs(15 * 60),
            argon2: Argon2Params::PRODUCTION,
            emulation: false,
            systemd: true,
            systemctl_bin: "systemctl".into(),
            journalctl_bin: "journalctl".into(),
            versions_file: "/usr/share/morfeu/versoes.json".into(),
            caliope_dir: "/opt/morfeu/caliope".into(),
            caliope_script: "/usr/lib/morfeu/caliope-asr.py".into(),
            caliope_model: "auto".into(),
            caliope_threads: 0,
            worker_bin: "/usr/lib/morfeu/morfeu-worker".into(),
            run_dir: "/run/morfeu/channels".into(),
            data_dir: "/var/lib/morfeu".into(),
            master_key_path: Some("/etc/morfeu/master.key".into()),
            cpu_cores: cores(),
            restart_delay: Duration::from_secs(1),
            boot_spacing: Duration::from_secs(2),
            max_failures: 5,
            failure_window: Duration::from_secs(10 * 60),
            hang_timeout: Duration::from_secs(6),
            hls_public_base: "/hls".into(),
            public_host: None,
            webhook_allow_loopback: false,
            metrics_allow_ips: Vec::new(),
            sysfs_net: "/sys/class/net".into(),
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
        if std::env::var("MORFEU_EMULATION").is_ok_and(|v| v == "1") {
            c.emulation = true;
        }
        match std::env::var("MORFEU_SUPERVISION").as_deref() {
            Ok("filhos" | "children") => c.systemd = false,
            Ok("systemd") => c.systemd = true,
            _ => {}
        }
        if let Ok(v) = std::env::var("MORFEU_SYSTEMCTL") {
            c.systemctl_bin = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_JOURNALCTL") {
            c.journalctl_bin = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_CALIOPE_DIR") {
            c.caliope_dir = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_CALIOPE_SCRIPT") {
            c.caliope_script = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_CALIOPE_MODEL") {
            if !v.trim().is_empty() {
                c.caliope_model = v.trim().to_string();
            }
        }
        if let Some(v) = std::env::var("MORFEU_CALIOPE_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            c.caliope_threads = v;
        }
        if let Ok(v) = std::env::var("MORFEU_VERSIONS_FILE") {
            c.versions_file = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_WORKER_BIN") {
            c.worker_bin = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_RUN_DIR") {
            c.run_dir = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_DATA_DIR") {
            c.data_dir = v.into();
        }
        if let Ok(v) = std::env::var("MORFEU_MASTER_KEY_PATH") {
            c.master_key_path = Some(v.into());
        }
        if let Ok(v) = std::env::var("MORFEU_HLS_PUBLIC_BASE") {
            c.hls_public_base = v.trim_end_matches('/').to_string();
        }
        if let Ok(v) = std::env::var("MORFEU_PUBLIC_HOST") {
            c.public_host = Some(v).filter(|s| !s.is_empty());
        }
        c.webhook_allow_loopback =
            c.emulation || std::env::var("MORFEU_WEBHOOK_ALLOW_LOOPBACK").is_ok_and(|v| v == "1");
        if let Ok(v) = std::env::var("MORFEU_METRICS_ALLOW") {
            c.metrics_allow_ips = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        }
        if let Ok(v) = std::env::var("MORFEU_SYSFS_NET") {
            c.sysfs_net = v.into();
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
            emulation: true,
            systemd: false,
            master_key_path: None,
            cpu_cores: 16.0,
            restart_delay: Duration::from_millis(200),
            boot_spacing: Duration::ZERO,
            webhook_allow_loopback: true,
            ..Self::production_defaults()
        }
    }
}
