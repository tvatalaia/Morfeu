//! Menu Diagnóstico: verificações fixas do servidor pelo painel, sem terminal.
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use std::time::{Duration, Instant};

use common::*;
use serde_json::json;

#[tokio::test]
async fn verificacoes_fixas_com_auditoria_e_codificador_do_canal() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.get("/api/v1/system/diagnostics", &Auth::None)
        .await
        .expect(401);
    let l = app.get("/api/v1/system/diagnostics", &admin).await;
    l.expect(200);
    let ids: Vec<&str> = l.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    for want in [
        "gpu",
        "gpu_uso",
        "codificadores",
        "processos",
        "canais_systemd",
    ] {
        assert!(ids.contains(&want), "{want}");
    }

    let r = app
        .post("/api/v1/system/diagnostics/carga/run", json!({}), &admin)
        .await;
    r.expect(200);
    assert!(r.json["output"].as_str().unwrap().contains("Carga média"));
    let r = app
        .post(
            "/api/v1/system/diagnostics/processos/run",
            json!({}),
            &admin,
        )
        .await;
    r.expect(200);
    assert!(
        r.json["output"].as_str().unwrap().contains("PID"),
        "{}",
        r.text
    );
    assert_eq!(r.json["exit_code"], 0);
    // só ids da lista: nada de comando vindo do painel
    app.post("/api/v1/system/diagnostics/rm%20-rf/run", json!({}), &admin)
        .await
        .expect(404);

    // canal no ar em emulação: codificador no processador, com o motivo
    let ch = json!({
        "name": "PGM", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": []
    });
    let id = app.post("/api/v1/channels", ch, &admin).await.json["id"]
        .as_str()
        .unwrap()
        .to_string();
    app.post(
        &format!("/api/v1/channels/{id}/actions/start"),
        json!({}),
        &admin,
    )
    .await
    .expect(200);
    let end = Instant::now() + Duration::from_secs(15);
    let out = loop {
        let r = app
            .post(
                "/api/v1/system/diagnostics/codificadores/run",
                json!({}),
                &admin,
            )
            .await;
        let out = r.json["output"].as_str().unwrap_or_default().to_string();
        if out.contains("processador (x264)") {
            break out;
        }
        assert!(Instant::now() < end, "sem codificador: {out}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    assert!(
        out.starts_with("PGM: processador (x264): modo emulação"),
        "{out}"
    );
    app.post(
        &format!("/api/v1/channels/{id}/actions/stop"),
        json!({"confirm_name": "PGM"}),
        &admin,
    )
    .await
    .expect(200);

    let audit = app
        .get("/api/v1/audit?action=system.diagnostic", &admin)
        .await;
    assert!(audit.text.contains("system.diagnostic"), "{}", audit.text);
}
