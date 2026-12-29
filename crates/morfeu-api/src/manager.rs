//! Supervisor dos canais (T5.5 a T5.10).
//!
//! Em **produção**, cada canal é a unidade `morfeu-worker@<id>.service` do systemd
//! (ADR-004, T5.14, ver `units.rs`): o canal não depende da API, segue no ar quando ela
//! reinicia ou é atualizada, e a API se reconecta ao socket. Se o systemd recusar (sem
//! polkit, unidade não instalada, fora do systemd), o canal volta a ser processo filho.
//!
//! Como **processo filho** (emulação, testes, notebook), `morfeu-worker run <config>`
//! é vigiado por esta API, que aplica a política de reinício (5 falhas em 10 min).
//!
//! Para cada canal no ar existe uma tarefa que: grava a configuração em `/run`,
//! inicia o worker, conecta no socket, repassa estado e métricas e manda `ping` a cada
//! 2 s.

use std::collections::{HashMap, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use morfeu_core::state::{RestartPolicy, WatchdogDecision};
use morfeu_proto::ipc::{
    decode_line, encode_line, Command, Envelope, Event, LineBuffer, Metrics, Reply, WorkerMessage,
};
use morfeu_proto::state::ChannelState;
use morfeu_proto::worker::WorkerConfig;
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command as ProcCmd};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};

use crate::clock::{iso, Clock};
use crate::units::{self, UnitInfo, Units};

/// Estado ao vivo de um canal.
#[derive(Debug, Clone, Serialize)]
pub struct Live {
    /// Estado.
    pub state: ChannelState,
    /// Motivo (falha, queda de entrada).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Desde quando está neste estado.
    pub since: String,
    /// Últimas métricas.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    /// PID do worker (emulação).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Reinícios automáticos desde o último início manual.
    pub restarts: u32,
    /// Alarmes abertos pelo worker em execução.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alarms: Vec<ActiveAlarm>,
    /// Break SCTE-35 em andamento.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_break: Option<serde_json::Value>,
}

/// Condição de alarme reportada pelo worker em execução (o alarme gerenciado, com
/// persistência, histerese e reconhecimento, fica em `alarm_event`; ver `alarms.rs`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActiveAlarm {
    /// Código (ex.: `SRT_DESCONECTADO`).
    pub code: String,
    /// Saída afetada.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_id: Option<String>,
    /// Mensagem.
    pub message: String,
    /// Desde quando.
    pub since: String,
}

/// Evento para o WebSocket.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type")]
pub enum LiveEvent {
    /// Estado ou métricas de um canal.
    #[serde(rename = "channel.status")]
    Status {
        /// Canal.
        channel_id: String,
        /// Estado.
        #[serde(flatten)]
        live: Box<Live>,
    },
    /// Níveis de áudio, 5 vezes por segundo (só para os medidores do painel).
    #[serde(rename = "channel.audio")]
    Audio {
        /// Canal.
        channel_id: String,
        /// Pico por faixa (dBFS).
        audio_peak_dbfs: Vec<f64>,
    },
    /// Evento operacional (conexão SRT, alarme).
    #[serde(rename = "channel.event")]
    ChannelEvent {
        /// Canal.
        channel_id: String,
        /// Quando.
        at: String,
        /// Tipo.
        kind: String,
        /// Dados.
        data: serde_json::Value,
    },
    /// Alarme aberto (M12).
    #[serde(rename = "alarm.opened")]
    AlarmOpened {
        /// Alarme.
        alarm: serde_json::Value,
    },
    /// Alarme fechado (M12).
    #[serde(rename = "alarm.cleared")]
    AlarmCleared {
        /// Alarme.
        alarm: serde_json::Value,
    },
    /// Configuração alterada.
    #[serde(rename = "config.changed")]
    ConfigChanged {
        /// Tipo do objeto.
        object_type: &'static str,
        /// Id.
        object_id: String,
        /// Nova versão.
        version: i64,
        /// Quem alterou.
        updated_by: String,
    },
}

/// Parâmetros do supervisor.
#[derive(Debug, Clone)]
pub struct ManagerConfig {
    /// Binário do worker.
    pub worker_bin: PathBuf,
    /// Diretório-base em `/run` (um subdiretório por canal).
    pub run_dir: PathBuf,
    /// Espera antes de reiniciar após falha.
    pub restart_delay: Duration,
    /// Falhas que levam a `failed`.
    pub max_failures: usize,
    /// Janela das falhas.
    pub failure_window: Duration,
    /// Sem `pong` por este tempo → worker travado.
    pub hang_timeout: Duration,
    /// Canais como unidades do systemd (`None` = processos filhos).
    pub units: Option<Units>,
}

