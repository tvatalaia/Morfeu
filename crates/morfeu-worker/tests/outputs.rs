//! Saídas a quente e HLS de ponta a ponta em emulação (marco M8).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::cast_precision_loss
)]

mod common;

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use morfeu_proto::ipc::{Command, Event, Metrics, OutputState, Reply, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::{json, Value};

static EXTRA_PORT: AtomicU16 = AtomicU16::new(19_700);

fn extra_port() -> u16 {
    EXTRA_PORT.fetch_add(1, Ordering::SeqCst)
}

/// Captura UDP guardando também o maior intervalo entre dois datagramas.
fn capture_gaps(port: u16, secs: f64) -> thread::JoinHandle<(Vec<u8>, Duration)> {
    let sock = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 65_536];
        let mut last: Option<Instant> = None;
        let mut gap = Duration::ZERO;
        while Instant::now() < end {
            if let Ok(n) = sock.recv(&mut buf) {
                let now = Instant::now();
                if let Some(l) = last {
                    gap = gap.max(now - l);
                }
                last = Some(now);
                out.extend_from_slice(&buf[..n]);
            }
        }
        (out, gap)
    })
}

fn channel_event(c: &mut Ipc, secs: f64, kind: &str, code: &str) -> bool {
    c.until(secs, |m| {
        matches!(&m.body, WorkerMessage::Event(Event::Channel { kind: k, data })
            if k == kind && data["code"] == code)
    })
    .is_some()
}

