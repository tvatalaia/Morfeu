//! SRT no worker (marco M6): montagem do `srtsink`/`srtsrc`, estatísticas por segundo,
//! reconexão com espera crescente e alarmes de conexão.
//!
//! Achados da sonda (registrados no `POC_REPORT.md`):
//! - A9: o `authentication` do GStreamer 1.24 anuncia padrão `true`, mas só vale se for
//!   definido explicitamente; sem isso o sinal `caller-connecting` nunca é emitido e o
//!   Stream ID não é conferido.
//! - A10: com `auto-reconnect`, o `srtsink` fica preso dentro do envio tentando
//!   reconectar a cada 10 ms, sem devolver o pacote. Por isso cada saída SRT roda num
//!   **pipeline próprio** (`appsrc → srtsink`, sem `auto-reconnect`), alimentado pelo
//!   pipeline do canal por um `appsink`. Quando a conexão cai, só esse pipeline é
//!   desmontado e remontado, com espera de 1, 2, 4… 30 s; o canal nem percebe.
//! - A11: a biblioteca não informa o motivo da recusa (passphrase errada). O erro chega
//!   em ~10 ms quando o destino responde e recusa, e em ~3 s quando não há ninguém.
//!   Recusas rápidas seguidas viram `SRT_FALHA_AUTENTICACAO`.

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gio::prelude::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use serde_json::json;

use morfeu_core::srt::{
    admit, backoff_ms, AlarmChange, FlapDetector, LossMonitor, Refusal, BACKOFF_MAX_MS,
};
use morfeu_proto::io::{SrtMode, SrtSettings};
use morfeu_proto::ipc::{OutputState, SrtStats};

use crate::shared::{lock, Shared};

/// Uma tentativa que falha antes disso foi recusada pelo outro lado (A11).
const FAST_REFUSAL: Duration = Duration::from_millis(1500);
/// Conexão que fica de pé por este tempo zera a espera entre tentativas. Antes zerava a
/// cada conexão: um enlace que caía poucos segundos depois de conectar era religado na
/// hora, dezenas de vezes por minuto (visto no PGM em 29/12/2026).
const STABLE_FOR: Duration = Duration::from_secs(30);
/// Janela do contador de quedas mostrado no painel.
const DROPS_WINDOW: Duration = Duration::from_secs(3600);
/// Caller da entrada sem mandar dados por este tempo é considerado caído.
const STALE_CALLER: Duration = Duration::from_secs(1);
/// Intervalo mínimo entre dois registros da mesma recusa no log de eventos.
const REFUSAL_LOG_EVERY: Duration = Duration::from_secs(10);
/// Recusas rápidas seguidas para abrir `SRT_FALHA_AUTENTICACAO`.
const REFUSALS_FOR_AUTH_ALARM: u32 = 3;

/// Endereço para URI (IPv6 entre colchetes).
fn host(addr: &str) -> String {
    let a = addr.trim();
    if a.contains(':') && !a.starts_with('[') {
        format!("[{a}]")
    } else {
        a.to_string()
    }
}

/// URI `srt://` com modo e overhead de retransmissão.
#[must_use]
pub fn uri(s: &SrtSettings) -> String {
    let mode = match s.mode {
        SrtMode::Listener => "listener",
        SrtMode::Caller => "caller",
        SrtMode::Rendezvous => "rendezvous",
    };
    let h = match s.mode {
        SrtMode::Listener if s.address.trim().is_empty() => String::new(),
        _ => host(&s.address),
    };
    // maxbw=0: limite relativo à taxa de entrada, com o overhead configurado
    let mut u = format!(
        "srt://{h}:{}?mode={mode}&maxbw=0&oheadbw={}",
        s.port, s.max_overhead_pct
    );
    if s.mode == SrtMode::Rendezvous {
        u = format!("{u}&localport={}", s.port);
    }
    u
}

