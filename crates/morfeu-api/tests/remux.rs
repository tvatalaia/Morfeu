//! Re-mux de BTS pela API (ADR-009, H1): cria, põe no ar, recebe o BTS de teste, confere a
//! NIT do novo canal na saída e o relatório (de/para), edita no ar e valida.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::cast_precision_loss
)]

mod common;

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use axum::http::Method;
use common::*;
use morfeu_core::bts::{nit_info, pid, test_signal, BTS, NIT_PID};
use serde_json::{json, Value};

async fn with_etag(app: &TestApp, auth: &Auth, m: Method, path: &str, body: Value, v: i64) -> Resp {
    let mut b = axum::http::Request::builder()
        .method(m)
        .uri(path)
        .header("x-real-ip", "10.0.0.50")
        .header("if-match", format!("\"{v}\""))
        .header("content-type", "application/json");
    if let Auth::Session(s) = auth {
        b = b
            .header("cookie", &s.cookie)
            .header("x-morfeu-csrf", &s.csrf);
    }
    app.send(b.body(axum::body::Body::from(body.to_string())).unwrap())
        .await
}

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Manda `frames` quadros do BTS de teste e devolve o que chegou na saída.
fn pump(port_in: u16, rx: &UdpSocket, frames: usize) -> Vec<u8> {
    let signal = test_signal(frames, true);
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let rx = rx.try_clone().unwrap();
    let reader = std::thread::spawn(move || {
        let mut got = Vec::new();
        let mut buf = vec![0u8; 65_536];
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            match rx.recv(&mut buf) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) if !got.is_empty() => break,
                Err(_) => {}
            }
        }
        got
    });
    for (k, c) in signal.chunks(7 * BTS).enumerate() {
        tx.send_to(c, ("127.0.0.1", port_in)).unwrap();
        if k % 20 == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    reader.join().unwrap()
}

fn last_nit(data: &[u8]) -> morfeu_core::bts::NitInfo {
    let p = data
        .chunks_exact(BTS)
        .rfind(|p| pid(p) == NIT_PID && p[1] & 0x40 != 0)
        .expect("NIT na saída");
    let s = &p[5..188];
    let len = 3 + ((usize::from(s[1] & 0x0F) << 8) | usize::from(s[2]));
    nit_info(&s[..len]).unwrap()
}

// várias threads: o teste espera o socket sem await e o supervisor tem de rodar
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remux_pela_api_troca_o_canal_e_edita_no_ar() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let (pin, rx) = (free_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    rx.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let pout = rx.local_addr().unwrap().port();
    let body = json!({
        "name": "Retransmissora Itabaiana",
        "input": {"address": "127.0.0.1", "port": pin},
        "output": {"address": "127.0.0.1", "port": pout},
        "patch": {"channel": 22, "area_code": 1802, "ts_name": "TV ATALAIA ITABAIANA"}
    });

    // validação
    let mut bad = body.clone();
    bad["patch"]["channel"] = json!(60);
    let r = app.post("/api/v1/remuxes", bad, &admin).await;
    r.expect(422);
    assert!(r.text.contains("patch.channel"), "{}", r.text);
    let mut bad = body.clone();
    bad["output"] = json!({"address": "127.0.0.1", "port": pin});
    assert!(app
        .post("/api/v1/remuxes", bad, &admin)
        .await
        .text
        .contains("mesmo endereço"));
    let op = app.user(&admin, "operador", "operator").await;
    app.post("/api/v1/remuxes", body.clone(), &op)
        .await
        .expect(403);

    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    r.expect(201);
    let id = r.json["id"].as_str().unwrap().to_string();
    assert_eq!(r.json["frequency_hz"], 521_142_857);
    assert_eq!(r.json["status"]["state"], "stopped");
    app.post("/api/v1/remuxes", body.clone(), &admin)
        .await
        .expect(422);

    // o operador põe no ar
    app.post(
        &format!("/api/v1/remuxes/{id}/actions/start"),
        json!({}),
        &op,
    )
    .await
    .expect(200);
    std::thread::sleep(Duration::from_millis(500));
    let got = pump(pin, &rx, 3);
    assert_eq!(got.len(), 3 * 4352 * BTS, "todos os pacotes");
    let nit = last_nit(&got);
    assert_eq!((nit.channel, nit.area_code), (Some(22), Some(1802)));
    assert_eq!(nit.ts_name.as_deref(), Some("TV ATALAIA ITABAIANA"));

    // o relatório mostra o de/para
    let t0 = Instant::now();
    let st = loop {
        let v = app.get(&format!("/api/v1/remuxes/{id}"), &admin).await.json;
        if v["status"]["stats"]["nit_in"].is_object() || t0.elapsed() > Duration::from_secs(4) {
            break v;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    let s = &st["status"]["stats"];
    assert_eq!(s["nit_in"]["channel"], 35, "{st}");
    assert_eq!(s["nit_in"]["area_code"], 1803);
    assert_eq!(s["nit_out"]["channel"], 22);
    assert_eq!(s["parity"], true);

    // edição no ar: canal 40
    let v = st["version"].as_i64().unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/remuxes/{id}"),
        json!({"patch": {"channel": 40}}),
        v,
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["patch"], json!({"channel": 40}));
    std::thread::sleep(Duration::from_millis(800));
    let got = pump(pin, &rx, 2);
    let nit = last_nit(&got);
    assert_eq!(nit.channel, Some(40));
    assert_eq!(
        nit.area_code,
        Some(1803),
        "sem área no pedido: fica a da entrada"
    );

    app.post(
        &format!("/api/v1/remuxes/{id}/actions/stop"),
        json!({}),
        &op,
    )
    .await
    .expect(200);
    let v = app.get(&format!("/api/v1/remuxes/{id}"), &admin).await.json["version"]
        .as_i64()
        .unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::DELETE,
        &format!("/api/v1/remuxes/{id}"),
        json!({}),
        v,
    )
    .await;
    assert_eq!(r.status, 204);
    let acts = app.audit_actions().await;
    for a in [
        "remux.create",
        "remux.start",
        "remux.update",
        "remux.stop",
        "remux.delete",
    ] {
        assert!(acts.contains(&a.to_string()), "falta {a} na auditoria");
    }
}

