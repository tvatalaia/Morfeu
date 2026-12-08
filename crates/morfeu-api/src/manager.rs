//! Supervisor dos canais (T5.5 a T5.10).
//!
//! Em **emulação**, cada canal é um processo filho `morfeu-worker run <config>` vigiado
//! por esta API. Em **produção**, o systemd faz esse papel (ADR-004, T5.14); a API só
//! se conecta ao socket do worker.
//!
//! Para cada canal no ar existe uma tarefa que: grava a configuração em `/run`,
//! inicia o worker, conecta no socket, repassa estado e métricas, manda `ping` a cada
//! 2 s e aplica a política de reinício (5 falhas em 10 min, ADR-004).

use std::collections::{HashMap, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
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
use tokio::process::{Child, Command as Proc};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};

use crate::clock::{iso, Clock};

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
        slots.insert(
            id.clone(),
            Slot {
                live: Arc::clone(&live),
                ctl: tx,
            },
        );
        drop(slots);
        lock(&self.finished).remove(&id);
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.run(wc, live, rx, on_up).await;
        });
        true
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

    #[allow(clippy::too_many_lines)]
    async fn run(
        self: Arc<Self>,
        mut wc: WorkerConfig,
        live: Arc<StdMutex<Live>>,
        mut ctl: mpsc::Receiver<Ctl>,
        on_up: OnUp,
    ) {
        let id = wc.channel_id.clone();
        let mut policy = RestartPolicy::new(
            self.cfg.max_failures,
            u64::try_from(self.cfg.failure_window.as_millis()).unwrap_or(u64::MAX),
        );
        let t0 = Instant::now();
        let mut stop_ack: Option<oneshot::Sender<()>> = None;

        'outer: loop {
            let config_path = match write_config(&wc) {
                Ok(p) => p,
                Err(e) => {
                    self.set(&id, &live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(format!("não foi possível gravar a configuração: {e}"));
                    });
                    break;
                }
            };
            let mut child = match spawn_worker(&self.cfg.worker_bin, &config_path) {
                Ok(c) => c,
                Err(e) => {
                    self.set(&id, &live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(format!("não foi possível iniciar o worker: {e}"));
                    });
                    break;
                }
            };
            let pid = child.id();
            self.set(&id, &live, |l| {
                l.state = ChannelState::Starting;
                l.pid = pid;
                l.reason = None;
                // alarmes são do processo: um worker novo começa sem nenhum
                l.alarms.clear();
                l.current_break = None;
            });
            let stderr_tail = Arc::new(StdMutex::new(VecDeque::<String>::new()));
            if let Some(err) = child.stderr.take() {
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
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            let (exit, stopping) = match stream {
                Some(s) => {
                    self.session(
                        &id,
                        &live,
                        s,
                        &mut child,
                        &mut ctl,
                        &mut stop_ack,
                        &on_up,
                        &mut wc,
                    )
                    .await
                }
                None => (child.wait().await.ok(), false),
            };

            if stopping {
                self.set(&id, &live, |l| {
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
                    self.set(&id, &live, |l| {
                        l.state = ChannelState::Failed;
                        l.reason = Some(reason);
                        l.pid = None;
                        l.metrics = None;
                    });
                    break 'outer;
                }
                WatchdogDecision::Restart => {
                    self.set(&id, &live, |l| {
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
                                    stop_ack = Some(ack);
                                    self.set(&id, &live, |l| l.state = ChannelState::Stopped);
                                    break 'outer;
                                }
                                // entre dois processos: a alteração vale para o próximo
                                Ctl::Hot { wc: Some(new_wc), reply, .. } => {
                                    wc = *new_wc;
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

        let final_live = lock(&live).clone();
        lock(&self.finished).insert(id.clone(), final_live);
        self.slots.lock().await.remove(&id);
        if let Some(ack) = stop_ack {
            let _ = ack.send(());
        }
    }

    /// Conversa com o worker até ele terminar. Devolve (código de saída, parada pedida).
    #[allow(clippy::too_many_arguments)]
    async fn session(
        &self,
        id: &str,
        live: &StdMutex<Live>,
        stream: UnixStream,
        child: &mut Child,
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
                    return (status.ok(), stopping);
                }
                n = rd.read(&mut buf) => {
                    let Ok(n) = n else { continue };
                    if n == 0 {
                        // socket fechou: espera o processo terminar
                        let status = tokio::time::timeout(Duration::from_secs(6), child.wait()).await;
                        if status.is_err() {
                            let _ = child.start_kill();
                        }
                        let code = match status { Ok(Ok(s)) => Some(s), _ => None };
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
                            let _ = child.start_kill();
                        }
                    } else if last_pong.elapsed() > self.cfg.hang_timeout {
                        tracing::warn!(channel_id = %id, "worker sem resposta; encerrando o processo");
                        let _ = child.start_kill();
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
                            let _ = child.start_kill();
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
    Proc::new(bin)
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