/// Aplica os parâmetros a um `srtsink` ou `srtsrc`.
pub fn configure(el: &gst::Element, s: &SrtSettings, passphrase: Option<&str>, sink: bool) {
    el.set_property("uri", uri(s));
    el.set_property("latency", i32::try_from(s.latency_ms).unwrap_or(120));
    // A9: precisa ser explícito
    el.set_property("authentication", true);
    if let Some(p) = passphrase.filter(|p| !p.is_empty()) {
        el.set_property("passphrase", p);
        el.set_property_from_str("pbkeylen", &s.key_length.to_string());
    }
    if s.mode != SrtMode::Listener {
        if let Some(id) = s.stream_id.as_deref().filter(|x| !x.is_empty()) {
            el.set_property("streamid", id);
        }
    }
    if sink {
        el.set_property("wait-for-connection", false);
        // A10: a reconexão é nossa (pipeline remontado com espera)
        el.set_property("auto-reconnect", false);
        el.set_property("sync", false);
    }
}

/// Contadores brutos lidos do `stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Raw {
    /// Conexões ativas.
    pub peers: usize,
    /// Pacotes (enviados ou recebidos).
    pub packets: u64,
    /// Perdidos.
    pub lost: u64,
    /// Retransmitidos.
    pub retransmitted: u64,
    /// Descartados.
    pub dropped: u64,
    /// RTT em ms.
    pub rtt_ms: f64,
    /// Banda estimada em Mbit/s.
    pub bandwidth_mbps: f64,
    /// Taxa em Mbit/s.
    pub rate_mbps: f64,
}

