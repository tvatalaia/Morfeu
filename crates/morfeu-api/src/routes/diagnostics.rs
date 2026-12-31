//! Diagnóstico do servidor pelo painel (menu Diagnóstico): uma lista **fixa** de
//! verificações só de leitura (GPU, processos, canais no systemd, carga, disco, rede).
//!
//! Não é um terminal: o painel só escolhe uma verificação pelo id; o comando e os
//! argumentos ficam aqui no código. Roda como o usuário `morfeu`, dentro do isolamento da
//! unidade da API, com tempo máximo e saída limitada. Cada execução vai para a auditoria.

use std::fmt::Write as _;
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
        id: "gpu_hw",
        group: "GPU",
        title: "Placa NVIDIA e driver",
        description: "Se há placa NVIDIA no servidor, se o driver está carregado e se o Morfeu enxerga os dispositivos /dev/nvidia*. Sem driver, todo canal codifica no processador.",
        timeout_s: 5,
        kind: Kind::Builtin(|_| Box::pin(gpu_hw())),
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
        id: "decklink",
        group: "SDI",
        title: "Placas DeckLink",
        description: "Se as placas Blackmagic estão no servidor, se o driver Desktop Video está carregado e quais portas o Morfeu enxerga (entrada ou saída).",
        timeout_s: 20,
        kind: Kind::Builtin(|st| Box::pin(decklink(st))),
    },
    Check {
        id: "legenda",
        group: "Legenda automática",
        title: "Calíope (legenda automática)",
        description: "Se o motor de reconhecimento de fala está instalado, qual modelo usa, se o modelo já foi baixado, onde roda (GPU ou processador) e como está cada canal com legenda automática.",
        timeout_s: 5,
        kind: Kind::Builtin(|st| Box::pin(caliope(st))),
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

/// Placa NVIDIA no barramento PCI (fabricante 0x10de), driver e dispositivos.
async fn gpu_hw() -> String {
    let mut cards = Vec::new();
    if let Ok(mut dir) = tokio::fs::read_dir("/sys/bus/pci/devices").await {
        while let Ok(Some(e)) = dir.next_entry().await {
            let p = e.path();
            let vendor = tokio::fs::read_to_string(p.join("vendor"))
                .await
                .unwrap_or_default();
            let class = tokio::fs::read_to_string(p.join("class"))
                .await
                .unwrap_or_default();
            // 0x03xxxx = vídeo
            if vendor.trim() == "0x10de" && class.trim().starts_with("0x03") {
                let device = tokio::fs::read_to_string(p.join("device"))
                    .await
                    .unwrap_or_default();
                let driver = tokio::fs::read_link(p.join("driver"))
                    .await
                    .ok()
                    .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "nenhum".into());
                cards.push(format!(
                    "{} (id 10de:{}), driver do kernel: {driver}",
                    e.file_name().to_string_lossy(),
                    device.trim().trim_start_matches("0x")
                ));
            }
        }
    }
    let version = tokio::fs::read_to_string("/proc/driver/nvidia/version")
        .await
        .ok()
        .and_then(|v| v.lines().next().map(str::to_string));
    let devs: Vec<String> = match tokio::fs::read_dir("/dev").await {
        Ok(mut d) => {
            let mut v = Vec::new();
            while let Ok(Some(e)) = d.next_entry().await {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("nvidia") {
                    v.push(n);
                }
            }
            v.sort();
            v
        }
        Err(_) => Vec::new(),
    };
    let mut s = String::new();
    if cards.is_empty() {
        s.push_str("Placa NVIDIA: nenhuma encontrada no barramento PCI.\n");
    } else {
        s.push_str("Placa NVIDIA:\n");
        for c in &cards {
            s.push_str("  ");
            s.push_str(c);
            s.push('\n');
        }
    }
    match &version {
        Some(v) => {
            s.push_str("Driver NVIDIA carregado: ");
            s.push_str(v.trim());
            s.push('\n');
        }
        None => s.push_str(
            "Driver NVIDIA carregado: não. Instale o driver (ex.: sudo ubuntu-drivers install --gpgpu) e reinicie o servidor.\n",
        ),
    }
    if devs.is_empty() {
        s.push_str("Dispositivos /dev/nvidia*: nenhum visível para o Morfeu.");
    } else {
        s.push_str("Dispositivos /dev/nvidia*: ");
        s.push_str(&devs.join(", "));
    }
    s
}

