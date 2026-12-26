//! SRT do re-mux e do Morfeu Edge (ADR-009, H3): pipelines enxutos `appsrc → srtsink` e
//! `srtsrc → appsink` que carregam o BTS como bytes, sem o resto do canal.
//!
//! Cada sessão é um pipeline próprio; quando a conexão cai (ou o outro lado ainda não
//! existe), o pipeline é desmontado e remontado com espera crescente (1, 2, 4… 30 s), como
//! nas saídas SRT dos canais (achado A10 do `POC_REPORT.md`). Os contadores do `libsrt` são
//! por conexão: ao fim de cada sessão eles se somam à base, para o relatório ser acumulado.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex, Once};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use morfeu_core::srt::backoff_ms;
use morfeu_proto::io::SrtSettings;
use morfeu_proto::remux::SrtLinkStats;

use crate::shared::lock;
use crate::srt::{configure, parse_stats, Raw};

/// Pacotes de 204 bytes por mensagem SRT: 6 × 204 = 1.224 bytes, abaixo do limite de 1.316
/// do modo ao vivo (sem fragmentar, inclusive dentro de VPN).
pub const PER_MESSAGE: usize = 6;

/// Sem dados por este tempo depois de conectado: a sessão é refeita (outro lado sumiu).
const STALE: Duration = Duration::from_secs(3);

static INIT: Once = Once::new();

fn init() {
    INIT.call_once(|| {
        let _ = gst::init();
    });
}

/// Contadores de uma ponta, somando as sessões.
#[derive(Debug, Default)]
struct Counters {
    base: Raw,
    session: Raw,
    connected: bool,
    reconnects: u64,
    prev_packets: u64,
    prev_lost: u64,
}

impl Counters {
    fn end_session(&mut self) {
        let s = self.session;
        self.base.packets += s.packets;
        self.base.lost += s.lost;
        self.base.retransmitted += s.retransmitted;
        self.base.dropped += s.dropped;
        self.session = Raw::default();
        if self.connected {
            self.reconnects += 1;
        }
        self.connected = false;
    }

    /// Relatório; a perda é a do intervalo desde a chamada anterior.
    #[allow(clippy::cast_precision_loss)]
    fn report(&mut self) -> SrtLinkStats {
        let packets = self.base.packets + self.session.packets;
        let lost = self.base.lost + self.session.lost;
        let dp = packets.saturating_sub(self.prev_packets);
        let dl = lost.saturating_sub(self.prev_lost);
        self.prev_packets = packets;
        self.prev_lost = lost;
        SrtLinkStats {
            connected: self.connected,
            rtt_ms: round2(self.session.rtt_ms),
            rate_mbps: round2(self.session.rate_mbps),
            packets,
            lost,
            retransmitted: self.base.retransmitted + self.session.retransmitted,
            dropped: self.base.dropped + self.session.dropped,
            loss_pct: if dp + dl == 0 {
                0.0
            } else {
                round2(dl as f64 * 100.0 / (dp + dl) as f64)
            },
            reconnects: self.reconnects,
        }
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Lê o `stats` do elemento SRT.
fn read_stats(el: &gst::Element, sender: bool) -> Raw {
    el.property::<Option<gst::Structure>>("stats")
        .map_or_else(Raw::default, |s| parse_stats(&s, sender))
}

fn bytes_caps() -> gst::Caps {
    gst::Caps::new_empty_simple("application/x-bts")
}

/// Dorme até `d` ou até `stop`; `false` = encerrando.
fn nap(stop: &AtomicBool, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50).min(end - Instant::now()));
    }
    !stop.load(Ordering::SeqCst)
}

