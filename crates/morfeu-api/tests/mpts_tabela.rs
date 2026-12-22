//! Lote G pela API: MPTS com tabela de PIDs (filtro e remapeamento com component tags),
//! tabelas editáveis (TSID, ONID, versões, nome do serviço na SDT), prévia e importação do
//! backup do mux Hitachi.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::many_single_char_names
)]

mod common;

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use axum::http::Method;
use common::*;
use serde_json::{json, Value};

fn channel(name: &str, sdi: u8) -> Value {
    json!({
        "name": name, "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": format!("decklink:0:{sdi}")},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1200, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": []
    })
}

/// Tabela de PIDs no padrão da Hitachi: HD (PMT 257, vídeo 273, áudio 274) e 1SEG
/// (PMT 8136, vídeo 641, áudio 643).
fn members(a: &str, b: &str) -> Value {
    json!([
        {"channel_id": a, "service_id": 8224, "service_name": "TV Atalaia HD", "service_type": 1,
         "pmt_version": 8,
         "routes": [{"in_pid": 256, "out_pid": 257},
                    {"in_pid": 257, "out_pid": 273, "component_tag": 0},
                    {"in_pid": 258, "out_pid": 274, "component_tag": 16}]},
        {"channel_id": b, "service_id": 8248, "service_name": "TV Atalaia 1SEG", "service_type": 192,
         "routes": [{"in_pid": 256, "out_pid": 8136},
                    {"in_pid": 257, "out_pid": 641, "component_tag": 129},
                    {"in_pid": 258, "out_pid": 643, "component_tag": 131}]}
    ])
}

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

fn pid(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

fn capture(sock: &UdpSocket, secs: u64) -> Vec<u8> {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut got = Vec::new();
    let mut buf = vec![0u8; 65_536];
    while Instant::now() < end {
        if let Ok(n) = sock.recv(&mut buf) {
            got.extend_from_slice(&buf[..n]);
        }
    }
    got
}

/// Última seção completa (num pacote só) do PID dado.
fn last_section(ts: &[u8], want: u16) -> Vec<u8> {
    let p = ts
        .chunks_exact(188)
        .rfind(|p| p[0] == 0x47 && pid(p) == want && p[1] & 0x40 != 0)
        .unwrap_or_else(|| panic!("sem seção no PID {want}"));
    let s = &p[5 + usize::from(p[4])..];
    let len = 3 + ((usize::from(s[1] & 0x0F) << 8) | usize::from(s[2]));
    s[..len].to_vec()
}

#[tokio::test]
async fn importa_o_backup_da_hitachi() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let xml = include_str!("../../../docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml");
    let r = app
        .post("/api/v1/muxes/import-backup", json!({"xml": xml}), &admin)
        .await;
    r.expect(200);
    assert_eq!(r.json["network_id"], 2305);
    assert_eq!(r.json["pat_version"], 8);
    let hd = &r.json["services"][1];
    assert_eq!(hd["service_id"], 8224);
    assert_eq!(hd["pcr_pid"], 768);
    assert_eq!(hd["streams"][0]["kind"], "video");
    assert_eq!(hd["streams"][5]["kind"], "caption");

    let r = app
        .post(
            "/api/v1/muxes/import-backup",
            json!({"xml": "<Outro/>"}),
            &admin,
        )
        .await;
    r.expect(422);
    assert!(r.text.contains("TableGenerator"), "{}", r.text);
    // só leitura: o operador também pode importar
    let op = app.user(&admin, "operador", "operator").await;
    app.post("/api/v1/muxes/import-backup", json!({"xml": xml}), &op)
        .await
        .expect(200);
}