/// Manda o BTS de teste no ritmo do ar (32,5 Mbit/s), numa linha de execução à parte.
fn feed_live(port_in: u16, frames: usize) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let signal = test_signal(frames, true);
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let per = Duration::from_secs_f64((7 * BTS * 8) as f64 / morfeu_core::isdb_frame::RATE_BPS);
        let t0 = Instant::now();
        for (k, c) in signal.chunks(7 * BTS).enumerate() {
            tx.send_to(c, ("127.0.0.1", port_in)).unwrap();
            if k % 16 == 15 {
                let due = t0 + per * u32::try_from(k + 1).unwrap();
                if let Some(w) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(w);
                }
            }
        }
    })
}

fn layout(b_modulation: &str, b_rate: &str) -> Value {
    json!({
        "mode": 3, "guard": "1/16", "partial": true,
        "layers": [
            {"segments": 1, "modulation": "QPSK", "code_rate": "2/3", "interleaving": 2, "source": "A"},
            {"segments": 12, "modulation": b_modulation, "code_rate": b_rate, "interleaving": 2, "source": "B"}
        ]
    })
}

async fn wait_stats(app: &TestApp, auth: &Auth, id: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let t0 = Instant::now();
    loop {
        let v = app.get(&format!("/api/v1/remuxes/{id}"), auth).await.json;
        if ok(&v["status"]["stats"]) || t0.elapsed() > Duration::from_secs(5) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transmissao_nova_pela_api_valida_confere_capacidade_e_remonta() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let (pin, rx) = (free_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    rx.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let pout = rx.local_addr().unwrap().port();
    let mut body = json!({
        "name": "Retransmissora Lagarto",
        "input": {"address": "127.0.0.1", "port": pin},
        "output": {"address": "127.0.0.1", "port": pout},
        "patch": {"channel": 22}
    });

    // validação da transmissão nova
    let mut bad = body.clone();
    bad["layout"] = layout("64QAM", "3/4");
    bad["layout"]["layers"][1]["segments"] = json!(11);
    let r = app.post("/api/v1/remuxes", bad, &admin).await;
    r.expect(422);
    assert!(r.text.contains("precisam somar 13"), "{}", r.text);
    let mut bad = body.clone();
    bad["layout"] = layout("64QAM", "3/4");
    bad["layout"]["layers"][1]["interleaving"] = json!(8);
    let r = app.post("/api/v1/remuxes", bad, &admin).await;
    r.expect(422);
    assert!(
        r.text.contains("layout.layers[1].interleaving"),
        "{}",
        r.text
    );

    // começa só trocando a NIT (H1) e entra no ar
    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    r.expect(201);
    let id = r.json["id"].as_str().unwrap().to_string();
    assert!(r.json["layout"].is_null());
    app.post(
        &format!("/api/v1/remuxes/{id}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let feeder = feed_live(pin, 10);
    let st = wait_stats(&app, &admin, &id, |s| {
        s["input_layers"][1]["in_mbps"]
            .as_f64()
            .is_some_and(|r| r > 8.0)
            && s["tmcc_in"].is_object()
    })
    .await;
    let s = &st["status"]["stats"];
    assert_eq!(s["tmcc_in"]["layers"][1]["modulation"], "16QAM", "{st}");
    let b_in = s["input_layers"][1]["in_mbps"]
        .as_f64()
        .unwrap_or_else(|| panic!("{st}"));
    assert!(b_in > 8.0, "B chega com {b_in}");

    // B em QPSK 1/2 não leva o que chega: recusa com os números
    let v = st["version"].as_i64().unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/remuxes/{id}"),
        json!({"layout": layout("QPSK", "1/2")}),
        v,
    )
    .await;
    r.expect(422);
    assert!(r.text.contains("DOES_NOT_FIT"), "{}", r.text);
    assert!(r.text.contains("layout.layers[1]"), "{}", r.text);

    // B em 64QAM 3/4 cabe: no ar, o processo reinicia remontando
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/remuxes/{id}"),
        json!({"layout": layout("64QAM", "3/4")}),
        v,
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["capacity_mbps"][1], 17.84, "{}", r.text);
    feeder.join().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // a saída remontada não para (sem entrada, sai IIP e nulos): só descarta o que já chegou
    rx.set_nonblocking(true).unwrap();
    let mut buf = vec![0u8; 65_536];
    while rx.recv(&mut buf).is_ok() {}
    rx.set_nonblocking(false).unwrap();
    let feeder = feed_live(pin, 8);
    let mut got = Vec::new();
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        if let Ok(n) = rx.recv(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
    }
    feeder.join().unwrap();
    let iip = got
        .chunks_exact(BTS)
        .find(|p| morfeu_core::bts::layer(p) == 8)
        .expect("IIP na saída");
    let t = morfeu_core::isdb_frame::tmcc_from_iip(&iip[..188]).unwrap();
    assert_eq!(
        t.layers[1].modulation,
        morfeu_proto::remux::Modulation::Qam64
    );
    let st = wait_stats(&app, &admin, &id, |s| s["rebuilt"] == true).await;
    let s = &st["status"]["stats"];
    assert_eq!(s["rebuilt"], true, "{st}");
    assert_eq!(s["layers"][1]["capacity_mbps"], 17.84);

    // null volta a só trocar a NIT
    let v = st["version"].as_i64().unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/remuxes/{id}"),
        json!({"layout": null}),
        v,
    )
    .await;
    r.expect(200);
    assert!(r.json["layout"].is_null());
    body["patch"] = json!({});
    let _ = body;
    app.post(
        &format!("/api/v1/remuxes/{id}/actions/stop"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
}

/// Processo filho que morre junto com o teste (mesmo se o teste falhar).
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// H3: saída SRT até um Morfeu Edge de verdade (processo `morfeu-worker edge`), senha no
/// cofre, estado da retransmissora no painel e alarmes quando o Edge some.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saida_srt_ate_o_edge_com_estado_da_retransmissora_e_alarmes() {
    const PASS: &str = "senha-SRT-da-retransmissora";
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let pin = free_port();
    let (p_srt, p_status) = (free_port(), {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    });
    let tx_sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx_sink
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();

    // o Edge da retransmissora (processo à parte, como no NanoPi)
    let dir = std::env::temp_dir().join(format!("edge-{p_srt}"));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("edge.json");
    std::fs::write(
        &cfg,
        json!({
            "version": 1, "name": "Lagarto",
            "input": {"mode": "listener", "address": "127.0.0.1", "port": p_srt, "latency_ms": 300,
                      "passphrase": {"value": PASS}},
            "passphrase": PASS,
            "output": {"address": "127.0.0.1", "port": tx_sink.local_addr().unwrap().port()},
            "status_listen": format!("127.0.0.1:{p_status}")
        })
        .to_string(),
    )
    .unwrap();
    let mut edge = Child(
        std::process::Command::new(worker_bin())
            .args(["edge", cfg.to_str().unwrap()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );

    let srt = |pass: Value| {
        json!({"mode": "caller", "address": "127.0.0.1", "port": p_srt, "latency_ms": 300,
               "passphrase": pass})
    };
    let mut body = json!({
        "name": "Retransmissora Lagarto",
        "input": {"address": "127.0.0.1", "port": pin},
        "output_srt": srt(json!({"value": "curta"})),
        "edge_status_url": format!("http://127.0.0.1:{p_status}/status"),
        "patch": {"channel": 22}
    });
    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    r.expect(422);
    assert!(r.text.contains("output_srt.passphrase"), "{}", r.text);
    body["output_srt"] = srt(json!({"set": true}));
    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    assert!(r.text.contains("REQUIRED"), "{}", r.text);
    body["edge_status_url"] = json!("ftp://x");
    body["output_srt"] = srt(json!({"value": PASS}));
    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    assert!(r.text.contains("edge_status_url"), "{}", r.text);
    body["edge_status_url"] = json!(format!("http://127.0.0.1:{p_status}/status"));

    // sem o campo de saída UDP: a saída é o SRT
    let r = app.post("/api/v1/remuxes", body.clone(), &admin).await;
    r.expect(201);
    let id = r.json["id"].as_str().unwrap().to_string();
    assert_eq!(r.json["output_srt"]["passphrase"]["set"], true);
    assert_eq!(r.json["output_srt"]["passphrase"]["last4"], "sora");
    assert!(!r.text.contains(PASS), "senha não volta: {}", r.text);
    let audit: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(\"before\", '') || COALESCE(\"after\", '') FROM audit_log",
    )
    .fetch_all(&app.st.db)
    .await
    .unwrap();
    assert!(
        audit.iter().all(|a| !a.contains(PASS)),
        "senha fora da auditoria"
    );
    app.post(
        &format!("/api/v1/remuxes/{id}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    tokio::time::sleep(Duration::from_millis(1500)).await;

    // o mux manda; o "transmissor" recebe pelo Edge
    let feeder = feed_live(pin, 10);
    let mut got = 0usize;
    let end = Instant::now() + Duration::from_secs(4);
    let mut buf = vec![0u8; 65_536];
    while Instant::now() < end {
        if let Ok(n) = tx_sink.recv(&mut buf) {
            got += n;
        }
    }
    let client = reqwest::Client::new();
    morfeu_api::remux_monitor::check(&app.st, &client).await;
    let v = app.get(&format!("/api/v1/remuxes/{id}"), &admin).await.json;
    feeder.join().unwrap();
    assert!(got > 5 * 4352 * BTS, "o transmissor recebeu {got} bytes");
    let s = &v["status"]["stats"];
    assert_eq!(s["srt"]["connected"], true, "{v}");
    let e = &v["edge"];
    assert_eq!(e["reachable"], true, "{v}");
    assert_eq!(e["stats"]["name"], "Lagarto");
    assert_eq!(e["stats"]["receiving"], true, "{v}");
    assert_eq!(e["stats"]["srt"]["connected"], true);
    assert_eq!(e["stats"]["tsp_gaps"], 0);

    // o Edge some: alarmes de SRT e da retransmissora
    edge.0.kill().unwrap();
    let _ = edge.0.wait();
    let mut codes = Vec::new();
    for _ in 0..12 {
        morfeu_api::remux_monitor::check(&app.st, &client).await;
        app.clock.advance(Duration::from_secs(2));
        app.st.alarms.tick_now().await;
        let r = app.get("/api/v1/alarms/active", &admin).await;
        codes = r.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_string())
            .collect();
        if codes.contains(&"REMUX_RETRANSMISSORA_SEM_RESPOSTA".to_string())
            && codes.contains(&"REMUX_SRT_DESCONECTADO".to_string())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    assert!(
        codes.contains(&"REMUX_RETRANSMISSORA_SEM_RESPOSTA".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"REMUX_SRT_DESCONECTADO".to_string()),
        "{codes:?}"
    );
    let v = app.get(&format!("/api/v1/remuxes/{id}"), &admin).await.json;
    assert_eq!(v["edge"]["reachable"], false, "{v}");

    // parar fecha as condições do re-mux; trocar para UDP apaga a senha
    app.post(
        &format!("/api/v1/remuxes/{id}/actions/stop"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    let ver = v["version"].as_i64().unwrap();
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/remuxes/{id}"),
        json!({"output_srt": null, "output": {"address": "127.0.0.1", "port": free_port()}}),
        ver,
    )
    .await;
    r.expect(200);
    assert!(r.json["output_srt"].is_null());
    let last4: Option<String> =
        sqlx::query_scalar("SELECT srt_secret_last4 FROM remux WHERE id = ?")
            .bind(&id)
            .fetch_one(&app.st.db)
            .await
            .unwrap();
    assert!(last4.is_none());
    let _ = std::fs::remove_dir_all(dir);
}
