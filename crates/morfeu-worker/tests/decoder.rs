//! Canal decoder de ponta a ponta em emulação (marcos M6 e M7): entrada SRT e UDP,
//! formato detectado, seleção de serviço, queda e volta da entrada, codec não
//! suportado e erros de continuidade.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value,
    clippy::cast_precision_loss,
    clippy::too_many_lines
)]

mod common;

use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use morfeu_proto::ipc::{Event, Metrics, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_proto::worker::WorkerConfig;
use morfeu_worker::runtime::{self, Exit};
use serde_json::{json, Value};

static NET_PORT: AtomicU16 = AtomicU16::new(19_400);
const PASS: &str = "senha-de-teste-1234";

fn net_port() -> u16 {
    NET_PORT.fetch_add(1, Ordering::SeqCst)
}

/// Canal decoder com saída SDI emulada no formato pedido.
fn decoder(tag: &str, input: Value, sdi_format: &str) -> WorkerConfig {
    let (mut cfg, _) = config(tag, |v| {
        v["spec"]["type"] = json!("decoder");
        v["spec"]["input"] = input;
        v["spec"]["outputs"] = json!([{"id": "sdi1", "name": "Switcher", "kind": "sdi",
            "sdi": {"sdi_port_id": "decklink:0:3", "format": sdi_format}}]);
    });
    cfg.secrets
        .insert("input.srt.passphrase".into(), PASS.into());
    cfg
}

fn srt_listener_input(port: u16) -> Value {
    json!({"kind": "srt", "srt": {"mode": "listener", "port": port, "latency_ms": 80,
        "stream_id": "externa1", "passphrase": {"value": PASS}}})
}

/// Transmissor de teste: um ou mais programas num TS, enviado por SRT ou UDP.
struct Sender(gst::Pipeline);

impl Sender {
    /// `programs`: (Service ID, largura, altura). `sink`: elemento de saída já configurado.
    fn start(programs: &[(i32, i32, i32)], video: &str, sink: gst::Element) -> Self {
        gst::init().unwrap();
        let p = gst::Pipeline::new();
        let mux = gst::ElementFactory::make("mpegtsmux")
            .property("alignment", 7i32)
            .build()
            .unwrap();
        let mut map = gst::Structure::builder("program_map");
        for (i, (sid, _, _)) in programs.iter().enumerate() {
            let vpid = 0x100 + 0x10 * i32::try_from(i).unwrap();
            map = map
                .field(format!("sink_{vpid}"), *sid)
                .field(format!("sink_{}", vpid + 1), *sid);
        }
        mux.set_property("prog-map", map.build());
        p.add_many([&mux, &sink]).unwrap();
        mux.link(&sink).unwrap();
        for (i, (_, w, h)) in programs.iter().enumerate() {
            let vpid = 0x100 + 0x10 * i32::try_from(i).unwrap();
            let src = gst::ElementFactory::make("videotestsrc")
                .property("is-live", true)
                .build()
                .unwrap();
            let caps = gst::ElementFactory::make("capsfilter")
                .property(
                    "caps",
                    gst::Caps::builder("video/x-raw")
                        .field("width", *w)
                        .field("height", *h)
                        .field("framerate", gst::Fraction::new(30000, 1001))
                        .field("format", "I420")
                        .build(),
                )
                .build()
                .unwrap();
            let enc: Vec<gst::Element> = if video == "h265" {
                vec![
                    gst::ElementFactory::make("x265enc")
                        .property_from_str("tune", "zerolatency")
                        .property_from_str("speed-preset", "ultrafast")
                        .property("bitrate", 600u32)
                        .property("key-int-max", 30i32)
                        .build()
                        .unwrap(),
                    gst::ElementFactory::make("h265parse").build().unwrap(),
                ]
            } else if video == "mpeg2" {
                vec![
                    gst::ElementFactory::make("avenc_mpeg2video")
                        .property("bitrate", 1_500_000i32)
                        .build()
                        .unwrap(),
                    gst::ElementFactory::make("mpegvideoparse").build().unwrap(),
                ]
            } else if video == "mpeg4" {
                vec![
                    gst::ElementFactory::make("avenc_mpeg4").build().unwrap(),
                    gst::ElementFactory::make("mpeg4videoparse")
                        .build()
                        .unwrap(),
                ]
            } else {
                vec![
                    gst::ElementFactory::make("x264enc")
                        .property_from_str("tune", "zerolatency")
                        .property_from_str("speed-preset", "ultrafast")
                        .property("bitrate", 800u32)
                        .property("key-int-max", 30u32)
                        .build()
                        .unwrap(),
                    gst::ElementFactory::make("h264parse").build().unwrap(),
                ]
            };
            let q = gst::ElementFactory::make("queue").build().unwrap();
            let mut chain = vec![src, caps];
            chain.extend(enc);
            chain.push(q);
            p.add_many(&chain).unwrap();
            gst::Element::link_many(&chain).unwrap();
            let pad = mux.request_pad_simple(&format!("sink_{vpid}")).unwrap();
            chain
                .last()
                .unwrap()
                .static_pad("src")
                .unwrap()
                .link(&pad)
                .unwrap();

            let asrc = gst::ElementFactory::make("audiotestsrc")
                .property("is-live", true)
                .build()
                .unwrap();
            let aenc = gst::ElementFactory::make("avenc_aac").build().unwrap();
            let aq = gst::ElementFactory::make("queue").build().unwrap();
            let conv = gst::ElementFactory::make("audioconvert").build().unwrap();
            p.add_many([&asrc, &conv, &aenc, &aq]).unwrap();
            gst::Element::link_many([&asrc, &conv, &aenc, &aq]).unwrap();
            let apad = mux
                .request_pad_simple(&format!("sink_{}", vpid + 1))
                .unwrap();
            aq.static_pad("src").unwrap().link(&apad).unwrap();
        }
        p.set_state(gst::State::Playing).unwrap();
        Self(p)
    }

    fn srt(port: u16, stream_id: &str) -> gst::Element {
        gst::ElementFactory::make("srtsink")
            .property("uri", format!("srt://127.0.0.1:{port}?mode=caller"))
            .property("streamid", stream_id)
            .property("passphrase", PASS)
            .property_from_str("pbkeylen", "32")
            .property("latency", 80i32)
            .property("wait-for-connection", false)
            .property("sync", false)
            .build()
            .unwrap()
    }

    fn udp(port: u16) -> gst::Element {
        gst::ElementFactory::make("udpsink")
            .property("host", "127.0.0.1")
            .property("port", i32::from(port))
            .property("sync", true)
            .build()
            .unwrap()
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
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

fn alarm(c: &mut Ipc, secs: f64, code: &str) -> Option<Value> {
    let m = c.until(secs, |m| {
        matches!(&m.body, WorkerMessage::Event(Event::Channel { kind, data })
            if kind == "alarm_raised" && data["code"] == code)
    })?;
    let WorkerMessage::Event(Event::Channel { data, .. }) = m.body else {
        unreachable!()
    };
    Some(data)
}

#[test]
fn entrada_srt_listener_entra_no_ar_cai_para_o_slate_e_volta_sozinha() {
    let _g = serial();
    let port = net_port();
    let cfg = decoder("dec-srt", srt_listener_input(port), "720p50");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    // sem caller: canal no ar com slate, sem entrada
    assert!(c.wait_state(ChannelState::NoInput, 10.0));
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(
        (m.fps - 50.0).abs() < 5.0,
        "saída sem sinal não pode parar: {} qps",
        m.fps
    );

    // caller conecta: NO_AR em até 3 s (US-3.2)
    let t = Instant::now();
    let tx = Sender::start(&[(1, 640, 360)], "h264", Sender::srt(port, "externa1"));
    assert!(c.wait_state(ChannelState::OnAir, 8.0), "não entrou no ar");
    let up = t.elapsed();
    assert!(up < Duration::from_secs(4), "demorou {up:?}");
    let m = metrics(&mut c, 4.0, |m| m.input_format.is_some()).expect("formato");
    assert_eq!(m.input_format.as_deref(), Some("640x360p29.97"));
    assert!(m.input_bitrate_kbps.unwrap_or(0.0) > 300.0, "{m:?}");
    assert_eq!(m.input_peer.as_deref(), Some("127.0.0.1"));
    assert!(m.input_srt.is_some());
    // depois da troca de fonte, a cadência da saída se estabiliza em 50 qps
    let fps: Vec<f64> = (0..4)
        .filter_map(|_| metrics(&mut c, 2.0, |_| true))
        .map(|m| m.fps)
        .collect();
    let last = fps.last().copied().unwrap_or(0.0);
    assert!((last - 50.0).abs() < 3.0, "saída em 720p50: {fps:?} qps");
    assert_eq!(m.cc_errors, 0);
    assert!(cfg.thumbnail_path().exists());

    // queda: SEM_ENTRADA em até 1 s, saída continua
    drop(tx);
    let t = Instant::now();
    assert!(c.wait_state(ChannelState::NoInput, 3.0));
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    let fps: Vec<f64> = (0..3)
        .filter_map(|_| metrics(&mut c, 2.0, |_| true))
        .map(|m| m.fps)
        .collect();
    assert!(
        fps.iter().skip(1).all(|f| (f - 50.0).abs() < 3.0),
        "{fps:?} qps durante a queda (congelado e slate)"
    );

    // o kit reconecta: volta sozinho
    let _tx = Sender::start(&[(1, 640, 360)], "h264", Sender::srt(port, "externa1"));
    assert!(c.wait_state(ChannelState::OnAir, 8.0), "não voltou");

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn stream_id_errado_na_entrada_e_recusado() {
    let _g = serial();
    let port = net_port();
    let cfg = decoder("dec-sid", srt_listener_input(port), "720p50");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::NoInput, 10.0));
    let _tx = Sender::start(&[(1, 320, 180)], "h264", Sender::srt(port, "intruso"));
    let a = alarm(&mut c, 6.0, "SRT_FALHA_AUTENTICACAO").expect("alarme");
    assert!(a["message"].as_str().unwrap().contains("Stream ID"), "{a}");
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(!m.input_present);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn entrada_udp_mpts_decodifica_o_servico_escolhido() {
    let _g = serial();
    let port = net_port();
    let input =
        json!({"kind": "udp", "service_id": 2, "udp": {"address": "127.0.0.1", "port": port}});
    let cfg = decoder("dec-mpts", input, "720p50");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    let _tx = Sender::start(&[(1, 640, 360), (2, 320, 180)], "h264", Sender::udp(port));
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let m = metrics(&mut c, 4.0, |m| m.input_format.is_some()).unwrap();
    assert_eq!(
        m.input_format.as_deref(),
        Some("320x180p29.97"),
        "serviço errado"
    );
    assert!(
        m.audio_peak_dbfs[0] > -60.0,
        "áudio do serviço: {:?}",
        m.audio_peak_dbfs
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn saida_1080i_entrelacada_a_partir_de_fonte_progressiva() {
    let _g = serial();
    let port = net_port();
    let input = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port}});
    let cfg = decoder("dec-1080i", input, "1080i59.94");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    let _tx = Sender::start(&[(1, 320, 180)], "h264", Sender::udp(port));
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    // quadros entrelaçados: 29,97 por segundo (59,94 campos)
    let m = metrics(&mut c, 6.0, |m| (m.fps - 29.97).abs() < 3.0);
    assert!(m.is_some(), "saída 1080i fora da cadência");
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn codec_nao_suportado_abre_alarme_e_mantem_o_slate() {
    let _g = serial();
    let port = net_port();
    let input = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port}});
    let cfg = decoder("dec-codec", input, "720p50");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    // VP9 não cabe em TS no GStreamer; MPEG-4 Part 2 cumpre o papel de codec fora da lista
    let _tx = Sender::start(&[(1, 320, 180)], "mpeg4", Sender::udp(port));
    let a = alarm(&mut c, 8.0, "CODEC_NAO_SUPORTADO").expect("alarme");
    assert!(
        a["message"].as_str().unwrap().contains("MPEG-4 Part 2"),
        "{a}"
    );
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(!m.input_present);
    assert!(m.fps > 40.0, "slate parado: {}", m.fps);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn pacotes_perdidos_na_rede_contam_erros_de_continuidade() {
    let _g = serial();
    let port = net_port();
    let input = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port}});
    let cfg = decoder("dec-cc", input, "720p50");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    // perde ~2% dos datagramas (7 pacotes TS cada) no caminho
    let lossy = gst::ElementFactory::make("bin").build().unwrap();
    let bin = lossy.downcast_ref::<gst::Bin>().unwrap();
    let id = gst::ElementFactory::make("identity")
        .property("drop-probability", 0.02f32)
        .build()
        .unwrap();
    let udp = Sender::udp(port);
    bin.add_many([&id, &udp]).unwrap();
    id.link(&udp).unwrap();
    bin.add_pad(&gst::GhostPad::with_target(&id.static_pad("sink").unwrap()).unwrap())
        .unwrap();
    let _tx = Sender::start(&[(1, 320, 180)], "h264", lossy);
    assert!(alarm(&mut c, 10.0, "TS_ERROS_CC").is_some());
    let m = metrics(&mut c, 3.0, |_| true).unwrap();
    assert!(m.cc_errors > 0);
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn decodifica_hevc_e_mpeg2() {
    let _g = serial();
    for codec in ["h265", "mpeg2"] {
        let port = net_port();
        let input = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port}});
        let cfg = decoder(&format!("dec-{codec}"), input, "720p50");
        let h = runtime::start(&cfg).unwrap();
        let mut c = Ipc::connect(&h.socket);
        let _tx = Sender::start(&[(1, 320, 180)], codec, Sender::udp(port));
        assert!(
            c.wait_state(ChannelState::OnAir, 10.0),
            "{codec} não entrou no ar"
        );
        let m = metrics(&mut c, 4.0, |m| m.input_format.is_some()).unwrap();
        assert_eq!(m.input_format.as_deref(), Some("320x180p29.97"), "{codec}");
        h.request_shutdown();
        assert_eq!(h.wait(), Exit::Stopped);
    }
}

