//! Canais de ponta a ponta com workers reais em emulação (marco M5).
//! Os testes que põem canais no ar rodam um de cada vez (trava global).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]
mod common;

use std::net::UdpSocket;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request};
use common::*;
use serde_json::{json, Value};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static PORT: AtomicU16 = AtomicU16::new(15_400);

async fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    SERIAL.lock().await
}

fn port() -> u16 {
    PORT.fetch_add(1, Ordering::SeqCst)
}

/// Encoder 640x360 com saída UDP local.
fn channel(name: &str, sdi: u8, udp_port: u16) -> Value {
    json!({
        "name": name, "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": format!("decklink:0:{sdi}")},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": udp_port}}]
    })
}

async fn create(app: &TestApp, auth: &Auth, body: Value) -> String {
    let r = app.post("/api/v1/channels", body, auth).await;
    r.expect(201);
    r.json["id"].as_str().unwrap().to_string()
}

async fn status(app: &TestApp, auth: &Auth, id: &str) -> Value {
    app.get(&format!("/api/v1/channels/{id}/status"), auth)
        .await
        .json
}

async fn wait_state(app: &TestApp, auth: &Auth, id: &str, want: &str, secs: u64) -> Value {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = status(app, auth, id).await;
        if s["state"] == want {
            return s;
        }
        assert!(Instant::now() < end, "esperava {want}, está em {s}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn action(app: &TestApp, auth: &Auth, id: &str, act: &str, body: Option<Value>) -> Resp {
    app.call(
        Method::POST,
        &format!("/api/v1/channels/{id}/actions/{act}"),
        body,
        auth,
    )
    .await
}

async fn with_if_match(
    app: &TestApp,
    auth: &Auth,
    m: Method,
    path: &str,
    body: Option<Value>,
    etag: &str,
) -> Resp {
    let Auth::Session(s) = auth else { panic!() };
    let mut b = Request::builder()
        .method(m)
        .uri(path)
        .header("cookie", &s.cookie)
        .header("x-morfeu-csrf", &s.csrf)
        .header("if-match", etag);
    let req = if let Some(v) = body {
        b.header("content-type", "application/json")
            .body(Body::from(v.to_string()))
    } else {
        b = b.header("content-length", "0");
        b.body(Body::empty())
    };
    app.send(req.unwrap()).await
}

fn received_bytes(sock: &UdpSocket, secs: f64) -> usize {
    sock.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let end = Instant::now() + Duration::from_secs_f64(secs);
    let mut buf = vec![0u8; 65_536];
    let mut n = 0;
    while Instant::now() < end {
        if let Ok(k) = sock.recv(&mut buf) {
            n += k;
        }
    }
    n
}

fn kill(pid: u64) {
    std::process::Command::new("kill")
        .arg("-9")
        .arg(pid.to_string())
        .status()
        .unwrap();
}

// ------------------------------------------------------------ cadastro (sem worker)

#[tokio::test]
async fn criar_canal_le_com_etag_e_nunca_devolve_o_segredo() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("Programa", 0, port());
    body["outputs"].as_array_mut().unwrap().push(json!({"name": "Parceiro", "kind": "srt",
        "srt": {"mode": "caller", "address": "200.1.2.3", "port": 9000, "passphrase": {"value": "senha-de-teste-9876"}}}));

    let r = app.post("/api/v1/channels", body, &admin).await;

    r.expect(201);
    assert_eq!(r.headers["etag"], "\"1\"");
    let id = r.json["id"].as_str().unwrap();
    assert_eq!(r.json["status"]["state"], "stopped");
    assert!(r.json["outputs"][1]["id"].is_string(), "saídas ganham id");
    assert_eq!(
        r.json["outputs"][1]["srt"]["passphrase"],
        json!({"set": true, "last4": "9876"})
    );
    let got = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    assert!(!got.text.contains("senha-de-teste"));
    let dump: Vec<String> = sqlx::query_scalar("SELECT COALESCE(after,'') FROM audit_log")
        .fetch_all(&app.st.db)
        .await
        .unwrap();
    assert!(
        dump.iter().all(|a| !a.contains("senha-de-teste")),
        "segredo na auditoria"
    );
    let raw: Vec<Vec<u8>> = sqlx::query_scalar("SELECT ciphertext FROM secret")
        .fetch_all(&app.st.db)
        .await
        .unwrap();
    assert_eq!(raw.len(), 1);
    assert!(
        !raw[0].windows(5).any(|w| w == b"senha"),
        "segredo em claro no banco"
    );
}

#[tokio::test]
async fn validacao_conflito_e_porta_inexistente() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut bad = channel("Ruim", 0, port());
    bad["config"]["video"]["bitrate_kbps"] = json!(100);
    let r = app.post("/api/v1/channels", bad, &admin).await;
    r.expect(422);
    assert_eq!(r.json["errors"][0]["field"], "video.bitrate_kbps");
    assert_eq!(r.json["errors"][0]["min"], 150.0);

    let first = create(&app, &admin, channel("Programa", 0, port())).await;
    let r = app
        .post("/api/v1/channels", channel("Outro", 0, port()), &admin)
        .await;
    r.expect(409);
    assert_eq!(r.code(), "CONFLICT_SDI_PORT");
    assert_eq!(r.json["conflicting_channel"], first);
    assert_eq!(r.json["field"], "input.sdi_port_id");

    let r = app
        .post("/api/v1/channels", channel("Fantasma", 9, port()), &admin)
        .await;
    r.expect(422);
    assert_eq!(r.json["errors"][0]["code"], "NOT_FOUND");

    let dup = app
        .post("/api/v1/channels", channel("Programa", 1, port()), &admin)
        .await;
    dup.expect(422);
    assert!(dup.text.contains("DUPLICATE"));
}

#[tokio::test]
async fn validate_de_canal_existente_nao_acusa_conflito_com_ele_mesmo() {
    // o editor valida enquanto a pessoa digita (US-2.1); editando, as portas do próprio
    // canal não são conflito
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let body = channel("A", 0, port());
    let id = create(&app, &admin, body.clone()).await;
    app.post("/api/v1/channels/validate", body.clone(), &admin)
        .await
        .expect(409);
    let r = app
        .post(
            &format!("/api/v1/channels/validate?channel_id={id}"),
            body.clone(),
            &admin,
        )
        .await;
    r.expect(200);

    let mut bad = body;
    bad["config"]["video"]["bitrate_kbps"] = json!(200_000);
    let r = app
        .post(
            &format!("/api/v1/channels/validate?channel_id={id}"),
            bad,
            &admin,
        )
        .await;
    r.expect(422);
    assert!(r.text.contains("video.bitrate_kbps"), "{}", r.text);
}

