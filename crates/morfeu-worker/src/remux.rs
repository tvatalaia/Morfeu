//! Processo do re-mux de BTS (ADR-009): recebe o BTS por UDP (multicast ou unicast, com ou
//! sem RTP) e envia por UDP (com ou sem RTP), 7 pacotes por datagrama.
//!
//! - H1 (sem `layout`): troca só a NIT do novo canal e envia assim que processa (o ritmo é o
//!   da entrada).
//! - H2 (com `layout`): troca a NIT (com modo, guarda e modulação novos) e remonta o BTS na
//!   transmissão nova com o `morfeu_core::isdb_frame::Rebuilder`. Uma linha de execução recebe;
//!   outra envia no relógio próprio (512/63 × 4 Mbit/s), acelerando ou desacelerando até
//!   100 ppm para seguir o relógio da entrada. Sem entrada, a saída continua (quadros com IIP e
//!   nulos), para o transmissor não perder o sincronismo.
//!
//! Um relatório JSON por segundo sai na saída padrão.

// O carimbo do RTP dá a volta de propósito (32 bits); as contagens de bytes por segundo
// ficam muito abaixo de 2^52.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap
)]

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use std::sync::Mutex;

use morfeu_core::bts::{layer, pid, Remux, TxParams, BTS, LAYER_IIP, NULL_PID};
use morfeu_core::isdb_frame::{layer_mbps, layer_name, tmcc_from_iip, Rebuilder, RATE_BPS};
use morfeu_proto::io::UdpSettings;
use morfeu_proto::remux::{LayerUse, RemuxConfig, RemuxStats, TmccInfo};

/// Pacotes por datagrama na saída (1428 bytes).
const PER_DATAGRAM: usize = 7;
/// Tipo do RTP para MPEG-2 TS.
const RTP_MP2T: u8 = 33;

/// Erro ao abrir os sockets.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RemuxError(pub String);

/// IPv4 da interface pelo nome (ex.: `eth1`).
fn interface_ipv4(name: &str) -> Option<Ipv4Addr> {
    nix::ifaddrs::getifaddrs().ok()?.find_map(|a| {
        (a.interface_name == name)
            .then(|| {
                a.address?
                    .as_sockaddr_in()
                    .map(nix::sys::socket::SockaddrIn::ip)
            })
            .flatten()
    })
}

fn open_input(i: &UdpSettings) -> Result<UdpSocket, RemuxError> {
    let group: Ipv4Addr = i
        .address
        .parse()
        .map_err(|_| RemuxError(format!("entrada: endereço IPv4 inválido \"{}\"", i.address)))?;
    let sock = if group.is_multicast() {
        let s = UdpSocket::bind((group, i.port))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, i.port)))
            .map_err(|e| RemuxError(format!("entrada na porta {}: {e}", i.port)))?;
        let iface = match &i.interface {
            Some(n) => interface_ipv4(n)
                .ok_or_else(|| RemuxError(format!("interface {n} sem endereço IPv4")))?,
            None => Ipv4Addr::UNSPECIFIED,
        };
        s.join_multicast_v4(&group, &iface)
            .map_err(|e| RemuxError(format!("entrar no grupo {group}: {e}")))?;
        s
    } else {
        UdpSocket::bind((group, i.port))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, i.port)))
            .map_err(|e| RemuxError(format!("entrada na porta {}: {e}", i.port)))?
    };
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|e| RemuxError(e.to_string()))?;
    Ok(sock)
}

pub(crate) fn open_output(o: &UdpSettings) -> Result<(UdpSocket, SocketAddr), RemuxError> {
    let dest = (o.address.as_str(), o.port)
        .to_socket_addrs()
        .map_err(|e| RemuxError(format!("saída inválida: {e}")))?
        .next()
        .ok_or_else(|| RemuxError("saída sem endereço".into()))?;
    // com interface, o socket sai pelo IP dela (origem dos datagramas)
    let local = o
        .interface
        .as_deref()
        .and_then(interface_ipv4)
        .unwrap_or(Ipv4Addr::UNSPECIFIED);
    let sock =
        UdpSocket::bind((local, 0)).map_err(|e| RemuxError(format!("socket de saída: {e}")))?;
    if dest.ip().is_multicast() {
        let _ = sock.set_multicast_ttl_v4(u32::from(o.ttl.max(1)));
    }
    Ok((sock, dest))
}

