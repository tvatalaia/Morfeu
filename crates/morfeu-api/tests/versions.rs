//! Versões e melhorias no menu Melhorias (pedido de 29/12/2026, como no Chronos).
#![allow(clippy::unwrap_used, clippy::expect_used)]
mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn versoes_com_as_melhorias_e_o_backup_da_ultima_atualizacao() {
    let d = std::env::temp_dir().join(format!("morfeu-versoes-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let file = d.join("versoes.json");
    std::fs::write(
        &file,
        json!({"instalada": "0.1.0+90.gbbb", "versoes": [
            {"id": "b", "data": "2026-12-29", "versao": "0.1.0+90.gbbb", "titulo": "Sem derrubar o ar",
             "melhorias": ["Canais fora da API", "Backup antes de atualizar"]},
            {"id": "a", "data": "2026-12-28", "versao": "0.1.0+88.gaaa", "titulo": "Atualização automática",
             "melhorias": ["Instala sozinho"]}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        d.join("update-status.json"),
        json!({"checked_at": "2026-12-29T20:00:00-03:00", "result": "instalada", "installed": "0.1.0+90.gbbb",
               "latest": "0.1.0+90.gbbb", "message": "atualizado", "backup": "/var/lib/morfeu/backup/atualizacoes/x"})
        .to_string(),
    )
    .unwrap();
    let (f, dd) = (file.clone(), d.clone());
    let app = TestApp::with(move |c| {
        c.versions_file = f;
        c.data_dir = dd;
    })
    .await;
    let a = app.admin().await;
    app.get("/api/v1/system/versions", &Auth::None)
        .await
        .expect(401);
    let r = app.get("/api/v1/system/versions", &a).await;
    r.expect(200);
    assert_eq!(r.json["installed"], "0.1.0+90.gbbb");
    assert_eq!(r.json["items"][0]["title"], "Sem derrubar o ar");
    assert_eq!(r.json["items"][0]["installed"], true);
    assert_eq!(
        r.json["items"][0]["improvements"][1],
        "Backup antes de atualizar"
    );
    assert_eq!(r.json["items"][1]["installed"], false);
    assert_eq!(r.json["update"]["result"], "instalada");
    assert_eq!(
        r.json["update"]["backup"],
        "/var/lib/morfeu/backup/atualizacoes/x"
    );
    let _ = std::fs::remove_dir_all(&d);

    // sem o arquivo (notebook, emulação): lista vazia e a versão do binário
    let app = TestApp::new().await;
    let a = app.admin().await;
    let r = app.get("/api/v1/system/versions", &a).await;
    r.expect(200);
    assert_eq!(r.json["items"], json!([]));
    assert!(r.json["update"].is_null());
    assert!(!r.json["installed"].as_str().unwrap().is_empty());
}
