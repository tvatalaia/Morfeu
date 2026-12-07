//! SCTE-35 de ponta a ponta em emulação (marco M9): seção no PID certo, PTS do corte
//! no quadro IDR, volta automática e marcas no HLS.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names,
    clippy::case_sensitive_file_extension_comparisons
)]

mod common;

use std::net::UdpSocket;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use morfeu_core::scte35::{decode, SpliceCommand};
use morfeu_proto::ipc::{Command, Reply, SpliceDirection, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::json;

const SCTE_PID: u16 = 500;

fn with_scte(v: &mut serde_json::Value) {
    v["spec"]["config"]["ts"]["scte35_pid"] = json!(SCTE_PID);
    v["spec"]["config"]["scte"] = json!({"manual": true, "auto_return": true});
}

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

fn splice(c: &mut Ipc, id: &str, cmd: Command) -> Reply {
    c.send(id, cmd);
    let m = c
        .until(5.0, |m| {
            m.id.as_deref() == Some(id) && matches!(m.body, WorkerMessage::Reply(_))
        })
        .expect("sem resposta");
    let WorkerMessage::Reply(r) = m.body else {
        unreachable!()
    };
    r
}

/// Seções SCTE-35 do PID (montadas a partir dos pacotes com início de seção).
fn sections(ts: &[u8]) -> Vec<Vec<u8>> {
    packets(ts)
        .filter(|p| pid(p) == SCTE_PID && p[1] & 0x40 != 0)
        .map(|p| {
            let pl = payload(p);
            let ptr = usize::from(pl[0]);
            pl[1 + ptr..].to_vec()
        })
        .collect()
}

/// (PTS, o PES começa num IDR) de cada PES de vídeo.
fn video_pes(ts: &[u8], vpid: u16) -> Vec<(u64, bool)> {
    let mut out = Vec::new();
    let mut cur: Option<(u64, Vec<u8>)> = None;
    let flush = |cur: &mut Option<(u64, Vec<u8>)>, out: &mut Vec<(u64, bool)>| {
        if let Some((pts, es)) = cur.take() {
            let idr = es
                .windows(4)
                .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1F == 5);
            out.push((pts, idr));
        }
    };
    for p in packets(ts).filter(|p| pid(p) == vpid) {
        let pl = payload(p);
        if p[1] & 0x40 != 0 && pl.len() > 14 && pl[..3] == [0, 0, 1] {
            flush(&mut cur, &mut out);
            if pl[7] & 0x80 == 0 {
                continue;
            }
            let b = &pl[9..14];
            let pts = (u64::from(b[0] >> 1) & 0x07) << 30
                | u64::from(b[1]) << 22
                | (u64::from(b[2]) >> 1) << 15
                | u64::from(b[3]) << 7
                | u64::from(b[4]) >> 1;
            let hdr = 9 + usize::from(pl[8]);
            cur = Some((pts, pl[hdr..].to_vec()));
        } else if let Some((_, es)) = cur.as_mut() {
            es.extend_from_slice(pl);
        }
    }
    flush(&mut cur, &mut out);
    out
}

