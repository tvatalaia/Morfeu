//! BISS de ponta a ponta em emulação (marco M11): saída cifrada que o TSDuck decifra
//! (BISS-1 e BISS-E) e decoder que decifra a entrada, com alarme de chave errada.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::format_collect
)]

mod common;

use std::collections::HashSet;
use std::net::UdpSocket;
use std::process::Command as Proc;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use morfeu_core::biss::control_word;
use morfeu_proto::ipc::{Event, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::json;

const SW: &str = "1122334455AA";
const ESW: &str = "E81816B87E5CF9C4";
const ID: &str = "FB5F9C585DD359";

fn capture(port: u16, secs: f64) -> thread::JoinHandle<Vec<u8>> {
    let sock = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 65_536];
        while Instant::now() < end {
            if let Ok(n) = sock.recv(&mut buf) {
                out.extend_from_slice(&buf[..n]);
            }
        }
        out
    })
}

fn tsc(p: &[u8]) -> u8 {
    p[3] >> 6
}

/// Pacotes do vídeo com carga útil inteira (sem campo de adaptação), em claro.
fn es_packets(ts: &[u8]) -> HashSet<Vec<u8>> {
    packets(ts)
        .filter(|p| pid(p) == 257 && (p[3] >> 4) & 3 == 1)
        .map(|p| {
            let mut v = p.to_vec();
            v[3] &= 0x0F; // ignora cifra e contador
            v
        })
        .collect()
}

/// Decifra com o TSDuck, se instalado; senão `None`.
fn tsduck_descramble(ts: &[u8], cw: [u8; 8], tag: &str) -> Option<Vec<u8>> {
    if Proc::new("tsp").arg("--version").output().is_err() {
        return None;
    }
    let dir = std::env::temp_dir();
    let (i, o) = (
        dir.join(format!("morfeu-biss-{tag}-{}.ts", std::process::id())),
        dir.join(format!("morfeu-biss-{tag}-{}-d.ts", std::process::id())),
    );
    std::fs::write(&i, ts).unwrap();
    let hex: String = cw.iter().map(|b| format!("{b:02X}")).collect();
    let st = Proc::new("tsp")
        .args(["-I", "file"])
        .arg(&i)
        .args([
            "-P",
            "descrambler",
            "--cw",
            &hex,
            "--pid",
            "257",
            "--pid",
            "258",
        ])
        .args(["-O", "file"])
        .arg(&o)
        .status()
        .unwrap();
    assert!(st.success());
    Some(std::fs::read(&o).unwrap())
}

fn biss_out(id: &str, port: u16, mode: &str) -> serde_json::Value {
    json!({"id": id, "name": id, "kind": "udp", "udp": {"address": "127.0.0.1", "port": port},
           "biss": {"mode": mode, "key": {"set": true}, "id": if mode == "E" { json!({"set": true}) } else { json!(null) }}})
}

#[test]
fn saidas_biss_1_e_biss_e_que_o_tsduck_decifra() {
    let _g = serial();
    let (p1, pe) = (19_801, 19_803);
    let (mut cfg, clear_port) = config("biss-out", |v| {
        let outs = v["spec"]["outputs"].as_array_mut().unwrap();
        outs.push(biss_out("b1", p1, "1"));
        outs.push(biss_out("be", pe, "E"));
    });
    for (k, v) in [
        ("output:b1.biss.key", SW),
        ("output:be.biss.key", ESW),
        ("output:be.biss.id", ID),
    ] {
        cfg.secrets.insert(k.into(), v.into());
    }
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let (a, b, e) = (capture(clear_port, 5.0), capture(p1, 5.0), capture(pe, 5.0));
    let (clear, s1, se) = (a.join().unwrap(), b.join().unwrap(), e.join().unwrap());
    let m = c
        .until(3.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_)))
        })
        .unwrap();
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert!(
        m.outputs["b1"].bitrate_kbps > 1500.0,
        "{:?}",
        m.outputs["b1"]
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);

    let reference = es_packets(&clear);
    for (tag, ts, cw) in [
        ("1", &s1, control_word(false, SW, None).unwrap()),
        ("e", &se, control_word(true, ESW, Some(ID)).unwrap()),
    ] {
        // vídeo com carga marcado como cifrado (só adaptação fica em claro); PAT em claro
        let es: Vec<_> = packets(ts)
            .filter(|p| pid(p) == 257 && (p[3] >> 4) & 1 == 1)
            .collect();
        assert!(!es.is_empty());
        assert!(
            es.iter().all(|p| tsc(p) == 2),
            "BISS-{tag}: pacote de vídeo em claro"
        );
        assert!(packets(ts).filter(|p| pid(p) == 0).all(|p| tsc(p) == 0));
        assert!(
            es_packets(ts).is_disjoint(&reference),
            "BISS-{tag}: carga não cifrada"
        );

        let Some(plain) = tsduck_descramble(ts, cw, tag) else {
            eprintln!("tsp ausente: decifração pelo TSDuck não conferida");
            continue;
        };
        let got = es_packets(&plain);
        let hit = got.intersection(&reference).count();
        assert!(
            hit * 100 >= got.len() * 95,
            "BISS-{tag}: TSDuck decifrou {hit} de {} pacotes iguais ao original",
            got.len()
        );
    }
}

#[test]
fn decoder_decifra_a_entrada_e_avisa_chave_errada() {
    let _g = serial();
    let (link, wrong_link) = (19_811, 19_813);
    // encoder com duas saídas BISS-1 (uma para cada decoder)
    let (mut enc, _) = config("biss-enc", |v| {
        let outs = v["spec"]["outputs"].as_array_mut().unwrap();
        outs.push(biss_out("x", link, "1"));
        outs.push(biss_out("y", wrong_link, "1"));
    });
    enc.secrets.insert("output:x.biss.key".into(), SW.into());
    enc.secrets.insert("output:y.biss.key".into(), SW.into());
    let dec_cfg = |tag: &str, port: u16, key: &str| {
        let (mut d, _) = config(tag, |v| {
            v["spec"]["type"] = json!("decoder");
            v["spec"]["input"] = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port},
                                        "biss": {"mode": "1", "key": {"set": true}}});
            v["spec"]["outputs"] = json!([{"id": "sdi1", "name": "Switcher", "kind": "sdi",
                "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}}]);
        });
        d.secrets.insert("input.biss.key".into(), key.into());
        d
    };
    let good = dec_cfg("biss-dec", link, SW);
    let bad = dec_cfg("biss-ruim", wrong_link, "AABBCCDDEEFF");
    let hd = runtime::start(&good).unwrap();
    let hb = runtime::start(&bad).unwrap();
    let he = runtime::start(&enc).unwrap();
    let mut cd = Ipc::connect(&hd.socket);
    let mut cb = Ipc::connect(&hb.socket);
    assert!(
        cd.wait_state(ChannelState::OnAir, 15.0),
        "chave certa não entrou no ar"
    );
    let alarm = cb.until(10.0, |m| {
        matches!(&m.body, WorkerMessage::Event(Event::Channel { kind, data })
            if kind == "alarm_raised" && data["code"] == "BISS_CHAVE_INVALIDA")
    });
    assert!(alarm.is_some(), "sem alarme de chave errada");
    let m = cb
        .until(3.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_)))
        })
        .unwrap();
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert!(!m.input_present, "chave errada não pode pôr imagem no ar");
    for h in [he, hd, hb] {
        h.request_shutdown();
        assert_eq!(h.wait(), Exit::Stopped);
    }
}
