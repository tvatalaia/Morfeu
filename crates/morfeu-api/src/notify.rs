//! Entrega das notificações de alarme (M12, US-9.2): lê o `notification_outbox` e envia
//! por webhook (HMAC-SHA256) ou SNMP trap v2c/v3 (`snmptrap` do net-snmp). Até 3 novas
//! tentativas (10 s, 60 s, 300 s); depois, desiste e abre `NOTIFICACAO_FALHOU`.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use sqlx::SqlitePool;

use crate::alarms::Alarms;
use crate::clock::{iso, parse_iso, Clock};
use crate::vault::{Sealed, Vault};

/// Esperas entre as tentativas (`API_SPEC.md` §8).
pub const BACKOFF: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
/// Prazo de resposta do receptor.
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// Raiz padrão da MIB: `netSnmpPlaypen.2026`, arco do net-snmp para uso local. Trocar
/// pelo PEN da emissora, quando registrado na IANA, na configuração `snmp.enterprise_oid`.
pub const DEFAULT_ENTERPRISE_OID: &str = "1.3.6.1.4.1.8072.9999.9999.2026";

/// Configuração de um destino (coluna `config`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TargetConfig {
    /// URL do webhook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Receptor SNMP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Porta SNMP (padrão 162).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Usuário `SNMPv3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Autenticação `SNMPv3`: `SHA` (padrão), `SHA-256` ou `SHA-512`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_protocol: Option<String>,
    /// Privacidade `SNMPv3`: `AES` (padrão) ou `AES-256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priv_protocol: Option<String>,
    /// Engine ID `SNMPv3` (hex); padrão: o do servidor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
}

/// Segredos `SNMPv3` (cifrados juntos).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V3Secret {
    /// Frase de autenticação.
    pub auth: String,
    /// Frase de privacidade.
    #[serde(rename = "priv")]
    pub privacy: String,
}

/// Um destino, com o segredo já decifrado.
#[derive(Debug, Clone)]
pub struct Target {
    /// Id.
    pub id: String,
    /// Nome.
    pub name: String,
    /// `snmp_v2c`, `snmp_v3` ou `webhook`.
    pub kind: String,
    /// Configuração.
    pub config: TargetConfig,
    /// Segredo (community, JSON v3 ou segredo do HMAC).
    pub secret: Option<String>,
}

/// AAD do segredo de um destino.
#[must_use]
pub fn secret_aad(target_id: &str) -> String {
    format!("notification_target:{target_id}")
}

/// Assinatura do corpo: `sha256=<hex>`.
#[must_use]
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC aceita chave de qualquer tamanho"));
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// Endereço proibido como destino de webhook (SSRF, `SECURITY_AND_COMPLIANCE.md` A10).
#[must_use]
pub fn blocked_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v) => {
            (v.is_loopback() && !allow_loopback)
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || v.is_broadcast()
        }
        IpAddr::V6(v) => {
            (v.is_loopback() && !allow_loopback)
                || v.is_unspecified()
                || v.is_multicast()
                || (v.segments()[0] & 0xffc0) == 0xfe80
                || v.to_ipv4_mapped()
                    .is_some_and(|m| blocked_ip(IpAddr::V4(m), allow_loopback))
        }
    }
}

