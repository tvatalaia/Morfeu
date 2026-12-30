//! Diagnóstico do servidor pelo painel (menu Diagnóstico): uma lista **fixa** de
//! verificações só de leitura (GPU, processos, canais no systemd, carga, disco, rede).
//!
//! Não é um terminal: o painel só escolhe uma verificação pelo id; o comando e os
//! argumentos ficam aqui no código. Roda como o usuário `morfeu`, dentro do isolamento da
//! unidade da API, com tempo máximo e saída limitada. Cada execução vai para a auditoria.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, State};
use axum::Json;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

use crate::audit::{self, Entry};
use crate::channels;
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// Saída máxima guardada de um comando.
const MAX_OUTPUT: usize = 64 * 1024;

/// O que a verificação faz.
enum Kind {
    /// Comando fixo (programa e argumentos).
    Cmd(fn(&AppState) -> Vec<String>),
    /// Calculado aqui mesmo.
    Builtin(
        fn(&AppState) -> std::pin::Pin<Box<dyn std::future::Future<Output = String> + Send + '_>>,
    ),
}

struct Check {
    id: &'static str,
    group: &'static str,
    title: &'static str,
    description: &'static str,
    timeout_s: u64,
    kind: Kind,
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

const CHECKS: &[Check] = &[
    Check {
        id: "codificadores",
        group: "GPU",
        title: "Codificador de cada canal",
        description: "Se cada canal no ar codifica na GPU (NVENC) ou no processador, e por quê.",
        timeout_s: 5,
        kind: Kind::Builtin(|st| Box::pin(encoders(st))),
    },
    Check {
        id: "gpu",
        group: "GPU",
        title: "Placa de vídeo (nvidia-smi)",
        description: "Modelo, driver, temperatura, memória e processos usando a GPU.",
        timeout_s: 15,
        kind: Kind::Cmd(|_| args(&["nvidia-smi"])),
    },
    Check {
        id: "gpu_uso",
        group: "GPU",
        title: "Uso da GPU por 5 segundos",
        description: "Uma linha por segundo. A coluna enc é a codificação de vídeo (NVENC): acima de 0 quer dizer que há canal codificando na GPU.",
        timeout_s: 15,
        kind: Kind::Cmd(|_| args(&["nvidia-smi", "dmon", "-s", "u", "-c", "5"])),
    },
    Check {
        id: "gpu_nvenc",
        group: "GPU",
        title: "Sessões de codificação na GPU",
        description: "Quantas codificações o NVENC está fazendo agora, com o uso do codificador e da GPU.",
        timeout_s: 15,
        kind: Kind::Cmd(|_| {
            args(&[
                "nvidia-smi",
                "--query-gpu=name,encoder.stats.sessionCount,encoder.stats.averageFps,utilization.encoder,utilization.gpu,temperature.gpu",
                "--format=csv",
            ])
        }),
    },
    Check {
        id: "processos",
        group: "Servidor",
        title: "Processos do Morfeu (CPU e memória)",
        description: "Os processos do Morfeu do que mais usa processador para o que menos usa. %CPU acima de 100 = mais de um núcleo.",
        timeout_s: 10,
        kind: Kind::Cmd(|_| {
            // dono de /proc/self = o usuário deste processo (morfeu)
            let uid = std::fs::metadata("/proc/self").map_or_else(
                |_| "morfeu".into(),
                |m| std::os::unix::fs::MetadataExt::uid(&m).to_string(),
            );
            vec![
                "ps".into(),
                "-u".into(),
                uid,
                "-o".into(),
                "pid,pcpu,pmem,etime,args".into(),
                "--sort=-pcpu".into(),
            ]
        }),
    },
    Check {
        id: "carga",
        group: "Servidor",
        title: "Carga e tempo ligado",
        description: "Carga média de 1, 5 e 15 minutos. Comparar com o número de núcleos.",
        timeout_s: 5,
        kind: Kind::Builtin(|st| Box::pin(load(st))),
    },
    Check {
        id: "memoria",
        group: "Servidor",
        title: "Memória",
        description: "Memória e swap em uso.",
        timeout_s: 5,
        kind: Kind::Cmd(|_| args(&["free", "-h"])),
    },
    Check {
        id: "disco",
        group: "Servidor",
        title: "Disco do Morfeu",
        description: "Espaço livre na pasta de dados (banco, HLS, backups).",
        timeout_s: 10,
        kind: Kind::Cmd(|st| {
            vec![
                "df".into(),
                "-h".into(),
                st.cfg.data_dir.display().to_string(),
            ]
        }),
    },
    Check {
        id: "reinicio",
        group: "Servidor",
        title: "Kernel e reinício pendente",
        description: "Versão do kernel em uso e se o Ubuntu pede reinício depois de uma atualização.",
        timeout_s: 5,
        kind: Kind::Builtin(|_| Box::pin(reboot())),
    },
    Check {
        id: "canais_systemd",
        group: "Canais",
        title: "Canais no systemd",
        description: "As unidades morfeu-worker@ (uma por canal) e o estado de cada uma.",
        timeout_s: 10,
        kind: Kind::Cmd(|st| {
            vec![
                st.cfg.systemctl_bin.display().to_string(),
                "list-units".into(),
                "--all".into(),
                "--plain".into(),
                "--no-legend".into(),
                "--no-pager".into(),
                "morfeu-worker@*".into(),
            ]
        }),
    },
    Check {
        id: "rede",
        group: "Rede",
        title: "Interfaces de rede",
        description: "Endereços IP de cada interface.",
        timeout_s: 5,
        kind: Kind::Cmd(|_| args(&["ip", "-br", "addr"])),
    },
];

fn find(id: &str) -> Option<&'static Check> {
    CHECKS.iter().find(|c| c.id == id)
}

