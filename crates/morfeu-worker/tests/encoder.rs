//! Testes de ponta a ponta do worker encoder em modo emulação (marco M4).
//!
//! Cada teste põe um canal no ar de verdade, captura o UDP e confere o TS.
//! Os testes rodam um de cada vez (trava global) para não disputar a CPU.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::cast_precision_loss)]

mod common;

use std::net::UdpSocket;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use morfeu_proto::ipc::{Command, Event, Reply, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit, StartError};
use serde_json::json;

// ------------------------------------------------------------ testes

#[test]
fn canal_no_ar_gera_ts_conforme_com_programa_e_pids_configurados() {
    let _g = serial();
    let (cfg, port) = config("conforme", |_| {});

    let ts = run_and_capture(&cfg, port, 1.0, 6.0);

    let r = tr101290(&ts, "conforme");
    assert_eq!(r["ok"], true, "{r:#}");
    let p = program(&ts);
    assert_eq!(p.number, 7);
    assert_eq!(p.pmt_pid, 4096);
    assert_eq!(p.pcr_pid, 257);
    assert_eq!(
        p.streams,
        vec![(0x1B, 257), (0x0F, 258)],
        "H.264 no 257 e AAC no 258"
    );
}

#[test]
fn video_sai_em_high_4_2_0_progressivo() {
    let _g = serial();
    let (cfg, port) = config("perfil", |_| {});
    let ts = run_and_capture(&cfg, port, 1.0, 3.0);
    assert_eq!(
        sps(&ts, 257),
        (100, 1, 1),
        "High (100), 4:2:0 (1), progressivo (1)"
    );
}

#[test]
fn entrelacado_480i_sai_codificado_por_campos_e_conforme() {
    let _g = serial();
    let (cfg, port) = config("entrelacado", |v| {
        let video = &mut v["spec"]["config"]["video"];
        video["width"] = json!(720);
        video["height"] = json!(480);
        video["scan"] = json!("interlaced");
    });
    let ts = run_and_capture(&cfg, port, 1.0, 4.0);
    assert_eq!(
        sps(&ts, 257),
        (100, 1, 0),
        "frame_mbs_only_flag = 0: codificação entrelaçada"
    );
    assert_eq!(tr101290(&ts, "entrelacado")["ok"], true);
}

#[test]
fn taxa_do_ts_e_constante() {
    let _g = serial();
    let (cfg, port) = config("cbr", |_| {});
    let ts = run_and_capture(&cfg, port, 1.0, 6.0);
    let r = tr101290(&ts, "cbr");
    let dur = r["duration_s"].as_f64().unwrap();
    let kbps = r["packets"].as_f64().unwrap() * 188.0 * 8.0 / dur / 1000.0;
    assert!(
        (kbps - 2000.0).abs() < 2000.0 * 0.02,
        "taxa medida {kbps:.1} kbit/s"
    );
}

#[test]
fn ipc_responde_ping_e_publica_estado_e_metricas() {
    let _g = serial();
    let (cfg, port) = config("ipc", |_| {});
    let sock = UdpSocket::bind(("127.0.0.1", port)).unwrap(); // evita ICMP de porta fechada
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);

    assert!(c.wait_state(ChannelState::OnAir, 5.0), "não entrou no ar");
    c.send("p1", Command::Ping);
    let pong = c
        .until(2.0, |m| m.id.as_deref() == Some("p1"))
        .expect("pong");
    assert_eq!(pong.body, WorkerMessage::Reply(Reply::Pong));

    // a 2ª métrica já tem um período inteiro de medição
    let mut seen = 0;
    let m = c
        .until(4.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_))) && {
                seen += 1;
                seen == 2
            }
        })
        .expect("métricas");
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert!((m.fps - 29.97).abs() < 3.0, "fps {}", m.fps);
    assert!(m.input_present);
    let out = &m.outputs["udp1"];
    assert!(
        (out.bitrate_kbps - 2000.0).abs() < 300.0,
        "saída {} kbit/s",
        out.bitrate_kbps
    );
    assert!(
        m.audio_peak_dbfs[0] > -30.0 && m.audio_peak_dbfs[0] < 0.0,
        "pico {}",
        m.audio_peak_dbfs[0]
    );

    c.send(
        "x",
        Command::Splice {
            direction: morfeu_proto::ipc::SpliceDirection::Out,
            duration_ms: None,
            event_id: 1,
            preroll_ms: None,
            auto_return: None,
        },
    );
    let r = c.until(2.0, |m| m.id.as_deref() == Some("x")).unwrap();
    // canal sem SCTE ligado
    assert!(
        matches!(r.body, WorkerMessage::Reply(Reply::Error { ref code, .. }) if code == "SCTE_DISABLED")
    );

    c.send("s", Command::Shutdown);
    assert_eq!(h.wait(), Exit::Stopped);
    assert!(
        !cfg.socket_path().exists(),
        "socket removido no encerramento"
    );
    drop(sock);
}

