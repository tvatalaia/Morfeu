//! Estado compartilhado entre as threads do worker (GStreamer, IPC, métricas).

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use gstreamer as gst;
use morfeu_core::state::{apply, ChannelEvent, Transition};
use morfeu_proto::ipc::{encode_line, Envelope, Event, WorkerMessage};
use morfeu_proto::state::ChannelState;

/// Trava sem propagar envenenamento (uma thread que caiu não derruba as outras).
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Estado compartilhado.
#[derive(Debug)]
pub struct Shared {
    /// Modo emulação.
    pub emulation: bool,
    /// Estado do canal.
    pub state: Mutex<ChannelState>,
    /// Entrada presente (vídeo ao vivo ativo no `fallbackswitch`).
    pub input_present: AtomicBool,
    /// Emulação: a entrada "existe" (testes de queda).
    pub emulated_input: AtomicBool,
    /// Emulação: legenda de teste ligada.
    pub emulated_captions: AtomicBool,
    /// Tom de teste ligado (emulação; desligado = silêncio).
    pub emulated_audio: AtomicBool,
    /// Quadros que chegaram ao codificador.
    pub frames: AtomicU64,
    /// Pico do último período por faixa de áudio (dBFS).
    pub audio_peaks: Mutex<Vec<f64>>,
    /// Bytes enviados por saída.
    pub output_bytes: Mutex<BTreeMap<String, u64>>,
    /// Saídas que não puderam ser montadas (id → motivo).
    pub output_errors: Mutex<BTreeMap<String, String>>,
    /// Último quadro ao vivo (para o congelamento).
    pub last_frame: Mutex<Option<gst::Buffer>>,
    /// Quando chegou o último quadro ao vivo.
    pub last_live_at: Mutex<Option<Instant>>,
    /// Pedido de encerramento.
    pub shutdown: AtomicBool,
    /// O pipeline terminou o fluxo (EOS).
    pub eos: AtomicBool,
    /// Erro fatal do pipeline.
    pub fatal: Mutex<Option<String>>,
    /// Clientes IPC conectados.
    pub clients: Mutex<Vec<UnixStream>>,
    /// Pontas SRT (entrada e saídas).
    pub srt_links: Mutex<Vec<std::sync::Arc<crate::srt::Link>>>,
    /// Bytes de TS recebidos (canais com entrada IP).
    pub input_bytes: AtomicU64,
    /// Formato de vídeo detectado na entrada (ex.: `1080i59.94`).
    pub input_format: Mutex<Option<String>>,
    /// Erros de continuidade do TS de entrada (acumulado).
    pub cc_errors: AtomicU64,
    /// SCTE-35 (canal encoder com SCTE ligado).
    pub scte: Mutex<Option<Arc<crate::scte::Scte>>>,
    /// Presença de closed caption no sinal ao vivo (T10.3).
    pub captions: Mutex<Option<Arc<crate::captions::Presence>>>,
    /// Legenda automática (Calíope), quando ligada.
    pub autocap: Mutex<Option<Arc<crate::autocap::AutoCap>>>,
    /// Início (tempo de execução) de cada segmento HLS, pelo caminho do arquivo.
    pub hls_starts: Mutex<std::collections::HashMap<std::path::PathBuf, u64>>,
    /// Saídas do canal (adicionadas e removidas a quente).
    pub outputs: Mutex<Option<crate::outputs::Outputs>>,
    /// Threads auxiliares (recepção), aguardadas no encerramento.
    pub side_threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// Alarmes abertos pelo worker (código, saída).
    pub alarms: Mutex<BTreeMap<(String, Option<String>), String>>,
}

impl Shared {
    /// Novo estado em `starting`.
    #[must_use]
    pub fn new(emulation: bool, audio_tracks: usize) -> Self {
        Self {
            emulation,
            state: Mutex::new(ChannelState::Starting),
            input_present: AtomicBool::new(false),
            emulated_input: AtomicBool::new(true),
            emulated_captions: AtomicBool::new(true),
            emulated_audio: AtomicBool::new(true),
            frames: AtomicU64::new(0),
            audio_peaks: Mutex::new(vec![f64::NEG_INFINITY; audio_tracks]),
            output_bytes: Mutex::default(),
            output_errors: Mutex::default(),
            last_frame: Mutex::new(None),
            last_live_at: Mutex::new(None),
            shutdown: AtomicBool::new(false),
            eos: AtomicBool::new(false),
            fatal: Mutex::new(None),
            clients: Mutex::default(),
            srt_links: Mutex::default(),
            input_bytes: AtomicU64::new(0),
            input_format: Mutex::new(None),
            cc_errors: AtomicU64::new(0),
            outputs: Mutex::new(None),
            scte: Mutex::new(None),
            captions: Mutex::new(None),
            autocap: Mutex::new(None),
            hls_starts: Mutex::default(),
            side_threads: Mutex::default(),
            alarms: Mutex::default(),
        }
    }

    /// Estado atual.
    pub fn state(&self) -> ChannelState {
        *lock(&self.state)
    }

    /// Aplica um evento à máquina de estados e avisa os clientes se o estado mudou.
    pub fn transition(&self, ev: ChannelEvent, reason: Option<String>) {
        let changed = {
            let mut st = lock(&self.state);
            match apply(*st, ev) {
                Ok(Transition::Changed(new)) => {
                    *st = new;
                    Some(new)
                }
                Ok(Transition::Unchanged(_)) => None,
                Err(e) => {
                    eprintln!("morfeu-worker: {e}");
                    None
                }
            }
        };
        if let Some(state) = changed {
            self.broadcast(None, &WorkerMessage::Event(Event::State { state, reason }));
        }
    }

    /// Envia uma mensagem a todos os clientes; quem falhar é desconectado.
    pub fn broadcast(&self, id: Option<String>, msg: &WorkerMessage) {
        let Ok(line) = encode_line(&Envelope::new(id, msg.clone())) else {
            return;
        };
        lock(&self.clients).retain_mut(|c| c.write_all(&line).is_ok());
    }

    /// Evento operacional (vai para o log de eventos do canal).
    pub fn channel_event(&self, kind: &str, data: serde_json::Value) {
        self.broadcast(
            None,
            &WorkerMessage::Event(Event::Channel {
                kind: kind.to_string(),
                data,
            }),
        );
    }

    /// Abre ou fecha um alarme; repetições são ignoradas.
    pub fn alarm(
        &self,
        code: &str,
        output_id: Option<&str>,
        change: morfeu_core::srt::AlarmChange,
        message: &str,
    ) {
        use morfeu_core::srt::AlarmChange;
        let key = (code.to_string(), output_id.map(str::to_string));
        let (kind, value) = {
            let mut open = lock(&self.alarms);
            match change {
                AlarmChange::Raised(v) => {
                    if open.insert(key, message.to_string()).is_some() {
                        return;
                    }
                    ("alarm_raised", Some(v))
                }
                AlarmChange::Cleared => {
                    if open.remove(&key).is_none() {
                        return;
                    }
                    ("alarm_cleared", None)
                }
            }
        };
        self.channel_event(
            kind,
            serde_json::json!({"code": code, "output_id": output_id, "value": value, "message": message}),
        );
    }

    /// Soma bytes enviados por uma saída.
    pub fn add_output_bytes(&self, id: &str, n: u64) {
        *lock(&self.output_bytes).entry(id.to_string()).or_default() += n;
    }

    /// Conta um quadro de vídeo.
    pub fn count_frame(&self) {
        self.frames.fetch_add(1, Ordering::Relaxed);
    }
}
