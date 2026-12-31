//! Ciclo de vida do worker: monta, põe no ar, publica métricas, alimenta o
//! congelamento e encerra de forma limpa.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use morfeu_core::state::ChannelEvent;
use morfeu_proto::ipc::{Event, Metrics, OutputMetrics, OutputState, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_proto::worker::WorkerConfig;

use crate::pipeline::{build, BuildError, Built};
use crate::shared::{lock, Shared};

/// Prazo para o pipeline entrar no ar (US-2.1).
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Prazo para o EOS limpo ao parar (o mux fecha os pacotes pendentes); passado, para assim mesmo.
pub const EOS_TIMEOUT: Duration = Duration::from_secs(5);

/// Como o worker terminou (vira o código de saída do processo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// Encerrado a pedido. Código 0.
    Stopped,
    /// Não entrou no ar a tempo. Código 3.
    StartTimeout,
    /// Erro do pipeline. Código 4.
    PipelineError(String),
}

impl Exit {
    /// Código de saída do processo.
    #[must_use]
    pub fn code(&self) -> u8 {
        match self {
            Self::Stopped => 0,
            Self::StartTimeout => 3,
            Self::PipelineError(_) => 4,
        }
    }
}

/// Erro ao iniciar.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// Montagem.
    #[error(transparent)]
    Build(#[from] BuildError),
    /// Sistema (socket, diretório).
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    /// GStreamer.
    #[error("GStreamer: {0}")]
    Gst(String),
}

/// Worker em execução.
#[derive(Debug)]
pub struct WorkerHandle {
    /// Estado compartilhado.
    pub shared: Arc<Shared>,
    /// Socket de controle.
    pub socket: PathBuf,
    pipeline: gst::Pipeline,
    threads: Vec<JoinHandle<()>>,
    started: Instant,
}

/// Inicializa o GStreamer e registra os elementos Rust embutidos no binário.
///
/// # Errors
/// Falha do GStreamer.
pub fn init_gst() -> Result<(), StartError> {
    gst::init().map_err(|e| StartError::Gst(e.to_string()))?;
    gstfallbackswitch::plugin_register_static().map_err(|e| StartError::Gst(e.to_string()))?;
    Ok(())
}

/// Monta e põe o canal no ar.
///
/// # Errors
/// [`StartError`] se a montagem ou o socket falharem.
pub fn start(cfg: &WorkerConfig) -> Result<WorkerHandle, StartError> {
    init_gst()?;
    std::fs::create_dir_all(&cfg.run_dir)?;
    let sh = Arc::new(Shared::new(cfg.emulation, cfg.spec.config.audio.len()));
    let Built {
        pipeline,
        freeze_src,
        frame_duration,
    } = build(cfg, &sh)?;

    let mut threads = vec![crate::ipc::serve(&cfg.socket_path(), Arc::clone(&sh))?];
    threads.push(bus_thread(&pipeline, &sh)?);
    threads.push(metrics_thread(cfg, &sh));
    threads.push(freeze_thread(
        freeze_src,
        frame_duration,
        cfg.spec.config.input_loss.freeze_ms,
        &sh,
    ));

    pipeline
        .set_state(gst::State::Playing)
        .map_err(|e| StartError::Gst(e.to_string()))?;
    Ok(WorkerHandle {
        shared: sh,
        socket: cfg.socket_path(),
        pipeline,
        threads,
        started: Instant::now(),
    })
}

impl WorkerHandle {
    /// Bloqueia até o encerramento (pedido por IPC, erro ou prazo de início).
    #[must_use]
    pub fn wait(self) -> Exit {
        self.wait_with(|| false)
    }