/// Linha de `notification_target` (id, nome, tipo, configuração, segredo cifrado).
type TargetRow = (
    String,
    String,
    String,
    String,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

/// Serviço de entrega.
#[derive(Debug)]
pub struct Notifier {
    db: SqlitePool,
    vault: Vault,
    clock: Arc<dyn Clock>,
    alarms: Arc<Alarms>,
    run_dir: PathBuf,
    allow_loopback: bool,
    busy: tokio::sync::Mutex<()>,
}

/// Resultado de uma entrega.
pub type Delivery = Result<String, String>;

impl Notifier {
    /// Cria e põe o laço de entrega para rodar.
    #[must_use]
    pub fn start(
        db: SqlitePool,
        vault: Vault,
        clock: Arc<dyn Clock>,
        alarms: Arc<Alarms>,
        run_dir: PathBuf,
        allow_loopback: bool,
    ) -> Arc<Self> {
        let me = Arc::new(Self {
            db,
            vault,
            clock,
            alarms,
            run_dir,
            allow_loopback,
            busy: tokio::sync::Mutex::new(()),
        });
        let bg = Arc::clone(&me);
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_millis(500));
            loop {
                iv.tick().await;
                bg.run_once().await;
            }
        });
        me
    }

    /// Carrega um destino.
    ///
    /// # Errors
    /// Erro do banco.
    pub async fn target(&self, id: &str) -> Result<Option<Target>, sqlx::Error> {
        let row: Option<TargetRow> = sqlx::query_as(
            "SELECT id, name, kind, config, secret_ciphertext, secret_nonce
                 FROM notification_target WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        Ok(row.map(|(id, name, kind, config, ct, nonce)| {
            let secret = match (ct, nonce) {
                (Some(ciphertext), Some(nonce)) => self
                    .vault
                    .open(&Sealed { ciphertext, nonce }, &secret_aad(&id))
                    .ok(),
                _ => None,
            };
            Target {
                config: serde_json::from_str(&config).unwrap_or(TargetConfig {
                    url: None,
                    host: None,
                    port: None,
                    user: None,
                    auth_protocol: None,
                    priv_protocol: None,
                    engine_id: None,
                }),
                id,
                name,
                kind,
                secret,
            }
        }))
    }

    /// Entrega o que está vencido (o laço chama a cada 500 ms).
    pub async fn run_once(&self) {
        let _g = self.busy.lock().await;
        let now = iso(self.clock.now());
        let due: Vec<(i64, String, String, String, i64)> = match sqlx::query_as(
            "SELECT id, delivery_id, target_id, payload, attempts FROM notification_outbox
             WHERE sent_at IS NULL AND gave_up_at IS NULL AND next_attempt_at <= ?
             ORDER BY id LIMIT 50",
        )
        .bind(&now)
        .fetch_all(&self.db)
        .await
        {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("outbox ilegível: {e}");
                return;
            }
        };
        for (id, delivery, tid, payload, attempts) in due {
            let Ok(Some(target)) = self.target(&tid).await else {
                continue;
            };
            let result = self.deliver(&target, &delivery, &payload).await;
            if let Err(e) = self.record(id, &target, attempts, &result).await {
                tracing::warn!(target = %target.name, "resultado da entrega não gravado: {e}");
            }
        }
    }

    async fn record(
        &self,
        id: i64,
        target: &Target,
        attempts: i64,
        result: &Delivery,
    ) -> Result<(), sqlx::Error> {
        let now_t = self.clock.now();
        let now = iso(now_t);
        let attempts = attempts + 1;
        match result {
            Ok(_) => {
                sqlx::query(
                    "UPDATE notification_outbox SET sent_at = ?, attempts = ?, last_error = NULL WHERE id = ?",
                )
                .bind(&now)
                .bind(attempts)
                .bind(id)
                .execute(&self.db)
                .await?;
                self.alarms
                    .signal_system("NOTIFICACAO_FALHOU", Some(&target.id), false, "");
            }
            Err(e) => {
                tracing::warn!(target = %target.name, attempt = attempts, "notificação não entregue: {e}");
                let retry = usize::try_from(attempts - 1)
                    .ok()
                    .and_then(|i| BACKOFF.get(i));
                if let Some(wait) = retry {
                    sqlx::query(
                        "UPDATE notification_outbox SET attempts = ?, last_error = ?, next_attempt_at = ? WHERE id = ?",
                    )
                    .bind(attempts)
                    .bind(e)
                    .bind(iso(now_t + *wait))
                    .bind(id)
                    .execute(&self.db)
                    .await?;
                } else {
                    sqlx::query(
                        "UPDATE notification_outbox SET attempts = ?, last_error = ?, gave_up_at = ? WHERE id = ?",
                    )
                    .bind(attempts)
                    .bind(e)
                    .bind(&now)
                    .bind(id)
                    .execute(&self.db)
                    .await?;
                    self.alarms.signal_system(
                        "NOTIFICACAO_FALHOU",
                        Some(&target.id),
                        true,
                        &format!(
                            "Destino \"{}\" não recebeu depois de 4 tentativas: {e}",
                            target.name
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    /// Envia um corpo a um destino (também usado pelo botão "Testar").
    ///
    /// # Errors
    /// Motivo da falha, legível (vai para `last_error` e para a tela).
    pub async fn deliver(&self, target: &Target, delivery: &str, payload: &str) -> Delivery {
        match target.kind.as_str() {
            "webhook" => self.webhook(target, delivery, payload).await,
            "snmp_v2c" | "snmp_v3" => self.snmp(target, payload).await,
            k => Err(format!("tipo de destino desconhecido: {k}")),
        }
    }

    async fn webhook(&self, target: &Target, delivery: &str, payload: &str) -> Delivery {
        let url = target.config.url.as_deref().ok_or("webhook sem URL")?;
        let parsed = reqwest::Url::parse(url).map_err(|e| format!("URL inválida: {e}"))?;
        let host = parsed.host_str().ok_or("URL sem host")?.to_string();
        let port = parsed.port_or_known_default().unwrap_or(443);
        // IPv6 literal vem entre colchetes na URL ("[::1]"); o resolvedor quer sem eles
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((bare, port))
            .await
            .map_err(|e| format!("não resolveu {host}: {e}"))?
            .collect();
        if addrs.is_empty()
            || addrs
                .iter()
                .any(|a| blocked_ip(a.ip(), self.allow_loopback))
        {
            return Err(format!(
                "destino {host} bloqueado (endereço local ou reservado)"
            ));
        }
        // conecta exatamente nos endereços conferidos acima: sem isto, um DNS que muda a
        // resposta entre a conferência e a conexão (DNS rebinding) levaria o webhook para
        // dentro do servidor
        let pinned = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("morfeu/", env!("CARGO_PKG_VERSION")))
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|e| format!("cliente HTTP: {e}"))?;
        let mut req = pinned
            .post(parsed)
            .header("content-type", "application/json")
            .header("x-morfeu-delivery", delivery)
            .body(payload.to_string());
        if let Some(s) = &target.secret {
            req = req.header("x-morfeu-signature", sign(s, payload.as_bytes()));
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                "sem resposta em 5 s".to_string()
            } else {
                format!("falha de conexão: {e}")
            }
        })?;
        let status = resp.status();
        if status.is_success() {
            Ok(format!("HTTP {}", status.as_u16()))
        } else {
            Err(format!("HTTP {}", status.as_u16()))
        }
    }

    async fn snmp(&self, target: &Target, payload: &str) -> Delivery {
        let body: Value = serde_json::from_str(payload).map_err(|e| e.to_string())?;
        let root = self.enterprise_oid().await;
        let host = target.config.host.as_deref().ok_or("SNMP sem host")?;
        let port = target.config.port.unwrap_or(162);
        let secret = target.secret.clone().unwrap_or_default();
        // as credenciais vão num snmp.conf temporário (0600), nunca na linha de comando
        let dir = self.run_dir.join(format!("snmp-{}", crate::util::new_id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut conf = String::new();
        let mut args: Vec<String> = Vec::new();
        if target.kind == "snmp_v3" {
            let v3: V3Secret =
                serde_json::from_str(&secret).map_err(|_| "credenciais v3 ilegíveis")?;
            let _ = writeln!(
                conf,
                "defAuthPassphrase {}\ndefPrivPassphrase {}",
                v3.auth, v3.privacy
            );
            let engine = match &target.config.engine_id {
                Some(e) => e.clone(),
                None => self.engine_id().await,
            };
            args.extend([
                "-v".into(),
                "3".into(),
                "-u".into(),
                target.config.user.clone().ok_or("SNMPv3 sem usuário")?,
                "-l".into(),
                "authPriv".into(),
                "-a".into(),
                target
                    .config
                    .auth_protocol
                    .clone()
                    .unwrap_or_else(|| "SHA".into()),
                "-x".into(),
                target
                    .config
                    .priv_protocol
                    .clone()
                    .unwrap_or_else(|| "AES".into()),
                "-e".into(),
                engine,
            ]);
        } else {
            let _ = writeln!(conf, "defCommunity {secret}");
            args.extend(["-v".into(), "2c".into()]);
        }
        let conf_path = dir.join("snmp.conf");
        let written = write_private(&conf_path, &conf);
        let result = match written {
            Ok(()) => {
                args.push(format!("udp:{host}:{port}"));
                args.push(String::new()); // uptime: o do agente
                args.extend(trap_varbinds(&root, &body));
                run_snmptrap(&args, &dir).await
            }
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    async fn setting(&self, key: &str) -> Option<String> {
        sqlx::query_scalar::<_, String>("SELECT value FROM setting WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.db)
            .await
            .ok()
            .flatten()
            .map(|v| serde_json::from_str::<String>(&v).unwrap_or(v))
    }

    async fn enterprise_oid(&self) -> String {
        self.setting("snmp.enterprise_oid")
            .await
            .unwrap_or_else(|| DEFAULT_ENTERPRISE_OID.into())
    }

    /// Engine ID `SNMPv3` do servidor (gerado uma vez e guardado).
    async fn engine_id(&self) -> String {
        if let Some(e) = self.setting("snmp.engine_id").await {
            return e;
        }
        // formato RFC 3411: enterprise do net-snmp (8072) + 8 bytes aleatórios
        let id = format!("0x80001f8804{}", hex::encode(crate::util::random_bytes(8)));
        let _ = sqlx::query(
            "INSERT OR IGNORE INTO setting (key, value, updated_at, updated_by) VALUES ('snmp.engine_id', ?, ?, 'system')",
        )
        .bind(serde_json::to_string(&id).unwrap_or_default())
        .bind(iso(self.clock.now()))
        .execute(&self.db)
        .await;
        self.setting("snmp.engine_id").await.unwrap_or(id)
    }
}

fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// Severidade como inteiro da MIB (`critical(1)` … `info(5)`).
#[must_use]
pub fn severity_number(s: &str) -> u8 {
    match s {
        "critical" => 1,
        "major" => 2,
        "minor" => 3,
        "warning" => 4,
        _ => 5,
    }
}

/// OID da notificação e varbinds do trap (`MORFEU-MIB`).
#[must_use]
pub fn trap_varbinds(root: &str, body: &Value) -> Vec<String> {
    let notif = match body["event"].as_str() {
        Some("alarm.opened") => 1,
        Some("alarm.cleared") => 2,
        _ => 3,
    };
    let a = &body["alarm"];
    let s = |v: &Value| v.as_str().map(str::to_string).unwrap_or_default();
    let value = match &a["value"] {
        Value::Null => String::new(),
        v => v.to_string(),
    };
    let time = if notif == 2 {
        s(&a["cleared_at"])
    } else {
        s(&a["opened_at"])
    };
    let mut out = vec![format!("{root}.0.{notif}")];
    let objs: [(u8, char, String); 10] = [
        (1, 's', s(&a["id"])),
        (2, 's', s(&a["code"])),
        (
            3,
            'i',
            severity_number(a["severity"].as_str().unwrap_or("info")).to_string(),
        ),
        (4, 's', s(&body["channel"]["id"])),
        (5, 's', s(&body["channel"]["name"])),
        (6, 's', s(&a["output_id"])),
        (7, 's', value),
        (8, 's', s(&a["message"])),
        (9, 's', time),
        (10, 's', s(&body["server"])),
    ];
    for (n, t, v) in objs {
        out.push(format!("{root}.1.{n}"));
        out.push(t.to_string());
        out.push(v);
    }
    out
}

async fn run_snmptrap(args: &[String], conf_dir: &std::path::Path) -> Delivery {
    let out = tokio::time::timeout(
        TIMEOUT,
        tokio::process::Command::new("snmptrap")
            .args(args)
            .env("SNMPCONFPATH", conf_dir)
            .env("MIBS", "")
            .env("HOME", conf_dir)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "snmptrap sem resposta em 5 s".to_string())?
    .map_err(|e| format!("snmptrap indisponível: {e}"))?;
    if out.status.success() {
        Ok("trap enviado".into())
    } else {
        Err(format!(
            "snmptrap: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Converte `next_attempt_at` em data (para a API mostrar).
#[must_use]
pub fn parse_when(s: &str) -> Option<time::OffsetDateTime> {
    parse_iso(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assinatura_hmac_conhecida() {
        // RFC 4231, caso 2
        assert_eq!(
            sign("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn ssrf_bloqueia_locais() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(blocked_ip(ip("127.0.0.1"), false));
        assert!(!blocked_ip(ip("127.0.0.1"), true));
        assert!(blocked_ip(ip("169.254.169.254"), true));
        assert!(blocked_ip(ip("::1"), false));
        assert!(blocked_ip(ip("fe80::1"), true));
        assert!(blocked_ip(ip("::ffff:169.254.1.1"), true));
        assert!(blocked_ip(ip("0.0.0.0"), true));
        assert!(!blocked_ip(ip("10.0.0.5"), false));
        assert!(!blocked_ip(ip("192.168.1.10"), false));
    }

    #[test]
    fn varbinds_do_trap() {
        let body = json!({"event": "alarm.cleared",
            "alarm": {"id": "a1", "code": "ENTRADA_PERDIDA", "severity": "critical",
                      "opened_at": "t0", "cleared_at": "t1", "value": 2.5, "message": "m"},
            "channel": {"id": "c1", "name": "Programa"}, "server": "morfeu-01"});
        let v = trap_varbinds("1.3.6.1.4.1.8072.9999.9999.2026", &body);
        assert_eq!(v[0], "1.3.6.1.4.1.8072.9999.9999.2026.0.2");
        assert_eq!(&v[1..4], ["1.3.6.1.4.1.8072.9999.9999.2026.1.1", "s", "a1"]);
        assert_eq!(&v[7..10], ["1.3.6.1.4.1.8072.9999.9999.2026.1.3", "i", "1"]);
        assert_eq!(v[15], "Programa");
        assert_eq!(v[21], "2.5");
        assert_eq!(v[27], "t1");
        assert_eq!(v.len(), 31);
    }
}