fn cmd(c: &mut Ipc, id: &str, command: Command) -> Reply {
    c.send(id, command);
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

fn output(v: Value) -> morfeu_proto::io::Output {
    serde_json::from_value(v).unwrap()
}

fn metrics(c: &mut Ipc, secs: f64, mut pred: impl FnMut(&Metrics) -> bool) -> Option<Metrics> {
    let m = c.until(
        secs,
        |m| matches!(&m.body, WorkerMessage::Event(Event::Metrics(x)) if pred(x)),
    )?;
    let WorkerMessage::Event(Event::Metrics(x)) = m.body else {
        unreachable!()
    };
    Some(x)
}

#[test]
fn saidas_entram_e_saem_a_quente_sem_interromper_a_que_ja_estava_no_ar() {
    let _g = serial();
    let (cfg, port_a) = config("quente", |_| {});
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    thread::sleep(Duration::from_millis(500));
    let cap_a = capture_gaps(port_a, 9.0);

    // entra a saída B
    let port_b = extra_port();
    let cap_b = capture_gaps(port_b, 2.5);
    let r = cmd(
        &mut c,
        "add",
        Command::AddOutput {
            output: output(json!({"id": "udp2", "name": "B", "kind": "udp",
                                  "udp": {"address": "127.0.0.1", "port": port_b}})),
            secrets: std::collections::BTreeMap::new(),
        },
    );
    assert_eq!(r, Reply::Ok);
    let (ts_b, _) = cap_b.join().unwrap();
    assert!(ts_b.len() > 300_000, "B recebeu {} bytes", ts_b.len());

    // id repetido é recusado
    let r = cmd(
        &mut c,
        "dup",
        Command::AddOutput {
            output: output(json!({"id": "udp2", "name": "B2", "kind": "udp",
                                  "udp": {"address": "127.0.0.1", "port": port_b}})),
            secrets: std::collections::BTreeMap::new(),
        },
    );
    assert!(
        matches!(r, Reply::Error { ref code, .. } if code == "OUTPUT_EXISTS"),
        "{r:?}"
    );

    // desliga, liga e remove B
    assert_eq!(
        cmd(
            &mut c,
            "off",
            Command::SetOutputEnabled {
                output_id: "udp2".into(),
                enabled: false
            }
        ),
        Reply::Ok
    );
    let m = metrics(&mut c, 3.0, |m| m.outputs.contains_key("udp2")).unwrap();
    assert_eq!(m.outputs["udp2"].state, OutputState::Disabled);
    assert_eq!(
        cmd(
            &mut c,
            "on",
            Command::SetOutputEnabled {
                output_id: "udp2".into(),
                enabled: true
            }
        ),
        Reply::Ok
    );
    thread::sleep(Duration::from_secs(1));
    assert_eq!(
        cmd(
            &mut c,
            "rm",
            Command::RemoveOutput {
                output_id: "udp2".into()
            }
        ),
        Reply::Ok
    );
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(!m.outputs.contains_key("udp2"));
    let r = cmd(
        &mut c,
        "rm2",
        Command::RemoveOutput {
            output_id: "udp2".into(),
        },
    );
    assert!(matches!(r, Reply::Error { ref code, .. } if code == "OUTPUT_NOT_FOUND"));

    // A nunca parou: TS conforme e nenhum buraco perceptível
    let (ts_a, gap) = cap_a.join().unwrap();
    let r = tr101290(&ts_a, "quente-a");
    assert_eq!(r["ok"], true, "{r:#}");
    assert!(
        gap < Duration::from_millis(150),
        "buraco de {gap:?} na saída A"
    );

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

/// Receptor SRT que para de ler (destino travado).
fn stalled_srt_receiver(port: u16) -> std::process::Child {
    std::process::Command::new("gst-launch-1.0")
        .args([
            "-q",
            "srtsrc",
            &format!("uri=srt://:{port}?mode=listener"),
            "latency=80",
            "!",
            "fakesink",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn saida_travada_nao_segura_as_outras() {
    let _g = serial();
    let srt_port = extra_port();
    let mut rx = stalled_srt_receiver(srt_port);
    let (cfg, port_a) = config("travada", |v| {
        v["spec"]["outputs"].as_array_mut().unwrap().push(json!(
            {"id": "srt1", "name": "Lenta", "kind": "srt",
             "srt": {"mode": "caller", "address": "127.0.0.1", "port": srt_port, "latency_ms": 80}}));
    });
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    thread::sleep(Duration::from_secs(1));
    // o receptor congela (SIGSTOP): a conexão SRT para de andar
    let pid = rx.id().to_string();
    std::process::Command::new("kill")
        .args(["-STOP", &pid])
        .status()
        .unwrap();
    let (ts, gap) = capture_gaps(port_a, 6.0).join().unwrap();
    std::process::Command::new("kill")
        .args(["-CONT", &pid])
        .status()
        .unwrap();
    let _ = rx.kill();
    let _ = rx.wait();
    let r = tr101290(&ts, "travada");
    assert_eq!(r["ok"], true, "{r:#}");
    assert!(
        gap < Duration::from_millis(150),
        "UDP parou {gap:?} por causa da saída SRT"
    );
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(m.outputs["udp1"].bitrate_kbps > 1500.0);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

// ------------------------------------------------------------------ HLS

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn extinf(playlist: &str) -> Vec<String> {
    playlist
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .map(|d| d.trim_end_matches(',').chars().take(5).collect())
        .collect()
}

/// O segmento começa num IDR (NAL tipo 5 no primeiro PES de vídeo).
fn starts_with_idr(seg: &Path) -> bool {
    let data = std::fs::read(seg).unwrap();
    let Some(vpid) = packets(&data).find_map(|p| {
        let pl = payload(p);
        (p[1] & 0x40 != 0 && pl.len() > 4 && pl[..3] == [0, 0, 1] && (0xE0..=0xEF).contains(&pl[3]))
            .then(|| pid(p))
    }) else {
        return false;
    };
    let mut es = Vec::new();
    for p in packets(&data).filter(|p| pid(p) == vpid).take(20) {
        es.extend_from_slice(payload(p));
    }
    es.windows(4)
        .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5)
        && !es
            .windows(4)
            .take_while(|w| !(w[..3] == [0, 0, 1] && w[3] & 0x1f == 5))
            .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 1)
}

fn hls_output(id: &str) -> Value {
    json!({"id": id, "name": "Íris", "kind": "hls",
           "hls": {"segment_s": 2, "playlist_size": 3, "renditions": [
               {"width": 640, "height": 360, "bitrate_kbps": 900},
               {"width": 320, "height": 180, "bitrate_kbps": 300}]}})
}

fn wait_segments(dir: &Path, n: usize, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if (0..2).all(|i| extinf(&read(&dir.join(format!("r{i}/index.m3u8")))).len() >= n) {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    false
}

#[test]
fn hls_com_escada_alinhada_retencao_e_endlist_ao_parar() {
    let _g = serial();
    let (cfg, _) = config("hls", |v| {
        v["spec"]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(hls_output("hls1"));
    });
    let dir: PathBuf = cfg.hls_root().join("hls1");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));

    let master = read(&dir.join("master.m3u8"));
    assert!(
        master.contains("RESOLUTION=640x360") && master.contains("r1/index.m3u8"),
        "{master}"
    );
    assert!(wait_segments(&dir, 3, 15), "segmentos não apareceram");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_eq!(m.outputs["hls1"].state, OutputState::Sending);
    assert!(
        m.outputs["hls1"].bitrate_kbps > 100.0,
        "{:?}",
        m.outputs["hls1"]
    );

    // mais alguns segmentos para conferir a retenção
    thread::sleep(Duration::from_secs(8));
    let p0 = read(&dir.join("r0/index.m3u8"));
    let p1 = read(&dir.join("r1/index.m3u8"));
    // perfis cortados nos mesmos instantes (GOP alinhado, T8.4)
    assert_eq!(extinf(&p0), extinf(&p1), "\n{p0}\n{p1}");
    assert_eq!(extinf(&p0).len(), 3, "playlist com 3 segmentos: {p0}");
    for r in ["r0", "r1"] {
        let segs: Vec<_> = std::fs::read_dir(dir.join(r))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "ts"))
            .collect();
        // max-files = 3 + 3 de folga, mais o segmento sendo gravado
        assert!(segs.len() <= 7, "{r}: {} segmentos em disco", segs.len());
        for name in morfeu_core::hls::referenced_segments(&read(&dir.join(r).join("index.m3u8"))) {
            assert!(
                starts_with_idr(&dir.join(r).join(&name)),
                "{r}/{name} não começa em IDR"
            );
        }
    }

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
    for r in ["r0", "r1"] {
        let p = read(&dir.join(r).join("index.m3u8"));
        assert!(p.contains("#EXT-X-ENDLIST"), "{r} sem ENDLIST:\n{p}");
    }
}

#[test]
fn hls_entra_e_sai_a_quente_e_fecha_a_playlist() {
    let _g = serial();
    let (cfg, _) = config("hls-quente", |_| {});
    let dir = cfg.hls_root().join("hls9");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let r = cmd(
        &mut c,
        "add",
        Command::AddOutput {
            output: output(hls_output("hls9")),
            secrets: std::collections::BTreeMap::new(),
        },
    );
    assert_eq!(r, Reply::Ok);
    assert!(wait_segments(&dir, 2, 12));
    assert_eq!(
        cmd(
            &mut c,
            "rm",
            Command::RemoveOutput {
                output_id: "hls9".into()
            }
        ),
        Reply::Ok
    );
    assert!(read(&dir.join("r0/index.m3u8")).contains("#EXT-X-ENDLIST"));
    // o canal segue no ar
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(m.fps > 25.0);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn decoder_gera_hls_junto_com_a_saida_sdi() {
    let _g = serial();
    let udp_in = extra_port();
    let (cfg, _) = config("dec-hls", |v| {
        v["spec"]["type"] = json!("decoder");
        v["spec"]["input"] =
            json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": udp_in}});
        v["spec"]["outputs"] = json!([
            {"id": "sdi1", "name": "Switcher", "kind": "sdi",
             "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}},
            hls_output("hls1")]);
    });
    let dir = cfg.hls_root().join("hls1");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    // sem entrada: o HLS já sai com o slate (o player da Íris nunca fica sem nada)
    assert!(c.wait_state(ChannelState::NoInput, 10.0));
    assert!(wait_segments(&dir, 2, 12), "HLS do decoder");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_eq!(m.outputs["sdi1"].state, OutputState::Sending);
    assert_eq!(m.outputs["hls1"].state, OutputState::Sending);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn decoder_recebe_hls_a_quente() {
    let _g = serial();
    let udp_in = extra_port();
    let (cfg, _) = config("dec-hls-quente", |v| {
        v["spec"]["type"] = json!("decoder");
        v["spec"]["input"] =
            json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": udp_in}});
        v["spec"]["outputs"] = json!([
            {"id": "sdi1", "name": "Switcher", "kind": "sdi",
             "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}}]);
    });
    let dir = cfg.hls_root().join("mon");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::NoInput, 10.0));
    let t = Instant::now();
    let r = cmd(
        &mut c,
        "add",
        Command::AddOutput {
            output: output(hls_output("mon")),
            secrets: std::collections::BTreeMap::new(),
        },
    );
    assert_eq!(r, Reply::Ok, "{:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(wait_segments(&dir, 2, 12));
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn hls_com_erro_para_so_a_saida_e_o_canal_segue_no_ar() {
    // achado do teste de longa duração: com o disco cheio, a limpeza de emergência
    // apagou segmentos que o hlssink2 ainda ia apagar; o erro dele derrubava o canal
    // inteiro (todas as saídas) até o watchdog desistir
    let _g = serial();
    let (cfg, port_a) = config("hls-erro", |v| {
        v["spec"]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(hls_output("hls1"));
    });
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let dir = cfg.hls_root().join("hls1");
    assert!(wait_segments(&dir, 2, 20), "HLS não começou");
    let pid_state = |c: &mut Ipc| metrics(c, 3.0, |_| true).unwrap();
    // some com os segmentos por baixo do hlssink2, como a limpeza fazia
    let end = Instant::now() + Duration::from_secs(25);
    let mut failed = false;
    while Instant::now() < end && !failed {
        for r in 0..2 {
            if let Ok(it) = std::fs::read_dir(dir.join(format!("r{r}"))) {
                for f in it.filter_map(Result::ok) {
                    if f.path().extension().is_some_and(|e| e == "ts") {
                        let _ = std::fs::remove_file(f.path());
                    }
                }
            }
        }
        failed = channel_event(&mut c, 1.0, "alarm_raised", "SAIDA_FALHOU");
    }
    assert!(failed, "SAIDA_FALHOU não abriu");
    // o canal continua no ar e a UDP continua mandando TS conforme
    let m = pid_state(&mut c);
    assert_eq!(m.outputs["hls1"].state, OutputState::Error);
    assert!(
        m.outputs["udp1"].bitrate_kbps > 1500.0,
        "{:?}",
        m.outputs["udp1"]
    );
    let (ts, gap) = capture_gaps(port_a, 3.0).join().unwrap();
    assert_eq!(tr101290(&ts, "hls-erro")["ok"], true);
    assert!(gap < Duration::from_millis(150), "UDP parou {gap:?}");
    assert!(!c.wait_state(ChannelState::Failed, 1.0));
    // nova tentativa em até 30 s: a saída volta e o alarme fecha
    assert!(
        channel_event(&mut c, 40.0, "alarm_cleared", "SAIDA_FALHOU"),
        "a saída HLS não voltou"
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}
