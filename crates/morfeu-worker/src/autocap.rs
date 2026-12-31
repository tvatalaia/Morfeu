//! Legenda automática pelo áudio (Calíope).
//!
//! - **Áudio:** a 1ª faixa, já sem compressão, desce para 16 kHz mono e vai pela entrada
//!   padrão do motor de reconhecimento (um processo separado: se ele travar ou cair, o
//!   vídeo segue no ar; só a legenda para e abre `LEGENDA_AUTO_PARADA`).
//! - **Texto:** o motor devolve frases em JSON, uma por linha; cada frase vira linhas de
//!   até 32 colunas em *roll-up* de 3 linhas (CEA-608, com os acentos do português).
//! - **Vídeo:** cada quadro leva um par CEA-608 como `GstVideoCaptionMeta`. Dali em
//!   diante é o caminho de sempre: SEI A/53 no codificador, legenda ABNT, WebVTT no HLS.
//!   No modo "só quando falta", a legenda que vem no sinal tem prioridade.
//!
//! Protocolo do motor (stdout, uma linha JSON por evento):
//! `{"type":"ready","model":"medium"}`,
//! `{"type":"text","text":"…","latency_ms":2100,"rtf":0.6,"dropped_s":0}`,
//! `{"type":"log","message":"…"}`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use morfeu_core::cea608::{cc_data_triplet, rollup_text, wrap, NULL_PAIR};
use morfeu_core::srt::AlarmChange;
use morfeu_proto::config::AutoCaptions;
use morfeu_proto::ipc::AutoCaptionStats;
use morfeu_proto::worker::{AutoCaptionsEngine, WorkerConfig};

use crate::pipeline::{make, BuildError};
use crate::shared::{lock, Shared};

/// Alarme de motor parado.
pub const ALARM: &str = "LEGENDA_AUTO_PARADA";
/// Linhas em tela no roll-up.
const ROWS: u8 = 3;
/// Colunas do CEA-608.
const COLS: usize = 32;
/// Atraso máximo de legenda na fila (segundos de pares); acima disso descarta as antigas.
const MAX_QUEUE_S: f64 = 8.0;
/// Pedaços de áudio na fila para o motor (cada um ~20 ms): ~4 s.
const AUDIO_QUEUE: usize = 200;
/// A legenda do sinal vale por este tempo depois do último quadro com legenda.
const INPUT_HOLD: Duration = Duration::from_secs(2);

/// Estado da legenda automática de um canal.
#[derive(Debug)]
pub struct AutoCap {
    mode: AutoCaptions,
    queue: Mutex<VecDeque<[u8; 2]>>,
    max_queue: usize,
    input_cc_at: Mutex<Option<Instant>>,
    stats: Mutex<AutoCaptionStats>,
    audio_tx: SyncSender<Vec<u8>>,
    audio_rx: Mutex<Option<Receiver<Vec<u8>>>>,
    dropped_chunks: std::sync::atomic::AtomicU64,
}

impl AutoCap {
    /// Estatísticas para as métricas.
    #[must_use]
    pub fn stats(&self) -> AutoCaptionStats {
        let mut s = lock(&self.stats).clone();
        // cada pedaço tem ~20 ms
        #[allow(clippy::cast_precision_loss)]
        let local = self.dropped_chunks.load(Ordering::Relaxed) as f32 * 0.02;
        s.dropped_s += local;
        s
    }

    /// Frase reconhecida → linhas de roll-up na fila do vídeo.
    pub fn push_text(&self, text: &str) {
        let lines = wrap(text.trim(), COLS);
        if lines.is_empty() {
            return;
        }
        let mut q = lock(&self.queue);
        for l in &lines {
            q.extend(rollup_text(ROWS, l));
        }
        while q.len() > self.max_queue {
            q.pop_front();
        }
        drop(q);
        let mut s = lock(&self.stats);
        s.lines.extend(lines);
        let n = s.lines.len();
        if n > 4 {
            s.lines.drain(..n - 4);
        }
    }

    /// Par do próximo quadro.
    fn next_pair(&self) -> [u8; 2] {
        lock(&self.queue).pop_front().unwrap_or(NULL_PAIR)
    }
}