#[tokio::test]
async fn validate_nao_salva_e_avisa_capacidade() {
    let app = TestApp::with(|c| c.cpu_cores = 0.5).await;
    let admin = app.admin().await;
    let r = app
        .post("/api/v1/channels/validate", channel("X", 0, port()), &admin)
        .await;
    r.expect(200);
    assert!(r.json["capacity_warning"]
        .as_str()
        .unwrap()
        .starts_with("CPU insuficiente"));
    assert_eq!(
        app.get("/api/v1/channels", &admin).await.json["items"],
        json!([])
    );
}

#[tokio::test]
async fn patch_com_if_match_mantem_ou_troca_o_segredo() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("Programa", 0, port());
    body["outputs"].as_array_mut().unwrap().push(json!({"name": "P", "kind": "srt",
        "srt": {"mode": "caller", "address": "200.1.2.3", "port": 9000, "passphrase": {"value": "primeira-senha-1111"}}}));
    body["outputs"].as_array_mut().unwrap().push(json!({"name": "Íris", "kind": "hls",
        "hls": {"segment_s": 4, "playlist_size": 6, "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 800}]}}));
    let id = create(&app, &admin, body).await;
    let path = format!("/api/v1/channels/{id}");
    let cur = app.get(&path, &admin).await.json;
    // a leitura traz a URL da Íris; mandar a saída de volta como veio não pode dar 422 (achado do QA)
    assert!(
        cur["outputs"][2]["url"].is_string(),
        "{}",
        cur["outputs"][2]
    );

    let r = with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"name": "Programa 2"})),
        "\"9\"",
    )
    .await;
    r.expect(412);

    // devolver o campo mascarado mantém o segredo salvo
    let outs = cur["outputs"].clone();
    let r = with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"name": "Programa 2", "outputs": outs})),
        "\"1\"",
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["outputs"][1]["srt"]["passphrase"]["last4"], "1111");
    assert_eq!(r.headers["etag"], "\"2\"");

    let mut outs2 = r.json["outputs"].clone();
    outs2[1]["srt"]["passphrase"] = json!({"value": "segunda-senha-2222"});
    let r = with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"outputs": outs2})),
        "\"2\"",
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["outputs"][1]["srt"]["passphrase"]["last4"], "2222");

    let r = with_if_match(&app, &admin, Method::PATCH, &path, Some(json!({"outputs": [{"id": "inventado", "name": "x", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 9}}]})), "\"3\"").await;
    r.expect(422);
}

#[tokio::test]
async fn perfis_somente_leitura_e_operador() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let viewer = app.user(&admin, "leitor", "viewer").await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;

    app.get("/api/v1/channels", &viewer).await.expect(200);
    app.get(&format!("/api/v1/channels/{id}/status"), &viewer)
        .await
        .expect(200);
    app.post("/api/v1/channels", channel("X", 1, port()), &viewer)
        .await
        .expect(403);
    action(&app, &viewer, &id, "start", None).await.expect(403);
    let thumb = app
        .get(&format!("/api/v1/channels/{id}/thumbnail.jpg"), &viewer)
        .await;
    thumb.expect(404);
}

// ------------------------------------------------------------ no ar (com worker)

#[tokio::test]
async fn ciclo_iniciar_no_ar_parar_com_confirmacao_e_excluir() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let p = port();
    let sock = UdpSocket::bind(("127.0.0.1", p)).unwrap();
    let id = create(&app, &admin, channel("Programa", 0, p)).await;

    let r = action(&app, &admin, &id, "start", None).await;
    r.expect(200);
    let s = wait_state(&app, &admin, &id, "on_air", 10).await;
    assert!(s["pid"].as_u64().is_some());
    assert!(
        received_bytes(&sock, 1.5) > 200_000,
        "TS não chegou pelo UDP"
    );
    action(&app, &admin, &id, "start", None).await.expect(200); // idempotente

    let thumb = app
        .get(&format!("/api/v1/channels/{id}/thumbnail.jpg"), &admin)
        .await;
    thumb.expect(200);
    assert_eq!(thumb.headers["content-type"], "image/jpeg");

    let path = format!("/api/v1/channels/{id}");
    with_if_match(&app, &admin, Method::DELETE, &path, None, "\"1\"")
        .await
        .expect(409);
    let no = action(&app, &admin, &id, "stop", None).await;
    no.expect(422);
    assert_eq!(no.json["errors"][0]["code"], "CONFIRMATION_REQUIRED");
    let ok = action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await;
    ok.expect(200);
    assert_eq!(ok.json["state"], "stopped");
    action(&app, &admin, &id, "stop", None).await.expect(200); // idempotente

    with_if_match(&app, &admin, Method::DELETE, &path, None, "\"1\"")
        .await
        .expect(204);
    create(&app, &admin, channel("Reusa a porta", 0, port())).await; // porta SDI liberada
    let actions = app.audit_actions().await;
    for a in [
        "channel.create",
        "channel.start",
        "channel.stop",
        "channel.delete",
    ] {
        assert!(actions.contains(&a.to_string()), "{a}");
    }
}

