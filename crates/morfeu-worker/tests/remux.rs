//! Re-mux de BTS de ponta a ponta (ADR-009, H1): BTS de teste por UDP na entrada, BTS na
//! saída com a NIT do novo canal e todo o resto igual, pacote a pacote; com e sem RTP.
#![allow(
    clippy::cast_precision_loss,
    clippy::too_many_lines,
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
use morfeu_proto::secret::SecretField;

/// Porta livre para a entrada do worker, fora da faixa efêmera (32768+): com a porta 0,
/// o sistema podia entregar a mesma porta ao socket de outro teste rodando junto, logo
/// depois de soltá-la (na CI, pacotes em dobro e "Address already in use").
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = 20_000 + u16::try_from(std::process::id() % 400).unwrap() * 30;
    loop {
        let p = base + NEXT.fetch_add(1, Ordering::SeqCst) % 30;
        if UdpSocket::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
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
        layout: None,
        output_srt: None,
        srt_passphrase: SecretField::default(),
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

/// H2: entrada em tempo real (32,5 Mbit/s), saída remontada com B em 64QAM 3/4.
#[test]
fn transmissao_nova_remonta_o_bts_no_relogio_proprio() {
    use morfeu_core::bts::layer;
    use morfeu_core::isdb_frame::{hitachi_layout, tmcc_from_iip, Modulation, RATE_BPS};
    let (pin, rx) = (free_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    rx.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let mut layout = hitachi_layout();
    layout.layers[1].modulation = Modulation::Qam64;
    let cfg = RemuxConfig {
        version: REMUX_CONFIG_VERSION,
        remux_id: "h2".into(),
        input: udp("127.0.0.1", pin),
        output: udp("127.0.0.1", rx.local_addr().unwrap().port()),
        output_rtp: false,
        patch: NitPatch {
            channel: Some(22),
            ..NitPatch::default()
        },
        layout: Some(layout),
        output_srt: None,
        srt_passphrase: SecretField::default(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&stop);
    let worker = std::thread::spawn(move || morfeu_worker::remux::run(&cfg, &s2));
    let signal = test_signal(14, true);
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let feeder = std::thread::spawn(move || {
        let per = Duration::from_secs_f64((7 * BTS * 8) as f64 / RATE_BPS);
        let t0 = Instant::now();
        for (k, c) in signal.chunks(7 * BTS).enumerate() {
            tx.send_to(c, ("127.0.0.1", pin)).unwrap();
            if k % 16 == 15 {
                let due = t0 + per * (k as u32 + 1);
                if let Some(w) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(w);
                }
            }
        }
        signal
    });
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65_536];
    let (mut first, mut last) = (None, Instant::now());
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if let Ok(n) = rx.recv(&mut buf) {
            first.get_or_insert_with(Instant::now);
            last = Instant::now();
            got.extend_from_slice(&buf[..n]);
        }
    }
    let signal = feeder.join().unwrap();
    stop.store(true, Ordering::SeqCst);
    worker.join().unwrap().unwrap();

    // relógio próprio: ≈ 32,5 Mbit/s
    let secs = (last - first.unwrap()).as_secs_f64();
    let rate = got.len() as f64 * 8.0 / secs;
    assert!((rate / RATE_BPS - 1.0).abs() < 0.05, "taxa {rate}");
    let pk: Vec<&[u8]> = got.chunks_exact(BTS).collect();
    let iip = pk.iter().find(|p| layer(p) == 8).unwrap();
    let t = tmcc_from_iip(&iip[..188]).unwrap();
    assert_eq!(t.layers[1].modulation, Modulation::Qam64);
    // camada B com 2592 posições por quadro (64QAM 3/4, 12 segmentos, modo 3)
    let heads: Vec<usize> = (0..pk.len()).filter(|i| pk[*i][188] & 2 != 0).collect();
    let frame = &pk[heads[1]..heads[2]];
    assert_eq!(frame.len(), 4352);
    assert_eq!(frame.iter().filter(|p| layer(p) == 2).count(), 2592);
    // NIT: canal 22 e B em 64QAM no descritor de informação do TS
    let nit = nit_sections(&got).into_iter().last().unwrap();
    assert_eq!(nit_info(&nit).unwrap().channel, Some(22));
    assert!(nit.windows(2).any(|w| w == [0x4F, 1]), "B em 64QAM na NIT");
    // o conteúdo de B sai inteiro e na ordem
    let content = |d: &[u8]| -> Vec<Vec<u8>> {
        d.chunks_exact(BTS)
            .filter(|p| layer(p) == 2 && pid(p) != morfeu_core::bts::NULL_PID && pid(p) != NIT_PID)
            .map(|p| {
                let mut x = p[..188].to_vec();
                if x[3] & 0x20 != 0 {
                    x[6..12].fill(0);
                }
                x
            })
            .collect()
    };
    let (i, o) = (content(&signal), content(&got));
    assert!(o.len() > 8 * 1296, "conteúdo de B: {}", o.len());
    let start = i.iter().position(|x| *x == o[0]).unwrap();
    assert_eq!(o[..], i[start..start + o.len()]);
}