/// Liga a legenda automática ao vídeo do canal (`live_out` = saída da fonte ao vivo).
/// Sem `captions.auto` não faz nada; sem motor instalado só marca o estado.
///
/// # Errors
/// Pad ausente.
pub fn install(
    cfg: &WorkerConfig,
    live_out: &gst::Element,
    sh: &Arc<Shared>,
) -> Result<(), BuildError> {
    let mode = cfg.spec.config.captions.auto;
    if mode == AutoCaptions::Off {
        return Ok(());
    }
    let fps = cfg.spec.config.video.fps.as_f64().max(1.0);
    let (audio_tx, audio_rx) = sync_channel(AUDIO_QUEUE);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ac = Arc::new(AutoCap {
        mode,
        queue: Mutex::new(VecDeque::new()),
        max_queue: (fps * MAX_QUEUE_S) as usize,
        input_cc_at: Mutex::new(None),
        stats: Mutex::new(AutoCaptionStats {
            state: if cfg.auto_captions.is_some() {
                "iniciando".into()
            } else {
                "nao_instalada".into()
            },
            model: cfg
                .auto_captions
                .as_ref()
                .map(|e| e.model.clone())
                .unwrap_or_default(),
            ..AutoCaptionStats::default()
        }),
        audio_tx,
        audio_rx: Mutex::new(Some(audio_rx)),
        dropped_chunks: std::sync::atomic::AtomicU64::new(0),
    });
    *lock(&sh.autocap) = Some(Arc::clone(&ac));
    let Some(engine) = cfg.auto_captions.clone() else {
        sh.alarm(
            ALARM,
            None,
            AlarmChange::Raised(0.0),
            "legenda automática ligada, mas o Calíope não está instalado (sudo morfeuctl legenda instalar)",
        );
        return Ok(());
    };
    let pad = live_out
        .static_pad("src")
        .ok_or_else(|| BuildError::Gst("vídeo sem src para a legenda".into()))?;
    let ac2 = Arc::clone(&ac);
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(gst::PadProbeData::Buffer(ref mut buf)) = info.data {
            let has = crate::captions::has_captions(buf);
            if has {
                *lock(&ac2.input_cc_at) = Some(Instant::now());
            }
            let input_recent = lock(&ac2.input_cc_at).is_some_and(|t| t.elapsed() < INPUT_HOLD);
            match ac2.mode {
                AutoCaptions::WhenMissing if has || input_recent => {
                    // a legenda do sinal manda; a gerada é descartada para não atrasar
                    lock(&ac2.queue).clear();
                }
                AutoCaptions::Off => {}
                _ => {
                    let pair = ac2.next_pair();
                    let b = buf.make_mut();
                    if has {
                        crate::captions::strip(b);
                    }
                    gst_video::VideoCaptionMeta::add(
                        b,
                        gst_video::VideoCaptionType::Cea708Raw,
                        &cc_data_triplet(pair),
                    );
                }
            }
        }
        gst::PadProbeReturn::Ok
    });
    spawn_engine(engine, ac, sh);
    Ok(())
}

