//! M12: alarmes com persistência e histerese, histórico, reconhecimento, definições,
//! notificações por webhook e SNMP, saúde do servidor, `/metrics` e retenção.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::many_single_char_names
)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, Method, StatusCode};
use common::*;
use morfeu_api::manager::{Live, LiveEvent};
use morfeu_proto::state::ChannelState;
use serde_json::{json, Value};

fn channel(name: &str, sdi: u8) -> Value {
    json!({
        "name": name, "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": format!("decklink:0:{sdi}")},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 15000 + u16::from(sdi)}}]
    })
}

async fn create_channel(app: &TestApp, auth: &Auth, name: &str, sdi: u8) -> String {
    let r = app.post("/api/v1/channels", channel(name, sdi), auth).await;
    r.expect(201);
    r.json["id"].as_str().unwrap().to_string()
}

fn status(app: &TestApp, id: &str, state: ChannelState, restarts: u32) {
    app.st.manager.publish(LiveEvent::Status {
        channel_id: id.to_string(),
        live: Box::new(Live {
            state,
            reason: None,
            since: String::new(),
            metrics: None,
            pid: None,
            restarts,
            alarms: Vec::new(),
            current_break: None,
        }),
    });
}

fn worker_alarm(app: &TestApp, id: &str, code: &str, raised: bool) {
    app.st.manager.publish(LiveEvent::ChannelEvent {
        channel_id: id.to_string(),
        at: app.st.now_iso(),
        kind: if raised { "alarm_raised" } else { "alarm_cleared" }.into(),
        data: json!({"code": code, "output_id": null, "value": 3.0, "message": format!("{code} de teste")}),
    });
}

/// Deixa o serviço de alarmes consumir os eventos publicados e avalia.
async fn settle(app: &TestApp) {
    tokio::time::sleep(Duration::from_millis(60)).await;
    app.st.alarms.tick_now().await;
}

/// Alarmes abertos de canais (os do servidor, como CPU alta com o relógio de teste
/// avançado e a máquina ocupada, ficam de fora).
async fn active(app: &TestApp, auth: &Auth) -> Vec<Value> {
    active_all(app, auth)
        .await
        .into_iter()
        .filter(|a| !a["channel_id"].is_null())
        .collect()
}

async fn active_all(app: &TestApp, auth: &Auth) -> Vec<Value> {
    let r = app.get("/api/v1/alarms/active", auth).await;
    r.expect(200);
    r.json["items"].as_array().unwrap().clone()
}

fn codes(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|a| a["code"].as_str().unwrap().to_string())
        .collect()
}