enum Ctl {
    Stop(oneshot::Sender<()>),
    Hot {
        cmd: Box<Command>,
        wc: Option<Box<WorkerConfig>>,
        reply: oneshot::Sender<Result<Option<serde_json::Value>, HotError>>,
    },
}

/// Falha de uma alteração a quente (saídas, M8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotError {
    /// O canal não está no ar (aplicar só no banco).
    NotRunning,
    /// O worker não respondeu a tempo ou caiu no meio.
    Unavailable,
    /// O worker recusou.
    Rejected {
        /// Código do worker (ex.: `OUTPUT_FAILED`).
        code: String,
        /// Mensagem.
        message: String,
    },
}

struct Slot {
    live: Arc<StdMutex<Live>>,
    ctl: mpsc::Sender<Ctl>,
    /// Roda como unidade do systemd (não para junto com a API).
    unit: Arc<AtomicBool>,
}

/// Processo do canal: filho desta API ou processo principal de uma unidade.
enum Proc {
    Child(Child),
    Unit { units: Units, id: String, pid: u32 },
}

impl Proc {
    fn pid(&self) -> Option<u32> {
        match self {
            Self::Child(c) => c.id(),
            Self::Unit { pid, .. } => Some(*pid),
        }
    }

    fn exited(&mut self) -> bool {
        match self {
            Self::Child(c) => matches!(c.try_wait(), Ok(Some(_))),
            Self::Unit { pid, .. } => !units::alive(*pid),
        }
    }

    /// Espera o processo terminar (para a unidade: confere a cada 250 ms).
    async fn wait(&mut self) -> Option<std::process::ExitStatus> {
        match self {
            Self::Child(c) => c.wait().await.ok(),
            Self::Unit { units, id, pid } => {
                while units::alive(*pid) {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                units.show(id).await.ok().and_then(|i| i.exit_status())
            }
        }
    }

    fn kill(&mut self) {
        match self {
            Self::Child(c) => {
                let _ = c.start_kill();
            }
            Self::Unit { pid, .. } => units::kill(*pid),
        }
    }
}

/// Resultado da supervisão pelo systemd.
enum UnitRun {
    /// Terminou (parado ou falha); estado já gravado.
    Done,
    /// O systemd recusou na primeira tentativa: segue como processo filho.
    Refused(String),
}

/// Supervisor.
pub struct Manager {
    cfg: ManagerConfig,
    clock: Arc<dyn Clock>,
    slots: Mutex<HashMap<String, Slot>>,
    /// Último estado de canais que já pararam (para consulta).
    finished: StdMutex<HashMap<String, Live>>,
    events: broadcast::Sender<LiveEvent>,
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

/// Callback quando o canal entra no ar com sucesso (grava o `applied`).
pub type OnUp = Box<dyn Fn() + Send + Sync>;

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Manager {
    /// Novo supervisor.
    #[must_use]
    pub fn new(cfg: ManagerConfig, clock: Arc<dyn Clock>) -> Self {
        let (events, _) = broadcast::channel(1024);
        Self {
            cfg,
            clock,
            slots: Mutex::default(),
            finished: StdMutex::default(),
            events,
        }
    }

    /// Assina os eventos ao vivo.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<LiveEvent> {
        self.events.subscribe()
    }

    /// Publica um evento.
    pub fn publish(&self, ev: LiveEvent) {
        let _ = self.events.send(ev);
    }

    /// Estado ao vivo de um canal (`stopped` se nunca rodou).
    pub async fn live(&self, id: &str) -> Live {
        if let Some(s) = self.slots.lock().await.get(id) {
            return lock(&s.live).clone();
        }
        lock(&self.finished)
            .get(id)
            .cloned()
            .unwrap_or_else(|| self.blank(ChannelState::Stopped, None))
    }

    /// Estados de todos os canais com tarefa ativa.
    pub async fn running(&self) -> HashMap<String, Live> {
        self.slots
            .lock()
            .await
            .iter()
            .map(|(k, s)| (k.clone(), lock(&s.live).clone()))
            .collect()
    }

    /// Marca um canal como falho sem iniciar (ex.: hardware ausente no boot).
    pub fn mark_failed(&self, id: &str, reason: String) {
        let live = self.blank(ChannelState::Failed, Some(reason));
        lock(&self.finished).insert(id.to_string(), live.clone());
        self.publish(LiveEvent::Status {
            channel_id: id.to_string(),
            live: Box::new(live),
        });
    }

    fn blank(&self, state: ChannelState, reason: Option<String>) -> Live {
        Live {
            state,
            reason,
            since: iso(self.clock.now()),
            metrics: None,
            pid: None,
            restarts: 0,
            alarms: Vec::new(),
            current_break: None,
        }
    }

