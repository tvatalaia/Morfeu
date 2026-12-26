//! Supervisor dos processos auxiliares do worker: MPTS (US-2.5, `morfeu-worker mpts`) e
//! re-mux de BTS (ADR-009, `morfeu-worker remux`). Um processo por item no ar, reiniciado
//! em 1 s se cair; o relatório de 1 em 1 s vem pela saída padrão.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use morfeu_proto::mpts::{MptsConfig, MptsStats};
use morfeu_proto::remux::{RemuxConfig, RemuxStats};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;

/// Estado de um processo.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProcStatus<S> {
    /// `running`, `restarting` ou `stopped`.
    pub state: &'static str,
    /// Último relatório.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<S>,
    /// Reinícios desde o início.
    pub restarts: u32,
    /// Último erro do processo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Estado de um MPTS.
pub type MuxStatus = ProcStatus<MptsStats>;
/// Estado de um re-mux.
pub type RemuxStatus = ProcStatus<RemuxStats>;

#[derive(Debug)]
struct Running<S> {
    stop: watch::Sender<bool>,
    status: Arc<StdMutex<ProcStatus<S>>>,
}

/// Supervisor de um tipo de processo (`kind` é o subcomando do worker).
#[derive(Debug)]
pub struct Procs<S> {
    kind: &'static str,
    worker_bin: PathBuf,
    run_dir: PathBuf,
    running: StdMutex<HashMap<String, Running<S>>>,
}

/// Supervisor dos MPTS.
pub type Muxes = Procs<MptsStats>;
/// Supervisor dos re-mux.
pub type Remuxes = Procs<RemuxStats>;

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Muxes {
    /// Novo supervisor de MPTS.
    #[must_use]
    pub fn new(worker_bin: PathBuf, run_dir: PathBuf) -> Self {
        Procs::with_kind("mpts", worker_bin, run_dir)
    }

    /// Põe no ar (ou reinicia com a configuração nova).
    ///
    /// # Errors
    /// Falha ao gravar a configuração.
    pub async fn start(&self, cfg: MptsConfig) -> std::io::Result<()> {
        let id = cfg.mux_id.clone();
        self.launch(&id, &cfg).await
    }
}

impl Remuxes {
    /// Novo supervisor de re-mux.
    #[must_use]
    pub fn new(worker_bin: PathBuf, run_dir: PathBuf) -> Self {
        Procs::with_kind("remux", worker_bin, run_dir)
    }

    /// Põe no ar (ou reinicia com a configuração nova).
    ///
    /// # Errors
    /// Falha ao gravar a configuração.
    pub async fn start(&self, cfg: RemuxConfig) -> std::io::Result<()> {
        let id = cfg.remux_id.clone();
        self.launch(&id, &cfg).await
    }
}

impl<S> Procs<S>
where
    S: DeserializeOwned + Serialize + Clone + Default + Send + 'static,
{
    fn with_kind(kind: &'static str, worker_bin: PathBuf, run_dir: PathBuf) -> Self {
        Self {
            kind,
            worker_bin,
            run_dir,
            running: StdMutex::default(),
        }
    }

    /// Estado de um item.
    #[must_use]
    pub fn status(&self, id: &str) -> ProcStatus<S> {
        lock(&self.running).get(id).map_or_else(
            || ProcStatus {
                state: "stopped",
                ..ProcStatus::default()
            },
            |r| lock(&r.status).clone(),
        )
    }

    async fn launch<C: Serialize>(&self, id: &str, cfg: &C) -> std::io::Result<()> {
        self.stop(id).await;
        let dir = self.run_dir.join(format!("{}-{id}", self.kind));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("config.json");
        // 0600: a configuração pode levar a senha do SRT (re-mux, H3)
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let _ = std::fs::remove_file(&path);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?
                .write_all(&serde_json::to_vec(cfg).unwrap_or_default())?;
        }
        let (tx, rx) = watch::channel(false);
        let status = Arc::new(StdMutex::new(ProcStatus {
            state: "running",
            ..ProcStatus::default()
        }));
        lock(&self.running).insert(
            id.to_string(),
            Running {
                stop: tx,
                status: Arc::clone(&status),
            },
        );
        tokio::spawn(supervise(
            self.kind,
            self.worker_bin.clone(),
            path,
            rx,
            status,
        ));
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

async fn supervise<S: DeserializeOwned + Send + 'static>(
    kind: &'static str,
    bin: PathBuf,
    config: PathBuf,
    mut stop: watch::Receiver<bool>,
    status: Arc<StdMutex<ProcStatus<S>>>,
) {
    loop {
        let child = tokio::process::Command::new(&bin)
            .arg(kind)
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
                    if let Ok(s) = serde_json::from_str::<S>(&l) {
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
                    tracing::warn!("{kind}: {l}");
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