async fn call(
    app: &TestApp,
    m: Method,
    path: &str,
    body: Option<Value>,
    auth: &Auth,
    etag: Option<i64>,
) -> Resp {
    let mut b = axum::http::Request::builder()
        .method(m)
        .uri(path)
        .header("x-real-ip", "10.0.0.50");
    if let Auth::Session(s) = auth {
        b = b
            .header("cookie", &s.cookie)
            .header("x-morfeu-csrf", &s.csrf);
    }
    if let Some(v) = etag {
        b = b.header("if-match", format!("\"{v}\""));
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
async fn entrada_perdida_com_persistencia_historico_e_reconhecimento() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    let mut ws_rx = app.st.manager.subscribe();

    status(&app, &id, ChannelState::NoInput, 0);
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty(), "abriu antes de 1 s");
    app.clock.advance(Duration::from_secs(1));
    settle(&app).await;
    let items = active(&app, &admin).await;
    assert_eq!(codes(&items), ["ENTRADA_PERDIDA"]);
    assert_eq!(items[0]["severity"], "critical");
    assert_eq!(items[0]["channel_name"], "Programa");
    let alarm_id = items[0]["id"].as_str().unwrap().to_string();

    // o WebSocket recebe alarm.opened
    let mut opened = false;
    while let Ok(ev) = ws_rx.try_recv() {
        if let LiveEvent::AlarmOpened { alarm } = ev {
            opened = alarm["code"] == "ENTRADA_PERDIDA";
        }
    }
    assert!(opened, "sem alarm.opened no WebSocket");

    // operador reconhece; visualizador não pode
    let viewer = app.user(&admin, "vera", "viewer").await;
    let op = app.user(&admin, "otavio", "operator").await;
    app.post(
        &format!("/api/v1/alarms/{alarm_id}/actions/ack"),
        json!({}),
        &viewer,
    )
    .await
    .expect(403);
    let r = app
        .post(
            &format!("/api/v1/alarms/{alarm_id}/actions/ack"),
            json!({}),
            &op,
        )
        .await;
    r.expect(200);
    assert_eq!(r.json["acked_by"], "otavio");
    assert!(app.audit_actions().await.contains(&"alarm.ack".to_string()));
    assert_eq!(
        app.get("/api/v1/alarms/active", &viewer).await.json["unacknowledged"],
        0
    );

    // sinal volta: histerese de 2 s
    status(&app, &id, ChannelState::OnAir, 0);
    settle(&app).await;
    app.clock.advance(Duration::from_millis(1500));
    settle(&app).await;
    assert_eq!(
        active(&app, &admin).await.len(),
        1,
        "fechou antes da histerese"
    );
    app.clock.advance(Duration::from_millis(600));
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty());

    let h = app
        .get(&format!("/api/v1/alarms/history?channel_id={id}"), &viewer)
        .await;
    h.expect(200);
    let a = &h.json["items"][0];
    assert_eq!(a["code"], "ENTRADA_PERDIDA");
    assert!(a["cleared_at"].is_string());
    assert!(
        (a["duration_s"].as_f64().unwrap() - 2.1).abs() < 0.01,
        "{a}"
    );
    assert_eq!(
        app.get("/api/v1/alarms/history?severity=urgente", &viewer)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn historico_paginado_e_filtrado() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let a = create_channel(&app, &admin, "A", 0).await;
    let b = create_channel(&app, &admin, "B", 1).await;
    for i in 0..3 {
        for id in [&a, &b] {
            worker_alarm(&app, id, "TS_ERROS_CC", true);
        }
        settle(&app).await;
        app.clock.advance(Duration::from_secs(1));
        for id in [&a, &b] {
            worker_alarm(&app, id, "TS_ERROS_CC", false);
        }
        settle(&app).await;
        app.clock.advance(Duration::from_secs(60 + i));
    }
    let r = app
        .get(
            &format!("/api/v1/alarms/history?channel_id={a}&limit=2"),
            &admin,
        )
        .await;
    r.expect(200);
    assert_eq!(r.json["items"].as_array().unwrap().len(), 2);
    let cursor = r.json["next_cursor"].as_str().unwrap().to_string();
    let r2 = app
        .get(
            &format!("/api/v1/alarms/history?channel_id={a}&limit=2&cursor={cursor}"),
            &admin,
        )
        .await;
    assert_eq!(r2.json["items"].as_array().unwrap().len(), 1);
    assert!(r2.json["next_cursor"].is_null());
    let all = app
        .get("/api/v1/alarms/history?code=TS_ERROS_CC", &admin)
        .await;
    assert_eq!(all.json["items"].as_array().unwrap().len(), 6);
    assert!(all.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["severity"] == "minor"));
}