    /// Inicia o canal. Idempotente: se já há tarefa ativa, não faz nada e devolve `false`.
    pub async fn start(self: &Arc<Self>, wc: WorkerConfig, on_up: OnUp) -> bool {
        let mut slots = self.slots.lock().await;
        if slots.contains_key(&wc.channel_id) {
            return false;
        }
        let id = wc.channel_id.clone();
        let live = Arc::new(StdMutex::new(self.blank(ChannelState::Starting, None)));
        let (tx, rx) = mpsc::channel(4);
        let unit = Arc::new(AtomicBool::new(self.cfg.units.is_some()));
        slots.insert(
            id.clone(),
            Slot {
                live: Arc::clone(&live),
                ctl: tx,
                unit: Arc::clone(&unit),
            },
        );
        drop(slots);
        lock(&self.finished).remove(&id);
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.run(wc, live, rx, on_up, unit).await;
        });
        true
    }

    /// A unidade do canal está no ar ou sendo reiniciada pelo systemd (a API acabou de
    /// subir e o canal ficou no ar sem ela). Sempre `false` com processos filhos.
    pub async fn unit_alive(&self, id: &str) -> bool {
        let Some(u) = &self.cfg.units else {
            return false;
        };
        if !units::valid_instance(id) {
            return false;
        }
        u.show(id)
            .await
            .is_ok_and(|i| i.running() || i.restarting())
    }

    /// Para as unidades de canais que ficaram no ar sem motivo: canal apagado ou que
    /// não deve estar no ar (`keep` = canais que devem seguir). Devolve quantas parou.
    pub async fn reap_orphans(&self, keep: &std::collections::HashSet<String>) -> usize {
        let Some(u) = self.cfg.units.clone() else {
            return 0;
        };
        let Ok(dir) = std::fs::read_dir(&self.cfg.run_dir) else {
            return 0;
        };
        let names: Vec<String> = dir
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| units::valid_instance(n))
            .collect();
        let mut n = 0;
        for id in names {
            if keep.contains(&id) || self.slots.lock().await.contains_key(&id) {
                continue;
            }
            if u.show(&id)
                .await
                .is_ok_and(|i| i.running() || i.restarting())
            {
                tracing::warn!(channel_id = %id, "canal no ar sem estar previsto; desligando a unidade");
                if u.stop(&id).await.is_ok() {
                    n += 1;
                }
            }
        }
        n
    }

    /// Encerramento da API: para só os canais que são processos filhos; as unidades
    /// do systemd seguem no ar (ADR-004).
    pub async fn shutdown(&self) {
        let ids: Vec<String> = self
            .slots
            .lock()
            .await
            .iter()
            .filter(|(_, s)| !s.unit.load(Ordering::SeqCst))
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    /// Para o canal e espera terminar (até ~6 s). Idempotente.
    pub async fn stop(&self, id: &str) {
        let ctl = self.slots.lock().await.get(id).map(|s| s.ctl.clone());
        let Some(ctl) = ctl else { return };
        let (tx, rx) = oneshot::channel();
        if ctl.send(Ctl::Stop(tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(8), rx).await;
        }
    }

    /// Manda uma alteração a quente ao worker. Se o worker aceitar, `wc` passa a ser a
    /// configuração usada nos reinícios automáticos.
    ///
    /// # Errors
    /// [`HotError`].
    pub async fn hot(&self, id: &str, cmd: Command, wc: WorkerConfig) -> Result<(), HotError> {
        self.ask(id, cmd, Some(Box::new(wc))).await.map(|_| ())
    }

    /// Registra o break em andamento logo na resposta do worker (o evento chega depois).
    pub async fn note_break(&self, id: &str, b: Option<serde_json::Value>) {
        let at = iso(self.clock.now());
        if let Some(s) = self.slots.lock().await.get(id) {
            let live = Arc::clone(&s.live);
            self.set(id, &live, |l| {
                l.current_break = b.map(|mut v| {
                    v["since"] = serde_json::json!(at);
                    v
                });
            });
        }
    }

    /// Manda um comando ao worker e devolve os dados da resposta (ex.: splice SCTE-35).
    ///
    /// # Errors
    /// [`HotError`].
    pub async fn command(
        &self,
        id: &str,
        cmd: Command,
    ) -> Result<Option<serde_json::Value>, HotError> {
        self.ask(id, cmd, None).await
    }

    async fn ask(
        &self,
        id: &str,
        cmd: Command,
        wc: Option<Box<WorkerConfig>>,
    ) -> Result<Option<serde_json::Value>, HotError> {
        let ctl = self.slots.lock().await.get(id).map(|s| s.ctl.clone());
        let Some(ctl) = ctl else {
            return Err(HotError::NotRunning);
        };
        let (tx, rx) = oneshot::channel();
        ctl.send(Ctl::Hot {
            cmd: Box::new(cmd),
            wc,
            reply: tx,
        })
        .await
        .map_err(|_| HotError::NotRunning)?;
        match tokio::time::timeout(Duration::from_secs(8), rx).await {
            Ok(Ok(r)) => r,
            _ => Err(HotError::Unavailable),
        }
    }

    /// Para todos (encerramento da API em emulação).
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.slots.lock().await.keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    /// Espera o canal sair de `starting`/`restarting`; devolve o estado alcançado.
    pub async fn wait_settled(&self, id: &str, timeout: Duration) -> ChannelState {
        let deadline = Instant::now() + timeout;
        loop {
            let s = self.live(id).await.state;
            if !matches!(s, ChannelState::Starting | ChannelState::Restarting)
                || Instant::now() >= deadline
            {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn set(&self, id: &str, live: &StdMutex<Live>, f: impl FnOnce(&mut Live)) {
        let snapshot = {
            let mut l = lock(live);
            let before = l.state;
            f(&mut l);
            if l.state != before {
                l.since = iso(self.clock.now());
            }
            l.clone()
        };
        self.publish(LiveEvent::Status {
            channel_id: id.to_string(),
            live: Box::new(snapshot),
        });
    }

    /// Evento do worker: atualiza os alarmes abertos e publica (o log é gravado por
    /// quem assina, ver `lib::persist_events`).
    fn channel_event(
        &self,
        id: &str,
        live: &StdMutex<Live>,
        kind: String,
        data: serde_json::Value,
    ) {
        let at = iso(self.clock.now());
        let code = data["code"].as_str().map(str::to_string);
        let output_id = data["output_id"].as_str().map(str::to_string);
        match (kind.as_str(), code) {
            ("alarm_raised", Some(code)) => {
                let message = data["message"].as_str().unwrap_or_default().to_string();
                let since = at.clone();
                self.set(id, live, |l| {
                    l.alarms
                        .retain(|a| a.code != code || a.output_id != output_id);
                    l.alarms.push(ActiveAlarm {
                        code,
                        output_id,
                        message,
                        since,
                    });
                });
            }
            ("alarm_cleared", Some(code)) => {
                self.set(id, live, |l| {
                    l.alarms
                        .retain(|a| a.code != code || a.output_id != output_id);
                });
            }
            // volta (automática, pela API ou do playout): o break acabou
            ("scte35_in", _) => self.set(id, live, |l| l.current_break = None),
            // break que não veio da API (SCTE-104 do playout): passa a ser o atual
            ("scte35_out", _) => {
                let mut b = data.clone();
                b["since"] = serde_json::json!(at);
                self.set(id, live, |l| {
                    if l.current_break.is_none() {
                        l.current_break = Some(b);
                    }
                });
            }
            _ => {}
        }
        self.publish(LiveEvent::ChannelEvent {
            channel_id: id.to_string(),
            at,
            kind,
            data,
        });
    }

    async fn run(
        self: Arc<Self>,
        mut wc: WorkerConfig,
        live: Arc<StdMutex<Live>>,
        mut ctl: mpsc::Receiver<Ctl>,
        on_up: OnUp,
        unit: Arc<AtomicBool>,
    ) {
        let id = wc.channel_id.clone();
        let mut stop_ack: Option<oneshot::Sender<()>> = None;
        let mut as_child = true;
        if let Some(u) = self.cfg.units.clone() {
            match self
                .run_unit(&u, &mut wc, &live, &mut ctl, &mut stop_ack, &on_up)
                .await
            {
                UnitRun::Done => as_child = false,
                UnitRun::Refused(why) => {
                    tracing::warn!(channel_id = %id, motivo = %why,
                        "o systemd recusou a unidade do canal; seguindo como processo filho da API");
                    self.channel_event(
                        &id,
                        &live,
                        "supervision_fallback".into(),
                        serde_json::json!({"message": format!(
                            "canal como processo filho da API (o systemd recusou: {why}); \
                             vai cair junto quando a API reiniciar")}),
                    );
                }
            }
        }
        if as_child {
            unit.store(false, Ordering::SeqCst);
            self.run_children(&mut wc, &live, &mut ctl, &mut stop_ack, &on_up)
                .await;
        }

        let final_live = lock(&live).clone();
        lock(&self.finished).insert(id.clone(), final_live);
        self.slots.lock().await.remove(&id);
        if let Some(ack) = stop_ack {
            let _ = ack.send(());
        }
    }

    /// Canal como unidade do systemd: liga (ou reconecta a uma que já está no ar),
    /// acompanha e, se cair, mostra o reinício que o próprio systemd faz.
    #[allow(clippy::too_many_lines)]
    async fn run_unit(
        &self,
        u: &Units,
        wc: &mut WorkerConfig,
        live: &StdMutex<Live>,
        ctl: &mut mpsc::Receiver<Ctl>,
        stop_ack: &mut Option<oneshot::Sender<()>>,
        on_up: &OnUp,
    ) -> UnitRun {
        let id = wc.channel_id.clone();
        if !units::valid_instance(&id) {
            return UnitRun::Refused(format!("id {id} não serve de nome de unidade"));
        }
        // a configuração em disco é a dos reinícios do systemd; o processo que já está
        // no ar não a relê
        if let Err(e) = write_config(wc) {
            self.set(&id, live, |l| {
                l.state = ChannelState::Failed;
                l.reason = Some(format!("não foi possível gravar a configuração: {e}"));
            });
            return UnitRun::Done;
        }
        let mut first = true;
        let mut crashed = false;
        loop {
            if crashed {
                // o systemd leva um instante para marcar o reinício
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let info = match u.show(&id).await {
                Ok(i) if i.load != "not-found" => i,
                Ok(_) => return UnitRun::Refused("unidade morfeu-worker@ não instalada".into()),
                Err(e) if first => return UnitRun::Refused(e.to_string()),
                Err(e) => {
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(format!("systemd sem resposta: {e}"));
                        l.pid = None;
                    });
                    return UnitRun::Done;
                }
            };
            if info.running() || info.restarting() {
                if first {
                    tracing::info!(channel_id = %id, "canal já estava no ar; reconectando");
                }
            } else if crashed {
                // o systemd não religou: códigos 2 e 5 ou 5 falhas em 10 min
                let tail = u.last_lines(&id, 5).await;
                self.set(&id, live, |l| {
                    l.state = ChannelState::Failed;
                    l.reason = Some(gave_up(&info, tail.last().map(String::as_str)));
                    l.pid = None;
                    l.metrics = None;
                });
                return UnitRun::Done;
            } else if let Err(e) = u.start(&id).await {
                if first {
                    return UnitRun::Refused(e.to_string());
                }
                self.set(&id, live, |l| {
                    l.state = ChannelState::Failed;
                    l.reason = Some(format!("o systemd não ligou o canal: {e}"));
                    l.pid = None;
                });
                return UnitRun::Done;
            }
            first = false;

            let pid = match self.wait_main_pid(u, wc, live, ctl, stop_ack).await {
                MainPid::Up(p) => p,
                MainPid::Stop => {
                    let _ = u.stop(&id).await;
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Stopped;
                        l.pid = None;
                        l.metrics = None;
                        l.alarms.clear();
                    });
                    return UnitRun::Done;
                }
                MainPid::Gone(info) => {
                    let tail = u.last_lines(&id, 5).await;
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(gave_up(&info, tail.last().map(String::as_str)));
                        l.pid = None;
                        l.metrics = None;
                    });
                    return UnitRun::Done;
                }
            };
            self.set(&id, live, |l| {
                if !matches!(l.state, ChannelState::Restarting) {
                    l.state = ChannelState::Starting;
                }
                l.pid = Some(pid);
                l.reason = None;
                l.alarms.clear();
                l.current_break = None;
            });
            let mut proc_ = Proc::Unit {
                units: u.clone(),
                id: id.clone(),
                pid,
            };
            let socket = wc.socket_path();
            let mut stream = None;
            for _ in 0..200 {
                if let Ok(s) = UnixStream::connect(&socket).await {
                    stream = Some(s);
                    break;
                }
                if proc_.exited() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let (exit, stopping) = match stream {
                Some(s) => {
                    self.session(&id, live, s, &mut proc_, ctl, stop_ack, on_up, wc)
                        .await
                }
                None => (proc_.wait().await, false),
            };
            if stopping {
                // se o worker não saiu sozinho e foi morto, o systemd o religaria
                let _ = u.stop(&id).await;
                self.set(&id, live, |l| {
                    l.state = ChannelState::Stopped;
                    l.pid = None;
                    l.metrics = None;
                    l.alarms.clear();
                });
                return UnitRun::Done;
            }
            let tail = u.last_lines(&id, 5).await;
            let reason = exit_reason(exit, tail.last().map(String::as_str));
            tracing::warn!(channel_id = %id, %reason, "falha do canal");
            self.set(&id, live, |l| {
                l.state = ChannelState::Restarting;
                l.reason = Some(reason);
                l.pid = None;
                l.restarts += 1;
            });
            crashed = true;
            // o systemd decide: reinicia (volta ao laço e reconecta) ou desiste
        }
    }

    /// Espera a unidade ter processo principal (até 20 s), atendendo pedidos.
    async fn wait_main_pid(
        &self,
        u: &Units,
        wc: &mut WorkerConfig,
        live: &StdMutex<Live>,
        ctl: &mut mpsc::Receiver<Ctl>,
        stop_ack: &mut Option<oneshot::Sender<()>>,
    ) -> MainPid {
        let id = wc.channel_id.clone();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut last = UnitInfo::default();
        loop {
            if let Ok(i) = u.show(&id).await {
                if i.running() {
                    return MainPid::Up(i.main_pid);
                }
                if !i.restarting() {
                    return MainPid::Gone(i);
                }
                last = i;
            }
            if Instant::now() >= deadline {
                return MainPid::Gone(last);
            }
            let tick = tokio::time::sleep(Duration::from_millis(200));
            tokio::pin!(tick);
            tokio::select! {
                () = &mut tick => {}
                Some(msg) = ctl.recv() => match msg {
                    Ctl::Stop(ack) => {
                        *stop_ack = Some(ack);
                        self.set(&id, live, |l| l.state = ChannelState::Stopping);
                        return MainPid::Stop;
                    }
                    Ctl::Hot { wc: Some(new_wc), reply, .. } => {
                        *wc = *new_wc;
                        let _ = write_config(wc);
                        let _ = reply.send(Ok(None));
                    }
                    Ctl::Hot { wc: None, reply, .. } => {
                        let _ = reply.send(Err(HotError::Unavailable));
                    }
                },
            }
        }
    }

    /// Canal como processo filho desta API, com a política de reinício da própria API.
    #[allow(clippy::too_many_lines)]
    async fn run_children(
        &self,
        wc: &mut WorkerConfig,
        live: &StdMutex<Live>,
        ctl: &mut mpsc::Receiver<Ctl>,
        stop_ack: &mut Option<oneshot::Sender<()>>,
        on_up: &OnUp,
    ) {
        let id = wc.channel_id.clone();
        let mut policy = RestartPolicy::new(
            self.cfg.max_failures,
            u64::try_from(self.cfg.failure_window.as_millis()).unwrap_or(u64::MAX),
        );
        let t0 = Instant::now();

        'outer: loop {
            let config_path = match write_config(wc) {
                Ok(p) => p,
                Err(e) => {
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(format!("não foi possível gravar a configuração: {e}"));
                    });
                    break;
                }
            };
            let mut child = match spawn_worker(&self.cfg.worker_bin, &config_path) {
                Ok(c) => Proc::Child(c),
                Err(e) => {
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(format!("não foi possível iniciar o worker: {e}"));
                    });
                    break;
                }
            };
            let pid = child.pid();
            self.set(&id, live, |l| {
                l.state = ChannelState::Starting;
                l.pid = pid;
                l.reason = None;
                // alarmes são do processo: um worker novo começa sem nenhum
                l.alarms.clear();
                l.current_break = None;
            });
            let stderr_tail = Arc::new(StdMutex::new(VecDeque::<String>::new()));
            let stderr = match &mut child {
                Proc::Child(c) => c.stderr.take(),
                Proc::Unit { .. } => None,
            };
            if let Some(err) = stderr {
                let tail = Arc::clone(&stderr_tail);
                let cid = id.clone();
                tokio::spawn(async move {
                    let mut lines = BufReader::new(err).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        tracing::info!(channel_id = %cid, worker = %line);
                        let mut t = lock(&tail);
                        t.push_back(line);
                        if t.len() > 5 {
                            t.pop_front();
                        }
                    }
                });
            }

            // conecta no socket enquanto o processo vive
            let socket = wc.socket_path();
            let mut stream = None;
            for _ in 0..100 {
                if let Ok(s) = UnixStream::connect(&socket).await {
                    stream = Some(s);
                    break;
                }
                if child.exited() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            let (exit, stopping) = match stream {
                Some(s) => {
                    self.session(&id, live, s, &mut child, ctl, stop_ack, on_up, wc)
                        .await
                }
                None => (child.wait().await, false),
            };

            if stopping {
                self.set(&id, live, |l| {
                    l.state = ChannelState::Stopped;
                    l.pid = None;
                    l.metrics = None;
                    l.alarms.clear();
                });
                break 'outer;
            }

            // falha inesperada
            let tail: Vec<String> = lock(&stderr_tail).iter().cloned().collect();
            let reason = exit_reason(exit, tail.last().map(String::as_str));
            tracing::warn!(channel_id = %id, %reason, "falha do canal");
            // 2 = configuração inválida, 5 = não monta: repetir não adianta
            let deterministic = matches!(exit.and_then(|s| s.code()), Some(2 | 5));
            let now_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
            let decision = if deterministic {
                WatchdogDecision::GiveUp
            } else {
                policy.on_failure(now_ms)
            };
            match decision {
                WatchdogDecision::GiveUp => {
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(reason);
                        l.pid = None;
                        l.metrics = None;
                    });
                    break 'outer;
                }
                WatchdogDecision::Restart => {
                    self.set(&id, live, |l| {
                        l.state = ChannelState::Restarting;
                        l.reason = Some(reason);
                        l.pid = None;
                        l.restarts += 1;
                    });
                    let wake = tokio::time::sleep(self.cfg.restart_delay);
                    tokio::pin!(wake);
                    loop {
                        tokio::select! {
                            () = &mut wake => break,
                            Some(msg) = ctl.recv() => match msg {
                                Ctl::Stop(ack) => {
                                    *stop_ack = Some(ack);
                                    self.set(&id, live, |l| l.state = ChannelState::Stopped);
                                    break 'outer;
                                }
                                // entre dois processos: a alteração vale para o próximo
                                Ctl::Hot { wc: Some(new_wc), reply, .. } => {
                                    *wc = *new_wc;
                                    let _ = reply.send(Ok(None));
                                }
                                // comandos de operação (splice) precisam do worker no ar
                                Ctl::Hot { wc: None, reply, .. } => {
                                    let _ = reply.send(Err(HotError::Unavailable));
                                }
                            },
                        }
                    }
                }
            }
        }
    }

    /// Conversa com o worker até ele terminar. Devolve (código de saída, parada pedida).
    #[allow(clippy::too_many_arguments)]
    async fn session(
        &self,
        id: &str,
        live: &StdMutex<Live>,
        stream: UnixStream,
        child: &mut Proc,
        ctl: &mut mpsc::Receiver<Ctl>,
        stop_ack: &mut Option<oneshot::Sender<()>>,
        on_up: &OnUp,
        wc: &mut WorkerConfig,
    ) -> (Option<std::process::ExitStatus>, bool) {
        let mut pending: HashMap<String, Pending> = HashMap::new();
        let (mut rd, mut wr) = stream.into_split();
        let mut lb = LineBuffer::default();
        let mut buf = vec![0u8; 16 * 1024];
        let mut ping = tokio::time::interval(Duration::from_secs(2));
        let mut last_pong = Instant::now();
        let mut seq: u64 = 0;
        let mut stopping = false;
        let mut went_up = false;
        let mut stop_deadline: Option<Instant> = None;

        loop {
            tokio::select! {
                status = child.wait() => {
                    return (status, stopping);
                }
                n = rd.read(&mut buf) => {
                    let Ok(n) = n else { continue };
                    if n == 0 {
                        // socket fechou: espera o processo terminar
                        let status = tokio::time::timeout(Duration::from_secs(6), child.wait()).await;
                        if status.is_err() {
                            child.kill();
                        }
                        let code = status.ok().flatten();
                        return (code, stopping);
                    }
                    for frame in lb.push(&buf[..n]) {
                        let Ok(raw) = frame else { continue };
                        let Ok(env) = decode_line::<WorkerMessage>(&raw) else { continue };
                        if resolve_hot(&mut pending, &env, wc) {
                            continue;
                        }
                        match env.body {
                            WorkerMessage::Reply(Reply::Pong) => last_pong = Instant::now(),
                            WorkerMessage::Event(Event::State { state, reason }) => {
                                if !went_up && matches!(state, ChannelState::OnAir | ChannelState::NoInput) {
                                    went_up = true;
                                    on_up();
                                }
                                if !stopping || matches!(state, ChannelState::Stopping | ChannelState::Stopped) {
                                    self.set(id, live, |l| { l.state = state; l.reason = reason; });
                                }
                            }
                            WorkerMessage::Event(Event::Metrics(m)) => {
                                last_pong = Instant::now();
                                self.set(id, live, |l| l.metrics = Some(m));
                            }
                            WorkerMessage::Event(Event::Channel { kind, data }) => {
                                self.channel_event(id, live, kind, data);
                            }
                            WorkerMessage::Event(Event::AudioLevels { peaks }) => {
                                // guarda no estado sem republicar tudo; o painel recebe só os níveis
                                if let Some(m) = lock(live).metrics.as_mut() {
                                    m.audio_peak_dbfs.clone_from(&peaks);
                                }
                                self.publish(LiveEvent::Audio {
                                    channel_id: id.to_string(),
                                    audio_peak_dbfs: peaks,
                                });
                            }
                            _ => {}
                        }
                    }
                }
                _ = ping.tick() => {
                    if let Some(d) = stop_deadline {
                        if Instant::now() > d {
                            child.kill();
                        }
                    } else if last_pong.elapsed() > self.cfg.hang_timeout {
                        tracing::warn!(channel_id = %id, "worker sem resposta; encerrando o processo");
                        child.kill();
                    } else {
                        seq += 1;
                        let _ = send(&mut wr, &format!("p{seq}"), Command::Ping).await;
                    }
                }
                Some(msg) = ctl.recv(), if !stopping => match msg {
                    Ctl::Stop(ack) => {
                        stopping = true;
                        *stop_ack = Some(ack);
                        self.set(id, live, |l| l.state = ChannelState::Stopping);
                        if send(&mut wr, "stop", Command::Shutdown).await.is_err() {
                            child.kill();
                        }
                        stop_deadline = Some(Instant::now() + Duration::from_secs(5));
                    }
                    Ctl::Hot { cmd, wc: new_wc, reply } => {
                        seq += 1;
                        let rid = format!("h{seq}");
                        if send(&mut wr, &rid, *cmd).await.is_err() {
                            let _ = reply.send(Err(HotError::Unavailable));
                        } else {
                            pending.insert(rid, (reply, new_wc));
                        }
                    }
                },
            }
        }
    }
}

