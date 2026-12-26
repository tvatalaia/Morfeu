//! Re-mux de BTS pela API (ADR-009, H1): cria, põe no ar, recebe o BTS de teste, confere a
//! NIT do novo canal na saída e o relatório (de/para), edita no ar e valida.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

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