// várias threads: o teste espera o socket sem await e o supervisor do MPTS tem de rodar
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mpts_com_tabela_de_pids_previa_edicao_e_no_ar() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let a = app.post("/api/v1/channels", channel("HD", 0), &admin).await;
    a.expect(201);
    let a = a.json["id"].as_str().unwrap().to_string();
    let b = app
        .post("/api/v1/channels", channel("1SEG", 1), &admin)
        .await;
    b.expect(201);
    let b = b.json["id"].as_str().unwrap().to_string();

    // prévia: a tabela final, sem gravar
    let r = app
        .post(
            "/api/v1/muxes/preview",
            json!({"members": members(&a, &b)}),
            &admin,
        )
        .await;
    r.expect(200);
    assert_eq!(r.json["ok"], true, "{}", r.text);
    let hd = &r.json["services"][0];
    assert_eq!(hd["pmt_pid"], 257);
    assert_eq!(hd["pcr_pid"], 273);
    assert_eq!(hd["streams"][1]["label"], "Vídeo");
    assert_eq!(hd["streams"][1]["out_pid"], 273);
    assert_eq!(hd["streams"][2]["component_tag"], 16);
    assert_eq!(r.json["channels"][1]["pids"][2]["label"], "Áudio 1");
    assert_eq!(r.json["channels"][1]["pcr_with_video"], true);
    // conflito aparece na prévia, sem erro HTTP
    let mut bad = members(&a, &b);
    bad[1]["routes"][1]["out_pid"] = json!(273);
    let r = app
        .post("/api/v1/muxes/preview", json!({"members": bad}), &admin)
        .await;
    assert_eq!(r.json["ok"], false);
    assert_eq!(
        r.json["channels"].as_array().unwrap().len(),
        2,
        "os PIDs vêm mesmo com conflito"
    );
    assert!(
        r.json["message"]
            .as_str()
            .unwrap()
            .contains("membros 1 e 2 usam o PID 273"),
        "{}",
        r.text
    );
    // deslocamento automático com o Service ID digitado
    let r = app
        .post(
            "/api/v1/muxes/preview",
            json!({"members": [{"channel_id": a, "service_id": 8224}, {"channel_id": b}]}),
            &admin,
        )
        .await;
    assert_eq!(r.json["services"][0]["service_id"], 8224, "{}", r.text);
    assert_eq!(
        r.json["services"][1]["streams"][0]["out_pid"], 512,
        "o segundo canal desloca +256"
    );
    let mut no_pcr = members(&a, &b);
    no_pcr[1]["routes"].as_array_mut().unwrap().remove(1);
    let r = app
        .post("/api/v1/muxes/preview", json!({"members": no_pcr}), &admin)
        .await;
    assert!(
        r.text.contains("o PCR (PID 257) precisa estar na tabela"),
        "{}",
        r.text
    );

    // cria com TSID, ONID e versões da tabela da Hitachi
    let out = UdpSocket::bind("127.0.0.1:0").unwrap();
    out.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let body = json!({"name": "Para o modulador", "tsid": 2305, "onid": 2305, "pat_version": 8,
                      "sdt_version": 8, "mux_rate_kbps": 5000,
                      "output": {"address": "127.0.0.1", "port": out.local_addr().unwrap().port()},
                      "members": members(&a, &b)});
    let mut v32 = body.clone();
    v32["pat_version"] = json!(32);
    app.post("/api/v1/muxes", v32, &admin).await.expect(422);
    let m = app.post("/api/v1/muxes", body, &admin).await;
    m.expect(201);
    let mux = m.json["id"].as_str().unwrap().to_string();
    assert_eq!(m.json["pat_version"], 8);
    assert_eq!(m.json["members"][0]["routes"].as_array().unwrap().len(), 3);
    assert_eq!(m.json["members"][1]["service_name"], "TV Atalaia 1SEG");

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
    let ts = capture(&out, 8);
    let pids: std::collections::BTreeSet<u16> = ts
        .chunks_exact(188)
        .filter(|p| p[0] == 0x47)
        .map(pid)
        .collect();
    for want in [0, 0x11, 257, 273, 274, 641, 643, 8136] {
        assert!(pids.contains(&want), "falta o PID {want}: {pids:?}");
    }
    for gone in [256, 258, 513, 514] {
        assert!(
            !pids.contains(&gone),
            "o PID {gone} não devia sair: {pids:?}"
        );
    }
    let pat = last_section(&ts, 0);
    assert_eq!(
        &pat[3..6],
        &[0x09, 0x01, 0xC1 | (8 << 1)],
        "TSID 2305 e versão 8"
    );
    let pmt = last_section(&ts, 257);
    assert_eq!(&pmt[3..6], &[0x20, 0x20, 0xC1 | (8 << 1)]);
    assert_eq!(&pmt[8..10], &[0xE1, 0x11], "PCR no PID 273");
    assert!(pmt
        .windows(8)
        .any(|w| w == [0x0F, 0xE1, 0x12, 0xF0, 3, 0x52, 1, 16]));
    let sdt = last_section(&ts, 0x11);
    assert!(sdt.windows(13).any(|w| w == b"TV Atalaia HD"));
    assert!(sdt.windows(15).any(|w| w == b"TV Atalaia 1SEG"));

    // edição no ar: o áudio do 1SEG sai da tabela e a PMT dele vai para a versão 9
    let v = app.get(&format!("/api/v1/muxes/{mux}"), &admin).await.json["version"]
        .as_i64()
        .unwrap();
    let mut edit = members(&a, &b);
    edit[1]["routes"].as_array_mut().unwrap().pop();
    edit[1]["pmt_version"] = json!(9);
    let mut swapped = edit.clone();
    swapped.as_array_mut().unwrap().reverse();
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/muxes/{mux}"),
        json!({"members": swapped}),
        v,
    )
    .await;
    r.expect(422);
    assert!(r.text.contains("para trocar os canais"), "{}", r.text);
    let r = with_etag(
        &app,
        &admin,
        Method::PATCH,
        &format!("/api/v1/muxes/{mux}"),
        json!({"members": edit}),
        v,
    )
    .await;
    r.expect(200);
    assert_eq!(r.json["members"][1]["routes"].as_array().unwrap().len(), 2);
    assert_eq!(r.json["members"][1]["pmt_version"], 9);
    // o que ficou no buffer do socket é de antes da edição; o MPTS volta com a tabela nova
    let t0 = Instant::now();
    let mut back = None;
    let mut buf = vec![0u8; 65_536];
    while t0.elapsed() < Duration::from_secs(20) {
        if let Ok(n) = out.recv(&mut buf) {
            let fresh = buf[..n].chunks_exact(188).any(|p| {
                pid(p) == 8136
                    && p[1] & 0x40 != 0
                    && p[5 + usize::from(p[4]) + 5] == 0xC1 | (9 << 1)
            });
            if fresh {
                back = Some(t0.elapsed());
                break;
            }
        }
    }
    assert!(
        back.is_some_and(|t| t < Duration::from_secs(5)),
        "o MPTS não voltou com a tabela nova em 5 s: {back:?}"
    );
    let ts = capture(&out, 5);
    let late: Vec<&[u8]> = ts.chunks_exact(188).filter(|p| p[0] == 0x47).collect();
    assert!(
        late.iter().all(|p| pid(p) != 643),
        "o áudio do 1SEG continuou saindo"
    );
    let pmt = last_section(&ts, 8136);
    assert_eq!(pmt[5], 0xC1 | (9 << 1), "versão 9");
    assert!(
        !pmt.windows(3).any(|w| w == [0x0F, 0xE2, 0x83]),
        "o áudio saiu da PMT"
    );

    app.post(
        &format!("/api/v1/muxes/{mux}/actions/stop"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    for (c, n) in [(&a, "HD"), (&b, "1SEG")] {
        app.post(
            &format!("/api/v1/channels/{c}/actions/stop"),
            json!({"confirm_name": n}),
            &admin,
        )
        .await;
    }
    let acts = app.audit_actions().await;
    assert!(acts.contains(&"mpts.update".to_string()));
}
