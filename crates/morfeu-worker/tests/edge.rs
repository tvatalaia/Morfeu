//! H3 (ADR-009): re-mux com saída SRT até o Morfeu Edge, passando por um enlace que perde
//! pacotes. O SRT recupera o que se perdeu e o transmissor (aqui, um socket UDP) recebe o
//! BTS inteiro, no ritmo e na ordem.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation
)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use morfeu_core::bts::{pid, test_signal, BTS, NIT_PID};
use morfeu_core::isdb_frame::RATE_BPS;
use morfeu_proto::io::{SrtMode, SrtSettings, UdpSettings};
use morfeu_proto::remux::{
    EdgeConfig, EdgeStats, NitPatch, RemuxConfig, EDGE_CONFIG_VERSION, REMUX_CONFIG_VERSION,
};
use morfeu_proto::secret::SecretField;

const PASS: &str = "senha-de-teste-123";

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn udp(port: u16) -> UdpSettings {
    UdpSettings {
        address: "127.0.0.1".into(),
        port,
        interface: None,
        ttl: 1,
    }
}

fn srt(mode: SrtMode, port: u16) -> SrtSettings {
    SrtSettings {
        mode,
        address: "127.0.0.1".into(),
        port,
        latency_ms: 400,
        stream_id: None,
        passphrase: SecretField::with_value(PASS),
        key_length: 32,
        allowed_sources: vec![],
        max_overhead_pct: 25,
        allow_multiple_callers: false,
    }
}

/// Enlace com perda: repassa do re-mux para o Edge descartando 1 em cada `every` pacotes de
/// dados do SRT (os de controle, que pedem o reenvio, passam). A volta passa inteira.
fn lossy_link(listen: u16, to: u16, every: u64, stop: Arc<AtomicBool>, dropped: Arc<AtomicU64>) {
    let a = UdpSocket::bind(("127.0.0.1", listen)).unwrap();
    let b = UdpSocket::bind("127.0.0.1:0").unwrap();
    a.set_nonblocking(true).unwrap();
    b.set_nonblocking(true).unwrap();
    let edge: SocketAddr = format!("127.0.0.1:{to}").parse().unwrap();
    std::thread::spawn(move || {
        let mut caller: Option<SocketAddr> = None;
        let mut buf = vec![0u8; 2048];
        let mut n_data = 0u64;
        while !stop.load(Ordering::SeqCst) {
            let mut idle = true;
            while let Ok((n, from)) = a.recv_from(&mut buf) {
                idle = false;
                caller = Some(from);
                // bit mais alto do primeiro byte: 0 = dados, 1 = controle
                if buf[0] & 0x80 == 0 {
                    n_data += 1;
                    if n_data % every == 0 {
                        dropped.fetch_add(1, Ordering::SeqCst);
                        continue;
                    }
                }
                let _ = b.send_to(&buf[..n], edge);
            }
            while let Ok((n, _)) = b.recv_from(&mut buf) {
                idle = false;
                if let Some(c) = caller {
                    let _ = a.send_to(&buf[..n], c);
                }
            }
            if idle {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    });
}

fn status(port: u16) -> EdgeStats {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(b"GET /status HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut r = String::new();
    s.read_to_string(&mut r).unwrap();
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    serde_json::from_str(r.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

#[test]
fn srt_ate_o_edge_recupera_a_perda_e_entrega_o_bts_inteiro() {
    let (p_in, p_link, p_edge, p_status) = (free_port(), free_port(), free_port(), {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    });
    let tx_sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx_sink
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicU64::new(0));
    lossy_link(p_link, p_edge, 50, Arc::clone(&stop), Arc::clone(&dropped));

    // retransmissora: Edge escuta o SRT e entrega ao "transmissor"
    let edge_cfg = EdgeConfig {
        version: EDGE_CONFIG_VERSION,
        name: "Itabaiana".into(),
        input: srt(SrtMode::Listener, p_edge),
        passphrase: SecretField::with_value(PASS),
        output: udp(tx_sink.local_addr().unwrap().port()),
        output_rtp: false,
        per_datagram: 7,
        status_listen: Some(format!("127.0.0.1:{p_status}")),
    };
    let es = Arc::clone(&stop);
    let edge = std::thread::spawn(move || morfeu_worker::edge::run(&edge_cfg, &es));

    // emissora: re-mux troca o canal e chama a retransmissora pelo enlace com perda
    let remux_cfg = RemuxConfig {
        version: REMUX_CONFIG_VERSION,
        remux_id: "h3".into(),
        input: udp(p_in),
        output: udp(1),
        output_rtp: false,
        patch: NitPatch {
            channel: Some(22),
            ..NitPatch::default()
        },
        layout: None,
        output_srt: Some(srt(SrtMode::Caller, p_link)),
        srt_passphrase: SecretField::with_value(PASS),
    };
    let rs = Arc::clone(&stop);
    let remux = std::thread::spawn(move || morfeu_worker::remux::run(&remux_cfg, &rs));
    std::thread::sleep(Duration::from_millis(1500));

    // o mux da emissora, no ritmo do ar
    let signal = test_signal(12, true);
    let feeder = {
        let signal = signal.clone();
        std::thread::spawn(move || {
            let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
            let per = Duration::from_secs_f64((7 * BTS * 8) as f64 / RATE_BPS);
            let t0 = Instant::now();
            for (k, c) in signal.chunks(7 * BTS).enumerate() {
                tx.send_to(c, ("127.0.0.1", p_in)).unwrap();
                if k % 16 == 15 {
                    let due = t0 + per * u32::try_from(k + 1).unwrap();
                    if let Some(w) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(w);
                    }
                }
            }
        })
    };
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65_536];
    let mut datagrams = Vec::new();
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end && got.len() < signal.len() {
        if let Ok(n) = tx_sink.recv(&mut buf) {
            datagrams.push(n);
            got.extend_from_slice(&buf[..n]);
        }
    }
    feeder.join().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let st = status(p_status);
    stop.store(true, Ordering::SeqCst);
    remux.join().unwrap().unwrap();
    edge.join().unwrap().unwrap();

    let lost = dropped.load(Ordering::SeqCst);
    assert!(lost > 100, "o enlace perdeu {lost} pacotes SRT");
    // nada faltou: mesmo número de pacotes e o contador TSP sem saltos
    assert_eq!(got.len(), signal.len(), "BTS inteiro no transmissor");
    assert_eq!(st.tsp_gaps, 0, "{st:?}");
    assert!(st.srt.retransmitted > 0 && st.srt.dropped == 0, "{st:?}");
    // datagramas de 7 pacotes para o transmissor
    assert!(datagrams.iter().all(|n| *n <= 7 * BTS && n % BTS == 0));
    assert!(datagrams.iter().filter(|n| **n == 7 * BTS).count() > datagrams.len() * 9 / 10);
    // tudo igual, na ordem, menos a NIT (o canal novo)
    let strip = |d: &[u8]| -> Vec<Vec<u8>> {
        d.chunks_exact(BTS)
            .filter(|p| pid(p) != NIT_PID)
            .map(<[u8]>::to_vec)
            .collect()
    };
    assert_eq!(strip(&got), strip(&signal));
    assert_eq!(st.name, "Itabaiana");
}
