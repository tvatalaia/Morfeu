//! Re-mux de BTS de ponta a ponta (ADR-009, H1): BTS de teste por UDP na entrada, BTS na
//! saída com a NIT do novo canal e todo o resto igual, pacote a pacote; com e sem RTP.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation
)]

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use morfeu_core::bts::{nit_info, parity_ok, pid, test_signal, BTS, NIT_PID};
use morfeu_proto::io::UdpSettings;
use morfeu_proto::remux::{NitPatch, RemuxConfig, REMUX_CONFIG_VERSION};

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn udp(address: &str, port: u16) -> UdpSettings {
    UdpSettings {
        address: address.into(),
        port,
        interface: None,
        ttl: 1,
    }
}

/// Manda o sinal em datagramas de 7 pacotes (com RTP, se pedido) e junta o que sai.
fn roundtrip(input_rtp: bool, output_rtp: bool, patch: NitPatch) -> (Vec<u8>, Vec<u8>) {
    let (pin, rx) = (free_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    rx.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let cfg = RemuxConfig {
        version: REMUX_CONFIG_VERSION,
        remux_id: "teste".into(),
        input: udp("127.0.0.1", pin),
        output: udp("127.0.0.1", rx.local_addr().unwrap().port()),
        output_rtp,
        patch,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&stop);
    let worker = std::thread::spawn(move || morfeu_worker::remux::run(&cfg, &s2));
    std::thread::sleep(Duration::from_millis(200));
    let signal = test_signal(3, true);
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let reader = std::thread::spawn(move || {
        let mut got = Vec::new();
        let mut buf = vec![0u8; 65_536];
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            match rx.recv(&mut buf) {
                Ok(n) => {
                    let d = &buf[..n];
                    if output_rtp {
                        assert_eq!(&d[..2], &[0x80, 33], "RTP tipo 33");
                        got.extend_from_slice(&d[12..]);
                    } else {
                        got.extend_from_slice(d);
                    }
                }
                Err(_) if !got.is_empty() => break,
                Err(_) => {}
            }
        }
        got
    });
    for (k, chunk) in signal.chunks(7 * BTS).enumerate() {
        if input_rtp {
            let mut d = vec![0x80, 33];
            d.extend_from_slice(&(k as u16).to_be_bytes());
            d.extend_from_slice(&[0, 0, 0, 0, 1, 2, 3, 4]);
            d.extend_from_slice(chunk);
            tx.send_to(&d, ("127.0.0.1", pin)).unwrap();
        } else {
            tx.send_to(chunk, ("127.0.0.1", pin)).unwrap();
        }
        if k % 20 == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let got = reader.join().unwrap();
    stop.store(true, Ordering::SeqCst);
    worker.join().unwrap().unwrap();
    (signal, got)
}

fn nit_sections(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for p in data
        .chunks_exact(BTS)
        .filter(|p| pid(p) == NIT_PID && p[1] & 0x40 != 0)
    {
        let s = &p[5..188];
        let len = 3 + ((usize::from(s[1] & 0x0F) << 8) | usize::from(s[2]));
        if len <= s.len() {
            out.push(s[..len].to_vec());
        }
    }
    out
}

#[test]
fn bts_sai_com_a_nit_do_novo_canal_e_o_resto_igual() {
    let patch = NitPatch {
        channel: Some(22),
        area_code: Some(1802),
        ts_name: Some("TV ATALAIA ITABAIANA".into()),
        ..NitPatch::default()
    };
    let (sent, got) = roundtrip(false, false, patch);
    assert_eq!(got.len(), sent.len(), "nenhum pacote a mais nem a menos");
    let mut changed = 0;
    for (a, b) in sent.chunks_exact(BTS).zip(got.chunks_exact(BTS)) {
        assert_eq!(a[188..196], b[188..196], "camada, contador e flags iguais");
        assert!(parity_ok(b));
        if a != b {
            changed += 1;
            assert_eq!(pid(a), NIT_PID);
        }
    }
    assert_eq!(changed, 3);
    let nit = nit_info(nit_sections(&got).last().unwrap()).unwrap();
    assert_eq!((nit.channel, nit.area_code), (Some(22), Some(1802)));
    assert_eq!(nit.frequency_hz, Some(521_142_857));
    assert_eq!(nit.ts_name.as_deref(), Some("TV ATALAIA ITABAIANA"));
}

#[test]
fn entrada_e_saida_com_rtp() {
    let (sent, got) = roundtrip(
        true,
        true,
        NitPatch {
            channel: Some(40),
            ..NitPatch::default()
        },
    );
    assert_eq!(got.len(), sent.len());
    let nit = nit_info(nit_sections(&got).last().unwrap()).unwrap();
    assert_eq!(nit.channel, Some(40));
}
