//! Auditoria: registro, segredos mascarados, cadeia de hashes, paginação e CSV (T3.8, T3.12, US-11.2).
mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn acoes_sao_registradas_com_ator_e_ip() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.create_user(&admin, "ana", "viewer").await;

    let r = app.get("/api/v1/audit?action=user.create", &admin).await;

    r.expect(200);
    let item = &r.json["items"][0];
    assert_eq!(item["actor_type"], "user");
    assert_eq!(item["actor_name"], "Administrador");
    assert_eq!(item["ip"], "10.0.0.50");
    assert_eq!(item["object_type"], "user");
    assert!(item["after"]
        .as_str()
        .unwrap()
        .contains("\"username\":\"ana\""));
    assert!(item.get("hash").is_none());
    assert_eq!(
        app.audit_actions().await,
        ["setup.complete", "auth.login", "user.create"]
    );
}

#[tokio::test]
async fn nenhuma_senha_vai_para_a_auditoria() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.user(&admin, "ana", "viewer").await;
    let _ = app.login("ana", "Tentativa#Errada1").await;

    let rows: Vec<String> = sqlx::query_scalar("SELECT COALESCE(before,'') || COALESCE(after,'') || COALESCE(actor_name,'') FROM audit_log")
        .fetch_all(&app.st.db)
        .await
        .unwrap();
    let all = rows.concat();
    for secret in [ADMIN_PW, NEW_PW, "Tentativa#Errada1"] {
        assert!(!all.contains(secret), "{secret} vazou");
    }
}

#[tokio::test]
async fn auditoria_nao_aceita_alteracao_nem_remocao() {
    let app = TestApp::new().await;
    app.setup().await;
    let upd = sqlx::query("UPDATE audit_log SET action = 'x'")
        .execute(&app.st.db)
        .await;
    let del = sqlx::query("DELETE FROM audit_log")
        .execute(&app.st.db)
        .await;
    assert!(upd.unwrap_err().to_string().contains("somente de inclusão"));
    assert!(del.unwrap_err().to_string().contains("retenção"));
}

#[tokio::test]
async fn verificacao_detecta_adulteracao_feita_por_fora() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.create_user(&admin, "ana", "viewer").await;
    let ok = app.get("/api/v1/audit/verify", &admin).await;
    assert_eq!(ok.json, json!({"ok": true, "checked": 3}));

    // alguém com acesso ao arquivo desliga a trava e muda um registro
    sqlx::query("DROP TRIGGER audit_log_no_update")
        .execute(&app.st.db)
        .await
        .unwrap();
    sqlx::query("UPDATE audit_log SET actor_name = 'outra pessoa' WHERE seq = 2")
        .execute(&app.st.db)
        .await
        .unwrap();

    let bad = app.get("/api/v1/audit/verify", &admin).await;
    assert_eq!(bad.json["ok"], false);
    assert_eq!(bad.json["first_bad_seq"], 2);
}

#[tokio::test]
async fn paginacao_por_cursor_percorre_tudo_sem_repetir() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    for i in 0..5 {
        app.create_user(&admin, &format!("user{i}"), "viewer").await;
    }
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log")
        .fetch_one(&app.st.db)
        .await
        .unwrap();

    let mut seen = Vec::new();
    let mut url = "/api/v1/audit?limit=2".to_string();
    loop {
        let r = app.get(&url, &admin).await;
        r.expect(200);
        seen.extend(
            r.json["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["seq"].as_i64().unwrap()),
        );
        match r.json["next_cursor"].as_str() {
            Some(c) => url = format!("/api/v1/audit?limit=2&cursor={c}"),
            None => break,
        }
    }

    assert_eq!(i64::try_from(seen.len()).unwrap(), total);
    assert!(
        seen.windows(2).all(|w| w[0] > w[1]),
        "mais recentes primeiro, sem repetir: {seen:?}"
    );
    app.get("/api/v1/audit?cursor=lixo", &admin)
        .await
        .expect(400);
}

#[tokio::test]
async fn exportacao_csv_com_cabecalho_e_campos_escapados() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.post(
        "/api/v1/users",
        json!({"username": "ana", "display_name": "=SOMA(A1), \"Ana\"", "role": "viewer"}),
        &admin,
    )
    .await
    .expect(201);

    let r = app.get("/api/v1/audit/export.csv", &admin).await;

    r.expect(200);
    assert!(r.headers["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/csv"));
    assert!(r.headers["content-disposition"]
        .to_str()
        .unwrap()
        .contains("auditoria-morfeu.csv"));
    let mut lines = r.text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "seq,at,actor_type,actor_id,actor_name,ip,action,object_type,object_id,before,after"
    );
    assert_eq!(r.text.lines().count(), 4);
    assert!(
        r.text.contains("\"\"display_name\"\":\"\"=SOMA(A1)"),
        "{}",
        r.text
    );
}