#[test]
fn break_com_pts_no_idr_e_volta_automatica() {
    let _g = serial();
    let (cfg, port) = config("scte", with_scte);
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let cap = capture(port, 11.0);
    thread::sleep(Duration::from_millis(500));

    let r = splice(
        &mut c,
        "out",
        Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: Some(4000),
            event_id: 77,
            preroll_ms: Some(2000),
            auto_return: None,
        },
    );
    let Reply::Data { data } = &r else {
        panic!("{r:?}")
    };
    assert_eq!(data["event_id"], 77);
    assert_eq!(data["auto_return"], true);
    // um segundo break com o primeiro em andamento é recusado
    let r = splice(
        &mut c,
        "out2",
        Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: Some(4000),
            event_id: 78,
            preroll_ms: None,
            auto_return: None,
        },
    );
    assert!(
        matches!(r, Reply::Error { ref code, .. } if code == "BREAK_ACTIVE"),
        "{r:?}"
    );

    let ts = cap.join().unwrap();
    let r = tr101290(&ts, "scte");
    assert_eq!(r["ok"], true, "{r:#}");

    let inserts: Vec<_> = sections(&ts)
        .iter()
        .filter_map(|s| decode(s).ok())
        .filter_map(|s| match s.command {
            SpliceCommand::Insert(i) => Some(i),
            _ => None,
        })
        .collect();
    assert_eq!(inserts.len(), 1, "{inserts:?}");
    let ins = &inserts[0];
    assert_eq!(ins.event_id, 77);
    assert!(ins.out_of_network && !ins.immediate);
    let d = ins.duration.unwrap();
    assert!(d.auto_return);
    assert_eq!(d.duration, 4000 * 90);
    let pts = ins.pts_time.unwrap();

    // o primeiro quadro no PTS do corte (ou logo depois, no mesmo período de quadro) é
    // um IDR; o da volta automática também
    let pes = video_pes(&ts, 257);
    let at = |target: u64| {
        pes.iter()
            .filter(|(p, _)| *p >= target)
            .min_by_key(|(p, _)| *p)
            .copied()
            .unwrap()
    };
    let (p, idr) = at(pts);
    assert!(p - pts < 3003, "sem quadro no PTS do corte: {p} vs {pts}");
    assert!(idr, "o quadro do corte não é IDR");
    let (p2, idr2) = at(pts + 4000 * 90);
    assert!(p2 - (pts + 4000 * 90) < 3003 && idr2, "volta sem IDR");

    // depois da volta automática, não há break a encerrar
    let r = splice(
        &mut c,
        "in",
        Command::Splice {
            direction: SpliceDirection::In,
            duration_ms: None,
            event_id: 77,
            preroll_ms: Some(0),
            auto_return: None,
        },
    );
    assert!(
        matches!(r, Reply::Error { ref code, .. } if code == "NO_ACTIVE_BREAK"),
        "{r:?}"
    );

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn canal_sem_scte_recusa_o_break() {
    let _g = serial();
    let (cfg, _) = config("sem-scte", |_| {});
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let r = splice(
        &mut c,
        "out",
        Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: None,
            event_id: 1,
            preroll_ms: None,
            auto_return: None,
        },
    );
    assert!(
        matches!(r, Reply::Error { ref code, .. } if code == "SCTE_DISABLED"),
        "{r:?}"
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn hls_marca_cue_out_e_cue_in_nos_segmentos_do_corte() {
    let _g = serial();
    let (cfg, _) = config("scte-hls", |v| {
        with_scte(v);
        v["spec"]["outputs"].as_array_mut().unwrap().push(json!(
            {"id": "iris", "name": "Íris", "kind": "hls",
             "hls": {"segment_s": 2, "playlist_size": 10, "renditions": [
                 {"width": 640, "height": 360, "bitrate_kbps": 800},
                 {"width": 320, "height": 180, "bitrate_kbps": 300}]}}));
    });
    let dir = cfg.hls_root().join("iris");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    thread::sleep(Duration::from_secs(3));
    let r = splice(
        &mut c,
        "out",
        Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: Some(5000),
            event_id: 9,
            preroll_ms: Some(1000),
            auto_return: Some(true),
        },
    );
    assert!(matches!(r, Reply::Data { .. }), "{r:?}");
    // corte em +1 s, volta em +6 s; mais um segmento para a volta aparecer
    let end = Instant::now() + Duration::from_secs(16);
    loop {
        let p0 = read(&dir.join("r0/index.m3u8"));
        if p0.contains("#EXT-X-CUE-IN") {
            break;
        }
        if Instant::now() >= end {
            let files: Vec<_> = std::fs::read_dir(dir.join("r0"))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            let raw = read(&dir.join("r0/index.m3u8.raw"));
            panic!("sem CUE-IN:\n{p0}\narquivos: {files:?}\ncru:\n{raw}");
        }
        thread::sleep(Duration::from_millis(300));
    }
    for r in ["r0", "r1"] {
        let p = read(&dir.join(r).join("index.m3u8"));
        assert_eq!(
            p.matches("#EXT-X-CUE-OUT:DURATION=5").count(),
            1,
            "{r}:\n{p}"
        );
        assert_eq!(p.matches("#EXT-X-CUE-IN").count(), 1, "{r}:\n{p}");
        // o segmento do corte começa num IDR (veio do IDR forçado)
        let after = p.split("#EXT-X-CUE-OUT:DURATION=5\n").nth(1).unwrap();
        let seg = after.lines().find(|l| l.ends_with(".ts")).unwrap();
        let data = std::fs::read(dir.join(r).join(seg)).unwrap();
        let first = video_pes(&data, 65)
            .into_iter()
            .chain(video_pes(&data, 256))
            .chain(video_pes(&data, 257))
            .next();
        let any_idr_first = first.is_some_and(|(_, idr)| idr);
        assert!(any_idr_first, "{r}/{seg} não começa em IDR");
    }
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
    assert!(read(&dir.join("r0/index.m3u8")).contains("#EXT-X-ENDLIST"));
}