/// Tira o cabeçalho RTP (versão 2, com CSRC e extensão), se houver.
#[must_use]
pub fn strip_rtp(d: &[u8]) -> (&[u8], bool) {
    if d.len() >= 12 && d[0] >> 6 == 2 && d[0] != 0x47 {
        let mut off = 12 + 4 * usize::from(d[0] & 0x0F);
        if d[0] & 0x10 != 0 && d.len() >= off + 4 {
            off += 4 + 4 * usize::from(u16::from_be_bytes([d[off + 2], d[off + 3]]));
        }
        if off <= d.len() {
            return (&d[off..], true);
        }
    }
    (d, false)
}

/// Alinha os pacotes de 204 bytes que chegam (podem vir quebrados entre datagramas).
#[derive(Debug, Default)]
pub struct Aligner {
    buf: Vec<u8>,
    /// Já achou o alinhamento: o que vem depois começa num pacote.
    locked: bool,
    /// O último trecho parecia TS de 188 bytes.
    pub ts188: bool,
}

impl Aligner {
    /// Junta e devolve os pacotes completos e alinhados.
    pub fn push(&mut self, d: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(d);
        // procura o início em que 0x47 se repete a cada 204 bytes
        let mut start = (self.locked && self.buf.first() == Some(&0x47)).then_some(0);
        for i in 0..self.buf.len().min(BTS) {
            if start.is_some() {
                break;
            }
            if self.buf[i] == 0x47 && self.buf.len() >= i + 2 * BTS {
                if self.buf[i + BTS] == 0x47 && self.buf[i + 2 * BTS] == 0x47 {
                    start = Some(i);
                    break;
                }
            } else if self.buf[i] == 0x47 && self.buf.len() > i + BTS && self.buf[i + BTS] == 0x47 {
                start = Some(i);
                break;
            }
        }
        let Some(s) = start else {
            self.locked = false;
            self.ts188 = self.buf.len() >= 3 * 188
                && self.buf[0] == 0x47
                && self.buf[188] == 0x47
                && self.buf[376] == 0x47;
            if self.buf.len() > 4 * BTS {
                self.buf.clear();
            }
            return Vec::new();
        };
        self.ts188 = false;
        self.locked = true;
        let mut out = Vec::new();
        let mut i = s;
        while i + BTS <= self.buf.len() && self.buf[i] == 0x47 {
            out.extend_from_slice(&self.buf[i..i + BTS]);
            i += BTS;
        }
        self.buf.drain(..i);
        out
    }
}

/// Por onde o BTS sai.
enum Path {
    /// UDP (com RTP, se pedido).
    Udp {
        sock: UdpSocket,
        dest: SocketAddr,
        rtp: bool,
        seq: u16,
        ssrc: u32,
        t0: Instant,
    },
    /// SRT até a retransmissora (H3).
    Srt(crate::bts_srt::SrtOut),
}

/// Envia o BTS em blocos de `per` pacotes: datagramas UDP (7 por padrão) ou mensagens SRT (6).
pub(crate) struct Sender {
    path: Path,
    per: usize,
    /// Junta pacotes até fechar blocos de `per` (SRT, e o Edge para o transmissor).
    batch: bool,
    /// O que ainda não fechou um bloco inteiro.
    pending: Vec<u8>,
    pending_since: Option<Instant>,
    /// Bytes enviados desde o último relatório.
    pub(crate) bytes: u64,
}

impl std::fmt::Debug for Sender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sender")
            .field("per", &self.per)
            .finish_non_exhaustive()
    }
}

/// Mensagem SRT incompleta não espera mais que isto.
const SRT_FLUSH: Duration = Duration::from_millis(10);

