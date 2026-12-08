//! Closed caption de ponta a ponta em emulação (marco M10): SEI A/53 no TS, presença e
//! alarme `CC_AUSENTE`, WebVTT no HLS e preservação no decoder.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::case_sensitive_file_extension_comparisons
)]

mod common;

use std::path::Path;
use std::process::Command as Proc;
use std::thread;
use std::time::{Duration, Instant};

use common::*;
use morfeu_proto::ipc::{Command, Event, Metrics, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::{json, Value};

fn with_cc(v: &mut Value, alarm_s: u32, webvtt: bool) {
    v["spec"]["config"]["captions"] =
        json!({"passthrough_608_708": true, "webvtt": webvtt, "absence_alarm_s": alarm_s});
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

fn channel_event(c: &mut Ipc, secs: f64, kind: &str, code: &str) -> bool {
    c.until(secs, |m| {
        matches!(&m.body, WorkerMessage::Event(Event::Channel { kind: k, data })
            if k == kind && data["code"] == code)
    })
    .is_some()
}

/// Texto das legendas do TS, lido pelo ffmpeg (`subcc`); `None` sem ffmpeg.
fn ffmpeg_captions(ts: &[u8], tag: &str) -> Option<String> {
    if Proc::new("ffmpeg").arg("-version").output().is_err() {
        eprintln!("ffmpeg ausente: verificação do SEI pulada");
        return None;
    }
    let f = std::env::temp_dir().join(format!("morfeu-cc-{}-{tag}.ts", std::process::id()));
    std::fs::write(&f, ts).unwrap();
    let out = Proc::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("movie={}[out0+subcc]", f.display()))
        .args(["-map", "0:s", "-f", "srt", "-"])
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&f);
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn legenda_vai_no_ts_como_sei_a53() {
    let _g = serial();
    let (cfg, port) = config("cc-sei", |v| with_cc(v, 0, false));
    let ts = run_and_capture(&cfg, port, 2.0, 6.0);
    if let Some(text) = ffmpeg_captions(&ts, "sei") {
        assert!(text.contains("MORFEU"), "sem legenda no TS:\n{text}");
    }
}

#[test]
fn sem_repasse_a_legenda_nao_sai() {
    let _g = serial();
    let (cfg, port) = config("cc-off", |v| {
        with_cc(v, 0, false);
        v["spec"]["config"]["captions"]["passthrough_608_708"] = json!(false);
    });
    let ts = run_and_capture(&cfg, port, 2.0, 5.0);
    if let Some(text) = ffmpeg_captions(&ts, "off") {
        assert!(!text.contains("MORFEU"), "legenda vazou:\n{text}");
    }
}

#[test]
fn presenca_e_alarme_cc_ausente() {
    let _g = serial();
    let (cfg, _) = config("cc-alarme", |v| with_cc(v, 2, false));
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    assert!(
        metrics(&mut c, 5.0, |m| m.captions_present).is_some(),
        "métrica sem legenda"
    );
    c.send("cc0", Command::EmulateCaptions { present: false });
    assert!(
        channel_event(&mut c, 6.0, "alarm_raised", "CC_AUSENTE"),
        "CC_AUSENTE não abriu"
    );
    assert!(metrics(&mut c, 3.0, |m| !m.captions_present).is_some());
    // quem conecta depois (a API reiniciou) recebe os alarmes já abertos
    let mut late = Ipc::connect(&h.socket);
    assert!(
        late.until(
            3.0,
            |m| matches!(&m.body, WorkerMessage::Event(Event::Channel { kind, data })
            if kind == "alarm_raised" && data["code"] == "CC_AUSENTE" && data["replay"] == true)
        )
        .is_some(),
        "alarme aberto não repassado ao cliente novo"
    );
    c.send("cc1", Command::EmulateCaptions { present: true });
    assert!(
        channel_event(&mut c, 5.0, "alarm_cleared", "CC_AUSENTE"),
        "CC_AUSENTE não fechou"
    );
    // sem sinal ao vivo (slate), legenda ausente não é alarme
    c.send("cc2", Command::EmulateCaptions { present: false });
    c.send("in0", Command::EmulateInput { present: false });
    assert!(!channel_event(&mut c, 4.0, "alarm_raised", "CC_AUSENTE"));
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn hls_ganha_legendas_webvtt() {
    let _g = serial();
    let (cfg, _) = config("cc-vtt", |v| {
        with_cc(v, 0, true);
        v["spec"]["outputs"].as_array_mut().unwrap().push(json!(
            {"id": "iris", "name": "Íris", "kind": "hls",
             "hls": {"segment_s": 2, "playlist_size": 10, "renditions": [
                 {"width": 640, "height": 360, "bitrate_kbps": 800}]}}));
    });
    let dir = cfg.hls_root().join("iris");
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    let end = Instant::now() + Duration::from_secs(15);
    let subs = dir.join("subs");
    loop {
        let p = read(&subs.join("index.m3u8"));
        if p.matches(".vtt").count() >= 3 {
            break;
        }
        assert!(Instant::now() < end, "playlist de legendas:\n{p}");
        thread::sleep(Duration::from_millis(300));
    }
    let master = read(&dir.join("master.m3u8"));
    assert!(master.contains("TYPE=SUBTITLES"), "{master}");
    assert!(master.contains("SUBTITLES=\"subs\""), "{master}");
    let playlist = read(&subs.join("index.m3u8"));
    let texts: Vec<String> = playlist
        .lines()
        .filter(|l| l.ends_with(".vtt"))
        .map(|l| read(&subs.join(l)))
        .collect();
    for t in &texts {
        assert!(t.starts_with("WEBVTT"), "{t}");
        assert!(t.contains("X-TIMESTAMP-MAP=MPEGTS:"), "{t}");
    }
    assert!(
        texts.iter().any(|t| t.contains("MORFEU")),
        "nenhuma deixa:\n{}",
        texts.join("\n---\n")
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
    assert!(read(&subs.join("index.m3u8")).contains("#EXT-X-ENDLIST"));
}

#[test]
fn decoder_preserva_a_legenda_recebida() {
    let _g = serial();
    // encoder emulado (com legenda) → UDP → decoder
    let (enc, port) = config("cc-enc", |v| with_cc(v, 0, false));
    let (mut dec, _) = config("cc-dec", |v| {
        with_cc(v, 0, false);
        v["spec"]["type"] = json!("decoder");
        v["spec"]["outputs"] = json!([{"id": "sdi1", "name": "Switcher", "kind": "sdi",
            "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p59.94"}}]);
    });
    dec.spec.input = serde_json::from_value(
        json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": port}}),
    )
    .unwrap();
    let e = runtime::start(&enc).unwrap();
    let d = runtime::start(&dec).unwrap();
    let mut c = Ipc::connect(&d.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    assert!(
        metrics(&mut c, 8.0, |m| m.input_present && m.captions_present).is_some(),
        "decoder não viu a legenda"
    );
    d.request_shutdown();
    assert_eq!(d.wait(), Exit::Stopped);
    e.request_shutdown();
    assert_eq!(e.wait(), Exit::Stopped);
}

#[test]
fn faixa_em_silencio_abre_e_fecha_audio_silencio() {
    // US-2.2: o worker sinaliza o silêncio; os 10 s ficam na regra da API (persistência)
    let _g = serial();
    let (cfg, _) = config("silencio", |v| with_cc(v, 0, false));
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 10.0));
    assert!(
        metrics(&mut c, 5.0, |m| m
            .audio_peak_dbfs
            .iter()
            .all(|p| *p > -30.0))
        .is_some(),
        "tom de teste sem nível"
    );
    assert!(
        !channel_event(&mut c, 2.0, "alarm_raised", "AUDIO_SILENCIO"),
        "abriu com áudio"
    );
    c.send("a0", Command::EmulateAudio { present: false });
    assert!(
        channel_event(&mut c, 5.0, "alarm_raised", "AUDIO_SILENCIO"),
        "AUDIO_SILENCIO não abriu"
    );
    c.send("a1", Command::EmulateAudio { present: true });
    assert!(
        channel_event(&mut c, 5.0, "alarm_cleared", "AUDIO_SILENCIO"),
        "AUDIO_SILENCIO não fechou"
    );
    // entrada perdida: o slate é silencioso, mas quem avisa é o ENTRADA_PERDIDA
    c.send("in0", Command::EmulateInput { present: false });
    std::thread::sleep(std::time::Duration::from_millis(300));
    c.send("a2", Command::EmulateAudio { present: false });
    assert!(!channel_event(
        &mut c,
        4.0,
        "alarm_raised",
        "AUDIO_SILENCIO"
    ));
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}