#[tokio::test]
async fn definicoes_alteram_severidade_e_desligam() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    let eng = app.user(&admin, "edu", "engineering").await;
    let op = app.user(&admin, "otavio", "operator").await;

    let defs = app.get("/api/v1/alarm-definitions", &op).await;
    defs.expect(200);
    let list = defs.json["items"].as_array().unwrap();
    assert!(list.len() >= 20);
    let cpu = list.iter().find(|d| d["code"] == "CPU_ALTA").unwrap();
    assert_eq!(cpu["threshold"], 90.0);
    assert_eq!(cpu["scope"], "system");

    app.call(
        Method::PATCH,
        "/api/v1/alarm-definitions/CC_AUSENTE",
        Some(json!({"severity": "minor"})),
        &op,
    )
    .await
    .expect(403);
    let r = app
        .call(
            Method::PATCH,
            "/api/v1/alarm-definitions/CC_AUSENTE",
            Some(json!({"persistence_ms": 4_000_000})),
            &eng,
        )
        .await;
    r.expect(422);
    let r = app
        .call(
            Method::PATCH,
            "/api/v1/alarm-definitions/CPU_ALTA",
            Some(json!({"threshold": null})),
            &eng,
        )
        .await;
    r.expect(422);
    let r = app
        .call(
            Method::PATCH,
            "/api/v1/alarm-definitions/CC_AUSENTE",
            Some(json!({"severity": "minor"})),
            &eng,
        )
        .await;
    r.expect(200);
    assert_eq!(r.json["updated_by"], "edu");

    worker_alarm(&app, &id, "CC_AUSENTE", true);
    settle(&app).await;
    let items = active(&app, &admin).await;
    assert_eq!(items[0]["severity"], "minor");

    // desligar fecha o que está aberto e impede novas aberturas
    app.call(
        Method::PATCH,
        "/api/v1/alarm-definitions/CC_AUSENTE",
        Some(json!({"enabled": false})),
        &eng,
    )
    .await
    .expect(200);
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty());
    worker_alarm(&app, &id, "CC_AUSENTE", false);
    worker_alarm(&app, &id, "CC_AUSENTE", true);
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty());
    assert!(app
        .audit_actions()
        .await
        .contains(&"alarm_definition.update".to_string()));
    app.call(
        Method::PATCH,
        "/api/v1/alarm-definitions/NAO_EXISTE",
        Some(json!({})),
        &eng,
    )
    .await
    .expect(404);
}

#[tokio::test]
async fn reinicio_e_falha_do_canal_viram_alarmes() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    status(&app, &id, ChannelState::OnAir, 0);
    status(&app, &id, ChannelState::Restarting, 1);
    settle(&app).await;
    assert_eq!(codes(&active(&app, &admin).await), ["CANAL_REINICIADO"]);
    status(&app, &id, ChannelState::Failed, 5);
    settle(&app).await;
    let c = codes(&active(&app, &admin).await);
    assert!(c.contains(&"CANAL_FALHOU".to_string()), "{c:?}");
    // parado a pedido: tudo do canal fecha
    status(&app, &id, ChannelState::Stopped, 0);
    settle(&app).await;
    app.clock.advance(Duration::from_secs(61));
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty());
}

#[tokio::test]
async fn alarme_piscando_vira_intermitente() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Externa", 0).await;
    // destino aceitando tudo: conta quantas notificações seriam enviadas
    let r = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "webhook", "name": "Contador", "config": {"url": "http://127.0.0.1:9/x"},
                   "min_severity": "info", "enabled": true}),
            &admin,
        )
        .await;
    r.expect(201);
    for _ in 0..8 {
        worker_alarm(&app, &id, "ENTRADA_INSTAVEL", true);
        settle(&app).await;
        app.clock.advance(Duration::from_secs(5));
        worker_alarm(&app, &id, "ENTRADA_INSTAVEL", false);
        settle(&app).await;
        app.clock.advance(Duration::from_secs(5));
    }
    let h = app
        .get("/api/v1/alarms/history?code=ALARME_INTERMITENTE", &admin)
        .await;
    assert_eq!(h.json["items"].as_array().unwrap().len(), 1, "{}", h.text);
    assert!(h.json["items"][0]["message"]
        .as_str()
        .unwrap()
        .contains("ENTRADA_INSTAVEL"));
    // 5 aberturas e 4 fechamentos notificados até o pisca ser reconhecido, mais o intermitente
    let sent: Vec<(String, String)> = sqlx::query_as(
        "SELECT o.transition, a.code FROM notification_outbox o JOIN alarm_event a ON a.id = o.alarm_event_id",
    )
    .fetch_all(&app.st.db)
    .await
    .unwrap();
    let instavel = sent.iter().filter(|(_, c)| c == "ENTRADA_INSTAVEL").count();
    assert_eq!(instavel, 9, "{sent:?}");
    assert_eq!(
        sent.iter()
            .filter(|(_, c)| c == "ALARME_INTERMITENTE")
            .count(),
        1
    );
    // 8 aberturas registradas no histórico, mesmo sem notificar todas
    let h = app
        .get(
            "/api/v1/alarms/history?code=ENTRADA_INSTAVEL&limit=100",
            &admin,
        )
        .await;
    assert_eq!(h.json["items"].as_array().unwrap().len(), 8);
    // estabilizou: fecha depois de 10 min de calma
    app.clock.advance(Duration::from_secs(600));
    settle(&app).await;
    assert!(active(&app, &admin).await.is_empty());
}