/// Vigia o barramento: `true` = encerrar, `false` = a sessão caiu.
fn watch(
    p: &gst::Pipeline,
    el: &gst::Element,
    stop: &AtomicBool,
    counters: &Mutex<Counters>,
    sender: bool,
    last_data: &Mutex<Option<Instant>>,
) -> bool {
    let Some(bus) = p.bus() else {
        return false;
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        if let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            if let gst::MessageView::Error(_) | gst::MessageView::Eos(_) = m.view() {
                return false;
            }
        }
        let raw = read_stats(el, sender);
        let mut c = lock(counters);
        c.session = raw;
        c.connected = raw.peers > 0;
        drop(c);
        // recebendo: o outro lado sumiu sem fechar (cabo, energia) → refaz a escuta
        if !sender {
            if let Some(t) = *lock(last_data) {
                if t.elapsed() > STALE {
                    *lock(last_data) = None;
                    return false;
                }
            }
        }
    }
}

/// Saída SRT: recebe mensagens prontas (múltiplos de 204 bytes) e as envia.
#[derive(Debug)]
pub struct SrtOut {
    current: Arc<Mutex<Option<gst_app::AppSrc>>>,
    counters: Arc<Mutex<Counters>>,
    handle: Option<JoinHandle<()>>,
}

impl SrtOut {
    /// Começa a conectar (caller) ou a escutar (listener) numa linha de execução própria.
    #[must_use]
    pub fn spawn(s: &SrtSettings, passphrase: Option<String>, stop: Arc<AtomicBool>) -> Self {
        init();
        let current: Arc<Mutex<Option<gst_app::AppSrc>>> = Arc::default();
        let counters: Arc<Mutex<Counters>> = Arc::default();
        let (cur, cnt, s) = (Arc::clone(&current), Arc::clone(&counters), s.clone());
        let handle = std::thread::spawn(move || {
            let mut failures = 0u32;
            let none: Mutex<Option<Instant>> = Mutex::new(None);
            while !stop.load(Ordering::SeqCst) {
                let built = (|| -> Result<_, gst::glib::BoolError> {
                    let p = gst::Pipeline::with_name("remux-srt");
                    let src = gst_app::AppSrc::builder()
                        .caps(&bytes_caps())
                        .is_live(true)
                        .format(gst::Format::Bytes)
                        .max_bytes(4 * 1024 * 1024)
                        .block(false)
                        .leaky_type(gst_app::AppLeakyType::Downstream)
                        .build();
                    let sink = gst::ElementFactory::make("srtsink").build()?;
                    configure(&sink, &s, passphrase.as_deref(), true);
                    p.add_many([src.upcast_ref(), &sink])?;
                    src.link(&sink)?;
                    Ok((p, src, sink))
                })();
                let Ok((p, src, sink)) = built else {
                    eprintln!("morfeu-worker: falha ao montar a saída SRT (srtsink)");
                    return;
                };
                let t = Instant::now();
                let quit = if p.set_state(gst::State::Playing).is_err() {
                    false
                } else {
                    *lock(&cur) = Some(src);
                    watch(&p, &sink, &stop, &cnt, true, &none)
                };
                *lock(&cur) = None;
                let _ = p.set_state(gst::State::Null);
                lock(&cnt).end_session();
                if quit {
                    break;
                }
                // sessão que durou: recomeça a espera do início
                failures = if t.elapsed() > Duration::from_secs(30) {
                    1
                } else {
                    failures + 1
                };
                if !nap(&stop, Duration::from_millis(backoff_ms(failures))) {
                    break;
                }
            }
        });
        Self {
            current,
            counters,
            handle: Some(handle),
        }
    }

    /// Envia uma mensagem; `false` = sem conexão agora (descartada).
    #[must_use]
    pub fn send(&self, msg: &[u8]) -> bool {
        lock(&self.current).as_ref().is_some_and(|src| {
            src.push_buffer(gst::Buffer::from_slice(msg.to_vec()))
                .is_ok()
        })
    }

    /// Relatório (a perda é a do intervalo desde a chamada anterior).
    #[must_use]
    pub fn stats(&self) -> SrtLinkStats {
        lock(&self.counters).report()
    }
}