/// Placas Blackmagic (fabricante PCI 0xbdbd), driver e o que o GStreamer enxerga.
async fn decklink(st: &AppState) -> String {
    let mut s = String::new();
    let mut cards = 0;
    if let Ok(mut dir) = tokio::fs::read_dir("/sys/bus/pci/devices").await {
        while let Ok(Some(e)) = dir.next_entry().await {
            let vendor = tokio::fs::read_to_string(e.path().join("vendor"))
                .await
                .unwrap_or_default();
            if vendor.trim() == "0xbdbd" {
                cards += 1;
                let driver = tokio::fs::read_link(e.path().join("driver"))
                    .await
                    .ok()
                    .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "nenhum".into());
                let _ = writeln!(
                    s,
                    "Placa Blackmagic em {}: driver do kernel {driver}",
                    e.file_name().to_string_lossy()
                );
            }
        }
    }
    if cards == 0 {
        s.push_str("Placa Blackmagic: nenhuma encontrada no barramento PCI (placa encaixada? servidor desligado na instalação?).\n");
    }
    let module = ["blackmagic_io", "blackmagic"]
        .iter()
        .find(|m| Path::new(&format!("/sys/module/{m}")).exists());
    if let Some(m) = module {
        let _ = writeln!(s, "Driver Desktop Video carregado: sim ({m})");
    } else {
        s.push_str("Driver Desktop Video carregado: não. Instale o Desktop Video para Linux (site da Blackmagic) e reinicie.\n");
    }
    let mut devs = Vec::new();
    if let Ok(mut d) = tokio::fs::read_dir("/dev/blackmagic").await {
        while let Ok(Some(e)) = d.next_entry().await {
            devs.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    devs.sort();
    if devs.is_empty() {
        s.push_str("Dispositivos /dev/blackmagic: nenhum visível para o Morfeu\n");
    } else {
        let _ = writeln!(s, "Dispositivos /dev/blackmagic: {}", devs.join(", "));
    }
    let (out, code, _) = exec(
        &[st.cfg.worker_bin.display().to_string(), "decklink".into()],
        Duration::from_secs(15),
    )
    .await;
    s.push_str("Portas que o Morfeu enxerga (GStreamer): ");
    match (code, serde_json::from_str::<Value>(out.trim())) {
        (Some(0), Ok(v)) => {
            let ports = v["ports"].as_array().cloned().unwrap_or_default();
            if v["plugin"] == false {
                s.push_str(
                    "plugin decklink do GStreamer ausente (pacote gstreamer1.0-plugins-bad)",
                );
            } else if ports.is_empty() {
                s.push_str("nenhuma");
            } else {
                for p in ports {
                    let dir = match (p["input"] == true, p["output"] == true) {
                        (true, true) => "entrada e saída",
                        (true, false) => "entrada",
                        (false, true) => "saída",
                        _ => "?",
                    };
                    let _ = write!(
                        s,
                        "\n  decklink:{}:0  {}  ({dir})",
                        p["device"],
                        p["model"].as_str().unwrap_or("?")
                    );
                }
            }
        }
        _ => s.push_str(out.trim()),
    }
    s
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
async fn caliope(st: &AppState) -> String {
    let cfg = &st.cfg;
    let mut s = String::new();
    let py = crate::caliope::python(cfg);
    let yes_no = |b: bool| if b { "sim" } else { "NÃO" };
    let _ = writeln!(
        s,
        "Ambiente Python ({}): {}",
        py.display(),
        yes_no(py.exists())
    );
    let _ = writeln!(
        s,
        "Motor ({}): {}",
        cfg.caliope_script.display(),
        yes_no(cfg.caliope_script.exists())
    );
    let (model, device) = crate::caliope::model_and_device(cfg);
    let _ = writeln!(
        s,
        "Modelo: {model} ({})",
        if device == "cuda" {
            "GPU NVIDIA"
        } else {
            "processador; com a GPU passa a large-v3-turbo"
        }
    );
    let dir = crate::caliope::models_dir(cfg);
    let mut found = false;
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == model || n.ends_with(&format!("-{model}")) {
                found = true;
            }
        }
    }
    let _ = writeln!(s, "Modelo baixado em {}: {}", dir.display(), yes_no(found));
    if !crate::caliope::installed(cfg) || !found {
        s.push_str("→ No servidor: sudo morfeuctl legenda instalar\n");
    }
    let running = st.manager.running().await;
    let all = match st.db.acquire().await {
        Ok(mut conn) => channels::load_all(&mut conn).await.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut any = false;
    for rec in &all {
        if rec.spec.config.captions.auto == morfeu_proto::config::AutoCaptions::Off {
            continue;
        }
        any = true;
        let state = running
            .get(&rec.id)
            .and_then(|l| l.metrics.as_ref())
            .and_then(|m| m.auto_captions.as_ref())
            .map_or_else(
                || "fora do ar".to_string(),
                |a| {
                    let mut t = format!(
                        "{}, atraso {:.1} s, carga {:.0}% do tempo real",
                        a.state,
                        f64::from(a.latency_ms) / 1000.0,
                        f64::from(a.rtf) * 100.0
                    );
                    if let Some(r) = &a.reason {
                        let _ = write!(t, " ({r})");
                    }
                    t
                },
            );
        let _ = writeln!(s, "Canal {}: {state}", rec.spec.name);
    }
    if !any {
        s.push_str("Nenhum canal com legenda automática ligada.\n");
    }
    s
}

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