/// Receptor de webhook de teste: guarda os pedidos e responde com o status da vez.
#[derive(Clone, Default)]
struct Receiver {
    got: Arc<Mutex<Vec<(HeaderMap, String)>>>,
    fail: Arc<Mutex<bool>>,
}

async fn receiver() -> (Receiver, String) {
    let r = Receiver::default();
    let state = r.clone();
    let app = axum::Router::new()
        .route(
            "/hook",
            axum::routing::post(
                |axum::extract::State(s): axum::extract::State<Receiver>,
                 h: HeaderMap,
                 body: String| async move {
                    s.got.lock().unwrap().push((h, body));
                    if *s.fail.lock().unwrap() {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        StatusCode::NO_CONTENT
                    }
                },
            ),
        )
        .with_state(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await });
    (r, url)
}

async fn wait_for(r: &Receiver, n: usize) -> Vec<(HeaderMap, String)> {
    for _ in 0..60 {
        if r.got.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    r.got.lock().unwrap().clone()
}

#[tokio::test]
async fn webhook_assinado_com_novas_tentativas_e_desistencia() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    let (rx, url) = receiver().await;
    let secret = "segredo-do-hmac-1234";
    let t = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "webhook", "name": "Automação", "config": {"url": url},
                   "secret": secret, "min_severity": "major"}),
            &admin,
        )
        .await;
    t.expect(201);
    assert_eq!(t.json["secret"], json!({"set": true, "last4": "1234"}));
    assert!(!t.text.contains(secret));
    let tid = t.json["id"].as_str().unwrap().to_string();

    // alarme menor não vai (mínimo: maior)
    worker_alarm(&app, &id, "TS_ERROS_CC", true);
    worker_alarm(&app, &id, "BISS_CHAVE_INVALIDA", true);
    settle(&app).await;
    app.st.notifier.run_once().await;
    let got = wait_for(&rx, 1).await;
    assert_eq!(got.len(), 1);
    let (h, body) = &got[0];
    let v: Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["event"], "alarm.opened");
    assert_eq!(v["alarm"]["code"], "BISS_CHAVE_INVALIDA");
    assert_eq!(v["alarm"]["severity"], "critical");
    assert_eq!(v["channel"]["name"], "Programa");
    assert_eq!(
        h["x-morfeu-signature"].to_str().unwrap(),
        morfeu_api::notify::sign(secret, body.as_bytes())
    );
    assert!(!h["x-morfeu-delivery"].is_empty());

    worker_alarm(&app, &id, "BISS_CHAVE_INVALIDA", false);
    settle(&app).await;
    app.st.notifier.run_once().await;
    let got = wait_for(&rx, 2).await;
    let v: Value = serde_json::from_str(&got[1].1).unwrap();
    assert_eq!(v["event"], "alarm.cleared");
    assert!(v["alarm"]["cleared_at"].is_string());

    // receptor fora do ar: 1 + 3 tentativas (10 s, 60 s, 300 s), depois desiste e alarma
    *rx.fail.lock().unwrap() = true;
    worker_alarm(&app, &id, "BISS_CHAVE_INVALIDA", true);
    settle(&app).await;
    for wait in [0, 10, 60, 300] {
        app.clock.advance(Duration::from_secs(wait));
        app.st.notifier.run_once().await;
    }
    let got = wait_for(&rx, 6).await;
    assert_eq!(got.len(), 6, "tentativas");
    let (attempts, gave_up, err): (i64, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT attempts, gave_up_at, last_error FROM notification_outbox ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.st.db)
    .await
    .unwrap();
    assert_eq!(attempts, 4);
    assert!(gave_up.is_some());
    assert_eq!(err.as_deref(), Some("HTTP 500"));
    settle(&app).await;
    let open = active_all(&app, &admin).await;
    let fail = open
        .iter()
        .find(|a| a["code"] == "NOTIFICACAO_FALHOU")
        .expect("NOTIFICACAO_FALHOU");
    assert_eq!(fail["output_id"], tid.as_str());
    assert!(fail["message"].as_str().unwrap().contains("Automação"));
    let list = app.get("/api/v1/notification-targets", &admin).await;
    assert_eq!(list.json["items"][0]["last_delivery"]["ok"], false);

    // volta: o botão "Testar" confirma, e a próxima entrega fecha o alarme
    *rx.fail.lock().unwrap() = false;
    let test = app
        .post(
            &format!("/api/v1/notification-targets/{tid}/actions/test"),
            json!({}),
            &admin,
        )
        .await;
    test.expect(200);
    assert_eq!(test.json["ok"], true, "{}", test.text);
    worker_alarm(&app, &id, "BISS_CHAVE_INVALIDA", false);
    settle(&app).await;
    app.st.notifier.run_once().await;
    settle(&app).await;
    assert!(!codes(&active_all(&app, &admin).await).contains(&"NOTIFICACAO_FALHOU".to_string()));
    assert!(app
        .audit_actions()
        .await
        .contains(&"notification_target.test".to_string()));
}