impl Drop for SrtOut {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Entrada SRT: entrega cada mensagem recebida num canal.
#[derive(Debug)]
pub struct SrtIn {
    counters: Arc<Mutex<Counters>>,
    handle: Option<JoinHandle<()>>,
}

impl SrtIn {
    /// Começa a escutar (listener) ou a chamar (caller); as mensagens chegam em `rx`.
    #[must_use]
    pub fn spawn(
        s: &SrtSettings,
        passphrase: Option<String>,
        stop: Arc<AtomicBool>,
    ) -> (Self, Receiver<Vec<u8>>) {
        init();
        let (tx, rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) =
            std::sync::mpsc::sync_channel(8192);
        let counters: Arc<Mutex<Counters>> = Arc::default();
        let (cnt, s) = (Arc::clone(&counters), s.clone());
        let handle = std::thread::spawn(move || {
            let mut failures = 0u32;
            let last_data: Arc<Mutex<Option<Instant>>> = Arc::default();
            while !stop.load(Ordering::SeqCst) {
                let tx = tx.clone();
                let ld = Arc::clone(&last_data);
                let built = (|| -> Result<_, gst::glib::BoolError> {
                    let p = gst::Pipeline::with_name("edge-srt");
                    let src = gst::ElementFactory::make("srtsrc").build()?;
                    configure(&src, &s, passphrase.as_deref(), false);
                    let sink = gst_app::AppSink::builder()
                        .sync(false)
                        .max_buffers(4096)
                        .drop(false)
                        .callbacks(
                            gst_app::AppSinkCallbacks::builder()
                                .new_sample(move |sink| {
                                    let sample =
                                        sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                                    if let Some(b) = sample.buffer() {
                                        if let Ok(m) = b.map_readable() {
                                            *lock(&ld) = Some(Instant::now());
                                            let _ = tx.try_send(m.as_slice().to_vec());
                                        }
                                    }
                                    Ok(gst::FlowSuccess::Ok)
                                })
                                .build(),
                        )
                        .build();
                    p.add_many([&src, sink.upcast_ref()])?;
                    src.link(&sink)?;
                    Ok((p, src))
                })();
                let Ok((p, src)) = built else {
                    eprintln!("morfeu-worker: falha ao montar a entrada SRT (srtsrc)");
                    return;
                };
                let t = Instant::now();
                let quit = p.set_state(gst::State::Playing).is_ok()
                    && watch(&p, &src, &stop, &cnt, false, &last_data);
                let _ = p.set_state(gst::State::Null);
                *lock(&last_data) = None;
                lock(&cnt).end_session();
                if quit {
                    break;
                }
                failures = if t.elapsed() > Duration::from_secs(30) {
                    1
                } else {
                    failures + 1
                };
                // escuta: volta logo (quem chama é o outro lado); chamada: espera crescente
                let wait = if s.mode == morfeu_proto::io::SrtMode::Listener {
                    200
                } else {
                    backoff_ms(failures)
                };
                if !nap(&stop, Duration::from_millis(wait)) {
                    break;
                }
            }
        });
        (
            Self {
                counters,
                handle: Some(handle),
            },
            rx,
        )
    }

    /// Relatório (a perda é a do intervalo desde a chamada anterior).
    #[must_use]
    pub fn stats(&self) -> SrtLinkStats {
        lock(&self.counters).report()
    }
}

impl Drop for SrtIn {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contadores_somam_as_sessoes_e_a_perda_e_do_intervalo() {
        let mut c = Counters {
            connected: true,
            session: Raw {
                peers: 1,
                packets: 1000,
                lost: 10,
                retransmitted: 10,
                ..Raw::default()
            },
            ..Counters::default()
        };
        let r = c.report();
        assert_eq!((r.packets, r.lost, r.retransmitted), (1000, 10, 10));
        assert!((r.loss_pct - 0.99).abs() < 0.01, "{}", r.loss_pct);
        c.end_session();
        assert_eq!(c.reconnects, 1);
        c.session = Raw {
            peers: 1,
            packets: 500,
            ..Raw::default()
        };
        let r = c.report();
        assert_eq!((r.packets, r.lost), (1500, 10));
        assert!(r.loss_pct.abs() < f64::EPSILON);
    }
}
