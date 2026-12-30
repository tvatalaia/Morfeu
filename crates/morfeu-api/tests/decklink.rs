//! Detecção real das placas DeckLink em produção (Mini Recorder = entrada, Mini Monitor =
//! saída), com um `morfeu-worker decklink` de mentira.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use std::os::unix::fs::PermissionsExt;

use common::*;
use serde_json::{json, Value};

fn encoder(input: &str) -> Value {
    json!({
        "name": format!("PGM {input}"), "type": "encoder",
        "input": {"kind": "sdi", "sdi_port_id": input},
        "config": config(),
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19_500}}]
    })
}

fn decoder(sdi_out: &str, port: u16) -> Value {
    json!({
        "name": format!("Externa {sdi_out}"), "type": "decoder",
        "input": {"kind": "srt", "srt": {"mode": "listener", "port": port, "latency_ms": 120,
                  "passphrase": {"value": "senha-de-teste-1234"}}},
        "config": config(),
        "outputs": [{"name": "Switcher", "kind": "sdi", "sdi": {"sdi_port_id": sdi_out, "format": "1080i59.94"}}]
    })
}

fn config() -> Value {
    json!({
        "video": {"codec": "h264", "profile": "high", "width": 1920, "height": 1080, "scan": "interlaced",
                  "fps": "30000/1001", "bitrate_kbps": 12000, "gop_frames": 30},
        "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 192, "lang": "por", "pid": 258}],
        "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 15000}})
}

#[tokio::test]
async fn recorder_vira_entrada_e_monitor_vira_saida() {
    let d = std::env::temp_dir().join(format!("morfeu-decklink-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let bin = d.join("morfeu-worker");
    let answer = d.join("resposta.json");
    std::fs::write(
        &answer,
        json!({"plugin": true, "ports": [
            {"device": 0, "model": "DeckLink Mini Recorder", "input": true, "output": false,
             "persistent_id": 2_595_873_822_i64},
            {"device": 1, "model": "DeckLink Mini Monitor", "input": false, "output": true}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\n[ \"$1\" = decklink ] && cat '{}'\n",
            answer.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let b = bin.clone();
    let app = TestApp::with(move |c| {
        c.emulation = false;
        c.worker_bin = b;
    })
    .await;
    let admin = app.admin().await;

    let r = app
        .post("/api/v1/system/hardware/detect", json!({}), &admin)
        .await;
    r.expect(200);
    assert_eq!(r.json["probe"]["found"], 2, "{}", r.text);
    let ports = r.json["sdi_ports"].as_array().unwrap();
    assert_eq!(ports[0]["id"], "decklink:0:0");
    assert_eq!(ports[0]["model"], "DeckLink Mini Recorder");
    assert_eq!(
        (ports[0]["input"].clone(), ports[0]["output"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(
        (ports[1]["input"].clone(), ports[1]["output"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(ports[0]["persistent_id"], 2_595_873_822_i64);
    assert!(ports[1]["persistent_id"].is_null());

    // entrada pelo Monitor e saída pelo Recorder: recusado com o motivo
    let r = app
        .post("/api/v1/channels", encoder("decklink:1:0"), &admin)
        .await;
    r.expect(422);
    assert!(r.text.contains("WRONG_DIRECTION"), "{}", r.text);
    assert!(r.text.contains("só tem saída SDI"), "{}", r.text);
    let r = app
        .post("/api/v1/channels", decoder("decklink:0:0", 19_601), &admin)
        .await;
    r.expect(422);
    assert!(r.text.contains("só tem entrada SDI"), "{}", r.text);
    // Recorder na entrada e Monitor na saída: aceito
    app.post("/api/v1/channels", encoder("decklink:0:0"), &admin)
        .await
        .expect(201);
    app.post("/api/v1/channels", decoder("decklink:1:0", 19_602), &admin)
        .await
        .expect(201);

    // a placa some (driver desinstalado): a porta fica ausente, nada é apagado
    std::fs::write(&answer, json!({"plugin": true, "ports": []}).to_string()).unwrap();
    let r = app
        .post("/api/v1/system/hardware/detect", json!({}), &admin)
        .await;
    r.expect(200);
    assert_eq!(r.json["probe"]["found"], 0);
    assert!(r.json["sdi_ports"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["present"] == false));
    let _ = std::fs::remove_dir_all(&d);
}