#[tokio::test]
async fn destinos_validados_mascarados_e_protegidos_contra_ssrf() {
    let app = TestApp::with(|c| c.webhook_allow_loopback = false).await;
    let admin = app.admin().await;
    let eng = app.user(&admin, "edu", "engineering").await;
    let bad = [
        json!({"kind": "webhook", "name": "x", "config": {"url": "ftp://a/b"}}),
        json!({"kind": "webhook", "name": "x", "config": {"url": "https://u:p@a/b"}}),
        json!({"kind": "webhook", "name": "x", "config": {"url": "https://a/b"}, "secret": "curto"}),
        json!({"kind": "snmp_v2c", "name": "x", "config": {"host": "10.0.0.9"}}),
        json!({"kind": "snmp_v3", "name": "x", "config": {"host": "10.0.0.9", "user": "m"}, "secret": {"auth": "a", "priv": "b"}}),
        json!({"kind": "snmp_v3", "name": "x", "config": {"host": "10.0.0.9"}, "secret": {"auth": "12345678", "priv": "12345678"}}),
        json!({"kind": "telegram", "name": "x", "config": {}}),
    ];
    for b in bad {
        let r = app
            .post("/api/v1/notification-targets", b.clone(), &admin)
            .await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{b} → {}",
            r.text
        );
    }
    app.post(
        "/api/v1/notification-targets",
        json!({"kind": "snmp_v2c", "name": "NMS", "config": {"host": "10.0.0.9"}, "secret": "public"}),
        &eng,
    )
    .await
    .expect(403);
    let r = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "snmp_v3", "name": "NMS", "config": {"host": "nms.tvatalaia.local", "user": "morfeu"},
                   "secret": {"auth": "auth-frase-123", "priv": "priv-frase-456"}}),
            &admin,
        )
        .await;
    r.expect(201);
    assert!(!r.text.contains("frase"));
    assert_eq!(r.json["secret"]["last4"], "****");
    let id = r.json["id"].as_str().unwrap().to_string();
    // alteração sem segredo mantém o segredo; com If-Match
    let p = call(
        &app,
        Method::PATCH,
        &format!("/api/v1/notification-targets/{id}"),
        Some(json!({"min_severity": "critical"})),
        &admin,
        Some(1),
    )
    .await;
    p.expect(200);
    assert_eq!(p.json["secret"]["set"], true);
    assert_eq!(p.json["min_severity"], "critical");
    call(
        &app,
        Method::PATCH,
        &format!("/api/v1/notification-targets/{id}"),
        Some(json!({"secret": null})),
        &admin,
        Some(2),
    )
    .await
    .expect(422);

    // webhook para o endereço de metadados da nuvem: bloqueado na entrega
    let w = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "webhook", "name": "Metadados", "config": {"url": "http://169.254.169.254/latest"}}),
            &admin,
        )
        .await;
    w.expect(201);
    let wid = w.json["id"].as_str().unwrap();
    let t = app
        .post(
            &format!("/api/v1/notification-targets/{wid}/actions/test"),
            json!({}),
            &admin,
        )
        .await;
    assert_eq!(t.json["ok"], false);
    assert!(
        t.json["error"].as_str().unwrap().contains("bloqueado"),
        "{}",
        t.text
    );
    let l = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "webhook", "name": "Local", "config": {"url": "http://127.0.0.1:8080/x"}}),
            &admin,
        )
        .await;
    let lid = l.json["id"].as_str().unwrap();
    let t = app
        .post(
            &format!("/api/v1/notification-targets/{lid}/actions/test"),
            json!({}),
            &admin,
        )
        .await;
    assert!(t.json["error"].as_str().unwrap().contains("bloqueado"));

    call(
        &app,
        Method::DELETE,
        &format!("/api/v1/notification-targets/{id}"),
        None,
        &admin,
        Some(1),
    )
    .await
    .expect(412);
    call(
        &app,
        Method::DELETE,
        &format!("/api/v1/notification-targets/{id}"),
        None,
        &admin,
        Some(2),
    )
    .await
    .expect(204);
    let acts = app.audit_actions().await;
    for a in [
        "notification_target.create",
        "notification_target.update",
        "notification_target.delete",
    ] {
        assert!(acts.contains(&a.to_string()), "{a}");
    }
}