    /// Como [`Self::wait`], mas também encerra quando `stop()` devolver verdadeiro (SIGTERM).
    pub fn wait_with(self, stop: impl Fn() -> bool) -> Exit {
        let sh = Arc::clone(&self.shared);
        loop {
            if let Some(err) = lock(&sh.fatal).clone() {
                return self.finish(Exit::PipelineError(err));
            }
            if sh.state() == ChannelState::Starting && self.started.elapsed() > START_TIMEOUT {
                sh.transition(
                    ChannelEvent::StartTimeout,
                    Some("pipeline não entrou no ar em 10 s".into()),
                );
                return self.finish(Exit::StartTimeout);
            }
            if sh.shutdown.load(Ordering::SeqCst) || stop() {
                return self.finish(Exit::Stopped);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Pede o encerramento (equivale ao comando IPC `shutdown`).
    pub fn request_shutdown(&self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
    }

    fn finish(self, exit: Exit) -> Exit {
        let sh = &self.shared;
        // o pipeline pode ir ao estado nulo (não há envio de EOS preso segurando a trava)
        let mut can_null = true;
        if exit == Exit::Stopped {
            sh.transition(ChannelEvent::Stop, None);
            // EOS limpo: o mux fecha os pacotes pendentes antes de parar. O envio vai numa
            // linha de execução à parte porque, raramente, ele fica preso numa trava interna
            // do GStreamer (consulta serializada pelo fallbackswitch com as filas; achado nos
            // testes de SCTE) e, preso, segura também a trava de estado do pipeline.
            let p = self.pipeline.clone();
            let eos = std::thread::spawn(move || {
                p.send_event(gst::event::Eos::new());
            });
            let deadline = Instant::now() + EOS_TIMEOUT;
            while !(sh.eos.load(Ordering::SeqCst) && eos.is_finished()) && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            if eos.is_finished() {
                let _ = eos.join();
            } else {
                // preso: pedir o estado nulo travaria aqui também. O processo do canal termina
                // logo em seguida e o sistema solta tudo.
                can_null = false;
                eprintln!(
                    "morfeu-worker: o EOS ficou preso no GStreamer; encerrando sem esperar o pipeline"
                );
            }
            sh.transition(ChannelEvent::Stopped, None);
        }
        if can_null {
            let _ = self.pipeline.set_state(gst::State::Null);
        }
        sh.shutdown.store(true, Ordering::SeqCst);
        if let Some(o) = lock(&sh.outputs).as_mut() {
            o.finalize_hls(sh);
            o.stop_all();
        }
        let side = std::mem::take(&mut *lock(&sh.side_threads));
        let threads = self.threads.into_iter().chain(side);
        if can_null {
            for t in threads {
                let _ = t.join();
            }
        } else {
            // com o pipeline preso, uma linha pode estar presa nele: espera um pouco e segue
            let deadline = Instant::now() + Duration::from_secs(2);
            for t in threads {
                while !t.is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if t.is_finished() {
                    let _ = t.join();
                }
            }
        }
        let _ = std::fs::remove_file(&self.socket);
        exit
    }
}

fn bus_thread(pipeline: &gst::Pipeline, sh: &Arc<Shared>) -> Result<JoinHandle<()>, StartError> {
    let bus = pipeline
        .bus()
        .ok_or_else(|| StartError::Gst("pipeline sem barramento".into()))?;
    let sh = Arc::clone(sh);
    let pipeline = pipeline.clone();
    Ok(std::thread::spawn(move || {
        while !sh.shutdown.load(Ordering::SeqCst) {
            let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) else {
                continue;
            };
            match msg.view() {
                gst::MessageView::Eos(_) => sh.eos.store(true, Ordering::SeqCst),
                gst::MessageView::Error(e) => {
                    let src = e.src().map(|s| s.name().to_string()).unwrap_or_default();
                    let reason = e.error().to_string();
                    // erro dentro de uma saída derruba só a saída (achado do teste de longa
                    // duração: o hlssink2 sem disco derrubava o canal inteiro)
                    let isolated = e.src().is_some_and(|el| {
                        // erro atrasado de um ramo que já saiu do pipeline: não é mais nosso
                        let gone = el
                            .downcast_ref::<gst::Element>()
                            .is_some_and(|x| !x.has_as_ancestor(&pipeline));
                        gone || lock(&sh.outputs)
                            .as_mut()
                            .is_some_and(|o| o.fail_from(el, &reason, &sh))
                    });
                    if !isolated {
                        *lock(&sh.fatal) = Some(format!("{src}: {reason}"));
                    }
                }
                gst::MessageView::Element(el) => record_level(el, &sh),
                _ => {}
            }
        }
    }))
}

fn record_level(el: &gst::message::Element, sh: &Shared) {
    let Some(s) = el.structure() else { return };
    if s.name() != "level" {
        return;
    }
    let Some(idx) = el.src().and_then(|src| {
        src.name()
            .strip_prefix("level_")
            .and_then(|n| n.parse::<usize>().ok())
    }) else {
        return;
    };
    let Ok(peaks) = s.get::<gst::glib::ValueArray>("peak") else {
        return;
    };
    let peak = peaks
        .iter()
        .filter_map(|v| v.get::<f64>().ok())
        .fold(f64::NEG_INFINITY, f64::max);
    if let Some(slot) = lock(&sh.audio_peaks).get_mut(idx) {
        *slot = peak;
    }
}

#[allow(clippy::too_many_lines)]
fn metrics_thread(cfg: &WorkerConfig, sh: &Arc<Shared>) -> JoinHandle<()> {
    let sh = Arc::clone(sh);
    let ip_input = !matches!(cfg.spec.input, morfeu_proto::io::Input::Sdi { .. });
    let video_encoder = crate::pipeline::encoder_in_use(cfg);
    std::thread::spawn(move || {
        let mut last_frames = 0u64;
        let mut last_in = 0u64;
        let mut cc = CcAlarm::default();
        let mut silence = SilenceAlarm::default();
        let mut retry_at = Instant::now();
        let mut disk_at = Instant::now();
        let mut last_bytes: BTreeMap<String, u64> = BTreeMap::new();
        let mut last_t = Instant::now();
        let mut levels_t = Instant::now();
        while !sh.shutdown.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            publish_levels(&sh, &mut levels_t);
            let dt = last_t.elapsed();
            if dt < Duration::from_secs(1) {
                continue;
            }
            last_t = Instant::now();
            let secs = dt.as_secs_f64();
            let frames = sh.frames.load(Ordering::Relaxed);
            #[allow(clippy::cast_precision_loss)]
            let fps = frames.saturating_sub(last_frames) as f64 / secs;
            last_frames = frames;

            let links = lock(&sh.srt_links).clone();
            let now = Instant::now();
            let mut input_srt = None;
            let mut srt = BTreeMap::new();
            for l in &links {
                let r = l.poll(&sh, now);
                match &l.output_id {
                    Some(id) => {
                        srt.insert(id.clone(), r);
                    }
                    None => input_srt = Some(r),
                }
            }
            let in_bytes = sh.input_bytes.load(Ordering::Relaxed);
            #[allow(clippy::cast_precision_loss)]
            let input_bitrate_kbps =
                ip_input.then(|| in_bytes.saturating_sub(last_in) as f64 * 8.0 / 1000.0 / secs);
            last_in = in_bytes;
            let cc_errors = sh.cc_errors.load(Ordering::Relaxed);
            cc.update(&sh, cc_errors, now);
            silence.update(&sh, &lock(&sh.audio_peaks).clone());
            retry_outputs(&sh, &mut retry_at);
            let captions = periodic_checks(&sh, now, &mut disk_at);
            let ids = lock(&sh.outputs)
                .as_ref()
                .map(crate::outputs::Outputs::ids)
                .unwrap_or_default();
            let bytes = lock(&sh.output_bytes).clone();
            let errors = lock(&sh.output_errors).clone();
            let mut outputs = BTreeMap::new();
            for (id, on) in &ids {
                let off = !*on;
                let now = bytes.get(id).copied().unwrap_or(0);
                let before = last_bytes.get(id).copied().unwrap_or(0);
                #[allow(clippy::cast_precision_loss)]
                let kbps = now.saturating_sub(before) as f64 * 8.0 / 1000.0 / secs;
                let link = srt.get(id);
                let state = if off {
                    OutputState::Disabled
                } else if errors.contains_key(id) {
                    OutputState::Error
                } else if let Some((st, _, _)) = link {
                    *st
                } else {
                    OutputState::Sending
                };
                outputs.insert(
                    id.clone(),
                    OutputMetrics {
                        state,
                        bitrate_kbps: kbps,
                        srt: link.map(|(_, s, _)| *s),
                        peer: link.and_then(|(_, _, p)| p.clone()),
                    },
                );
            }
            last_bytes = bytes;

            let m = Metrics {
                input_present: sh.input_present.load(Ordering::SeqCst),
                input_format: lock(&sh.input_format).clone(),
                input_bitrate_kbps,
                input_srt: input_srt.as_ref().map(|(_, s, _)| *s),
                input_peer: input_srt.and_then(|(_, _, p)| p),
                cc_errors,
                fps,
                dropped_frames: 0,
                captions_present: captions.as_ref().is_some_and(|p| p.present()),
                audio_peak_dbfs: lock(&sh.audio_peaks).clone(),
                outputs,
                video_encoder: video_encoder.clone(),
                auto_captions: lock(&sh.autocap).as_ref().map(|a| Box::new(a.stats())),
            };
            sh.broadcast(None, &WorkerMessage::Event(Event::Metrics(m)));
        }
    })
}

/// Verificações de 1 em 1 s: SCTE-35, closed caption e (a cada 10 s) disco do HLS.
fn periodic_checks(
    sh: &Shared,
    now: Instant,
    disk_at: &mut Instant,
) -> Option<Arc<crate::captions::Presence>> {
    if let Some(s) = lock(&sh.scte).clone() {
        s.tick(sh);
    }
    let captions = lock(&sh.captions).clone();
    if let Some(p) = &captions {
        p.tick(sh);
    }
    if now.duration_since(*disk_at) >= DISK_CHECK {
        *disk_at = now;
        check_disk(sh);
    }
    captions
}

/// Níveis de áudio para os medidores do painel, a cada [`AUDIO_LEVELS_EVERY`].
fn publish_levels(sh: &Arc<Shared>, at: &mut Instant) {
    if at.elapsed() < AUDIO_LEVELS_EVERY {
        return;
    }
    *at = Instant::now();
    let peaks = lock(&sh.audio_peaks).clone();
    if !peaks.is_empty() {
        sh.broadcast(None, &WorkerMessage::Event(Event::AudioLevels { peaks }));
    }
}

/// Nova tentativa das saídas que pararam com erro, a cada [`OUTPUT_RETRY_EVERY`].
fn retry_outputs(sh: &Arc<Shared>, at: &mut Instant) {
    if at.elapsed() < OUTPUT_RETRY_EVERY {
        return;
    }
    *at = Instant::now();
    if let Some(o) = lock(&sh.outputs).as_mut() {
        o.retry_failed(sh);
    }
}

/// Saída que parou com erro: nova tentativa a cada 30 s.
const OUTPUT_RETRY_EVERY: Duration = Duration::from_secs(30);

/// Medidores de áudio do painel: 5 vezes por segundo (US-2.2).
const AUDIO_LEVELS_EVERY: Duration = Duration::from_millis(200);

/// Intervalo da verificação do disco do HLS.
const DISK_CHECK: Duration = Duration::from_secs(10);

/// `DISCO_HLS_CHEIO` e limpeza de emergência (T8.6).
fn check_disk(sh: &Shared) {
    use morfeu_core::hls::{disk_action, DiskAction};
    use morfeu_core::srt::AlarmChange;
    let (root, active) = match lock(&sh.outputs).as_ref() {
        Some(o) => (o.hls_root(), o.hls_ids()),
        None => return,
    };
    if active.is_empty() {
        return;
    }
    let Some(pct) = crate::disk::used_pct(&root) else {
        return;
    };
    match disk_action(pct) {
        DiskAction::Ok => sh.alarm("DISCO_HLS_CHEIO", None, AlarmChange::Cleared, ""),
        action => {
            sh.alarm(
                "DISCO_HLS_CHEIO",
                None,
                AlarmChange::Raised(pct),
                &format!("Disco do HLS com {pct:.0}% de ocupação"),
            );
            if action == DiskAction::Purge {
                let n = crate::disk::purge_stale(&root, &active);
                sh.channel_event(
                    "hls_disk_purge",
                    serde_json::json!({"used_pct": pct, "removed_files": n}),
                );
            }
        }
    }
}

/// `AUDIO_SILENCIO` (US-2.2): alguma faixa abaixo de −60 dBFS com a entrada presente.
/// O worker só sinaliza; o tempo (padrão 10 s) é a persistência da regra na API.
/// Com a entrada perdida o silêncio é do slate, e quem avisa é o `ENTRADA_PERDIDA`.
#[derive(Debug, Default)]
struct SilenceAlarm {
    open: bool,
}

impl SilenceAlarm {
    const FLOOR_DBFS: f64 = -60.0;