/// `GET /system/diagnostics`: as verificações disponíveis.
pub async fn list(p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::SystemConfigure)?;
    let items: Vec<Value> = CHECKS
        .iter()
        .map(|c| {
            json!({
                "id": c.id, "group": c.group, "title": c.title,
                "description": c.description, "timeout_s": c.timeout_s,
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// `POST /system/diagnostics/{id}/run`: executa uma verificação.
pub async fn run(
    State(st): State<AppState>,
    p: Principal,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::SystemConfigure)?;
    let check = find(&id).ok_or_else(ApiError::not_found)?;
    // no máximo 2 verificações ao mesmo tempo no servidor do ar
    let _permit = st.diagnostics.try_acquire().map_err(|_| {
        ApiError::conflict("BUSY", "Outra verificação está rodando; tente em seguida")
    })?;
    let started = Instant::now();
    let ran_at = st.now_iso();
    let (output, exit_code, truncated) = match &check.kind {
        Kind::Builtin(f) => (f(&st).await, Some(0), false),
        Kind::Cmd(f) => exec(&f(&st), Duration::from_secs(check.timeout_s)).await,
    };
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        audit::record(
            &mut tx,
            &ran_at,
            &p.actor(),
            Entry {
                action: "system.diagnostic",
                object_type: None,
                object_id: None,
                before: None,
                after: Some(json!({"check": check.id, "exit_code": exit_code})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    Ok(Json(json!({
        "id": check.id,
        "ran_at": ran_at,
        "duration_ms": duration_ms,
        "exit_code": exit_code,
        "output": output,
        "truncated": truncated,
    })))
}

/// Roda o comando sem shell, com tempo máximo; junta saída e erro.
async fn exec(argv: &[String], timeout: Duration) -> (String, Option<i32>, bool) {
    let Some((prog, rest)) = argv.split_first() else {
        return ("comando vazio".into(), None, false);
    };
    let child = tokio::process::Command::new(prog)
        .args(rest)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let hint = if prog == "nvidia-smi" {
                " (o driver da NVIDIA está instalado no servidor?)"
            } else {
                ""
            };
            return (format!("comando não encontrado: {prog}{hint}"), None, false);
        }
        Err(e) => {
            return (
                format!("não foi possível executar {prog}: {e}"),
                None,
                false,
            )
        }
    };
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let read = async {
        let mut a = Vec::new();
        let mut b = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut a).await;
        }
        if let Some(e) = err.as_mut() {
            let _ = e.take(MAX_OUTPUT as u64).read_to_end(&mut b).await;
        }
        let status = child.wait().await.ok();
        (a, b, status)
    };
    match tokio::time::timeout(timeout, read).await {
        Ok((mut a, b, status)) => {
            let truncated = a.len() > MAX_OUTPUT;
            a.truncate(MAX_OUTPUT);
            let mut text = String::from_utf8_lossy(&a).into_owned();
            if !b.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&String::from_utf8_lossy(&b));
            }
            (text, status.and_then(|s| s.code()), truncated)
        }
        Err(_) => (
            format!(
                "{prog} não terminou em {} s; interrompido",
                timeout.as_secs()
            ),
            None,
            false,
        ),
    }
}