impl Sender {
    /// Saída UDP com `per` pacotes por datagrama.
    pub(crate) fn udp(sock: UdpSocket, dest: SocketAddr, rtp: bool, per: usize) -> Self {
        Self {
            path: Path::Udp {
                sock,
                dest,
                rtp,
                seq: 0,
                ssrc: rand_ssrc(),
                t0: Instant::now(),
            },
            per: per.clamp(1, 7),
            batch: false,
            pending: Vec::new(),
            pending_since: None,
            bytes: 0,
        }
    }

    /// Saída SRT (mensagens de 6 pacotes).
    pub(crate) fn srt(out: crate::bts_srt::SrtOut) -> Self {
        Self {
            path: Path::Srt(out),
            per: crate::bts_srt::PER_MESSAGE,
            batch: true,
            pending: Vec::new(),
            pending_since: None,
            bytes: 0,
        }
    }

    /// Junta pacotes até fechar datagramas inteiros (o Edge, que recebe mensagens de 6).
    #[must_use]
    pub(crate) fn batched(mut self) -> Self {
        self.batch = true;
        self
    }

    /// Relatório do SRT, se a saída for SRT.
    pub(crate) fn srt_stats(&self) -> Option<morfeu_proto::remux::SrtLinkStats> {
        match &self.path {
            Path::Srt(o) => Some(o.stats()),
            Path::Udp { .. } => None,
        }
    }

    fn emit(&mut self, chunk: &[u8]) {
        let ok = match &mut self.path {
            Path::Udp {
                sock,
                dest,
                rtp,
                seq,
                ssrc,
                t0,
            } => if *rtp {
                let ts = (t0.elapsed().as_micros() * 9 / 100) as u32;
                let mut d = Vec::with_capacity(12 + chunk.len());
                d.extend_from_slice(&[0x80, RTP_MP2T]);
                d.extend_from_slice(&seq.to_be_bytes());
                d.extend_from_slice(&ts.to_be_bytes());
                d.extend_from_slice(&ssrc.to_be_bytes());
                d.extend_from_slice(chunk);
                *seq = seq.wrapping_add(1);
                sock.send_to(&d, *dest)
            } else {
                sock.send_to(chunk, *dest)
            }
            .is_ok(),
            Path::Srt(o) => o.send(chunk),
        };
        if ok {
            self.bytes += chunk.len() as u64;
        }
    }

    /// Envia pacotes de 204 bytes.
    pub(crate) fn send(&mut self, packets: &[u8]) {
        let n = self.per * BTS;
        if !self.batch {
            // re-mux por UDP: o que chega sai logo (o último datagrama pode ter menos pacotes)
            for c in packets.chunks(n) {
                self.emit(c);
            }
            return;
        }
        if self.pending.is_empty() {
            self.pending_since = Some(Instant::now());
        }
        self.pending.extend_from_slice(packets);
        while self.pending.len() >= n {
            let c: Vec<u8> = self.pending.drain(..n).collect();
            self.emit(&c);
            self.pending_since = Some(Instant::now());
        }
        self.tick();
    }

    /// Manda o bloco incompleto que já esperou demais (entrada parada ou no fim).
    pub(crate) fn tick(&mut self) {
        if !self.pending.is_empty() && self.pending_since.is_some_and(|t| t.elapsed() >= SRT_FLUSH)
        {
            let c = std::mem::take(&mut self.pending);
            self.emit(&c);
            self.pending_since = None;
        }
    }
}

/// O que a recepção conta (compartilhado com o relatório).
#[derive(Debug, Default)]
struct InputSide {
    bytes: u64,
    got: bool,
    rtp: bool,
    not_bts: bool,
    /// Pacotes de conteúdo (sem nulos) por camada da entrada.
    content: [u64; 3],
    /// Camadas que aparecem na entrada (mesmo só com nulos).
    seen: [bool; 3],
    tmcc: Option<TmccInfo>,
}