#[test]
fn queda_de_entrada_congela_vai_para_o_slate_e_volta_sem_quebrar_o_ts() {
    let _g = serial();
    let (cfg, port) = config("queda", |_| {});
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 5.0));

    let cap = capture(port, 5.0);
    thread::sleep(Duration::from_millis(500));
    let t0 = Instant::now();
    c.send("q", Command::EmulateInput { present: false });
    assert!(
        c.wait_state(ChannelState::NoInput, 2.0),
        "não detectou a queda"
    );
    let to_no_input = t0.elapsed();
    thread::sleep(Duration::from_secs(2)); // congelamento (500 ms) e depois slate
    let t1 = Instant::now();
    c.send("v", Command::EmulateInput { present: true });
    assert!(c.wait_state(ChannelState::OnAir, 2.0), "não voltou");
    let back = t1.elapsed();
    let ts = cap.join().unwrap();

    assert!(
        to_no_input < Duration::from_secs(1),
        "troca em {to_no_input:?} (meta ≤ 1 s)"
    );
    assert!(back < Duration::from_millis(500), "volta em {back:?}");
    let r = tr101290(&ts, "queda");
    assert_eq!(r["ok"], true, "TS quebrou durante a queda: {r:#}");

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn miniatura_jpeg_e_gerada_e_atualizada() {
    let _g = serial();
    let (cfg, _) = config("miniatura", |_| {});
    let h = runtime::start(&cfg).unwrap();
    thread::sleep(Duration::from_secs(3));
    let path = cfg.thumbnail_path();
    let a = std::fs::read(&path).expect("miniatura");
    let t_a = std::fs::metadata(&path).unwrap().modified().unwrap();
    thread::sleep(Duration::from_secs(2));
    let t_b = std::fs::metadata(&path).unwrap().modified().unwrap();
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);

    assert_eq!(&a[..2], &[0xFF, 0xD8], "JPEG");
    assert!(a.len() > 500);
    assert!(t_b > t_a, "miniatura não foi atualizada");
}

#[test]
fn he_aac_v1_e_v2_no_ar_com_o_plugin_fdkaac() {
    let _g = serial();
    for (codec, kbps, profile) in [("he_aac_v1", 64, "HE-AAC"), ("he_aac_v2", 32, "HE-AACv2")] {
        let (he, port) = config(&format!("heaac-{codec}"), |v| {
            v["spec"]["config"]["audio"][0]["codec"] = json!(codec);
            v["spec"]["config"]["audio"][0]["bitrate_kbps"] = json!(kbps);
        });
        gstreamer::init().unwrap();
        if gstreamer::ElementFactory::find("fdkaacenc").is_none() {
            // sem o plugin (packaging/fdkaac/build.sh), o erro diz o que falta
            let err = runtime::start(&he).unwrap_err();
            assert!(matches!(err, StartError::Build(_)));
            assert!(err.to_string().contains("fdkaacenc"), "{err}");
            continue;
        }
        let rx = capture(port, 4.0);
        let h = runtime::start(&he).unwrap();
        let ts = rx.join().unwrap();
        h.request_shutdown();
        assert_eq!(h.wait(), Exit::Stopped);
        let r = tr101290(&ts, codec);
        assert_eq!(r["ok"], true, "{r:#}");
        match ffprobe_audio_profile(&ts, codec) {
            Some(got) => assert_eq!(got, profile, "{codec}"),
            None => eprintln!("ffprobe ausente: perfil {profile} não conferido"),
        }
    }
}