#[tokio::test]
async fn canal_protegido_so_engenharia_para() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let op = app.user(&admin, "operador", "operator").await;
    let eng = app.user(&admin, "engenharia", "engineering").await;
    let mut body = channel("Principal", 0, port());
    body["protected"] = json!(true);
    let id = create(&app, &admin, body).await;
    action(&app, &op, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 10).await;

    let r = action(
        &app,
        &op,
        &id,
        "stop",
        Some(json!({"confirm_name": "Principal"})),
    )
    .await;
    r.expect(403);
    assert_eq!(r.code(), "CHANNEL_PROTECTED");
    action(
        &app,
        &eng,
        &id,
        "stop",
        Some(json!({"confirm_name": "Principal"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn watchdog_reinicia_o_worker_que_morre() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    let s = wait_state(&app, &admin, &id, "on_air", 10).await;
    let pid = s["pid"].as_u64().unwrap();

    kill(pid);

    // espera um processo novo no ar (logo após o kill, a API ainda pode mostrar o antigo)
    let end = Instant::now() + Duration::from_secs(10);
    let back = loop {
        let s = status(&app, &admin, &id).await;
        if s["state"] == "on_air" && s["pid"].as_u64().is_some_and(|p| p != pid) {
            break s;
        }
        assert!(Instant::now() < end, "não voltou: {s}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(back["restarts"], 1);
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn watchdog_desiste_apos_o_limite_de_falhas() {
    let _g = serial().await;
    let app = TestApp::with(|c| c.max_failures = 3).await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);

    let mut last = 0;
    for _ in 0..3 {
        let end = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            let s = status(&app, &admin, &id).await;
            if let Some(p) = s["pid"]
                .as_u64()
                .filter(|p| *p != last && s["state"] == "on_air")
            {
                break p;
            }
            assert!(Instant::now() < end, "não voltou: {s}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        kill(pid);
        last = pid;
    }

    let f = wait_state(&app, &admin, &id, "failed", 5).await;
    let reason = f["reason"].as_str().unwrap();
    // morto por SIGKILL: o motivo diz o sinal, não a última linha do log do worker
    assert!(
        reason.contains("worker terminou pelo sinal 9 (SIGKILL)"),
        "{f}"
    );
    assert!(!reason.contains("iniciando"), "{f}");
}

#[tokio::test]
async fn falha_deterministica_vai_direto_para_failed_com_o_motivo() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("Pass-through", 0, port());
    // passa na validação; sem a DeckLink o worker não monta pass-through de áudio
    body["config"]["audio"][0]["codec"] = json!("passthrough");
    body["config"]["audio"][0]
        .as_object_mut()
        .unwrap()
        .remove("bitrate_kbps");
    body["config"]["ts"]["mux_rate_kbps"] = json!(4000);
    let id = create(&app, &admin, body).await;

    action(&app, &admin, &id, "start", None).await.expect(200);

    let f = wait_state(&app, &admin, &id, "failed", 10).await;
    assert!(
        f["reason"].as_str().unwrap().contains("pass-through"),
        "{f}"
    );
    assert_eq!(f["restarts"], 0, "erro de montagem não é repetido");
}

#[tokio::test]
async fn apply_aplica_e_restart_required_some() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 10).await;
    let path = format!("/api/v1/channels/{id}");
    tokio::time::sleep(Duration::from_millis(300)).await; // 'applied' é gravado após entrar no ar

    let mut cfg = app.get(&path, &admin).await.json["config"].clone();
    cfg["video"]["bitrate_kbps"] = json!(1200);
    let r = with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"config": cfg})),
        "\"1\"",
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["restart_required"], true);

    action(&app, &admin, &id, "apply", None).await.expect(200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = app.get(&path, &admin).await;
    assert_eq!(after.json["status"]["state"], "on_air");
    assert_eq!(after.json["restart_required"], false);
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn apply_rejeitado_volta_para_a_configuracao_anterior() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 10).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let path = format!("/api/v1/channels/{id}");

    let mut cfg = app.get(&path, &admin).await.json["config"].clone();
    cfg["audio"][0]["codec"] = json!("passthrough"); // passa na validação, falha no worker
    cfg["audio"][0]
        .as_object_mut()
        .unwrap()
        .remove("bitrate_kbps");
    cfg["ts"]["mux_rate_kbps"] = json!(4000);
    with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"config": cfg})),
        "\"1\"",
    )
    .await
    .expect(200);

    let r = action(&app, &admin, &id, "apply", None).await;

    r.expect(409);
    assert_eq!(r.code(), "CONFIG_REJECTED");
    assert!(
        r.json["detail"].as_str().unwrap().contains("pass-through"),
        "{}",
        r.text
    );
    let now = app.get(&path, &admin).await.json;
    assert_eq!(
        now["config"]["audio"][0]["codec"], "aac_lc",
        "configuração anterior restaurada"
    );
    assert_eq!(now["status"]["state"], "on_air");
    assert!(app
        .audit_actions()
        .await
        .contains(&"channel.config_rejected".to_string()));
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn retomada_no_boot_e_hardware_ausente() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    sqlx::query("INSERT INTO sdi_port (id, device_index, port_index, model, present, last_seen_at) VALUES ('decklink:1:0', 1, 0, 'teste', 0, 'x')")
        .execute(&app.st.db).await.unwrap();
    let a = create(&app, &admin, channel("Programa", 0, port())).await;
    let b = create(
        &app,
        &admin,
        channel("Sem placa", 0, port()).tap_sdi("decklink:1:0"),
    )
    .await;
    let c = create(&app, &admin, channel("Parado", 2, port())).await;
    action(&app, &admin, &a, "start", None).await.expect(200);
    wait_state(&app, &admin, &a, "on_air", 10).await;
    sqlx::query("UPDATE channel SET desired_state = 'running' WHERE id = ?")
        .bind(&b)
        .execute(&app.st.db)
        .await
        .unwrap();

    // "desliga" o servidor: os workers param, o estado desejado fica no banco
    app.st.manager.stop_all().await;
    assert_eq!(status(&app, &admin, &a).await["state"], "stopped");

    let n = morfeu_api::routes::channels::resume_on_boot(&app.st)
        .await
        .unwrap();

    assert_eq!(n, 1);
    wait_state(&app, &admin, &a, "on_air", 10).await;
    let sb = status(&app, &admin, &b).await;
    assert_eq!(sb["state"], "failed");
    assert!(sb["reason"]
        .as_str()
        .unwrap()
        .starts_with("HARDWARE_AUSENTE"));
    assert_eq!(status(&app, &admin, &c).await["state"], "stopped");
    assert!(app
        .audit_actions()
        .await
        .contains(&"system.boot_resume".to_string()));
    app.st.manager.stop_all().await;
}

trait TapSdi {
    fn tap_sdi(self, port: &str) -> Self;
}
impl TapSdi for Value {
    fn tap_sdi(mut self, port: &str) -> Self {
        self["input"]["sdi_port_id"] = json!(port);
        self
    }
}

#[tokio::test]
async fn sem_capacidade_o_inicio_e_recusado() {
    let app = TestApp::with(|c| c.cpu_cores = 0.5).await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    let r = action(&app, &admin, &id, "start", None).await;
    r.expect(422);
    assert_eq!(r.json["errors"][0]["code"], "CAPACITY_EXCEEDED");
    assert_eq!(r.json["resource"], "cpu");
}

// ------------------------------------------------------------ slate