async fn load(st: &AppState) -> String {
    let avg = tokio::fs::read_to_string("/proc/loadavg")
        .await
        .unwrap_or_default();
    let up = tokio::fs::read_to_string("/proc/uptime")
        .await
        .unwrap_or_default();
    let parts: Vec<&str> = avg.split_whitespace().collect();
    let secs = up
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let secs = secs as u64;
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    format!(
        "Carga média: {} (1 min) · {} (5 min) · {} (15 min)\nNúcleos: {}\nLigado há: {d} d {h} h {m} min",
        parts.first().unwrap_or(&"?"),
        parts.get(1).unwrap_or(&"?"),
        parts.get(2).unwrap_or(&"?"),
        st.cfg.cpu_cores,
    )
}

async fn reboot() -> String {
    let kernel = tokio::fs::read_to_string("/proc/sys/kernel/osrelease")
        .await
        .unwrap_or_else(|_| "?".into());
    let pending = Path::new("/run/reboot-required").exists();
    let pkgs = tokio::fs::read_to_string("/run/reboot-required.pkgs")
        .await
        .unwrap_or_default();
    let mut s = format!("Kernel em uso: {}", kernel.trim());
    if pending {
        s.push_str("\nReinício pendente: sim. Agende um reinício; os canais voltam sozinhos.");
        let list: Vec<&str> = pkgs.lines().filter(|l| !l.trim().is_empty()).collect();
        if !list.is_empty() {
            s.push_str("\nPacotes que pedem reinício: ");
            s.push_str(&list.join(", "));
        }
    } else {
        s.push_str("\nReinício pendente: não");
    }
    s
}

/// Codificador de cada canal no ar, com o motivo.
async fn encoders(st: &AppState) -> String {
    let running = st.manager.running().await;
    if running.is_empty() {
        return "Nenhum canal no ar.".into();
    }
    let all = match st.db.acquire().await {
        Ok(mut conn) => channels::load_all(&mut conn).await.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut lines = Vec::new();
    for rec in &all {
        let Some(live) = running.get(&rec.id) else {
            continue;
        };
        let enc = live.metrics.as_ref().and_then(|m| m.video_encoder.clone());
        lines.push(format!(
            "{}: {}",
            rec.spec.name,
            explain(enc.as_deref(), &rec.spec, st.cfg.emulation)
        ));
    }
    if lines.is_empty() {
        "Nenhum canal no ar.".into()
    } else {
        lines.join("\n")
    }
}

/// Texto do codificador em uso e por quê.
fn explain(enc: Option<&str>, spec: &morfeu_proto::io::ChannelSpec, emulation: bool) -> String {
    use morfeu_proto::config::{ChannelType, EncoderChoice, Scan};
    if spec.channel_type == ChannelType::Decoder {
        return "decoder (não codifica vídeo)".into();
    }
    let v = &spec.config.video;
    match enc {
        None => "ainda sem informação (o canal acabou de entrar no ar?)".into(),
        Some("nvenc") => "GPU (NVENC)".into(),
        Some(cpu) => {
            let why = if emulation {
                "modo emulação sempre codifica no processador"
            } else {
                match v.encoder {
                    EncoderChoice::X264 | EncoderChoice::X265 => {
                        "o canal está configurado para o processador"
                    }
                    EncoderChoice::Auto if v.scan == Scan::Interlaced => {
                        "canal entrelaçado: no automático, a GPU só é usada em progressivo até a validação do NVENC entrelaçado (T1.7, ADR-005)"
                    }
                    _ => "nenhuma GPU com NVENC disponível para o Morfeu (driver, plugin nvcodec do GStreamer ou permissão de /dev/nvidia*)",
                }
            };
            format!("processador ({cpu}): {why}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unicos_e_comandos_sem_shell() {
        let mut ids: Vec<&str> = CHECKS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CHECKS.len());
        for c in CHECKS {
            assert!(c.timeout_s <= 20, "{}", c.id);
        }
    }

    #[tokio::test]
    async fn comando_ausente_e_tempo_maximo() {
        let (out, code, _) = exec(&args(&["nvidia-smi-nao-existe"]), Duration::from_secs(2)).await;
        assert!(out.starts_with("comando não encontrado"), "{out}");
        assert!(code.is_none());
        let (out, code, _) = exec(&args(&["sleep", "5"]), Duration::from_millis(300)).await;
        assert!(out.contains("não terminou"), "{out}");
        assert!(code.is_none());
        let (out, code, trunc) = exec(&args(&["echo", "ok"]), Duration::from_secs(2)).await;
        assert_eq!((out.as_str(), code, trunc), ("ok\n", Some(0), false));
        let (out, code, _) = exec(&args(&["ls", "/nao/existe"]), Duration::from_secs(2)).await;
        assert!(code.is_some_and(|c| c != 0));
        assert!(!out.is_empty(), "o erro vem junto");
    }
}