/// Processo principal da unidade.
enum MainPid {
    Up(u32),
    Stop,
    Gone(UnitInfo),
}

/// Por que o systemd não religou o canal.
fn gave_up(info: &UnitInfo, last_line: Option<&str>) -> String {
    let base = exit_reason(info.exit_status(), last_line);
    if info.result == "start-limit-hit" {
        format!("{base}; o systemd desistiu depois de 5 falhas em 10 min")
    } else {
        base
    }
}

/// Alteração a quente esperando resposta: quem pediu e a configuração que passa a valer.
type Pending = (
    oneshot::Sender<Result<Option<serde_json::Value>, HotError>>,
    Option<Box<WorkerConfig>>,
);

/// Resposta do worker a uma alteração a quente; `true` se era uma.
fn resolve_hot(
    pending: &mut HashMap<String, Pending>,
    env: &Envelope<WorkerMessage>,
    wc: &mut WorkerConfig,
) -> bool {
    let (Some(rid), WorkerMessage::Reply(r)) = (&env.id, &env.body) else {
        return false;
    };
    let Some((reply, new_wc)) = pending.remove(rid) else {
        return false;
    };
    let res = match r {
        Reply::Ok | Reply::Data { .. } => {
            if let Some(n) = new_wc {
                *wc = *n;
                // vale também para quando o systemd religar o canal
                if let Err(e) = write_config(wc) {
                    tracing::warn!(channel_id = %wc.channel_id, error = %e, "não regravou a configuração");
                }
            }
            Ok(match r {
                Reply::Data { data } => Some(data.clone()),
                _ => None,
            })
        }
        Reply::Error { code, message } => Err(HotError::Rejected {
            code: code.clone(),
            message: message.clone(),
        }),
        Reply::Pong => Err(HotError::Unavailable),
    };
    let _ = reply.send(res);
    true
}