fn multipart(name: Option<&str>, file: Option<(&str, &[u8])>) -> (String, Vec<u8>) {
    let boundary = "----morfeu-teste";
    let mut body = Vec::new();
    if let Some(n) = name {
        body.extend(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{n}\r\n")
                .as_bytes(),
        );
    }
    if let Some((fname, data)) = file {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{fname}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
        body.extend_from_slice(data);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn upload(
    app: &TestApp,
    auth: &Auth,
    name: Option<&str>,
    file: Option<(&str, &[u8])>,
) -> Resp {
    let Auth::Session(s) = auth else { panic!() };
    let (ct, body) = multipart(name, file);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/slates")
        .header("cookie", &s.cookie)
        .header("x-morfeu-csrf", &s.csrf)
        .header("content-type", ct)
        .body(Body::from(body))
        .unwrap();
    app.send(req).await
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, _| {
        image::Rgb([u8::try_from(x % 256).unwrap(), 40, 160])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn slate_recodificado_tipos_recusados_e_em_uso() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;

    let r = upload(
        &app,
        &admin,
        Some("Logo"),
        Some(("logo.png", &png(640, 360))),
    )
    .await;
    r.expect(201);
    let slate = r.json["id"].as_str().unwrap().to_string();
    assert_eq!(
        (r.json["width"].as_u64(), r.json["height"].as_u64()),
        (Some(640), Some(360))
    );

    let fake = upload(
        &app,
        &admin,
        Some("Falso"),
        Some(("x.png", b"isto nao e uma imagem")),
    )
    .await;
    fake.expect(415);
    let broken = upload(
        &app,
        &admin,
        Some("Quebrado"),
        Some(("x.png", &[0x89, b'P', b'N', b'G', 1, 2, 3])),
    )
    .await;
    broken.expect(415);
    upload(&app, &admin, None, Some(("x.png", &png(8, 8))))
        .await
        .expect(422);
    let big = vec![0u8; 11 * 1024 * 1024];
    let r = upload(&app, &admin, Some("Grande"), Some(("g.png", &big))).await;
    assert_eq!(r.status, 413, "{}", r.text);

    let mut body = channel("Com slate", 0, port());
    body["slate_id"] = json!(slate);
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 10).await;
    let del = app
        .call(
            Method::DELETE,
            &format!("/api/v1/slates/{slate}"),
            None,
            &admin,
        )
        .await;
    del.expect(409);
    assert_eq!(del.code(), "SLATE_IN_USE");
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Com slate"})),
    )
    .await
    .expect(200);
}

// ------------------------------------------------------------ WebSocket

#[tokio::test]
async fn websocket_entrega_o_estado_ao_vivo() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app.router();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let Auth::Session(s) = &admin else { panic!() };
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("cookie", s.cookie.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    ws.send(Message::Text(
        json!({"type": "subscribe", "topics": [format!("channel:{id}")]})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    action(&app, &admin, &id, "start", None).await.expect(200);

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_on_air = false;
    let mut saw_metrics = false;
    while Instant::now() < deadline && !(saw_on_air && saw_metrics) {
        let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_secs(2), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(&t).unwrap();
        if v["type"] == "ping" {
            continue;
        }
        if v["type"] == "channel.audio" {
            continue;
        }
        assert_eq!(v["type"], "channel.status");
        assert_eq!(v["channel_id"], id);
        saw_on_air |= v["state"] == "on_air";
        saw_metrics |= v["metrics"]["fps"].as_f64().is_some_and(|f| f > 20.0);
    }
    assert!(
        saw_on_air && saw_metrics,
        "on_air={saw_on_air} metrics={saw_metrics}"
    );

    // medidores de áudio: pelo menos 5 vezes por segundo (US-2.2)
    let t0 = Instant::now();
    let mut levels = 0;
    while t0.elapsed() < Duration::from_secs(3) {
        let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_secs(1), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(&t).unwrap();
        if v["type"] == "channel.audio" {
            assert_eq!(v["channel_id"], id);
            assert!(
                v["audio_peak_dbfs"][0].as_f64().is_some_and(|p| p > -60.0),
                "{v}"
            );
            levels += 1;
        }
    }
    assert!(levels >= 13, "{levels} atualizações de nível em 3 s");
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);

    // sem login, o WebSocket é recusado
    let anon = tokio_tungstenite::connect_async(format!("ws://{addr}/api/v1/ws")).await;
    assert!(anon.is_err());
}

/// Caller SRT de teste (processo `gst-launch-1.0`, só nos testes).
struct SrtCaller(std::process::Child);

impl SrtCaller {
    fn spawn(port: u16, stream_id: &str, passphrase: &str) -> Self {
        let child = std::process::Command::new("gst-launch-1.0")
            .arg("-q")
            .arg("srtsrc")
            .arg(format!("uri=srt://127.0.0.1:{port}?mode=caller"))
            .arg(format!("streamid={stream_id}"))
            .arg(format!("passphrase={passphrase}"))
            .arg("pbkeylen=32")
            .arg("!")
            .arg("fakesink")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("gst-launch-1.0");
        Self(child)
    }
}

impl Drop for SrtCaller {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn events(app: &TestApp, auth: &Auth, id: &str, kind: &str) -> Vec<Value> {
    app.get(&format!("/api/v1/channels/{id}/events?type={kind}"), auth)
        .await
        .json["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn saida_srt_listener_registra_recusa_conexao_ip_e_alarme_no_status() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let srt_port = port() + 3000;
    let mut body = channel("Embratel", 0, port());
    body["outputs"].as_array_mut().unwrap().push(json!({
        "name": "Embratel", "kind": "srt",
        "srt": {"mode": "listener", "port": srt_port, "latency_ms": 80, "stream_id": "embratel",
                "passphrase": {"value": "senha-de-teste-1234"}}}));
    let id = create(&app, &admin, body).await;
    let out_id = app
        .get(&format!("/api/v1/channels/{id}"), &admin)
        .await
        .json["outputs"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    action(&app, &admin, &id, "start", None).await.expect(200);
    let s = wait_state(&app, &admin, &id, "on_air", 15).await;
    let _ = s;

    // Stream ID errado: recusado, evento gravado e alarme aberto no status
    let bad = SrtCaller::spawn(srt_port, "outro", "senha-de-teste-1234");
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let s = status(&app, &admin, &id).await;
        if s["alarms"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["code"] == "SRT_FALHA_AUTENTICACAO"))
        {
            assert_eq!(s["alarms"][0]["output_id"], out_id.as_str());
            break;
        }
        assert!(Instant::now() < end, "sem alarme: {s}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop(bad);
    let rej = events(&app, &admin, &id, "srt_peer_rejected").await;
    assert!(!rej.is_empty());
    assert_eq!(rej[0]["data"]["stream_id"], "outro");
    assert_eq!(rej[0]["data"]["ip"], "127.0.0.1");

    // Stream ID certo: conecta, o IP aparece no status e no log, e o alarme fecha
    let _good = SrtCaller::spawn(srt_port, "embratel", "senha-de-teste-1234");
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let s = status(&app, &admin, &id).await;
        let o = &s["metrics"]["outputs"][&out_id];
        if o["state"] == "connected" && s["alarms"].is_null() {
            assert_eq!(o["peer"], "127.0.0.1");
            assert!(o["srt"]["rtt_ms"].as_f64().is_some());
            break;
        }
        assert!(Instant::now() < end, "não conectou: {s}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let conn = events(&app, &admin, &id, "srt_peer_connected").await;
    assert_eq!(conn[0]["data"]["ip"], "127.0.0.1");
    let all = app
        .get(&format!("/api/v1/channels/{id}/events?limit=2"), &admin)
        .await;
    all.expect(200);
    assert_eq!(all.json["items"].as_array().unwrap().len(), 2);
    assert!(all.json["next_cursor"].is_string());
    // a passphrase nunca aparece no log de eventos
    let dump = app
        .get(&format!("/api/v1/channels/{id}/events?limit=500"), &admin)
        .await;
    assert!(!dump.text.contains("senha-de-teste"));

    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Embratel"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn decoder_srt_recebe_a_externa_e_mostra_formato_e_origem() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let srt_port = port() + 3000;
    let body = json!({
        "name": "Externa", "type": "decoder",
        "input": {"kind": "srt", "srt": {"mode": "listener", "port": srt_port, "latency_ms": 80,
                  "stream_id": "externa1", "passphrase": {"value": "senha-de-teste-1234"}}},
        "config": channel("x", 0, 1)["config"].clone(),
        "outputs": [{"name": "Switcher", "kind": "sdi",
                     "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}}]
    });
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "no_input", 15).await;

    let _kit = KitSender::spawn(srt_port, "externa1", "senha-de-teste-1234");
    let s = wait_state(&app, &admin, &id, "on_air", 15).await;
    let _ = s;

    // saída que o worker não sabe montar (TS no decoder, que é coisa do transcoder):
    // recusada pelo worker e nada gravado
    let before = app
        .get(&format!("/api/v1/channels/{id}"), &admin)
        .await
        .json["version"]
        .as_i64();
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs"),
            json!({"name": "TS", "kind": "udp", "udp": {"address": "127.0.0.1", "port": port()}}),
            &admin,
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.json);
    assert_eq!(r.code(), "OUTPUT_REJECTED");
    let after = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    assert_eq!(after.json["version"].as_i64(), before);
    assert_eq!(after.json["outputs"].as_array().unwrap().len(), 1);
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = status(&app, &admin, &id).await;
        let m = &s["metrics"];
        if m["input_format"].is_string() && m["input_peer"].is_string() {
            assert_eq!(m["input_format"], "320x180p29.97");
            assert_eq!(m["input_peer"], "127.0.0.1");
            assert!(m["input_bitrate_kbps"].as_f64().unwrap() > 100.0, "{m}");
            break;
        }
        assert!(Instant::now() < end, "sem formato: {s}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let ev = events(&app, &admin, &id, "input_format_changed").await;
    assert_eq!(ev[0]["data"]["format"], "320x180p29.97");
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Externa"})),
    )
    .await
    .expect(200);
}

/// Kit de externa de teste: TS H.264 por SRT caller (`gst-launch-1.0`, só nos testes).
struct KitSender(std::process::Child);

impl KitSender {
    fn spawn(port: u16, stream_id: &str, passphrase: &str) -> Self {
        let args = format!(
            "-q videotestsrc is-live=true ! video/x-raw,width=320,height=180,framerate=30000/1001 \
             ! x264enc tune=zerolatency speed-preset=ultrafast bitrate=500 key-int-max=30 ! h264parse \
             ! mpegtsmux alignment=7 ! srtsink uri=srt://127.0.0.1:{port}?mode=caller \
             streamid={stream_id} passphrase={passphrase} pbkeylen=32 wait-for-connection=false"
        );
        let child = std::process::Command::new("gst-launch-1.0")
            .args(args.split_whitespace().filter(|a| *a != "\\"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("gst-launch-1.0");
        Self(child)
    }
}

impl Drop for KitSender {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn saidas_entram_e_saem_com_o_canal_no_ar_sem_reiniciar() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Programa", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    let s = wait_state(&app, &admin, &id, "on_air", 15).await;
    let pid = s["pid"].as_u64().unwrap();

    // HLS para a Íris, a quente
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs"),
            json!({"name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 3,
                   "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 800}]}}),
            &admin,
        )
        .await;
    r.expect(201);
    let hls_id = r.json["id"].as_str().unwrap().to_string();
    let url = r.json["url"].as_str().unwrap();
    assert_eq!(url, format!("/hls/{id}/{hls_id}/master.m3u8"));
    let master = app
        .st
        .cfg
        .data_dir
        .join("hls")
        .join(&id)
        .join(&hls_id)
        .join("master.m3u8");
    assert!(master.exists(), "{}", master.display());

    // UDP a quente: chega pacote
    let p2 = port();
    let sock = UdpSocket::bind(("127.0.0.1", p2)).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs"),
            json!({"name": "Contribuição B", "kind": "udp", "udp": {"address": "127.0.0.1", "port": p2}}),
            &admin,
        )
        .await;
    r.expect(201);
    let udp_id = r.json["id"].as_str().unwrap().to_string();
    let mut buf = [0u8; 2048];
    assert!(
        sock.recv(&mut buf).is_ok(),
        "a saída nova não mandou pacotes"
    );

    // com segredo: SRT com passphrase e UDP com BISS-1 a quente. O worker só tinha os
    // segredos da partida e recusava a saída (achado do teste de longa duração)
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs"),
            json!({"name": "Parceiro", "kind": "srt", "srt": {"mode": "caller", "address": "127.0.0.1",
                   "port": port(), "latency_ms": 120, "passphrase": {"value": "senha-a-quente-1234"}}}),
            &admin,
        )
        .await;
    r.expect(201);
    let p3 = port();
    let sock3 = UdpSocket::bind(("127.0.0.1", p3)).unwrap();
    sock3
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs"),
            json!({"name": "Cifrada", "kind": "udp", "udp": {"address": "127.0.0.1", "port": p3},
                   "biss": {"mode": "1", "key": {"value": "0123456789ab"}}}),
            &admin,
        )
        .await;
    r.expect(201);
    assert!(
        sock3.recv(&mut buf).is_ok(),
        "a saída com BISS não mandou pacotes"
    );

    // nada reiniciou e a configuração no ar é a gravada
    let ch = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    assert_eq!(ch.json["status"]["pid"].as_u64(), Some(pid));
    assert_eq!(ch.json["restart_required"], false);
    assert_eq!(ch.json["outputs"][1]["url"], url);

    // operador liga e desliga, mas não cria
    let op = app.user(&admin, "oper", "operator").await;
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/outputs/{udp_id}/actions/disable"),
            json!({}),
            &op,
        )
        .await;
    r.expect(200);
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let l = app
            .get(&format!("/api/v1/channels/{id}/outputs"), &admin)
            .await;
        let o = l.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == udp_id.as_str())
            .cloned()
            .unwrap();
        if o["enabled"] == false && o["status"]["state"] == "disabled" {
            break;
        }
        assert!(Instant::now() < end, "{o}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    app.post(
        &format!("/api/v1/channels/{id}/outputs"),
        json!({"name": "x", "kind": "udp",
        "udp": {"address": "127.0.0.1", "port": port()}}),
        &op,
    )
    .await
    .expect(403);

    // remove exige If-Match
    let r = app
        .call(
            Method::DELETE,
            &format!("/api/v1/channels/{id}/outputs/{udp_id}"),
            None,
            &admin,
        )
        .await;
    r.expect(428);
    let before = app
        .get(&format!("/api/v1/channels/{id}"), &admin)
        .await
        .json["version"]
        .as_i64()
        .unwrap();
    let etag = format!("\"{before}\"");
    let r = with_if_match(
        &app,
        &admin,
        Method::DELETE,
        &format!("/api/v1/channels/{id}/outputs/{udp_id}"),
        None,
        &etag,
    )
    .await;
    r.expect(204);
    let l = app
        .get(&format!("/api/v1/channels/{id}/outputs"), &admin)
        .await;
    // Mux, Íris, Parceiro (SRT) e Cifrada (BISS); a UDP B saiu
    assert_eq!(l.json["items"].as_array().unwrap().len(), 4);
    let acts = app.audit_actions().await;
    for a in [
        "channel.output_add",
        "channel.output_disable",
        "channel.output_remove",
    ] {
        assert!(
            acts.iter().any(|x| x == a),
            "{a} fora da auditoria: {acts:?}"
        );
    }
    assert_eq!(
        status(&app, &admin, &id).await["pid"].as_u64(),
        Some(pid),
        "o canal reiniciou"
    );
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);
}

async fn splice_req(app: &TestApp, auth: &Auth, id: &str, body: Value, key: Option<&str>) -> Resp {
    let mut b = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/channels/{id}/splices"))
        .header("content-type", "application/json");
    match auth {
        Auth::Session(s) => {
            b = b
                .header("cookie", &s.cookie)
                .header("x-morfeu-csrf", &s.csrf);
        }
        Auth::Bearer(t) => b = b.header("authorization", format!("Bearer {t}")),
        _ => {}
    }
    if let Some(k) = key {
        b = b.header("idempotency-key", k);
    }
    app.send(b.body(Body::from(body.to_string())).unwrap())
        .await
}

#[tokio::test]
async fn break_scte35_pela_api_idempotente_com_volta_e_registro() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("Programa", 0, port());
    body["config"]["ts"]["scte35_pid"] = json!(500);
    body["config"]["scte"] = json!({"manual": true, "auto_return": true});
    let id = create(&app, &admin, body).await;
    // fora do ar: não há a quem pedir
    let r = splice_req(
        &app,
        &admin,
        &id,
        json!({"type": "out", "duration_ms": 30000}),
        None,
    )
    .await;
    r.expect(409);
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;

    // automação com token de integração (só channel.splice) pede o break
    let t = app
        .post(
            "/api/v1/tokens",
            json!({"name": "playout", "role": "integration", "permissions": ["channel.read", "channel.splice"]}),
            &admin,
        )
        .await;
    t.expect(201);
    let bot = Auth::Bearer(t.json["token"].as_str().unwrap().to_string());
    let r = splice_req(
        &app,
        &bot,
        &id,
        json!({"type": "out", "duration_ms": 30000, "event_id": 4242}),
        Some("k-1"),
    )
    .await;
    r.expect(201);
    assert_eq!(r.json["break"]["event_id"], 4242);
    assert_eq!(r.json["break"]["auto_return"], true);
    // a mesma chave devolve a mesma resposta, sem repetir
    let again = splice_req(
        &app,
        &bot,
        &id,
        json!({"type": "out", "duration_ms": 30000, "event_id": 4242}),
        Some("k-1"),
    )
    .await;
    again.expect(201);
    assert_eq!(again.json, r.json);
    // duplo clique sem chave: devolve o break atual
    let dup = splice_req(
        &app,
        &admin,
        &id,
        json!({"type": "out", "duration_ms": 60000}),
        None,
    )
    .await;
    dup.expect(200);
    assert_eq!(dup.json["created"], false);
    assert_eq!(dup.json["break"]["event_id"], 4242);
    let cur = app
        .get(&format!("/api/v1/channels/{id}/splices/current"), &admin)
        .await;
    assert_eq!(cur.json["break"]["event_id"], 4242);

    // leitor não pede break; operador pede a volta
    let viewer = app.user(&admin, "leitor", "viewer").await;
    splice_req(&app, &viewer, &id, json!({"type": "in"}), None)
        .await
        .expect(403);
    let op = app.user(&admin, "oper", "operator").await;
    let r = splice_req(&app, &op, &id, json!({"type": "in", "preroll_ms": 0}), None).await;
    r.expect(201);
    let cur = app
        .get(&format!("/api/v1/channels/{id}/splices/current"), &admin)
        .await;
    assert!(cur.json["break"].is_null());
    let r = splice_req(&app, &op, &id, json!({"type": "in"}), None).await;
    r.expect(409);
    assert_eq!(r.code(), "NO_ACTIVE_BREAK");

    // validação, log de eventos e auditoria
    let r = splice_req(
        &app,
        &admin,
        &id,
        json!({"type": "out", "duration_ms": 0}),
        None,
    )
    .await;
    r.expect(422);
    let ev = events(&app, &admin, &id, "scte35_out").await;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0]["data"]["event_id"], 4242);
    assert_eq!(events(&app, &admin, &id, "scte35_in").await.len(), 1);
    let acts = app.audit_actions().await;
    assert!(acts.iter().any(|a| a == "channel.splice_out"), "{acts:?}");
    assert!(acts.iter().any(|a| a == "channel.splice_in"), "{acts:?}");

    // volta automática do worker encerra o break também na API
    let r = splice_req(
        &app,
        &op,
        &id,
        json!({"type": "out", "duration_ms": 2000, "preroll_ms": 0}),
        None,
    )
    .await;
    r.expect(201);
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let cur = app
            .get(&format!("/api/v1/channels/{id}/splices/current"), &admin)
            .await;
        if cur.json["break"].is_null() {
            break;
        }
        assert!(Instant::now() < end, "break seguiu aberto: {}", cur.json);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // limite: 10 pedidos por minuto por canal
    let mut last = 0;
    for _ in 0..8 {
        last = splice_req(&app, &op, &id, json!({"type": "in"}), None)
            .await
            .status
            .as_u16();
    }
    assert_eq!(last, 429);

    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Programa"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn canal_sem_scte_recusa_break() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create(&app, &admin, channel("Sem SCTE", 0, port())).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;
    let r = splice_req(&app, &admin, &id, json!({"type": "out"}), None).await;
    r.expect(409);
    assert_eq!(r.code(), "SCTE_DISABLED");
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Sem SCTE"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn segredos_nunca_aparecem_e_revelacao_e_auditada() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let pass = "senha-super-secreta-XYZ";
    let key = "ABCDEF123456";
    let mut body = channel("Embratel", 0, port());
    body["outputs"].as_array_mut().unwrap().push(json!({
        "name": "Embratel", "kind": "srt",
        "srt": {"mode": "caller", "address": "10.0.0.9", "port": 9000, "passphrase": {"value": pass}},
        "biss": {"mode": "1", "key": {"value": key}}}));
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;
    tokio::time::sleep(Duration::from_secs(2)).await;

    // em nenhuma resposta, exportação, log de eventos ou estado ao vivo (T11.7)
    let mut seen = String::new();
    for path in [
        "/api/v1/channels".to_string(),
        format!("/api/v1/channels/{id}"),
        format!("/api/v1/channels/{id}/outputs"),
        format!("/api/v1/channels/{id}/status"),
        format!("/api/v1/channels/{id}/events?limit=500"),
        "/api/v1/audit?limit=500".to_string(),
        "/api/v1/audit/export.csv".to_string(),
    ] {
        let r = app.get(&path, &admin).await;
        assert!(r.status.is_success(), "{path}: {}", r.text);
        seen.push_str(&r.text);
    }
    assert!(
        !seen.contains(pass) && !seen.contains(key),
        "segredo vazou numa resposta"
    );
    let ch = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    let out = &ch.json["outputs"][1];
    assert_eq!(
        out["srt"]["passphrase"],
        json!({"set": true, "last4": "-XYZ"})
    );
    assert_eq!(out["biss"]["key"], json!({"set": true, "last4": "3456"}));
    let oid = out["id"].as_str().unwrap().to_string();

    // nem no banco fora da tabela de segredos (cifrada)
    let dump: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(config, '') || COALESCE(applied, '') || COALESCE(input, '') FROM channel
         UNION ALL SELECT body FROM channel_output
         UNION ALL SELECT COALESCE(after, '') || COALESCE(before, '') FROM audit_log
         UNION ALL SELECT data FROM channel_event",
    )
    .fetch_all(&app.st.db)
    .await
    .unwrap();
    assert!(
        dump.iter().all(|s| !s.contains(pass) && !s.contains(key)),
        "segredo gravado em claro"
    );

    // revelação: Admin e Engenharia sim, operador não; fica na auditoria sem o valor
    let field = format!("output:{oid}.biss.key");
    let path = format!("/api/v1/channels/{id}/secrets/{field}/actions/reveal");
    let op = app.user(&admin, "oper", "operator").await;
    app.post(&path, json!({}), &op).await.expect(403);
    let eng = app.user(&admin, "engenheira", "engineering").await;
    let r = app.post(&path, json!({}), &eng).await;
    r.expect(200);
    assert_eq!(r.json["value"], key);
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = app
        .post(
            &format!("/api/v1/channels/{id}/secrets/nao.existe/actions/reveal"),
            json!({}),
            &admin,
        )
        .await;
    r.expect(404);
    let acts = app.audit_actions().await;
    assert!(acts.iter().any(|a| a == "secret.reveal"));
    let audit = app.get("/api/v1/audit?limit=500", &admin).await;
    assert!(!audit.text.contains(key));
    assert!(audit.text.contains(&field), "campo revelado registrado");

    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "Embratel"})),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn websocket_limita_conexoes_por_usuario() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let app = TestApp::new().await;
    let admin = app.admin().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app.router();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let Auth::Session(s) = &admin else { panic!() };
    let connect = || {
        let mut req = format!("ws://{addr}/api/v1/ws")
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("cookie", s.cookie.parse().unwrap());
        tokio_tungstenite::connect_async(req)
    };

    let mut open = Vec::new();
    for _ in 0..20 {
        open.push(connect().await.expect("dentro do limite").0);
    }
    let over = connect().await;
    assert!(
        over.is_err(),
        "21ª conexão do mesmo usuário deveria ser recusada"
    );

    // fechou uma, abre outra
    drop(open.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if connect().await.is_ok() {
            break;
        }
        assert!(Instant::now() < deadline, "a vaga não foi liberada");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Sinal sem legenda: zerar o alarme de legenda ausente com o canal no ar vale na hora,
/// fecha o alarme aberto e não pede reinício (o PGM não precisa cair para isso).
#[tokio::test]
async fn alarme_de_legenda_desliga_no_ar_sem_reiniciar() {
    let _g = serial().await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("PGM", 0, port());
    body["config"]["captions"] = json!({"passthrough_608_708": true, "absence_alarm_s": 1});
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    let pid = wait_state(&app, &admin, &id, "on_air", 10).await["pid"].clone();
    tokio::time::sleep(Duration::from_millis(300)).await; // 'applied' é gravado após entrar no ar
    app.st
        .manager
        .command(
            &id,
            morfeu_proto::ipc::Command::EmulateCaptions { present: false },
        )
        .await
        .unwrap();
    let has_cc = |s: &Value| {
        s["alarms"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["code"] == "CC_AUSENTE"))
    };
    let end = Instant::now() + Duration::from_secs(10);
    while !has_cc(&status(&app, &admin, &id).await) {
        assert!(Instant::now() < end, "CC_AUSENTE não abriu");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let path = format!("/api/v1/channels/{id}");
    let mut cfg = app.get(&path, &admin).await.json["config"].clone();
    cfg["captions"]["absence_alarm_s"] = json!(0);
    let r = with_if_match(
        &app,
        &admin,
        Method::PATCH,
        &path,
        Some(json!({"config": cfg})),
        "\"1\"",
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["restart_required"], false, "{}", r.text);
    let end = Instant::now() + Duration::from_secs(5);
    while has_cc(&status(&app, &admin, &id).await) {
        assert!(Instant::now() < end, "CC_AUSENTE não fechou");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let s = status(&app, &admin, &id).await;
    assert!(!has_cc(&s), "o alarme voltou: {s}");
    assert_eq!(s["pid"], pid, "o canal foi reiniciado");
    assert_eq!(s["state"], "on_air");
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "PGM"})),
    )
    .await
    .expect(200);
}