fn num(s: &gst::StructureRef, k: &str) -> Option<f64> {
    let v = s.value(k).ok()?;
    #[allow(clippy::cast_precision_loss)]
    v.get::<i64>()
        .map(|x| x as f64)
        .or_else(|_| v.get::<i32>().map(f64::from))
        .or_else(|_| v.get::<u64>().map(|x| x as f64))
        .or_else(|_| v.get::<f64>())
        .ok()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn count(s: &gst::StructureRef, k: &str) -> u64 {
    num(s, k).map_or(0, |x| x.max(0.0) as u64)
}

/// Uma conexão (estrutura plana) do `stats`.
fn one(s: &gst::StructureRef, sender: bool) -> Option<Raw> {
    let (pk, lo, re, dr, rate) = if sender {
        (
            "packets-sent",
            "packets-sent-lost",
            "packets-retransmitted",
            "packets-sent-dropped",
            "send-rate-mbps",
        )
    } else {
        (
            "packets-received",
            "packets-received-lost",
            "packets-received-retransmitted",
            "packets-received-dropped",
            "receive-rate-mbps",
        )
    };
    // sem conexão, o `stats` só traz o total de bytes
    s.has_field(pk).then(|| Raw {
        peers: 1,
        packets: count(s, pk),
        lost: count(s, lo),
        retransmitted: count(s, re),
        dropped: count(s, dr),
        rtt_ms: num(s, "rtt-ms").unwrap_or(0.0),
        bandwidth_mbps: num(s, "bandwidth-mbps").unwrap_or(0.0),
        rate_mbps: num(s, rate).unwrap_or(0.0),
    })
}

/// Soma as conexões de um listener.
fn sum(it: impl Iterator<Item = Raw>) -> Raw {
    let mut acc = Raw::default();
    for r in it {
        acc.peers += 1;
        acc.packets += r.packets;
        acc.lost += r.lost;
        acc.retransmitted += r.retransmitted;
        acc.dropped += r.dropped;
        acc.rtt_ms = acc.rtt_ms.max(r.rtt_ms);
        acc.bandwidth_mbps += r.bandwidth_mbps;
        acc.rate_mbps += r.rate_mbps;
    }
    acc
}

/// Lê o `stats` (caller: estrutura plana; listener: lista `callers`).
#[must_use]
pub fn parse_stats(s: &gst::StructureRef, sender: bool) -> Raw {
    if let Ok(arr) = s.get::<gst::glib::ValueArray>("callers") {
        return sum(arr
            .iter()
            .filter_map(|v| v.get::<gst::Structure>().ok())
            .filter_map(|c| one(&c, sender)));
    }
    one(s, sender).unwrap_or_default()
}

/// Estado mutável de uma conexão SRT.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // flags independentes de conexão e de alarmes
struct State {
    connected: bool,
    ever: bool,
    failures: u32,
    refusals: u32,
    auth_alarm: bool,
    down_alarm: bool,
    prev: Raw,
    loss: LossMonitor,
    flaps: FlapDetector,
    peer: Option<String>,
    peers: usize,
    last_refusal: Option<(String, Instant)>,
    last_bytes: u64,
    data_at: Instant,
    /// Desde quando a conexão atual está de pé.
    connected_at: Option<Instant>,
    /// Quedas na última hora.
    drop_times: std::collections::VecDeque<Instant>,
}

/// Zera a espera entre tentativas depois de [`STABLE_FOR`] conectado e descarta as quedas
/// com mais de 1 hora; devolve as quedas da última hora.
fn housekeeping(st: &mut State, now: Instant) -> u32 {
    if st
        .connected_at
        .is_some_and(|t| now.duration_since(t) >= STABLE_FOR)
    {
        st.failures = 0;
    }
    while st
        .drop_times
        .front()
        .is_some_and(|&t| now.duration_since(t) >= DROPS_WINDOW)
    {
        st.drop_times.pop_front();
    }
    u32::try_from(st.drop_times.len()).unwrap_or(u32::MAX)
}

/// Uma ponta SRT do canal (entrada ou saída).
#[derive(Debug)]
pub struct Link {
    /// Id da saída, ou `None` para a entrada.
    pub output_id: Option<String>,
    /// `srtsink` ou `srtsrc` em uso (troca a cada remontagem).
    element: Mutex<Option<gst::Element>>,
    /// Modo.
    pub mode: SrtMode,
    /// Envia (saída) ou recebe (entrada).
    pub sender: bool,
    t0: Instant,
    st: Mutex<State>,
    /// Entrada listener: a escuta deve ser reaberta (caller antigo preso, sem dados).
    pub restart: AtomicBool,
}

impl Link {
    /// Nova ponta.
    #[must_use]
    pub fn new(output_id: Option<String>, mode: SrtMode, sender: bool) -> Arc<Self> {
        let now = Instant::now();
        Arc::new(Self {
            output_id,
            element: Mutex::new(None),
            mode,
            sender,
            t0: now,
            restart: AtomicBool::new(false),
            st: Mutex::new(State {
                connected: false,
                ever: false,
                failures: 0,
                refusals: 0,
                auth_alarm: false,
                down_alarm: false,
                prev: Raw::default(),
                loss: LossMonitor::default(),
                flaps: FlapDetector::default(),
                peer: None,
                peers: 0,
                last_refusal: None,
                last_bytes: 0,
                data_at: now,
                connected_at: None,
                drop_times: std::collections::VecDeque::new(),
            }),
        })
    }

    fn ms(&self, now: Instant) -> u64 {
        u64::try_from(now.duration_since(self.t0).as_millis()).unwrap_or(u64::MAX)
    }

    fn label(&self) -> String {
        self.output_id
            .as_ref()
            .map_or_else(|| "entrada SRT".to_string(), |id| format!("saída {id}"))
    }

    fn alarm(&self, sh: &Shared, code: &str, change: AlarmChange, message: &str) {
        sh.alarm(code, self.output_id.as_deref(), change, message);
    }

    /// Elemento SRT em uso. As conexões pertencem ao elemento: um novo começa vazio
    /// (o `srtsrc` que encerrou nem sempre avisa a saída do caller).
    pub fn set_element(&self, el: Option<gst::Element>) {
        *lock(&self.element) = el;
        lock(&self.st).peers = 0;
        self.restart.store(false, Ordering::SeqCst);
    }

    /// Este é o elemento da ponta? (avisos do barramento)
    #[must_use]
    pub fn owns(&self, obj: &gst::Object) -> bool {
        lock(&self.element)
            .as_ref()
            .is_some_and(|e| e.upcast_ref::<gst::Object>() == obj)
    }

    /// A sessão (pipeline próprio da saída) terminou em erro depois de `lived`.
    /// Fecha a conexão, abre os alarmes e devolve quanto esperar antes da próxima.
    pub fn session_ended(&self, sh: &Shared, lived: Duration, now: Instant) -> Duration {
        self.disconnected(sh, now);
        let (wait, raise) = {
            let mut st = lock(&self.st);
            st.failures = st.failures.saturating_add(1);
            if lived < FAST_REFUSAL {
                st.refusals += 1;
            } else {
                st.refusals = 0;
            }
            let raise = st.refusals >= REFUSALS_FOR_AUTH_ALARM && !st.auth_alarm;
            if raise {
                st.auth_alarm = true;
            }
            // com falha de autenticação, não adianta insistir: 30 s (User Flow 6)
            let wait = if st.auth_alarm {
                BACKOFF_MAX_MS
            } else {
                backoff_ms(st.failures)
            };
            (Duration::from_millis(wait), raise)
        };
        if raise {
            self.alarm(
                sh,
                "SRT_FALHA_AUTENTICACAO",
                AlarmChange::Raised(f64::from(REFUSALS_FOR_AUTH_ALARM)),
                &format!(
                    "{}: o destino recusa a conexão; confira a passphrase e o Stream ID dos dois lados",
                    self.label()
                ),
            );
        }
        wait
    }

    /// Listener: conexão recusada (lista de origens, Stream ID ou já ocupado).
    pub fn refused(&self, sh: &Shared, ip: Option<IpAddr>, reason: &str, stream_id: Option<&str>) {
        let ip_s = ip.map(|i| i.to_string());
        // um caller insistindo gera dezenas de tentativas por segundo: 1 registro a cada 10 s
        let key = format!("{ip_s:?}|{reason}|{stream_id:?}");
        {
            let mut st = lock(&self.st);
            let now = Instant::now();
            if st
                .last_refusal
                .as_ref()
                .is_some_and(|(k, t)| *k == key && now.duration_since(*t) < REFUSAL_LOG_EVERY)
            {
                return;
            }
            st.last_refusal = Some((key, now));
        }
        sh.channel_event(
            "srt_peer_rejected",
            json!({"output_id": self.output_id, "ip": ip_s, "stream_id": stream_id, "reason": reason}),
        );
        // ocupado não é falha de autenticação
        let auth = !reason.starts_with("já");
        let raise = auth && {
            let mut st = lock(&self.st);
            !std::mem::replace(&mut st.auth_alarm, true)
        };
        if raise {
            self.alarm(
                sh,
                "SRT_FALHA_AUTENTICACAO",
                AlarmChange::Raised(1.0),
                &format!(
                    "{}: conexão de {} recusada ({reason})",
                    self.label(),
                    ip_s.as_deref().unwrap_or("origem desconhecida")
                ),
            );
        }
    }

    /// Listener: guarda o IP de quem conectou (aparece no painel e no log).
    pub fn peer_added(&self, sh: &Shared, ip: Option<IpAddr>) {
        let ip_s = ip.map(|i| i.to_string());
        {
            let mut st = lock(&self.st);
            st.peer.clone_from(&ip_s);
            st.peers += 1;
        }
        sh.channel_event(
            "srt_peer_connected",
            json!({"output_id": self.output_id, "ip": ip_s}),
        );
    }

    /// A sessão de recepção terminou: se havia conexão, registra a queda.
    pub fn closed(&self, sh: &Shared) {
        self.disconnected(sh, Instant::now());
    }

    /// A conexão caiu: eventos e alarmes (uma vez por queda).
    fn disconnected(&self, sh: &Shared, now: Instant) {
        let now_ms = self.ms(now);
        let mut changes: Vec<(&str, AlarmChange, String)> = Vec::new();
        let peer = {
            let mut st = lock(&self.st);
            if !st.connected {
                return;
            }
            st.connected = false;
            st.connected_at = None;
            st.drop_times.push_back(now);
            if let Some(c) = st.loss.reset() {
                changes.push(("SRT_PERDA_ALTA", c, String::new()));
            }
            if let Some(c) = st.flaps.dropped(now_ms) {
                changes.push((
                    "ENTRADA_INSTAVEL",
                    c,
                    format!("{}: mais de 5 quedas em 1 minuto", self.label()),
                ));
            }
            // listener sem cliente é espera normal; caller que perde o destino é falha
            if !self.mode_is_listener() && self.sender {
                st.down_alarm = true;
                changes.push((
                    "SRT_DESCONECTADO",
                    AlarmChange::Raised(0.0),
                    format!("{}: conexão com o destino caiu; reconectando", self.label()),
                ));
            }
            st.peer.take()
        };
        sh.channel_event(
            "srt_disconnected",
            json!({"output_id": self.output_id, "ip": peer}),
        );
        for (code, c, msg) in changes {
            self.alarm(sh, code, c, &msg);
        }
    }

    /// Listener: um caller saiu.
    pub fn peer_removed(&self) {
        let mut st = lock(&self.st);
        st.peers = st.peers.saturating_sub(1);
    }

    fn busy(&self) -> bool {
        lock(&self.st).peers > 0
    }

    /// Entrada: quanto tempo sem chegar dado (medido pelo contador de bytes do canal).
    fn silent_for(&self, sh: &Shared, now: Instant) -> Duration {
        let bytes = sh.input_bytes.load(Ordering::Relaxed);
        let mut st = lock(&self.st);
        if bytes != st.last_bytes {
            st.last_bytes = bytes;
            st.data_at = now;
        }
        now.duration_since(st.data_at)
    }

    /// Leitura de 1 segundo: estado, estatísticas e alarmes.
    pub fn poll(&self, sh: &Shared, now: Instant) -> (OutputState, SrtStats, Option<String>) {
        let el = lock(&self.element).clone();
        let s: Option<gst::Structure> = el.and_then(|e| e.property("stats"));
        let raw = s
            .as_ref()
            .map(|s| parse_stats(s, self.sender))
            .unwrap_or_default();
        let now_ms = self.ms(now);
        let connected = raw.peers > 0;
        let mut changes: Vec<(&str, AlarmChange, String)> = Vec::new();
        let mut events: Vec<(&str, serde_json::Value)> = Vec::new();
        let mut st = lock(&self.st);

        if connected && !st.connected {
            st.connected = true;
            st.ever = true;
            st.connected_at = Some(now);
            // a espera só zera depois de STABLE_FOR conectado (ver abaixo)
            st.refusals = 0;
            if !self.mode_is_listener() {
                events.push(("srt_connected", json!({"output_id": self.output_id})));
            }
            if std::mem::take(&mut st.auth_alarm) {
                changes.push((
                    "SRT_FALHA_AUTENTICACAO",
                    AlarmChange::Cleared,
                    String::new(),
                ));
            }
            if std::mem::take(&mut st.down_alarm) {
                changes.push(("SRT_DESCONECTADO", AlarmChange::Cleared, String::new()));
            }
        } else if !connected && st.connected {
            drop(st);
            self.disconnected(sh, now);
            st = lock(&self.st);
        }
        if let Some(c) = st.flaps.tick(now_ms) {
            changes.push(("ENTRADA_INSTAVEL", c, String::new()));
        }
        let drops_1h = housekeeping(&mut st, now);

        let mut stats = SrtStats::default();
        if connected {
            if let Some(c) = st.loss.sample(now_ms, raw.packets, raw.lost) {
                let msg = match c {
                    AlarmChange::Raised(p) => {
                        format!("{}: perda de {p:.1}% nos últimos 10 s", self.label())
                    }
                    AlarmChange::Cleared => String::new(),
                };
                changes.push(("SRT_PERDA_ALTA", c, msg));
            }
            let dp = raw.packets.saturating_sub(st.prev.packets);
            let dl = raw.lost.saturating_sub(st.prev.lost);
            #[allow(clippy::cast_precision_loss)]
            let loss_pct = if dp + dl == 0 {
                0.0
            } else {
                dl as f64 * 100.0 / (dp + dl) as f64
            };
            stats = SrtStats {
                rtt_ms: raw.rtt_ms,
                bandwidth_kbps: raw.bandwidth_mbps * 1000.0,
                loss_pct,
                retransmitted: raw.retransmitted,
                dropped: raw.dropped,
                drops_1h,
            };
            st.prev = raw;
        } else {
            st.prev = Raw::default();
            stats.drops_1h = drops_1h;
        }

        let out_state = if connected {
            OutputState::Connected
        } else if self.mode_is_listener() {
            OutputState::Idle
        } else if st.ever {
            OutputState::Reconnecting
        } else {
            OutputState::Connecting
        };
        let peer = st.peer.clone();
        drop(st);

        for (kind, data) in events {
            sh.channel_event(kind, data);
        }
        for (code, c, msg) in changes {
            self.alarm(sh, code, c, &msg);
        }
        (out_state, stats, peer)
    }

    fn mode_is_listener(&self) -> bool {
        self.mode == SrtMode::Listener
    }
}

fn ip_of(v: &gst::glib::Value) -> Option<IpAddr> {
    let a = v.get::<gio::SocketAddress>().ok()?;
    let inet = a.downcast::<gio::InetSocketAddress>().ok()?;
    inet.address().to_string().parse().ok()
}

/// Liga os sinais do listener: lista de origens, Stream ID e registro do IP.
pub fn watch_listener(link: &Arc<Link>, el: &gst::Element, s: &SrtSettings, sh: &Arc<Shared>) {
    let (l, cfg, shc) = (Arc::clone(link), s.clone(), Arc::clone(sh));
    el.connect("caller-connecting", false, move |v| {
        let ip = v.get(1).and_then(ip_of);
        let sid = v
            .get(2)
            .and_then(|x| x.get::<Option<String>>().ok().flatten());
        let verdict = match admit(&cfg, ip, sid.as_deref()) {
            Err(Refusal::Source) => Err("origem fora da lista de IPs permitidos"),
            Err(Refusal::StreamId) => Err("Stream ID diferente do configurado"),
            // US-3.1: segundo caller recusado, a menos que configurado
            Ok(()) if !cfg.allow_multiple_callers && l.busy() => {
                // entrada: se o caller anterior caiu sem avisar (kit sem rede), a escuta
                // é reaberta e o novo entra na próxima tentativa, sem esperar o timeout
                if !l.sender && l.silent_for(&shc, std::time::Instant::now()) > STALE_CALLER {
                    l.restart.store(true, Ordering::SeqCst);
                    Err("já existe um caller conectado, mas sem dados; reabrindo a escuta")
                } else {
                    Err("já existe um caller conectado")
                }
            }
            Ok(()) => Ok(()),
        };
        let ok = match verdict {
            Ok(()) => true,
            Err(reason) => {
                l.refused(&shc, ip, reason, sid.as_deref());
                false
            }
        };
        Some(ok.to_value())
    });
    let (l, shc) = (Arc::clone(link), Arc::clone(sh));
    el.connect("caller-added", false, move |v| {
        l.peer_added(&shc, v.get(2).and_then(ip_of));
        None
    });
    let l = Arc::clone(link);
    el.connect("caller-removed", false, move |_| {
        l.peer_removed();
        None
    });
}

/// Caps do TS entregue ao pipeline da saída.
fn ts_caps() -> gst::Caps {
    gst::Caps::builder("video/mpegts")
        .field("systemstream", true)
        .field("packetsize", 188i32)
        .build()
}

/// Saída SRT isolada (A10): o `appsink` do canal entrega o TS a quem estiver
/// conectado; uma thread monta, vigia e remonta o pipeline `appsrc → srtsink`.
#[derive(Debug)]
pub struct Sender {
    current: Mutex<Option<gst_app::AppSrc>>,
}

impl Sender {
    /// Entrega um pacote ao pipeline da saída; `false` = sem conexão (descartado).
    pub fn push(&self, buf: gst::Buffer) -> bool {
        lock(&self.current)
            .as_ref()
            .is_some_and(|src| src.push_buffer(buf).is_ok())
    }
}

enum Outcome {
    Shutdown,
    Failed,
}

/// Monta a sessão: `appsrc → srtsink`.
fn session(
    s: &SrtSettings,
    passphrase: Option<&str>,
    name: &str,
) -> Result<(gst::Pipeline, gst_app::AppSrc, gst::Element), gst::glib::BoolError> {
    let p = gst::Pipeline::with_name(&format!("saida-{name}"));
    let src = gst_app::AppSrc::builder()
        .name("src")
        .caps(&ts_caps())
        .is_live(true)
        .format(gst::Format::Time)
        .max_bytes(2 * 1024 * 1024)
        .block(false)
        .leaky_type(gst_app::AppLeakyType::Downstream)
        .build();
    let sink = gst::ElementFactory::make("srtsink").name("srt").build()?;
    configure(&sink, s, passphrase, true);
    p.add_many([src.upcast_ref(), &sink])?;
    src.link(&sink)?;
    Ok((p, src, sink))
}

/// Dorme até `d` ou até o encerramento; `false` = encerrando.
fn nap(done: &dyn Fn() -> bool, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if done() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50).min(end - Instant::now()));
    }
    !done()
}

