//! Perfis de acesso, tokens de API e limite de requisições (T3.6, T3.7, T3.11).
mod common;

use std::time::Duration;

use axum::http::Method;
use common::*;
use serde_json::json;

#[tokio::test]
async fn so_o_admin_gerencia_usuarios_tokens_e_auditoria() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let sessions = [
        ("engineering", app.user(&admin, "eng", "engineering").await),
        ("operator", app.user(&admin, "oper", "operator").await),
        ("viewer", app.user(&admin, "ver", "viewer").await),
    ];
    let routes = [
        "/api/v1/users",
        "/api/v1/tokens",
        "/api/v1/audit",
        "/api/v1/audit/verify",
    ];

    for path in routes {
        app.get(path, &admin).await.expect(200);
        for (role, s) in &sessions {
            let r = app.get(path, s).await;
            assert_eq!(r.status, 403, "{role} em {path}");
            assert_eq!(r.code(), "FORBIDDEN");
        }
    }
    for (_, s) in &sessions {
        app.post(
            "/api/v1/users",
            json!({"username": "x1", "display_name": "x", "role": "viewer"}),
            s,
        )
        .await
        .expect(403);
        app.get("/api/v1/auth/me", s).await.expect(200);
    }
}

#[tokio::test]
async fn permissoes_efetivas_aparecem_no_me() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let op = app.user(&admin, "oper", "operator").await;

    let perms = app.get("/api/v1/auth/me", &op).await.json["permissions"].clone();

    assert_eq!(
        perms,
        json!([
            "channel.read",
            "channel.start_stop",
            "channel.splice",
            "alarm.ack"
        ])
    );
}

#[tokio::test]
async fn token_aparece_uma_vez_funciona_sem_csrf_e_pode_ser_revogado() {
    let app = TestApp::new().await;
    let admin = app.admin().await;

    let r = app
        .post("/api/v1/tokens", json!({"name": "Íris produção", "role": "integration", "permissions": ["channel.read"]}), &admin)
        .await;
    r.expect(201);
    let secret = r.json["token"].as_str().unwrap().to_string();
    assert!(secret.starts_with("mf_"));
    let id = r.json["id"].as_str().unwrap().to_string();

    let list = app.get("/api/v1/tokens", &admin).await;
    assert!(!list.text.contains(&secret), "segredo na listagem");
    assert!(!list.text.contains("secret_hash"));

    let bearer = Auth::Bearer(secret.clone());
    let me = app.get("/api/v1/auth/me", &bearer).await;
    me.expect(200);
    assert_eq!(me.json["kind"], "token");
    assert_eq!(me.json["permissions"], json!(["channel.read"]));
    app.get("/api/v1/users", &bearer).await.expect(403);

    app.call(
        Method::DELETE,
        &format!("/api/v1/tokens/{id}"),
        None,
        &admin,
    )
    .await
    .expect(204);
    app.get("/api/v1/auth/me", &bearer).await.expect(401);
    let audit: Vec<String> = sqlx::query_scalar("SELECT COALESCE(after, '') FROM audit_log")
        .fetch_all(&app.st.db)
        .await
        .unwrap();
    assert!(
        audit.iter().all(|a| !a.contains(&secret)),
        "segredo na auditoria"
    );
}

#[tokio::test]
async fn token_de_integracao_so_recebe_permissoes_permitidas() {
    let app = TestApp::new().await;
    let admin = app.admin().await;

    let none = app
        .post(
            "/api/v1/tokens",
            json!({"name": "x", "role": "integration"}),
            &admin,
        )
        .await;
    none.expect(422);
    let bad = app
        .post(
            "/api/v1/tokens",
            json!({"name": "x", "role": "integration", "permissions": ["user.manage"]}),
            &admin,
        )
        .await;
    bad.expect(422);
    assert!(bad.text.contains("permissions[0]"));
    let mixed = app
        .post(
            "/api/v1/tokens",
            json!({"name": "x", "role": "viewer", "permissions": ["channel.read"]}),
            &admin,
        )
        .await;
    mixed.expect(422);
}

#[tokio::test]
async fn token_expirado_e_token_malformado_sao_recusados() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let r = app
        .post(
            "/api/v1/tokens",
            json!({"name": "curto", "role": "viewer", "expires_at": "2026-12-06T13:00:00.000Z"}),
            &admin,
        )
        .await;
    r.expect(201);
    let t = Auth::Bearer(r.json["token"].as_str().unwrap().to_string());
    app.get("/api/v1/auth/me", &t).await.expect(200);

    app.clock.advance(Duration::from_secs(3601));
    let r = app.get("/api/v1/auth/me", &t).await;
    r.expect(401);
    assert_eq!(r.json["detail"], "Token expirado");

    for bad in ["abc", "mf_semsegredo", "mf_naoexiste_xxxxxxxx"] {
        app.get("/api/v1/auth/me", &Auth::Bearer(bad.into()))
            .await
            .expect(401);
    }
    let past = app
        .post(
            "/api/v1/tokens",
            json!({"name": "x", "role": "viewer", "expires_at": "2020-01-01T00:00:00.000Z"}),
            &admin,
        )
        .await;
    past.expect(422);
}

#[tokio::test]
async fn limite_de_requisicoes_vale_para_escritas_e_tokens_mas_nao_para_leitura_do_painel() {
    let app = TestApp::with(|c| c.rate_limit_per_min = 5).await;
    let admin = app.admin().await;

    // O painel lê muito (multiview: uma miniatura por canal por segundo): leitura com
    // sessão não conta.
    for _ in 0..20 {
        app.get("/api/v1/auth/me", &admin).await.expect(200);
    }

    // Escrita com sessão conta.
    let mut last = None;
    for i in 0..6 {
        last = Some(
            app.post(
                "/api/v1/presets",
                json!({"name": format!("P{i}"), "type": "encoder", "config": {}}),
                &admin,
            )
            .await,
        );
    }
    let r = last.unwrap();
    r.expect(429);
    assert_eq!(r.code(), "RATE_LIMITED");
    assert!(r.headers.contains_key("retry-after"));

    // Token de integração: leitura também conta (é uma máquina).
    app.clock.advance(Duration::from_secs(60));
    let t = app
        .post(
            "/api/v1/tokens",
            json!({"name": "Íris", "role": "integration", "permissions": ["channel.read"]}),
            &admin,
        )
        .await;
    t.expect(201);
    let tok = Auth::Bearer(t.json["token"].as_str().unwrap().to_string());
    for _ in 0..5 {
        app.get("/api/v1/channels", &tok).await.expect(200);
    }
    app.get("/api/v1/channels", &tok).await.expect(429);

    app.clock.advance(Duration::from_secs(60));
    app.get("/api/v1/channels", &tok).await.expect(200);
}
