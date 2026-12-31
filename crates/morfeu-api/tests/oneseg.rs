//! Programa 1seg (PIP) pela API: o canal com `config.oneseg` entra duas vezes no MPTS
//! (principal e 1seg), com as saídas internas certas, e o MPTS sai com os dois serviços
//! nos PIDs da tabela da Hitachi, como o Kyrion manda hoje.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

mod common;

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use common::*;
use serde_json::{json, Value};

/// Canal como o "TV Atalaia HD" do Kyrion: principal 273/274 e 1seg 641/643 (PMT 8136).
fn channel() -> Value {
    json!({
        "name": "TV Atalaia HD", "type": "encoder",
        "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360,
                      "fps": "30000/1001", "bitrate_kbps": 1200, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 274}],
            "ts": {"service_id": 8224, "pmt_pid": 257, "pcr_pid": 273, "video_pid": 273,
                   "mux_rate_kbps": 2000, "isdb_tb": true},
            "oneseg": {"video_bitrate_kbps": 289, "audio_bitrate_kbps": 32, "service_id": 8248,
                       "service_name": "TV Atalaia 1SEG", "pmt_pid": 8136, "video_pid": 641,
                       "audio_pid": 643, "mux_rate_kbps": 600}},
        "outputs": []
    })
}

fn pid(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canal_com_1seg_entra_duas_vezes_no_mpts() {
    let app = TestApp::new().await;
    let admin = app.admin().await;

    // saída do 1seg num canal sem 1seg: recusada com o campo
    let mut sem = channel();
    sem["config"].as_object_mut().unwrap().remove("oneseg");
    sem["outputs"] = json!([{"name": "1seg", "kind": "udp", "program": "oneseg",
                             "udp": {"address": "127.0.0.1", "port": 5999}}]);
    let r = app.post("/api/v1/channels", sem.clone(), &admin).await;
    r.expect(422);
    assert!(r.text.contains("outputs[0].program"), "{}", r.text);

    let c = app.post("/api/v1/channels", channel(), &admin).await;
    c.expect(201);
    assert_eq!(c.json["config"]["oneseg"]["pmt_pid"], 8136);
    let id = c.json["id"].as_str().unwrap().to_string();
    let other = app.post("/api/v1/channels", sem_saida(sem), &admin).await;
    other.expect(201);
    let other = other.json["id"].as_str().unwrap().to_string();

    // 1seg de canal que não tem: recusado na prévia
    let r = app
        .post(
            "/api/v1/muxes/preview",
            json!({"members": [{"channel_id": id}, {"channel_id": other, "program": "oneseg"}]}),
            &admin,
        )
        .await;
    assert_eq!(r.json["ok"], false, "{}", r.text);
    assert!(r.text.contains("não tem programa 1seg"), "{}", r.text);

    // prévia com os dois programas do mesmo canal, sem remapear
    let members = json!([{"channel_id": id, "service_name": "TV Atalaia HD"},
                         {"channel_id": id, "program": "oneseg", "service_name": "TV Atalaia 1SEG"}]);
    let r = app
        .post("/api/v1/muxes/preview", json!({"members": members}), &admin)
        .await;
    assert_eq!(r.json["ok"], true, "{}", r.text);
    let one = &r.json["services"][1];
    assert_eq!(one["program"], "oneseg");
    assert_eq!(one["service_id"], 8248);
    assert_eq!(one["service_type"], 192);
    assert_eq!(one["pmt_pid"], 8136);
    assert_eq!(one["streams"][1]["out_pid"], 641);
    assert_eq!(one["streams"][1]["component_tag"], 0x81);

    let out = UdpSocket::bind("127.0.0.1:0").unwrap();
    out.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let m = app
        .post(
            "/api/v1/muxes",
            json!({"name": "Para o ISMUX", "mux_rate_kbps": 4000,
                   "output": {"address": "127.0.0.1", "port": out.local_addr().unwrap().port()},
                   "members": members}),
            &admin,
        )
        .await;
    m.expect(201);
    assert_eq!(m.json["members"][1]["program"], "oneseg");
    let mux = m.json["id"].as_str().unwrap().to_string();

    // o canal ganhou as duas saídas internas, uma de cada programa
    let ch = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    let outs = ch.json["outputs"].as_array().unwrap();
    assert_eq!(outs.len(), 2, "{}", ch.text);
    assert!(outs.iter().any(|o| o["program"] == "oneseg"), "{}", ch.text);
    assert!(
        outs.iter().any(|o| o.get("program").is_none()),
        "{}",
        ch.text
    );

    // tirar o 1seg do canal com ele no MPTS: recusado
    let mut cfg = ch.json["config"].clone();
    cfg.as_object_mut().unwrap().remove("oneseg");
    let Auth::Session(s) = &admin else { panic!() };
    let req = axum::http::Request::builder()
        .method(axum::http::Method::PATCH)
        .uri(format!("/api/v1/channels/{id}"))
        .header("cookie", &s.cookie)
        .header("x-morfeu-csrf", &s.csrf)
        .header("if-match", format!("\"{}\"", ch.json["version"]))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(json!({"config": cfg}).to_string()))
        .unwrap();
    let r = app.send(req).await;
    assert_eq!(r.status, 422, "{}", r.text);

    app.post(
        &format!("/api/v1/channels/{id}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    app.post(
        &format!("/api/v1/muxes/{mux}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    let end = Instant::now() + Duration::from_secs(10);
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65_536];
    while Instant::now() < end {
        if let Ok(n) = out.recv(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
    }
    let pids: std::collections::BTreeSet<u16> = got
        .chunks_exact(188)
        .filter(|p| p[0] == 0x47)
        .map(pid)
        .collect();
    for want in [0, 0x11, 257, 273, 274, 8136, 641, 643] {
        assert!(pids.contains(&want), "PID {want} ausente: {pids:?}");
    }
}

fn sem_saida(mut v: Value) -> Value {
    v["outputs"] = json!([]);
    v["name"] = json!("Outro");
    v["input"]["sdi_port_id"] = json!("decklink:0:1");
    v
}