/// `snmptrapd` de teste numa porta alta; devolve a saída e o processo.
fn trapd(port: u16, conf: &str) -> Option<(tokio::process::Child, std::path::PathBuf)> {
    if std::process::Command::new("snmptrapd")
        .arg("-v")
        .output()
        .is_err()
    {
        eprintln!("snmptrapd ausente: teste SNMP pulado");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("morfeu-trapd-{port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("snmptrapd.conf"), conf).unwrap();
    let log = dir.join("traps.log");
    let child = tokio::process::Command::new("snmptrapd")
        .args(["-f", "-C", "-n", "-On", "-Lf"])
        .arg(&log)
        .arg("-c")
        .arg(dir.join("snmptrapd.conf"))
        .arg(format!("udp:127.0.0.1:{port}"))
        .env("SNMP_PERSISTENT_DIR", &dir)
        .env("MIBS", "")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    Some((child, log))
}

async fn wait_log(log: &std::path::Path, needle: &str) -> String {
    for _ in 0..50 {
        let t = std::fs::read_to_string(log).unwrap_or_default();
        if t.contains(needle) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    std::fs::read_to_string(log).unwrap_or_default()
}

#[tokio::test]
async fn traps_snmp_v2c_e_v3() {
    let Some((_v2, log2)) = trapd(16_262, "disableAuthorization yes\n") else {
        return;
    };
    let engine = "0x80001f88040102030405060708";
    let Some((_v3, log3)) = trapd(
        16_263,
        &format!(
            "createUser -e {engine} morfeu SHA auth-frase-123 AES priv-frase-456\nauthUser log morfeu\n"
        ),
    ) else {
        return;
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    let v2 = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "snmp_v2c", "name": "NMS v2c", "config": {"host": "127.0.0.1", "port": 16262},
                   "secret": "public", "min_severity": "warning"}),
            &admin,
        )
        .await;
    v2.expect(201);
    let v3 = app
        .post(
            "/api/v1/notification-targets",
            json!({"kind": "snmp_v3", "name": "NMS v3", "config": {"host": "127.0.0.1", "port": 16263,
                   "user": "morfeu", "engine_id": engine},
                   "secret": {"auth": "auth-frase-123", "priv": "priv-frase-456"}}),
            &admin,
        )
        .await;
    v3.expect(201);
    let v3id = v3.json["id"].as_str().unwrap();
    let t = app
        .post(
            &format!("/api/v1/notification-targets/{v3id}/actions/test"),
            json!({}),
            &admin,
        )
        .await;
    assert_eq!(t.json["ok"], true, "{}", t.text);
    let text = wait_log(&log3, "TESTE").await;
    assert!(
        text.contains(".8072.9999.9999.2026.0.3"),
        "trap de teste v3:\n{text}"
    );

    status(&app, &id, ChannelState::NoInput, 0);
    settle(&app).await;
    app.clock.advance(Duration::from_secs(1));
    settle(&app).await;
    app.st.notifier.run_once().await;
    let text = wait_log(&log2, "ENTRADA_PERDIDA").await;
    assert!(
        text.contains(".8072.9999.9999.2026.0.1"),
        "trap de abertura:\n{text}"
    );
    assert!(text.contains("\"Programa\""), "{text}");
    assert!(text.contains("INTEGER: 1"), "severidade crítica:\n{text}");
    assert!(wait_log(&log3, "ENTRADA_PERDIDA")
        .await
        .contains("ENTRADA_PERDIDA"));
    // as credenciais nunca vão na linha de comando nem ficam no disco
    assert!(
        std::fs::read_dir(app.st.cfg.run_dir.clone()).map_or(true, |d| d
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().starts_with("snmp-")))
    );
}