#[test]
fn hls_a_quente_com_a_externa_no_ar() {
    let _g = serial();
    let port = net_port();
    let (mut cfg, _) = config("dec-hls-ar", |v| {
        v["spec"]["type"] = json!("decoder");
        v["spec"]["input"] = srt_listener_input(port);
        v["spec"]["outputs"] = json!([
            {"id": "sdi1", "name": "Switcher", "kind": "sdi",
             "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}},
            {"id": "iris", "name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 4,
             "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 900},
                            {"width": 320, "height": 180, "bitrate_kbps": 300}]}}]);
    });
    cfg.secrets
        .insert("input.srt.passphrase".into(), PASS.into());
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    let _tx = Sender::start(&[(1, 320, 180)], "h264", Sender::srt(port, "externa1"));
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    std::thread::sleep(Duration::from_secs(3));
    for round in 0..3 {
        let id = format!("mon{round}");
        let out: morfeu_proto::io::Output = serde_json::from_value(json!(
            {"id": id, "name": id, "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 3,
             "renditions": [{"width": 320, "height": 180, "bitrate_kbps": 300}]}}))
        .unwrap();
        let t = Instant::now();
        c.send(
            &format!("a{round}"),
            morfeu_proto::ipc::Command::AddOutput {
                output: out,
                secrets: std::collections::BTreeMap::new(),
            },
        );
        let r = c.until(10.0, |m| m.id.as_deref() == Some(&format!("a{round}")));
        assert!(
            r.is_some(),
            "rodada {round}: sem resposta em {:?}",
            t.elapsed()
        );
        std::thread::sleep(Duration::from_secs(2));
        c.send(
            &format!("r{round}"),
            morfeu_proto::ipc::Command::RemoveOutput { output_id: id },
        );
        let r = c.until(10.0, |m| m.id.as_deref() == Some(&format!("r{round}")));
        assert!(r.is_some(), "rodada {round}: remoção sem resposta");
        eprintln!("rodada {round}: adição respondida, {:?}", t.elapsed());
    }
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}