/// Leva a 1ª faixa de áudio (já sem compressão) para o motor: 16 kHz, mono, S16LE.
///
/// # Errors
/// Elemento ausente.
pub fn tap_audio(pipeline: &gst::Pipeline, sh: &Arc<Shared>) -> Result<(), BuildError> {
    let Some(ac) = lock(&sh.autocap).clone() else {
        return Ok(());
    };
    let Some(tee) = pipeline.by_name("a0_rawtee") else {
        return Ok(()); // canal sem áudio
    };
    let q = make("queue", "cap_q")?;
    q.set_property_from_str("leaky", "downstream");
    q.set_property("max-size-time", 1_000_000_000u64);
    let conv = make("audioconvert", "cap_conv")?;
    let res = make("audioresample", "cap_res")?;
    let caps = make("capsfilter", "cap_caps")?;
    caps.set_property(
        "caps",
        gst::Caps::builder("audio/x-raw")
            .field("format", "S16LE")
            .field("layout", "interleaved")
            .field("rate", 16_000i32)
            .field("channels", 1i32)
            .build(),
    );
    let sink = gst_app::AppSink::builder()
        .name("cap_sink")
        .sync(false)
        .max_buffers(50)
        .drop(true)
        .async_(false)
        .build();
    pipeline.add_many([&q, &conv, &res, &caps, sink.upcast_ref()])?;
    tee.link(&q)?;
    gst::Element::link_many([&q, &conv, &res, &caps, sink.upcast_ref()])?;
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                if let Some(buf) = sample.buffer() {
                    if let Ok(map) = buf.map_readable() {
                        // fila cheia: o motor não acompanha, o trecho é descartado
                        if let Err(TrySendError::Full(_)) =
                            ac.audio_tx.try_send(map.as_slice().to_vec())
                        {
                            ac.dropped_chunks.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    Ok(())
}

/// Mensagem do motor.
#[derive(serde::Deserialize)]
struct EngineMsg {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    latency_ms: Option<f64>,
    #[serde(default)]
    rtf: Option<f64>,
    #[serde(default)]
    dropped_s: Option<f64>,
    #[serde(default)]
    message: String,
}

/// Trata uma linha do motor; `true` quando o motor ficou pronto.
fn handle_line(ac: &AutoCap, line: &str) -> bool {
    let Ok(m) = serde_json::from_str::<EngineMsg>(line) else {
        if !line.trim().is_empty() {
            eprintln!("legenda automática: saída fora do protocolo: {line}");
        }
        return false;
    };
    match m.kind.as_str() {
        "ready" => {
            let mut s = lock(&ac.stats);
            s.state = "ouvindo".into();
            s.reason = None;
            if let Some(model) = m.model {
                s.model = model;
            }
            true
        }
        "text" => {
            {
                let mut s = lock(&ac.stats);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                if let Some(l) = m.latency_ms {
                    s.latency_ms = l.max(0.0) as u32;
                }
                #[allow(clippy::cast_possible_truncation)]
                if let Some(r) = m.rtf {
                    s.rtf = r as f32;
                }
                #[allow(clippy::cast_possible_truncation)]
                if let Some(d) = m.dropped_s {
                    s.dropped_s = d as f32;
                }
            }
            ac.push_text(&m.text);
            false
        }
        "log" => {
            eprintln!("legenda automática: {}", m.message);
            false
        }
        _ => false,
    }
}

fn spawn_child(engine: &AutoCaptionsEngine) -> std::io::Result<Child> {
    Command::new(&engine.program)
        .args(&engine.args)
        .envs(engine.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

/// Mantém o motor rodando: religa se cair (5, 10, 20… até 60 s), com alarme.
fn spawn_engine(engine: AutoCaptionsEngine, ac: Arc<AutoCap>, sh: &Arc<Shared>) {
    let Some(audio_rx) = lock(&ac.audio_rx).take() else {
        return;
    };
    let audio_rx = Arc::new(Mutex::new(audio_rx));
    let sh2 = Arc::clone(sh);
    let h = std::thread::spawn(move || {
        let sh = sh2;
        let mut backoff = Duration::from_secs(5);
        while !sh.shutdown.load(Ordering::SeqCst) {
            let started = Instant::now();
            let reason = run_once(&engine, &ac, &audio_rx, &sh);
            if sh.shutdown.load(Ordering::SeqCst) {
                break;
            }
            eprintln!("legenda automática: motor parou: {reason}");
            {
                let mut s = lock(&ac.stats);
                s.state = "parada".into();
                s.reason = Some(reason.clone());
            }
            sh.alarm(ALARM, None, AlarmChange::Raised(0.0), &reason);
            if started.elapsed() > Duration::from_secs(120) {
                backoff = Duration::from_secs(5);
            }
            let until = Instant::now() + backoff;
            while Instant::now() < until && !sh.shutdown.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    });
    lock(&sh.side_threads).push(h);
}

/// Uma vida do motor; devolve por que acabou.
fn run_once(
    engine: &AutoCaptionsEngine,
    ac: &Arc<AutoCap>,
    audio_rx: &Arc<Mutex<Receiver<Vec<u8>>>>,
    sh: &Arc<Shared>,
) -> String {
    let mut child = match spawn_child(engine) {
        Ok(c) => c,
        Err(e) => return format!("não executou {}: {e}", engine.program.display()),
    };
    lock(&ac.stats).state = "iniciando".into();
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return "motor sem entrada ou saída".into();
    };
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // áudio → motor
    let rx = Arc::clone(audio_rx);
    let alive_w = Arc::clone(&alive);
    let writer = std::thread::spawn(move || {
        let rx = lock(&rx);
        while alive_w.load(Ordering::SeqCst) {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(chunk) => {
                    if stdin.write_all(&chunk).is_err() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    // motor → legenda
    let ac_r = Arc::clone(ac);
    let sh_r = Arc::clone(sh);
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if handle_line(&ac_r, &line) {
                sh_r.alarm(ALARM, None, AlarmChange::Cleared, "");
            }
        }
    });
    // erros do motor: guarda a última linha para o motivo
    let last_err = Arc::new(Mutex::new(String::new()));
    let le = Arc::clone(&last_err);
    let errs = std::thread::spawn(move || {
        let mut text = String::new();
        let mut r = BufReader::new(stderr);
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            text.push_str(&String::from_utf8_lossy(&buf[..n]));
            if let Some(l) = text.lines().rfind(|l| !l.trim().is_empty()) {
                *lock(&le) = l.trim().to_string();
            }
            if text.len() > 16_384 {
                text.drain(..8192);
            }
        }
    });
    let status = loop {
        if sh.shutdown.load(Ordering::SeqCst) {
            let _ = child.kill();
            break child.wait().ok();
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => break None,
        }
    };
    alive.store(false, Ordering::SeqCst);
    let _ = writer.join();
    let _ = reader.join();
    let _ = errs.join();
    let err = lock(&last_err).clone();
    let code = status.map_or_else(|| "?".into(), |s| s.to_string());
    if err.is_empty() {
        format!("motor terminou ({code})")
    } else {
        format!("motor terminou ({code}): {err}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ac() -> AutoCap {
        let (tx, rx) = sync_channel(4);
        AutoCap {
            mode: AutoCaptions::Always,
            queue: Mutex::new(VecDeque::new()),
            max_queue: 240,
            input_cc_at: Mutex::new(None),
            stats: Mutex::new(AutoCaptionStats::default()),
            audio_tx: tx,
            audio_rx: Mutex::new(Some(rx)),
            dropped_chunks: std::sync::atomic::AtomicU64::new(0),
        }
    }

    #[test]
    fn frase_vira_roll_up_e_entra_nas_estatisticas() {
        let a = ac();
        assert!(handle_line(&a, r#"{"type":"ready","model":"medium"}"#));
        assert!(!handle_line(
            &a,
            r#"{"type":"text","text":"O governo de Sergipe anunciou nesta terça-feira um novo pacote","latency_ms":2100,"rtf":0.5}"#
        ));
        let s = a.stats();
        assert_eq!(s.state, "ouvindo");
        assert_eq!(s.model, "medium");
        assert_eq!(s.latency_ms, 2100);
        assert_eq!(s.lines.len(), 2);
        // os pares decodificam de volta para o texto
        let mut d = morfeu_core::cea608::Decoder::default();
        let mut screen = String::new();
        while let Some(p) = lock(&a.queue).pop_front() {
            if let Some(t) = d.feed(p) {
                screen = t;
            }
        }
        assert_eq!(
            screen,
            "O governo de Sergipe anunciou\nnesta terça-feira um novo pacote"
        );
        // lixo na saída do motor não derruba nada
        assert!(!handle_line(&a, "Traceback (most recent call last):"));
    }

    #[test]
    fn fila_nao_passa_do_atraso_maximo() {
        let a = ac();
        for _ in 0..50 {
            a.push_text("uma frase comprida para encher a fila de legenda");
        }
        assert!(lock(&a.queue).len() <= 240);
        assert_eq!(a.stats().lines.len(), 4);
    }
}