/// Uso do processador por canal (sem GPU): gravado, devolvido e validado.
#[tokio::test]
async fn uso_do_processador_gravado_e_validado() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let mut body = channel("PGM", 0, port());
    body["config"]["video"]["cpu_usage"] = json!("economico");
    let id = create(&app, &admin, body.clone()).await;
    let r = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    assert_eq!(r.json["config"]["video"]["cpu_usage"], "economico");
    body["name"] = json!("Outro");
    body["config"]["video"]["cpu_usage"] = json!("turbo");
    let r = app.post("/api/v1/channels", body, &admin).await;
    assert_eq!(r.status.as_u16(), 422, "{}", r.text);
    // canal antigo sem o campo: normal
    let id2 = create(&app, &admin, channel("Antigo", 1, port())).await;
    let r = app.get(&format!("/api/v1/channels/{id2}"), &admin).await;
    assert_eq!(r.json["config"]["video"]["cpu_usage"], "normal");
}

/// Legenda automática (Calíope) com um motor de mentira: as frases viram legenda no
/// canal, o painel vê o estado, e motor ausente ou que cai abre `LEGENDA_AUTO_PARADA`
/// sem derrubar o vídeo.
#[tokio::test]
async fn legenda_automatica_com_motor_de_mentira() {
    use std::os::unix::fs::PermissionsExt;
    let _g = serial().await;
    let dir = std::env::temp_dir().join(format!("morfeu-caliope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    // "python" de mentira: lê o áudio e devolve uma frase por segundo
    let engine = dir.join("bin/python");
    std::fs::write(
        &engine,
        "#!/bin/sh\n\
         printf '{\"type\":\"ready\",\"model\":\"teste\"}\\n'\n\
         n=0\n\
         while dd bs=32000 count=1 status=none of=/dev/null 2>/dev/null; do\n\
           n=$((n+1))\n\
           printf '{\"type\":\"text\",\"text\":\"Ação número %s em São Paulo\",\"latency_ms\":1500,\"rtf\":0.4}\\n' $n\n\
           sleep 1\n\
         done\n",
    )
    .unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = dir.join("caliope-asr.py");
    std::fs::write(&script, "").unwrap();
    let (d, s) = (dir.clone(), script.clone());
    let app = TestApp::with(move |c| {
        c.caliope_dir = d;
        c.caliope_script = s;
    })
    .await;
    let admin = app.admin().await;
    let mut body = channel("PGM", 0, port());
    body["config"]["captions"] = json!({"auto": "always", "absence_alarm_s": 0});
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;
    let end = Instant::now() + Duration::from_secs(20);
    let s = loop {
        let s = status(&app, &admin, &id).await;
        let ac = &s["metrics"]["auto_captions"];
        if ac["state"] == "ouvindo" && ac["lines"].as_array().is_some_and(|l| !l.is_empty()) {
            break s;
        }
        assert!(Instant::now() < end, "legenda automática não chegou: {s}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let ac = &s["metrics"]["auto_captions"];
    assert_eq!(ac["model"], "teste");
    assert_eq!(ac["latency_ms"], 1500);
    assert!(
        ac["lines"][0].as_str().unwrap().contains("São Paulo"),
        "{ac}"
    );
    // a legenda gerada está nos quadros (sai no TS como as do sinal)
    let end = Instant::now() + Duration::from_secs(10);
    while status(&app, &admin, &id).await["metrics"]["captions_present"] != true {
        assert!(Instant::now() < end, "quadros sem legenda");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "PGM"})),
    )
    .await
    .expect(200);

    // motor que cai logo: alarme aberto, vídeo segue no ar
    std::fs::write(
        &engine,
        "#!/bin/sh\necho 'modelo não encontrado' >&2\nexit 3\n",
    )
    .unwrap();
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let s = status(&app, &admin, &id).await;
        let open = s["alarms"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["code"] == "LEGENDA_AUTO_PARADA"));
        if open && s["metrics"]["auto_captions"]["state"] == "parada" {
            assert!(
                s["metrics"]["auto_captions"]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("modelo não encontrado"),
                "{s}"
            );
            assert_eq!(s["state"], "on_air");
            break;
        }
        assert!(
            Instant::now() < end,
            "alarme do motor parado não abriu: {s}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "PGM"})),
    )
    .await
    .expect(200);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sem o Calíope instalado: o canal entra no ar e o alarme diz como instalar.
#[tokio::test]
async fn legenda_automatica_sem_motor_instalado() {
    let _g = serial().await;
    let app = TestApp::with(|c| c.caliope_dir = "/nao/existe".into()).await;
    let admin = app.admin().await;
    let mut body = channel("PGM", 0, port());
    body["config"]["captions"] = json!({"auto": "when_missing"});
    let id = create(&app, &admin, body).await;
    action(&app, &admin, &id, "start", None).await.expect(200);
    wait_state(&app, &admin, &id, "on_air", 15).await;
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let s = status(&app, &admin, &id).await;
        let alarm = s["alarms"].as_array().and_then(|a| {
            a.iter()
                .find(|x| x["code"] == "LEGENDA_AUTO_PARADA")
                .cloned()
        });
        if let (Some(a), Some(st)) = (alarm, s["metrics"]["auto_captions"]["state"].as_str()) {
            assert!(a.to_string().contains("morfeuctl legenda instalar"), "{a}");
            assert_eq!(st, "nao_instalada");
            break;
        }
        assert!(Instant::now() < end, "sem alarme: {s}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    action(
        &app,
        &admin,
        &id,
        "stop",
        Some(json!({"confirm_name": "PGM"})),
    )
    .await
    .expect(200);
}

/// Vocabulário da emissora: gravado, limpo, auditado e escrito no arquivo do motor.
#[tokio::test]
async fn vocabulario_da_legenda_automatica() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let r = app.get("/api/v1/system/captions", &admin).await;
    r.expect(200);
    assert_eq!(r.json["installed"], false);
    assert_eq!(r.json["vocabulary"]["terms"], json!([]));
    let r = app
        .call(
            Method::PUT,
            "/api/v1/system/captions/vocabulary",
            Some(json!({"terms": ["Aracaju", " aracaju ", "Atalaia"], "fixes": [["ara caju", "Aracaju"]]})),
            &admin,
        )
        .await;
    r.expect(200);
    assert_eq!(r.json["vocabulary"]["terms"], json!(["Aracaju", "Atalaia"]));
    let file = app.st.cfg.data_dir.join("caliope/vocabulario.json");
    let v: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(v["fixes"], json!([["ara caju", "Aracaju"]]));
    let r = app.get("/api/v1/system/captions", &admin).await;
    assert_eq!(r.json["vocabulary"]["terms"][1], "Atalaia");
}
