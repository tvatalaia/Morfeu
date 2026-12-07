//! Saídas SRT de ponta a ponta em emulação (marco M6): cifra, estatísticas,
//! reconexão com espera, falha de autenticação e controle de acesso do listener.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value
)]

mod common;

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use morfeu_proto::ipc::{Event, Metrics, OutputState, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::{json, Value};

static SRT_PORT: AtomicU16 = AtomicU16::new(19_100);
const PASS: &str = "senha-de-teste-1234";

fn srt_port() -> u16 {
    SRT_PORT.fetch_add(1, Ordering::SeqCst)
}

/// Receptor SRT de teste com captura dos bytes recebidos. Como o `srtsrc` listener
/// encerra quando o caller sai (A13), o receptor se remonta sozinho nesse caso.
struct Peer {
    pipeline: gst::Pipeline,
    bytes: Arc<Mutex<Vec<u8>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl Peer {
    /// `srtsrc` (listener ou caller) → appsink.
    fn receiver(uri: &str, passphrase: Option<&str>, stream_id: Option<&str>) -> Self {
        gst::init().unwrap();
        let p = gst::Pipeline::new();
        let src = gst::ElementFactory::make("srtsrc")
            .property("uri", uri)
            .property("latency", 80i32)
            .build()
            .unwrap();
        if let Some(pw) = passphrase {
            src.set_property("passphrase", pw);
            src.set_property_from_str("pbkeylen", "32");
        }
        if let Some(id) = stream_id {
            src.set_property("streamid", id);
        }
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let b = Arc::clone(&bytes);
        let sink = gst_app::AppSink::builder()
            .sync(false)
            .callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |s| {
                        let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        if let Some(m) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                            b.lock().unwrap().extend_from_slice(m.as_slice());
                        }
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            )
            .build();
        p.add_many([&src, sink.upcast_ref()]).unwrap();
        src.link(&sink).unwrap();
        p.set_state(gst::State::Playing).unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (pw, st) = (p.clone(), Arc::clone(&stop));
        let watcher = std::thread::spawn(move || {
            let bus = pw.bus().unwrap();
            while !st.load(Ordering::SeqCst) {
                if let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
                    if let gst::MessageView::Eos(_) | gst::MessageView::Error(_) = m.view() {
                        let _ = pw.set_state(gst::State::Null);
                        let _ = pw.set_state(gst::State::Playing);
                    }
                }
            }
        });
        Self {
            pipeline: p,
            bytes,
            stop,
            watcher: Some(watcher),
        }
    }

    fn len(&self) -> usize {
        self.bytes.lock().unwrap().len()
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes.lock().unwrap())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.watcher.take() {
            let _ = w.join();
        }
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn srt_output(id: &str, mode: &str, port: u16, extra: Value) -> Value {
    let mut srt = json!({"mode": mode, "address": if mode == "listener" { "" } else { "127.0.0.1" },
                         "port": port, "latency_ms": 80, "passphrase": {"value": PASS}});
    if let (Some(o), Some(e)) = (srt.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    json!({"id": id, "name": id, "kind": "srt", "srt": srt})
}

fn with_output(tag: &str, out: Value) -> (morfeu_proto::worker::WorkerConfig, u16) {
    let id = out["id"].as_str().unwrap().to_string();
    let pass = out["srt"]["passphrase"]["value"]
        .as_str()
        .map(str::to_string);
    let (mut cfg, port) = config(tag, |v| {
        v["spec"]["outputs"].as_array_mut().unwrap().push(out);
    });
    if let Some(p) = pass {
        cfg.secrets.insert(format!("output:{id}.srt.passphrase"), p);
    }
    (cfg, port)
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

fn channel_event(c: &mut Ipc, secs: f64, kind: &str, code: Option<&str>) -> Option<Value> {
    let m = c.until(secs, |m| {
        matches!(&m.body, WorkerMessage::Event(Event::Channel { kind: k, data })
            if k == kind && code.is_none_or(|c| data["code"] == c))
    })?;
    let WorkerMessage::Event(Event::Channel { data, .. }) = m.body else {
        unreachable!()
    };
    Some(data)
}

#[test]
fn saida_srt_caller_cifrada_entrega_ts_conforme_e_publica_estatisticas() {
    let _g = serial();
    let sp = srt_port();
    let rx = Peer::receiver(&format!("srt://:{sp}?mode=listener"), Some(PASS), None);
    let (cfg, _) = with_output("srt-caller", srt_output("srt1", "caller", sp, json!({})));
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);

    let m = metrics(&mut c, 10.0, |m| {
        m.outputs
            .get("srt1")
            .is_some_and(|o| o.state == OutputState::Connected)
    })
    .expect("saída SRT não conectou");
    let o = &m.outputs["srt1"];
    let s = o.srt.expect("estatísticas SRT");
    assert!(s.rtt_ms >= 0.0 && s.bandwidth_kbps > 0.0, "{s:?}");

    rx.take();
    std::thread::sleep(Duration::from_secs(5));
    let ts = rx.take();
    // 2 Mbit/s de TS em 5 s
    assert!(ts.len() > 900_000, "recebidos {} bytes", ts.len());
    let r = tr101290(&ts, "srt-caller");
    assert_eq!(r["ok"], true, "{r:#}");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(
        m.outputs["srt1"].bitrate_kbps > 1500.0,
        "{:?}",
        m.outputs["srt1"]
    );

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn destino_srt_cai_e_volta_com_alarme_sem_afetar_as_outras_saidas() {
    let _g = serial();
    let sp = srt_port();
    let (cfg, udp_port) = with_output("srt-reconn", srt_output("srt1", "caller", sp, json!({})));
    let _udp = std::net::UdpSocket::bind(("127.0.0.1", udp_port)).unwrap();
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    // canal no ar mesmo sem o destino SRT
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_eq!(m.outputs["srt1"].state, OutputState::Connecting);
    assert_eq!(m.outputs["udp1"].state, OutputState::Sending);

    // destino aparece: conecta na próxima tentativa (espera de no máximo 4 s)
    let rx = Peer::receiver(&format!("srt://:{sp}?mode=listener"), Some(PASS), None);
    assert!(metrics(&mut c, 12.0, |m| m.outputs["srt1"].state
        == OutputState::Connected)
    .is_some());

    // destino cai: RECONECTANDO + alarme, UDP segue enviando
    drop(rx);
    let t_drop = Instant::now();
    let raised =
        channel_event(&mut c, 8.0, "alarm_raised", Some("SRT_DESCONECTADO")).expect("alarme");
    assert_eq!(raised["output_id"], "srt1");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_eq!(m.outputs["srt1"].state, OutputState::Reconnecting);
    assert!(
        m.outputs["udp1"].bitrate_kbps > 1500.0,
        "UDP afetado: {:?}",
        m.outputs["udp1"]
    );

    // volta: reconecta sozinho e fecha o alarme
    std::thread::sleep(Duration::from_secs(2));
    let rx = Peer::receiver(&format!("srt://:{sp}?mode=listener"), Some(PASS), None);
    let cleared = channel_event(&mut c, 15.0, "alarm_cleared", Some("SRT_DESCONECTADO"));
    assert!(
        cleared.is_some(),
        "não reconectou em {:?}",
        t_drop.elapsed()
    );
    std::thread::sleep(Duration::from_secs(2));
    assert!(rx.len() > 100_000, "sem dados depois de reconectar");

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn passphrase_errada_no_destino_abre_falha_de_autenticacao() {
    let _g = serial();
    let sp = srt_port();
    let _rx = Peer::receiver(
        &format!("srt://:{sp}?mode=listener"),
        Some("outra-senha-qualquer"),
        None,
    );
    let (cfg, _) = with_output("srt-auth", srt_output("srt1", "caller", sp, json!({})));
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    let a = channel_event(&mut c, 20.0, "alarm_raised", Some("SRT_FALHA_AUTENTICACAO"))
        .expect("alarme de autenticação");
    let msg = a["message"].as_str().unwrap();
    assert!(msg.contains("passphrase"), "{msg}");
    // o segredo nunca aparece na mensagem
    assert!(!msg.contains(PASS) && !msg.contains("outra-senha"), "{msg}");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_ne!(m.outputs["srt1"].state, OutputState::Connected);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn saida_listener_confere_stream_id_registra_o_ip_e_recusa_segundo_caller() {
    let _g = serial();
    let sp = srt_port();
    let (cfg, _) = with_output(
        "srt-listen",
        srt_output(
            "srt1",
            "listener",
            sp,
            json!({"stream_id": "embratel", "allowed_sources": ["127.0.0.0/8"]}),
        ),
    );
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert_eq!(m.outputs["srt1"].state, OutputState::Idle);

    let uri = format!("srt://127.0.0.1:{sp}?mode=caller");
    let bad = Peer::receiver(&uri, Some(PASS), Some("outro"));
    let rej = channel_event(&mut c, 6.0, "srt_peer_rejected", None).expect("recusa");
    assert_eq!(rej["stream_id"], "outro");
    assert_eq!(rej["ip"], "127.0.0.1");
    drop(bad);

    let good = Peer::receiver(&uri, Some(PASS), Some("embratel"));
    let ev = channel_event(&mut c, 6.0, "srt_peer_connected", None).expect("conexão");
    assert_eq!(ev["ip"], "127.0.0.1");
    let m = metrics(&mut c, 4.0, |m| {
        m.outputs["srt1"].state == OutputState::Connected
    })
    .unwrap();
    assert_eq!(m.outputs["srt1"].peer.as_deref(), Some("127.0.0.1"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(good.len() > 100_000);

    // segundo caller: recusado (allow_multiple_callers = false)
    let _second = Peer::receiver(&uri, Some(PASS), Some("embratel"));
    let rej = channel_event(&mut c, 6.0, "srt_peer_rejected", None).expect("segundo recusado");
    assert!(
        rej["reason"].as_str().unwrap().contains("já existe"),
        "{rej}"
    );

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}
