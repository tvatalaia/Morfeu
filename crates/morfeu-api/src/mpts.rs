//! Supervisor dos processos de MPTS (US-2.5): um `morfeu-worker mpts <config.json>` por
//! MPTS no ar, reiniciado em 1 s se cair; o relatório de 1 em 1 s vem pela saída padrão.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use morfeu_proto::mpts::{MptsConfig, MptsStats};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

/// Estado de um MPTS.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MuxStatus {
    /// `running`, `restarting` ou `stopped`.
    pub state: &'static str,
    /// Último relatório.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<MptsStats>,
    /// Reinícios desde o início.
    pub restarts: u32,
    /// Último erro do processo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug)]
struct Running {
    stop: watch::Sender<bool>,
    status: Arc<StdMutex<MuxStatus>>,
}

/// Supervisor.
#[derive(Debug)]
pub struct Muxes {
    worker_bin: PathBuf,
    run_dir: PathBuf,
    running: StdMutex<HashMap<String, Running>>,
}

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Muxes {
    /// Novo supervisor.
    #[must_use]
    pub fn new(worker_bin: PathBuf, run_dir: PathBuf) -> Self {
        Self {
            worker_bin,
            run_dir,
            running: StdMutex::default(),
        }
    }

    /// Estado de um MPTS.
    #[must_use]
    pub fn status(&self, id: &str) -> MuxStatus {
        lock(&self.running).get(id).map_or_else(
            || MuxStatus {
                state: "stopped",
                ..MuxStatus::default()
            },
            |r| lock(&r.status).clone(),
        )
    }

    /// Põe no ar (ou reinicia com a configuração nova).
    ///
    /// # Errors
    /// Falha ao gravar a configuração.
    pub async fn start(&self, cfg: MptsConfig) -> std::io::Result<()> {
        self.stop(&cfg.mux_id).await;
        let dir = self.run_dir.join(format!("mpts-{}", cfg.mux_id));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("config.json");
        std::fs::write(&path, serde_json::to_vec(&cfg).unwrap_or_default())?;
        let (tx, rx) = watch::channel(false);
        let status = Arc::new(StdMutex::new(MuxStatus {
            state: "running",
            ..MuxStatus::default()
        }));
        lock(&self.running).insert(
            cfg.mux_id.clone(),
            Running {
                stop: tx,
                status: Arc::clone(&status),
            },
        );
        tokio::spawn(supervise(self.worker_bin.clone(), path, rx, status));
        Ok(())
    }

    /// Tira do ar.
    pub async fn stop(&self, id: &str) {
        let r = lock(&self.running).remove(id);
        if let Some(r) = r {
            let _ = r.stop.send(true);
            // dá tempo ao processo de sair e soltar as portas
            for _ in 0..40 {
                if r.stop.receiver_count() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }

    /// Tira todos do ar (encerramento da API).
    pub async fn stop_all(&self) {
        let ids: Vec<String> = lock(&self.running).keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }
}

async fn supervise(
    bin: PathBuf,
    config: PathBuf,
    mut stop: watch::Receiver<bool>,
    status: Arc<StdMutex<MuxStatus>>,
) {
    loop {
        let child = tokio::process::Command::new(&bin)
            .arg("mpts")
            .arg(&config)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                lock(&status).last_error = Some(format!("não iniciou: {e}"));
                if wait_or_stop(&mut stop, Duration::from_secs(1)).await {
                    return;
                }
                continue;
            }
        };
        lock(&status).state = "running";
        let st = Arc::clone(&status);
        if let Some(out) = child.stdout.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    if let Ok(s) = serde_json::from_str::<MptsStats>(&l) {
                        lock(&st).stats = Some(s);
                    }
                }
            });
        }
        let st = Arc::clone(&status);
        if let Some(err) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    tracing::warn!("mpts: {l}");
                    lock(&st).last_error = Some(l);
                }
            });
        }
        tokio::select! {
            _ = child.wait() => {
                let mut s = lock(&status);
                s.state = "restarting";
                s.restarts += 1;
                s.stats = None;
            }
            _ = stop.changed() => {
                // SIGTERM e espera curta; depois, o kill_on_drop resolve
                if let Some(pid) = child.id() {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap_or(0)),
                        nix::sys::signal::Signal::SIGTERM,
                    );
                }
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                return;
            }
        }
        if wait_or_stop(&mut stop, Duration::from_secs(1)).await {
            return;
        }
    }
}

/// Espera `d`; `true` se pediram para parar.
async fn wait_or_stop(stop: &mut watch::Receiver<bool>, d: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(d) => *stop.borrow(),
        _ = stop.changed() => true,
    }
}