/// Perfil do primeiro fluxo de áudio segundo o ffprobe (`None` se o ffprobe faltar).
fn ffprobe_audio_profile(ts: &[u8], tag: &str) -> Option<String> {
    let f = std::env::temp_dir().join(format!("morfeu-{}-{tag}-a.ts", std::process::id()));
    std::fs::write(&f, ts).unwrap();
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=profile",
            "-of",
            "csv=p=0",
        ])
        .arg(&f)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

#[test]
fn configuracoes_ainda_nao_suportadas_dao_erro_claro() {
    let _g = serial();
    // PCR em PID próprio passou a funcionar no Lote F; sem DeckLink segue sem suporte o
    // pass-through de áudio
    let (pt, _) = config("passthrough", |v| {
        v["spec"]["config"]["audio"][0]["codec"] = json!("passthrough");
    });
    assert!(runtime::start(&pt)
        .unwrap_err()
        .to_string()
        .contains("pass-through"));
}

#[test]
fn saida_ainda_nao_suportada_fica_em_erro_sem_derrubar_o_canal() {
    let _g = serial();
    // saída BISS sem a chave no worker: só ela fica em erro
    let (cfg, port) = config("biss", |v| {
        v["spec"]["outputs"].as_array_mut().unwrap().push(json!(
            {"id": "biss1", "name": "BISS", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 9999},
             "biss": {"mode": "1", "key": {"value": "0123456789ab"}}}));
    });
    let _sock = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 5.0));
    let m = c
        .until(3.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_)))
        })
        .unwrap();
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert_eq!(
        m.outputs["biss1"].state,
        morfeu_proto::ipc::OutputState::Error
    );
    assert_eq!(
        m.outputs["udp1"].state,
        morfeu_proto::ipc::OutputState::Sending
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

/// ADR-006: o mux não pode travar em nenhuma combinação permitida pela validação.
#[test]
fn matriz_do_mux_adr006_nao_trava_e_gera_ts_conforme() {
    let _g = serial();
    for (i, (video, mux)) in [(800u32, 1100u32), (1500, 1900), (3000, 3600), (4000, 4700)]
        .into_iter()
        .enumerate()
    {
        let tag = format!("matriz{i}");
        let (cfg, port) = config(&tag, |v| {
            v["spec"]["config"]["video"]["bitrate_kbps"] = json!(video);
            v["spec"]["config"]["ts"]["mux_rate_kbps"] = json!(mux);
            v["spec"]["config"]["audio"] = json!([]);
        });
        assert!(
            morfeu_core::validation::validate_channel(&cfg.spec).is_ok(),
            "{video}/{mux} deveria ser válido"
        );
        let ts = run_and_capture(&cfg, port, 0.8, 2.5);
        let r = tr101290(&ts, &tag);
        assert_eq!(r["ok"], true, "vídeo {video} / mux {mux}: {r:#}");
    }
}

#[test]
fn elementos_de_emulacao_estao_instalados() {
    let report = morfeu_worker::check_elements(morfeu_worker::REQUIRED_EMULATION).unwrap();
    assert!(report.missing.is_empty(), "ausentes: {:?}", report.missing);
}

#[test]
fn pipeline_sintetico_termina_com_eos() {
    morfeu_worker::run_smoke_pipeline(30).unwrap();
}