#[tokio::test]
async fn saude_do_servidor_e_historico_por_minuto() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.st.health.sample().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    app.st.health.sample().await;
    let h = app.get("/api/v1/system/health", &admin).await;
    h.expect(200);
    assert!(h.json["cpu_cores"].as_u64().unwrap() >= 1);
    assert!(h.json["mem_pct"].as_f64().unwrap() > 0.0);
    assert!(h.json["disk_pct"].is_number());
    assert!(h.json["cpu_pct"].is_number());
    // virou o minuto: grava média, mínimo e máximo do anterior
    app.clock.advance(Duration::from_secs(60));
    app.st.health.sample().await;
    let r = app
        .get("/api/v1/system/health/history?metric=mem_pct", &admin)
        .await;
    r.expect(200);
    let pts = r.json["points"].as_array().unwrap();
    assert_eq!(pts.len(), 1, "{}", r.text);
    assert!(pts[0]["min"].as_f64().unwrap() <= pts[0]["max"].as_f64().unwrap());
    assert!(r.json["available"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m == "cpu_pct"));
}

#[tokio::test]
async fn alarme_de_limite_do_sistema() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let eng = app.user(&admin, "edu", "engineering").await;
    // limite de memória em 1%: qualquer servidor passa
    app.call(
        Method::PATCH,
        "/api/v1/alarm-definitions/MEMORIA_ALTA",
        Some(json!({"threshold": 1.0, "persistence_ms": 0})),
        &eng,
    )
    .await
    .expect(200);
    app.st.health.sample().await;
    settle(&app).await;
    let a = active_all(&app, &admin).await;
    let mem = a
        .iter()
        .find(|x| x["code"] == "MEMORIA_ALTA")
        .expect("MEMORIA_ALTA");
    assert!(mem["channel_id"].is_null());
    assert!(mem["value"].as_f64().unwrap() > 1.0);
    assert!(mem["message"].as_str().unwrap().starts_with("Memória em"));
}

#[tokio::test]
async fn metrics_no_formato_prometheus() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Programa", 0).await;
    app.st.health.sample().await;
    assert_eq!(
        app.get("/metrics", &Auth::None).await.status,
        StatusCode::UNAUTHORIZED
    );
    let tok = app
        .post(
            "/api/v1/tokens",
            json!({"name": "prometheus", "role": "viewer"}),
            &admin,
        )
        .await;
    tok.expect(201);
    let r = app
        .get(
            "/metrics",
            &Auth::Bearer(tok.json["token"].as_str().unwrap().into()),
        )
        .await;
    r.expect(200);
    assert!(r.headers["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain; version=0.0.4"));
    assert!(r.text.contains("# TYPE morfeu_channel_state gauge"));
    assert!(r.text.contains(&format!(
        "morfeu_channel_state{{channel_id=\"{id}\",channel=\"Programa\",state=\"stopped\"}} 1"
    )));
    assert!(r
        .text
        .contains("morfeu_alarms_active{severity=\"critical\"} 0"));
    assert!(r.text.contains("morfeu_system_memory_percent "));

    // Prometheus da TI liberado por IP, sem token
    let app2 = TestApp::with(|c| c.metrics_allow_ips = vec!["10.0.0.50".parse().unwrap()]).await;
    app2.setup().await;
    app2.get("/metrics", &Auth::None).await.expect(200);
}