    fn update(&mut self, sh: &Shared, peaks: &[f64]) {
        use morfeu_core::srt::AlarmChange;
        let input = sh.input_present.load(Ordering::SeqCst)
            && (!sh.emulation || sh.emulated_input.load(Ordering::SeqCst));
        let silent: Vec<usize> = peaks
            .iter()
            .enumerate()
            .filter(|(_, p)| **p < Self::FLOOR_DBFS)
            .map(|(i, _)| i + 1)
            .collect();
        if input && !silent.is_empty() {
            let list = silent
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            sh.alarm(
                "AUDIO_SILENCIO",
                None,
                AlarmChange::Raised(peaks.iter().copied().fold(f64::INFINITY, f64::min)),
                &format!("Áudio em silêncio (abaixo de −60 dBFS) na faixa {list}"),
            );
            self.open = true;
        } else if self.open {
            sh.alarm("AUDIO_SILENCIO", None, AlarmChange::Cleared, "");
            self.open = false;
        }
    }
}

/// `TS_ERROS_CC`: abre quando aparecem erros de continuidade e fecha depois de
/// 10 s sem nenhum novo (T7.8).
#[derive(Debug, Default)]
struct CcAlarm {
    last: u64,
    last_increase: Option<Instant>,
}

impl CcAlarm {
    const QUIET: Duration = Duration::from_secs(10);