/// Inicia a saída SRT: devolve quem recebe o TS e a thread de controle.
#[must_use]
pub fn spawn_sender(
    link: &Arc<Link>,
    s: &SrtSettings,
    passphrase: Option<String>,
    sh: &Arc<Shared>,
    stop: Arc<AtomicBool>,
) -> (Arc<Sender>, JoinHandle<()>) {
    let sender = Arc::new(Sender {
        current: Mutex::new(None),
    });
    let (snd, l, s, sh) = (
        Arc::clone(&sender),
        Arc::clone(link),
        s.clone(),
        Arc::clone(sh),
    );
    let name = l
        .output_id
        .clone()
        .unwrap_or_default()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    let h = std::thread::spawn(move || {
        let done = || sh.shutdown.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst);
        while !done() {
            let Ok((p, src, sink)) = session(&s, passphrase.as_deref(), &name) else {
                eprintln!("morfeu-worker: falha ao montar a saída SRT {name}");
                return;
            };
            if l.mode == SrtMode::Listener {
                watch_listener(&l, &sink, &s, &sh);
            }
            l.set_element(Some(sink));
            let t = Instant::now();
            let outcome = if p.set_state(gst::State::Playing).is_err() {
                Outcome::Failed
            } else {
                *lock(&snd.current) = Some(src);
                watch(&p, &done)
            };
            *lock(&snd.current) = None;
            let _ = p.set_state(gst::State::Null);
            l.set_element(None);
            match outcome {
                Outcome::Shutdown => break,
                Outcome::Failed => {
                    let wait = l.session_ended(&sh, t.elapsed(), Instant::now());
                    if !nap(&done, wait) {
                        break;
                    }
                }
            }
        }
    });
    (sender, h)
}