#[tokio::test]
async fn retencao_apaga_o_vencido_e_anonimiza() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let id = create_channel(&app, &admin, "Antigo", 0).await;
    let (uid, _) = app.create_user(&admin, "saiu", "viewer").await;
    worker_alarm(&app, &id, "TS_ERROS_CC", true);
    settle(&app).await;
    worker_alarm(&app, &id, "TS_ERROS_CC", false);
    settle(&app).await;
    sqlx::query("INSERT INTO metric_minute (scope, metric, minute, avg, min, max) VALUES ('system','cpu_pct','2026-12-06T12:00:00.000Z',1,1,1)")
        .execute(&app.st.db)
        .await
        .unwrap();
    // exclui usuário e canal
    let u = app.get(&format!("/api/v1/users/{uid}"), &admin).await;
    let v: i64 = u.headers["etag"]
        .to_str()
        .unwrap()
        .trim_matches('"')
        .parse()
        .unwrap();
    call(
        &app,
        Method::DELETE,
        &format!("/api/v1/users/{uid}"),
        None,
        &admin,
        Some(v),
    )
    .await
    .expect(204);
    let c = app.get(&format!("/api/v1/channels/{id}"), &admin).await;
    let cv: i64 = c.headers["etag"]
        .to_str()
        .unwrap()
        .trim_matches('"')
        .parse()
        .unwrap();
    call(
        &app,
        Method::DELETE,
        &format!("/api/v1/channels/{id}"),
        None,
        &admin,
        Some(cv),
    )
    .await
    .expect(204);

    // nada vence antes do prazo
    let r0 = morfeu_api::retention::run_once(
        &app.st.db,
        app.clock.as_ref(),
        &app.st.write_lock,
        &app.st.cfg.data_dir,
    )
    .await
    .unwrap();
    assert_eq!(r0.users_anonymized + r0.channels + r0.audit + r0.alarms, 0);

    app.clock.advance(Duration::from_secs(400 * 86_400));
    let r = morfeu_api::retention::run_once(
        &app.st.db,
        app.clock.as_ref(),
        &app.st.write_lock,
        &app.st.cfg.data_dir,
    )
    .await
    .unwrap();
    assert_eq!(r.metrics, 1);
    assert_eq!(r.alarms, 1);
    assert_eq!(r.channels, 1);
    assert_eq!(r.users_anonymized, 1);
    assert!(r.audit > 3);
    assert!(r.channel_events >= 2);
    let (name, email, hash): (String, Option<String>, String) =
        sqlx::query_as("SELECT display_name, email, password_hash FROM user WHERE id = ?")
            .bind(&uid)
            .fetch_one(&app.st.db)
            .await
            .unwrap();
    assert_eq!(name, "Usuário excluído");
    assert!(email.is_none());
    assert_eq!(hash, "!");
    // a remoção da auditoria fica registrada e a cadeia continua íntegra
    assert_eq!(app.audit_actions().await, ["audit.retention"]);
    let v = app.get("/api/v1/audit/verify", &admin).await;
    // a sessão do admin venceu com os 400 dias: entra de novo
    let admin = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());
    let v = if v.status == StatusCode::OK {
        v
    } else {
        app.get("/api/v1/audit/verify", &admin).await
    };
    assert_eq!(v.json["ok"], true, "{}", v.text);
    // a trava voltou a fechar
    assert!(sqlx::query("DELETE FROM audit_log")
        .execute(&app.st.db)
        .await
        .is_err());
}
