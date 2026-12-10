//! Papéis das interfaces de rede (US-1.2).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::Method;
use common::{Auth, TestApp};
use serde_json::{json, Value};

/// `/sys/class/net` de mentira com duas placas físicas.
fn fake_sysfs() -> PathBuf {
    let root = PathBuf::from(format!("/tmp/mfnet-{}", morfeu_api::util::random_token(6)));
    nic(&root, "enp1s0", "up", "1", "1000");
    nic(&root, "enp2s0", "up", "1", "10000");
    root
}

fn nic(root: &Path, name: &str, oper: &str, carrier: &str, speed: &str) {
    let d = root.join(name);
    std::fs::create_dir_all(d.join("device")).unwrap();
    std::fs::write(d.join("operstate"), oper).unwrap();
    std::fs::write(d.join("carrier"), carrier).unwrap();
    std::fs::write(d.join("speed"), speed).unwrap();
    std::fs::write(d.join("address"), "02:00:00:00:00:01").unwrap();
}

async fn app_with(root: &Path) -> TestApp {
    let r = root.to_path_buf();
    TestApp::with(move |c| c.sysfs_net = r).await
}

fn find<'a>(list: &'a Value, name: &str) -> &'a Value {
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == name)
        .unwrap_or_else(|| panic!("{name} não listada: {list}"))
}

async fn set_roles(app: &TestApp, auth: &Auth, roles: Value) -> common::Resp {
    app.call(
        Method::PATCH,
        "/api/v1/system/network",
        Some(json!({ "interfaces": roles })),
        auth,
    )
    .await
}

fn encoder_udp(iface: &str) -> Value {
    json!({
        "name": format!("Mux {iface}"), "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [{"name": "Multicast", "kind": "udp",
                     "udp": {"address": "239.10.0.1", "port": 5000, "interface": iface}}]
    })
}

#[tokio::test]
async fn lista_as_placas_com_estado_velocidade_e_papel() {
    let root = fake_sysfs();
    let app = app_with(&root).await;
    let admin = app.admin().await;
    let eng = app.user(&admin, "edu", "engineering").await;
    let op = app.user(&admin, "ana", "operator").await;

    let r = app.get("/api/v1/system/network", &eng).await;
    r.expect(200);
    let a = find(&r.json, "enp1s0");
    assert_eq!(a["link"], true);
    assert_eq!(a["speed_mbps"], 1000);
    assert_eq!(a["role"], "unused");
    assert_eq!(find(&r.json, "enp2s0")["speed_mbps"], 10000);
    assert!(a["addresses"].is_array());

    app.get("/api/v1/system/network", &op).await.expect(403);
}

#[tokio::test]
async fn papeis_so_o_admin_muda_e_sempre_sobra_uma_de_gestao() {
    let root = fake_sysfs();
    let app = app_with(&root).await;
    let admin = app.admin().await;
    let eng = app.user(&admin, "edu", "engineering").await;

    set_roles(
        &app,
        &eng,
        json!([{"name": "enp1s0", "role": "management"}]),
    )
    .await
    .expect(403);

    let r = set_roles(
        &app,
        &admin,
        json!([{"name": "enp1s0", "role": "management"}, {"name": "enp2s0", "role": "media"}]),
    )
    .await;
    r.expect(200);
    assert_eq!(find(&r.json, "enp1s0")["role"], "management");
    assert_eq!(find(&r.json, "enp2s0")["role"], "media");

    // tirar a única de gestão: bloqueado
    let r = set_roles(&app, &admin, json!([{"name": "enp1s0", "role": "media"}])).await;
    r.expect(409);
    assert_eq!(r.code(), "LAST_MANAGEMENT_INTERFACE");

    // placa que não existe e papel inválido
    set_roles(&app, &admin, json!([{"name": "eth9", "role": "media"}]))
        .await
        .expect(422);
    set_roles(&app, &admin, json!([{"name": "enp2s0", "role": "video"}]))
        .await
        .expect(422);

    assert!(app
        .audit_actions()
        .await
        .contains(&"system.network.update".to_string()));
}

#[tokio::test]
async fn saida_multicast_so_em_placa_de_midia() {
    let root = fake_sysfs();
    let app = app_with(&root).await;
    let admin = app.admin().await;

    // sem papéis definidos ainda: qualquer placa serve (servidor recém-instalado)
    let r = app
        .post("/api/v1/channels/validate", encoder_udp("enp1s0"), &admin)
        .await;
    r.expect(200);

    set_roles(
        &app,
        &admin,
        json!([{"name": "enp1s0", "role": "management"}, {"name": "enp2s0", "role": "media"}]),
    )
    .await
    .expect(200);

    let r = app
        .post("/api/v1/channels", encoder_udp("enp1s0"), &admin)
        .await;
    r.expect(422);
    assert!(r.text.contains("outputs[0].udp.interface"), "{}", r.text);
    assert!(r.text.contains("mídia"), "{}", r.text);

    app.post("/api/v1/channels", encoder_udp("enp2s0"), &admin)
        .await
        .expect(201);
}

#[tokio::test]
async fn placa_de_midia_sem_link_abre_rede_sem_link() {
    let root = fake_sysfs();
    let app = app_with(&root).await;
    let admin = app.admin().await;
    set_roles(
        &app,
        &admin,
        json!([{"name": "enp1s0", "role": "management"}, {"name": "enp2s0", "role": "media"}]),
    )
    .await
    .expect(200);

    let open = |app: &TestApp| {
        let st = app.st.clone();
        async move {
            morfeu_api::netif::check_links(&st).await;
            tokio::time::sleep(Duration::from_millis(30)).await;
            st.alarms.tick_now().await;
        }
    };

    std::fs::write(root.join("enp2s0/carrier"), "0").unwrap();
    std::fs::write(root.join("enp2s0/operstate"), "down").unwrap();
    open(&app).await;
    app.clock.advance(Duration::from_secs(3));
    open(&app).await;
    let r = app.get("/api/v1/alarms/active", &admin).await;
    let alarm = r.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["code"] == "REDE_SEM_LINK")
        .unwrap_or_else(|| panic!("REDE_SEM_LINK não abriu: {}", r.json));
    assert!(alarm["message"].as_str().unwrap().contains("enp2s0"));

    // a de gestão sem link não abre (o painel nem chegaria); a de mídia voltando fecha
    std::fs::write(root.join("enp2s0/carrier"), "1").unwrap();
    std::fs::write(root.join("enp2s0/operstate"), "up").unwrap();
    open(&app).await;
    app.clock.advance(Duration::from_secs(6));
    open(&app).await;
    let r = app.get("/api/v1/alarms/active", &admin).await;
    assert!(
        !r.text.contains("REDE_SEM_LINK"),
        "deveria ter fechado: {}",
        r.text
    );
}