/// Vigia o barramento da sessão até um erro ou o encerramento.
fn watch(p: &gst::Pipeline, done: &dyn Fn() -> bool) -> Outcome {
    let Some(bus) = p.bus() else {
        return Outcome::Failed;
    };
    loop {
        if done() {
            return Outcome::Shutdown;
        }
        if let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            if let gst::MessageView::Error(_) | gst::MessageView::Eos(_) = m.view() {
                return Outcome::Failed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_proto::secret::SecretField;

    fn s(mode: SrtMode, address: &str) -> SrtSettings {
        SrtSettings {
            mode,
            address: address.into(),
            port: 9001,
            latency_ms: 200,
            stream_id: None,
            passphrase: SecretField::default(),
            key_length: 32,
            allowed_sources: vec![],
            max_overhead_pct: 25,
            allow_multiple_callers: false,
        }
    }

    #[test]
    fn conexao_que_cai_logo_nao_zera_a_espera() {
        let sh = Shared::new(true, 1);
        let l = Link::new(None, SrtMode::Caller, false);
        let t0 = Instant::now();
        // três tentativas sem sucesso: 1, 2, 4 s
        for want in [1, 2, 4] {
            let w = l.session_ended(&sh, Duration::from_secs(3), t0);
            assert_eq!(w, Duration::from_secs(want));
        }
        // conecta e cai 5 s depois: a espera continua crescendo (antes voltava a 1 s)
        {
            let mut st = lock(&l.st);
            st.connected = true;
            st.connected_at = Some(t0);
            assert_eq!(housekeeping(&mut st, t0 + Duration::from_secs(5)), 0);
        }
        let w = l.session_ended(&sh, Duration::from_secs(5), t0 + Duration::from_secs(5));
        assert_eq!(w, Duration::from_secs(8));
        // conexão de pé por 30 s zera; a queda seguinte espera 1 s
        {
            let mut st = lock(&l.st);
            st.connected = true;
            st.connected_at = Some(t0 + Duration::from_secs(10));
            assert_eq!(housekeeping(&mut st, t0 + Duration::from_secs(41)), 1);
        }
        let w = l.session_ended(&sh, Duration::from_secs(40), t0 + Duration::from_secs(41));
        assert_eq!(w, Duration::from_secs(1));
        // as quedas contam por 1 hora
        let mut st = lock(&l.st);
        assert_eq!(housekeeping(&mut st, t0 + Duration::from_secs(60)), 2);
        assert_eq!(housekeeping(&mut st, t0 + Duration::from_secs(3700)), 0);
    }

    #[test]
    fn uris() {
        assert_eq!(
            uri(&s(SrtMode::Listener, "")),
            "srt://:9001?mode=listener&maxbw=0&oheadbw=25"
        );
        assert_eq!(
            uri(&s(SrtMode::Caller, "200.1.2.3")),
            "srt://200.1.2.3:9001?mode=caller&maxbw=0&oheadbw=25"
        );
        assert_eq!(
            uri(&s(SrtMode::Rendezvous, "2001:db8::1")),
            "srt://[2001:db8::1]:9001?mode=rendezvous&maxbw=0&oheadbw=25&localport=9001"
        );
    }

    #[test]
    fn estatisticas_de_caller_e_de_listener() {
        gst::init().unwrap();
        let flat = gst::Structure::builder("application/x-srt-statistics")
            .field("packets-sent", 1000i64)
            .field("packets-sent-lost", 7i32)
            .field("packets-retransmitted", 9i32)
            .field("packets-sent-dropped", 1i32)
            .field("rtt-ms", 12.5f64)
            .field("bandwidth-mbps", 50.0f64)
            .field("send-rate-mbps", 2.0f64)
            .build();
        let r = parse_stats(&flat, true);
        assert_eq!(
            (r.peers, r.packets, r.lost, r.retransmitted, r.dropped),
            (1, 1000, 7, 9, 1)
        );
        assert!((r.rtt_ms - 12.5).abs() < 1e-9);

        let gone = gst::Structure::builder("application/x-srt-statistics")
            .field("bytes-sent-total", 1u64)
            .build();
        assert_eq!(parse_stats(&gone, true).peers, 0);

        let caller = gst::Structure::builder("application/x-srt-statistics")
            .field("packets-received", 500i64)
            .field("packets-received-lost", 2i32)
            .field("rtt-ms", 30.0f64)
            .build();
        let one_caller = one(&caller, false).unwrap();
        let r = sum([one_caller, one_caller].into_iter());
        assert_eq!((r.peers, r.packets, r.lost), (2, 1000, 4));
    }

    #[test]
    fn espera_entre_sessoes_e_recusa_rapida() {
        let link = Link::new(Some("o1".into()), SrtMode::Caller, true);
        let sh = Shared::new(true, 0);
        let t = link.t0;
        let slow = Duration::from_secs(3);
        let fast = Duration::from_millis(10);
        // destino ausente: 1, 2, 4… s
        assert_eq!(link.session_ended(&sh, slow, t), Duration::from_secs(1));
        assert_eq!(link.session_ended(&sh, slow, t), Duration::from_secs(2));
        assert_eq!(link.session_ended(&sh, slow, t), Duration::from_secs(4));
        assert!(!lock(&link.st).auth_alarm);
        // recusas rápidas seguidas: alarme e espera de 30 s
        link.session_ended(&sh, fast, t);
        link.session_ended(&sh, fast, t);
        assert!(!lock(&link.st).auth_alarm);
        assert_eq!(link.session_ended(&sh, fast, t), Duration::from_secs(30));
        assert!(lock(&link.st).auth_alarm);
        assert_eq!(lock(&sh.alarms).len(), 1);
    }
}