/// Lê um datagrama (sem trava nenhuma: a leitura espera até 100 ms).
fn recv_one(input: &UdpSocket, buf: &mut [u8]) -> Result<Option<usize>, RemuxError> {
    match input.recv(buf) {
        Ok(n) => Ok(Some(n)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(RemuxError(format!("entrada: {e}"))),
    }
}

/// Trata um datagrama: tira o RTP, alinha, conta por camada, lê o IIP e troca a NIT.
fn handle(
    datagram: &[u8],
    align: &mut Aligner,
    remux: &mut Remux,
    side: &mut InputSide,
) -> Vec<u8> {
    let (payload, rtp) = strip_rtp(datagram);
    side.rtp = rtp;
    side.got = true;
    let mut packets = align.push(payload);
    side.not_bts = align.ts188;
    side.bytes += packets.len() as u64;
    for p in packets.chunks_exact(BTS) {
        let l = layer(p);
        if (1..=3).contains(&l) {
            side.seen[usize::from(l - 1)] = true;
            if pid(p) != NULL_PID {
                side.content[usize::from(l - 1)] += 1;
            }
        } else if l == LAYER_IIP {
            if let Some(t) = tmcc_from_iip(&p[..188]) {
                side.tmcc = Some(t);
            }
        }
    }
    remux.process(&mut packets);
    packets
}

fn emit(s: &RemuxStats) {
    if let Ok(l) = serde_json::to_string(s) {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{l}");
        let _ = o.flush();
    }
}

/// Conteúdo que chegou em cada camada desde o último relatório.
fn input_layers(side: &InputSide, prev: &mut [u64; 3], secs: f64) -> Vec<LayerUse> {
    let v = (0..3)
        .filter(|i| side.seen[*i])
        .map(|i| LayerUse {
            layer: layer_name(i).into(),
            in_mbps: mbps(side.content[i] - prev[i], secs),
            ..LayerUse::default()
        })
        .collect();
    *prev = side.content;
    v
}

fn mbps(packets: u64, secs: f64) -> f64 {
    round2(packets as f64 * 188.0 * 8.0 / secs / 1e6)
}

/// Roda até `stop` ficar verdadeiro.
///
/// # Errors
/// Sockets que não abrem ou configuração inválida.
pub fn run(cfg: &RemuxConfig, stop: &Arc<AtomicBool>) -> Result<(), RemuxError> {
    if let Err((f, m)) = morfeu_core::bts::check_patch(&cfg.patch) {
        return Err(RemuxError(format!("{f}: {m}")));
    }
    if let Some(l) = &cfg.layout {
        if let Err((f, m)) = morfeu_core::isdb_frame::check_layout(l) {
            return Err(RemuxError(format!("{f}: {m}")));
        }
    }
    let input = open_input(&cfg.input)?;
    let sender = if let Some(s) = &cfg.output_srt {
        let pass = cfg.srt_passphrase.value().map(|p| p.expose().to_string());
        Sender::srt(crate::bts_srt::SrtOut::spawn(s, pass, Arc::clone(stop)))
    } else {
        let (sock, dest) = open_output(&cfg.output)?;
        Sender::udp(sock, dest, cfg.output_rtp, PER_DATAGRAM)
    };
    match &cfg.layout {
        None => run_light(cfg, stop, &input, sender),
        Some(_) => run_rebuild(cfg, stop, input, sender),
    }
}

/// H1: troca a NIT e envia no ritmo da entrada.
fn run_light(
    cfg: &RemuxConfig,
    stop: &Arc<AtomicBool>,
    input: &UdpSocket,
    mut sender: Sender,
) -> Result<(), RemuxError> {
    let mut remux = Remux::new(cfg.patch.clone());
    let mut align = Aligner::default();
    let mut buf = vec![0u8; 65_536];
    let mut side = InputSide::default();
    let mut last = Instant::now();
    let mut prev = [0u64; 3];
    while !stop.load(Ordering::SeqCst) {
        if let Some(n) = recv_one(input, &mut buf)? {
            let packets = handle(&buf[..n], &mut align, &mut remux, &mut side);
            sender.send(&packets);
        }
        sender.tick();
        if last.elapsed() >= Duration::from_secs(1) {
            let secs = last.elapsed().as_secs_f64();
            let layers = input_layers(&side, &mut prev, secs);
            let mut st = stats(
                &remux,
                &side,
                secs,
                sender.bytes,
                (layers.clone(), layers),
                false,
            );
            st.srt = sender.srt_stats();
            emit(&st);
            (side.bytes, side.got, sender.bytes) = (0, false, 0);
            last = Instant::now();
        }
    }
    Ok(())
}

fn stats(
    remux: &Remux,
    side: &InputSide,
    secs: f64,
    out_bytes: u64,
    layers: (Vec<LayerUse>, Vec<LayerUse>),
    rebuilt: bool,
) -> RemuxStats {
    let (input_layers, layers) = layers;
    let c = remux.counters();
    let (nin, nout) = remux.nit();
    RemuxStats {
        in_mbps: round2(side.bytes as f64 * 8.0 / secs / 1e6),
        out_mbps: round2(out_bytes as f64 * 8.0 / secs / 1e6),
        receiving: side.got,
        not_bts: side.not_bts,
        input_rtp: side.rtp,
        packets: c.packets,
        nit_sections: c.nit_sections,
        nit_overflow: c.nit_overflow,
        nit_dropped: c.nit_dropped,
        parity: c.parity,
        nit_in: nin.cloned(),
        nit_out: nout.cloned(),
        tmcc_in: side.tmcc.clone(),
        input_layers,
        layers,
        rebuilt,
        srt: None,
    }
}

/// Máximo de correção do relógio da saída para seguir a entrada.
const MAX_PPM: f64 = 100e-6;

/// H2: remonta o BTS na transmissão nova e envia no relógio próprio.
fn run_rebuild(
    cfg: &RemuxConfig,
    stop: &Arc<AtomicBool>,
    input: UdpSocket,
    mut sender: Sender,
) -> Result<(), RemuxError> {
    let layout = cfg
        .layout
        .clone()
        .unwrap_or_else(morfeu_core::isdb_frame::hitachi_layout);
    let rb = Arc::new(Mutex::new(Rebuilder::new(layout.clone(), true)));
    let remux = Arc::new(Mutex::new(Remux::with_tx(
        cfg.patch.clone(),
        Some(TxParams::from_layout(&layout)),
    )));
    let side = Arc::new(Mutex::new(InputSide::default()));
    let failed: Arc<Mutex<Option<RemuxError>>> = Arc::default();
    let n = { lock(&rb).slots_per_frame() } as i64;
    // um quadro de folga entre a entrada e a saída
    let target_lag = n;
    let rx = {
        let (rb, remux, side, failed, stop) = (
            Arc::clone(&rb),
            Arc::clone(&remux),
            Arc::clone(&side),
            Arc::clone(&failed),
            Arc::clone(stop),
        );
        std::thread::spawn(move || {
            let mut align = Aligner::default();
            let mut buf = vec![0u8; 65_536];
            while !stop.load(Ordering::SeqCst) {
                match recv_one(&input, &mut buf) {
                    Ok(Some(n)) => {
                        let p = {
                            let mut r = lock(&remux);
                            let mut s = lock(&side);
                            handle(&buf[..n], &mut align, &mut r, &mut s)
                        };
                        lock(&rb).feed(&p);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        *lock(&failed) = Some(e);
                        stop.store(true, Ordering::SeqCst);
                    }
                }
            }
        })
    };
    let period = (PER_DATAGRAM * BTS * 8) as f64 / RATE_BPS;
    let start = Instant::now();
    // espera a folga (ou 2 s: sem entrada, a saída sai assim mesmo, com nulos)
    while !stop.load(Ordering::SeqCst)
        && lock(&rb).lag() < target_lag
        && start.elapsed() < Duration::from_secs(2)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut next = Instant::now();
    let mut last = Instant::now();
    let mut chunk = vec![0u8; PER_DATAGRAM * BTS];
    let mut prev = Prev::default();
    while !stop.load(Ordering::SeqCst) {
        let lag = {
            let mut r = lock(&rb);
            for k in 0..PER_DATAGRAM {
                chunk[k * BTS..(k + 1) * BTS].copy_from_slice(&r.next_slot());
            }
            let lag = r.lag();
            // a entrada sumiu e voltou (ou adiantou demais): recomeça com um quadro de folga
            if lag > 4 * n || (lag < -n && r.queued() > 0) {
                r.resync(target_lag);
            }
            lag
        };
        sender.send(&chunk);
        // relógio da saída segue o da entrada: mais distância, envia um pouco mais rápido
        let adj = ((lag - target_lag) as f64 / n as f64 * MAX_PPM).clamp(-MAX_PPM, MAX_PPM);
        next += Duration::from_secs_f64(period / (1.0 + adj));
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > Duration::from_millis(200) {
            next = now; // atrasou demais (máquina parada): não manda rajada
        }
        if last.elapsed() >= Duration::from_secs(1) {
            let secs = last.elapsed().as_secs_f64();
            report(
                &layout,
                &lock(&rb),
                &lock(&remux),
                &mut lock(&side),
                &mut sender,
                &mut prev,
                secs,
            );
            last = Instant::now();
        }
    }
    let _ = rx.join();
    let err = lock(&failed).take();
    err.map_or(Ok(()), Err)
}

/// Contadores do relatório anterior (para as taxas do segundo que passou).
#[derive(Default)]
struct Prev {
    input: [u64; 3],
    sent: [u64; 3],
    dropped: [u64; 3],
}

/// Relatório da remontagem: o que chega, a capacidade e o que sai em cada camada.
fn report(
    layout: &morfeu_proto::remux::Layout,
    r: &Rebuilder,
    rm: &Remux,
    s: &mut InputSide,
    sender: &mut Sender,
    prev: &mut Prev,
    secs: f64,
) {
    let counts = *r.counts();
    let mut layers = Vec::new();
    for (i, x) in layout.layers.iter().enumerate() {
        let src = x
            .source
            .as_deref()
            .and_then(|v| ["A", "B", "C"].iter().position(|n| *n == v));
        let in_now = src.map_or(0, |k| s.content[k] - prev.input[k]);
        layers.push(LayerUse {
            layer: layer_name(i).into(),
            in_mbps: mbps(in_now, secs),
            capacity_mbps: Some(round2(layer_mbps(layout.mode, layout.guard, x))),
            out_mbps: Some(mbps(counts[i].sent - prev.sent[i], secs)),
            dropped: counts[i].dropped - prev.dropped[i],
        });
        prev.sent[i] = counts[i].sent;
        prev.dropped[i] = counts[i].dropped;
    }
    let inl = input_layers(s, &mut prev.input, secs);
    let mut st = stats(rm, s, secs, sender.bytes, (inl, layers), true);
    st.srt = sender.srt_stats();
    emit(&st);
    (s.bytes, s.got, sender.bytes) = (0, false, 0);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn rand_ssrc() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    t ^ std::process::id().rotate_left(16)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn alinha_pacotes_quebrados_entre_datagramas() {
        let s = morfeu_core::bts::test_signal(1, false);
        let mut a = Aligner::default();
        let mut got = a.push(&s[100..1000]);
        got.extend(a.push(&s[1000..5000]));
        assert_eq!(got.len() % BTS, 0);
        assert_eq!(got[..], s[BTS..BTS + got.len()]);
        // TS comum (188) é avisado
        let mut b = Aligner::default();
        let ts: Vec<u8> = (0..10)
            .flat_map(|_| {
                let mut p = [0xFFu8; 188];
                p[0] = 0x47;
                p
            })
            .collect();
        assert!(b.push(&ts).is_empty());
        assert!(b.ts188);
    }

    #[test]
    fn tira_o_rtp() {
        let mut d = vec![0x80, 33, 0, 1, 0, 0, 0, 0, 1, 2, 3, 4];
        d.extend_from_slice(&[0x47; 10]);
        let (p, rtp) = strip_rtp(&d);
        assert!(rtp);
        assert_eq!(p, &[0x47; 10]);
        assert!(!strip_rtp(&[0x47; 20]).1);
    }
}