async fn send(
    wr: &mut tokio::net::unix::OwnedWriteHalf,
    id: &str,
    cmd: Command,
) -> std::io::Result<()> {
    let line =
        encode_line(&Envelope::new(Some(id.to_string()), cmd)).map_err(std::io::Error::other)?;
    wr.write_all(&line).await
}

/// Grava `config.json` com permissão 0600, de forma atômica (ARCHITECTURE §3.1).
fn write_config(wc: &WorkerConfig) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(&wc.run_dir)?;
    std::fs::set_permissions(&wc.run_dir, std::fs::Permissions::from_mode(0o700))?;
    let path = WorkerConfig::file_in(&wc.run_dir);
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec(wc).map_err(std::io::Error::other)?;
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::io::Write::write_all(&mut f, &body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

fn spawn_worker(bin: &Path, config: &Path) -> std::io::Result<Child> {
    ProcCmd::new(bin)
        .arg("run")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
}

/// Motivo legível do fim inesperado do worker. Morto por sinal: diz qual (a última linha
/// do log não explica nada). Saiu com código: junta a última linha de erro.
fn exit_reason(exit: Option<std::process::ExitStatus>, last_line: Option<&str>) -> String {
    use std::os::unix::process::ExitStatusExt;
    let line = last_line.map(|l| format!(": {l}")).unwrap_or_default();
    match exit {
        Some(s) if s.code().is_some() => {
            format!(
                "worker terminou (código {}){line}",
                s.code().unwrap_or_default()
            )
        }
        Some(s) => match s.signal() {
            Some(n) => format!("worker terminou pelo sinal {n} ({})", signal_name(n)),
            None => format!("worker terminou{line}"),
        },
        None => format!("worker terminou sem status{line}"),
    }
}

fn signal_name(n: i32) -> &'static str {
    match n {
        6 => "SIGABRT",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        15 => "SIGTERM",
        _ => "sinal",
    }
}