    fn update(&mut self, sh: &Shared, errors: u64, now: Instant) {
        use morfeu_core::srt::AlarmChange;
        if errors > self.last {
            #[allow(clippy::cast_precision_loss)]
            let n = (errors - self.last) as f64;
            sh.alarm(
                "TS_ERROS_CC",
                None,
                AlarmChange::Raised(n),
                "Erros de continuidade no TS de entrada (pacotes perdidos na rede)",
            );
            self.last_increase = Some(now);
        } else if self
            .last_increase
            .is_some_and(|t| now.duration_since(t) >= Self::QUIET)
        {
            sh.alarm("TS_ERROS_CC", None, AlarmChange::Cleared, "");
            self.last_increase = None;
        }
        self.last = errors;
    }
}

/// Repete o último quadro ao vivo enquanto a queda durar menos que `freeze_ms`.
/// Depois disso para de alimentar, e o `fallbackswitch` cai para o slate.
fn freeze_thread(
    src: gstreamer_app::AppSrc,
    frame: Duration,
    freeze_ms: u32,
    sh: &Arc<Shared>,
) -> JoinHandle<()> {
    let sh = Arc::clone(sh);
    let window = Duration::from_millis(u64::from(freeze_ms));
    std::thread::spawn(move || {
        let mut next = Instant::now();
        while !sh.shutdown.load(Ordering::SeqCst) {
            next += frame;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
            let recent = lock(&sh.last_live_at).is_some_and(|t| t.elapsed() < window);
            if !recent {
                continue;
            }
            let Some(buf) = lock(&sh.last_frame).clone() else {
                continue;
            };
            let mut copy = buf.copy();
            {
                let b = copy.make_mut();
                b.set_pts(gst::ClockTime::NONE);
                b.set_dts(gst::ClockTime::NONE);
                b.set_duration(gst::ClockTime::NONE);
                // o congelado não repete a última legenda
                crate::captions::strip(b);
            }
            if src.push_buffer(copy).is_err() {
                break;
            }
        }
    })
}
