//! M14 pela API: presets (modelo e completo), canal a partir de preset, exportação e
//! importação com simulação, MPTS com remapeamento proposto e canal transcoder.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::many_single_char_names
)]

mod common;

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};

fn channel(name: &str, sdi: u8, udp_port: u16) -> Value {
    json!({
        "name": name, "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": format!("decklink:0:{sdi}")},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [
            {"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": udp_port}},
            {"name": "Nuvem", "kind": "srt", "srt": {"mode": "caller", "address": "200.1.2.3", "port": 9000,
              "latency_ms": 500, "passphrase": {"value": "segredo-da-externa-2026"}}}
        ]
    })
}

async fn create(app: &TestApp, auth: &Auth, body: Value) -> Value {
    let r = app.post("/api/v1/channels", body, auth).await;
    r.expect(201);
    r.json
}

async fn with_etag(
    app: &TestApp,
    auth: &Auth,
    m: Method,
    path: &str,
    body: Option<Value>,
    v: i64,
) -> Resp {
    let mut b = axum::http::Request::builder()
        .method(m)
        .uri(path)
        .header("x-real-ip", "10.0.0.50")
        .header("if-match", format!("\"{v}\""));
    if let Auth::Session(s) = auth {
        b = b
            .header("cookie", &s.cookie)
            .header("x-morfeu-csrf", &s.csrf);
    }
    let req = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(axum::body::Body::from(v.to_string())),
        None => b.body(axum::body::Body::empty()),
    }
    .unwrap();
    app.send(req).await
}

#[tokio::test]
async fn preset_modelo_e_canal_a_partir_dele() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let ch = create(&app, &admin, channel("Programa", 0, 15_100)).await;
    let id = ch["id"].as_str().unwrap();
    let op = app.user(&admin, "otavio", "operator").await;
    app.post(
        &format!("/api/v1/channels/{id}/actions/save-as-preset"),
        json!({"name": "X"}),
        &op,
    )
    .await
    .expect(403);

    let r = app
        .post(
            &format!("/api/v1/channels/{id}/actions/save-as-preset"),
            json!({"name": "Padrão SD", "is_template": true}),
            &admin,
        )
        .await;
    r.expect(201);
    assert!(
        !r.text.contains("segredo-da-externa"),
        "segredo no preset: {}",
        r.text
    );
    assert!(
        !r.text.contains("200.1.2.3") && !r.text.contains("15100"),
        "destino no modelo: {}",
        r.text
    );
    let body = &r.json["body"];
    assert_eq!(body["config"]["video"]["bitrate_kbps"], 1500);
    assert_eq!(body["outputs"][1]["srt"]["latency_ms"], 500);
    assert!(body["outputs"][0]["id"].is_null());
    let preset = r.json["id"].as_str().unwrap().to_string();
    assert_eq!(
        app.get("/api/v1/presets", &op).await.json["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // operador do canal: só escolhe a entrada e os destinos
    let incompleto = app
        .post(
            "/api/v1/channels",
            json!({"preset_id": preset, "name": "Novo", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:1"}}),
            &admin,
        )
        .await;
    incompleto.expect(422);
    assert!(incompleto.text.contains("address"), "{}", incompleto.text);
    let novo = app
        .post(
            "/api/v1/channels",
            json!({"preset_id": preset, "name": "Novo", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:1"},
                   "outputs": [{"udp": {"address": "239.1.1.1", "port": 5000}},
                               {"srt": {"address": "200.9.9.9", "port": 9100, "passphrase": {"value": "outra-senha-boa-2026"}}}]}),
            &admin,
        )
        .await;
    novo.expect(201);
    assert_eq!(novo.json["type"], "encoder");
    assert_eq!(novo.json["config"]["video"]["bitrate_kbps"], 1500);
    assert_eq!(novo.json["outputs"][0]["udp"]["address"], "239.1.1.1");
    assert_eq!(novo.json["outputs"][1]["srt"]["latency_ms"], 500);
    app.post(
        "/api/v1/channels",
        json!({"preset_id": "nao-existe", "name": "Y", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:2"}}),
        &admin,
    )
    .await
    .expect(422);

    // edição e exclusão com If-Match
    let pth = format!("/api/v1/presets/{preset}");
    with_etag(
        &app,
        &admin,
        Method::PATCH,
        &pth,
        Some(json!({"name": "Padrão SD 2"})),
        1,
    )
    .await
    .expect(200);
    with_etag(&app, &admin, Method::DELETE, &pth, None, 1)
        .await
        .expect(412);
    with_etag(&app, &admin, Method::DELETE, &pth, None, 2)
        .await
        .expect(204);
    let acts = app.audit_actions().await;
    for a in [
        "preset.create_from_channel",
        "preset.update",
        "preset.delete",
    ] {
        assert!(acts.contains(&a.to_string()), "{a}");
    }
}

#[tokio::test]
async fn preset_criado_direto_valida_a_configuracao() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let ch = channel("Base", 0, 15_101);
    let r = app
        .post(
            "/api/v1/presets",
            json!({"name": "Completo", "type": "encoder", "body": {"config": ch["config"], "outputs": ch["outputs"]}}),
            &admin,
        )
        .await;
    r.expect(201);
    assert!(!r.text.contains("segredo-da-externa"));
    // completo: guarda os destinos
    assert_eq!(r.json["body"]["outputs"][0]["udp"]["port"], 15_101);
    let bad = app
        .post(
            "/api/v1/presets",
            json!({"name": "Ruim", "type": "encoder", "body": {"config": {"video": {}}}}),
            &admin,
        )
        .await;
    bad.expect(422);
    app.post(
        "/api/v1/presets",
        json!({"name": "Completo", "type": "encoder", "body": {"config": ch["config"]}}),
        &admin,
    )
    .await
    .expect(422);
}

#[tokio::test]
async fn exporta_sem_segredos_e_importa_com_simulacao() {
    let a = TestApp::new().await;
    let admin = a.admin().await;
    create(&a, &admin, channel("Programa", 0, 15_102)).await;
    let mut ch = channel("Base", 0, 15_103);
    ch["outputs"] = json!([{"name": "Switcher", "kind": "sdi", "sdi": {"sdi_port_id": "decklink:9:9", "format": "720p59.94"}}]);
    a.post(
        "/api/v1/presets",
        json!({"name": "Decoder SDI", "type": "decoder", "body": {"config": ch["config"], "outputs": ch["outputs"]}}),
        &admin,
    )
    .await
    .expect(201);
    let ex = a.get("/api/v1/config/export", &admin).await;
    ex.expect(200);
    assert!(ex.headers["content-disposition"]
        .to_str()
        .unwrap()
        .contains("morfeu-config-"));
    assert!(!ex.text.contains("segredo-da-externa"), "segredo exportado");
    assert!(!ex.text.contains("last4"), "{}", ex.text);
    let doc = ex.json.clone();
    assert_eq!(doc["format"], "morfeu-config");
    assert_eq!(doc["channels"].as_array().unwrap().len(), 1);

    let b = TestApp::new().await;
    let admin_b = b.admin().await;
    let eng_b = b.user(&admin_b, "edu", "engineering").await;
    b.post("/api/v1/config/import", doc.clone(), &eng_b)
        .await
        .expect(403);
    let sim = b.post("/api/v1/config/import", doc.clone(), &admin_b).await;
    sim.expect(200);
    assert_eq!(sim.json["dry_run"], true);
    assert_eq!(sim.json["created"], 0);
    let items = sim.json["items"].as_array().unwrap();
    let preset = items.iter().find(|i| i["type"] == "preset").unwrap();
    assert_eq!(preset["action"], "create");
    assert!(preset["messages"][0]
        .as_str()
        .unwrap()
        .contains("decklink:9:9"));
    // o canal tinha uma saída SRT com senha: sem o segredo, a validação daqui recusa
    let channel_item = items.iter().find(|i| i["type"] == "channel").unwrap();
    assert_eq!(channel_item["action"], "error", "{channel_item}");
    assert!(b.get("/api/v1/presets", &admin_b).await.json["items"]
        .as_array()
        .unwrap()
        .is_empty());

    let real = b
        .post("/api/v1/config/import?dry_run=false", doc.clone(), &admin_b)
        .await;
    real.expect(200);
    assert_eq!(real.json["created"], 1);
    assert_eq!(
        b.get("/api/v1/presets", &admin_b).await.json["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let again = b
        .post("/api/v1/config/import?dry_run=false", doc.clone(), &admin_b)
        .await;
    assert_eq!(again.json["items"][0]["action"], "skip");
    assert!(b
        .audit_actions()
        .await
        .contains(&"config.import".to_string()));

    let mut newer = doc;
    newer["schema_version"] = json!(99);
    let r = b.post("/api/v1/config/import", newer, &admin_b).await;
    r.expect(422);
    assert!(r.text.contains("SCHEMA_TOO_NEW"), "{}", r.text);
}

#[tokio::test]
async fn mpts_com_remapeamento_saidas_protegidas_e_no_ar() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut a = channel("Canal A", 0, 15_104);
    let mut b = channel("Canal B", 1, 15_105);
    for c in [&mut a, &mut b] {
        c["outputs"].as_array_mut().unwrap().pop();
    }
    let a = create(&app, &admin, a).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let b = create(&app, &admin, b).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let out = UdpSocket::bind("127.0.0.1:0").unwrap();
    out.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let out_port = out.local_addr().unwrap().port();
    let body = json!({"name": "Modulador", "tsid": 100, "mux_rate_kbps": 5000,
                      "output": {"address": "127.0.0.1", "port": out_port},
                      "members": [{"channel_id": a}, {"channel_id": b}]});

    let r = app.post("/api/v1/muxes", body.clone(), &admin).await;
    r.expect(409);
    assert_eq!(r.code(), "MPTS_REMAP_REQUIRED");
    let prop = r.json["proposal"].as_array().unwrap();
    assert_eq!(prop[1]["service_id"], 2);
    assert_eq!(prop[1]["pid_offset"], 256);

    let mut low = body.clone();
    low["mux_rate_kbps"] = json!(3000);
    low["accept_remap"] = json!(true);
    app.post("/api/v1/muxes", low, &admin).await.expect(422);

    let mut ok = body.clone();
    ok["accept_remap"] = json!(true);
    let m = app.post("/api/v1/muxes", ok, &admin).await;
    m.expect(201);
    let mux = m.json["id"].as_str().unwrap().to_string();
    let feed = m.json["members"][0]["output_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(m.json["members"][1]["service_id"], 2);
    let chan = app.get(&format!("/api/v1/channels/{a}"), &admin).await;
    assert!(chan.text.contains("MPTS: Modulador"));
    let v: i64 = chan.headers["etag"]
        .to_str()
        .unwrap()
        .trim_matches('"')
        .parse()
        .unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::DELETE,
        &format!("/api/v1/channels/{a}/outputs/{feed}"),
        None,
        v,
    )
    .await;
    r.expect(409);
    assert_eq!(r.code(), "OUTPUT_IN_MPTS");
    let r = with_etag(
        &app,
        &admin,
        Method::DELETE,
        &format!("/api/v1/channels/{a}"),
        None,
        v,
    )
    .await;
    assert_eq!(r.code(), "CHANNEL_IN_MPTS");
    // o mesmo canal não entra em dois MPTS
    let mut dup = body.clone();
    dup["name"] = json!("Outro");
    dup["accept_remap"] = json!(true);
    app.post("/api/v1/muxes", dup, &admin).await.expect(422);

    // no ar: canais e MPTS
    for c in [&a, &b] {
        app.post(
            &format!("/api/v1/channels/{c}/actions/start"),
            json!({}),
            &admin,
        )
        .await
        .expect(200);
    }
    app.post(
        &format!("/api/v1/muxes/{mux}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    let end = Instant::now() + Duration::from_secs(20);
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65_536];
    while Instant::now() < end && got.len() < 2_000_000 {
        if let Ok(n) = out.recv(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
    }
    // PAT com os dois serviços (1 e 2); as primeiras saem antes de os membros chegarem
    let pat = got
        .chunks_exact(188)
        .rfind(|p| p[0] == 0x47 && p[1] & 0x5F == 0x40 && p[2] == 0)
        .expect("sem PAT");
    assert_eq!(&pat[13..15], &[0, 1]);
    assert_eq!(&pat[17..19], &[0, 2]);
    let s = app.get(&format!("/api/v1/muxes/{mux}"), &admin).await;
    assert_eq!(s.json["status"]["state"], "running");
    let members = s.json["status"]["stats"]["members"].as_array().unwrap();
    assert!(members.iter().all(|m| m["receiving"] == true), "{}", s.text);

    app.post(
        &format!("/api/v1/muxes/{mux}/actions/stop"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    for c in [&a, &b] {
        app.post(
            &format!("/api/v1/channels/{c}/actions/stop"),
            json!({"confirm_name": if *c == a {"Canal A"} else {"Canal B"}}),
            &admin,
        )
        .await;
    }
    let v = app.get(&format!("/api/v1/muxes/{mux}"), &admin).await.json["version"]
        .as_i64()
        .unwrap();
    with_etag(
        &app,
        &admin,
        Method::DELETE,
        &format!("/api/v1/muxes/{mux}"),
        None,
        v,
    )
    .await
    .expect(204);
    let chan = app.get(&format!("/api/v1/channels/{a}"), &admin).await;
    assert!(
        !chan.text.contains("MPTS: Modulador"),
        "saída do MPTS ficou"
    );
    let acts = app.audit_actions().await;
    for x in ["mpts.create", "mpts.start", "mpts.stop", "mpts.delete"] {
        assert!(acts.contains(&x.to_string()), "{x}");
    }
}

#[tokio::test]
async fn canal_transcoder_aceito_pela_api() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut t = channel("Parceiro", 0, 15_106);
    t["type"] = json!("transcoder");
    t["input"] = json!({"kind": "srt", "srt": {"mode": "listener", "port": 9300, "latency_ms": 800,
                         "allowed_sources": ["10.0.0.0/8"]}});
    t["config"]["video"]["deinterlace"] = json!("none");
    t["outputs"].as_array_mut().unwrap().pop();
    let r = app.post("/api/v1/channels", t, &admin).await;
    r.expect(201);
    assert_eq!(r.json["type"], "transcoder");
    assert_eq!(r.json["config"]["video"]["deinterlace"], "none");
    let _ = StatusCode::OK;
}
