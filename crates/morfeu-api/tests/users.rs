//! Gestão de usuários (T3.10, US-11.1).
mod common;

use axum::http::Method;
use common::*;
use serde_json::{json, Value};

#[allow(clippy::unwrap_used)]
async fn call_if(
    app: &TestApp,
    m: Method,
    path: &str,
    body: Option<Value>,
    auth: &Auth,
    etag: Option<&str>,
) -> Resp {
    use axum::body::Body;
    use axum::http::Request;
    let Auth::Session(s) = auth else { panic!() };
    let mut b = Request::builder()
        .method(m)
        .uri(path)
        .header("cookie", &s.cookie)
        .header("x-morfeu-csrf", &s.csrf);
    if let Some(e) = etag {
        b = b.header("if-match", e);
    }
    let req = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(v.to_string())),
        None => b.body(Body::empty()),
    };
    app.send(req.unwrap()).await
}

#[tokio::test]
async fn criar_usuario_mostra_a_senha_temporaria_uma_vez() {
    let app = TestApp::new().await;
    let admin = app.admin().await;

    let r = app
        .post(
            "/api/v1/users",
            json!({"username": "ana.lima", "display_name": "Ana Lima", "role": "operator"}),
            &admin,
        )
        .await;

    r.expect(201);
    let temp = r.json["temporary_password"].as_str().unwrap();
    assert_eq!(r.json["user"]["must_change_password"], true);
    assert_eq!(r.headers["etag"], "\"1\"");
    let list = app.get("/api/v1/users", &admin).await;
    assert!(!list.text.contains(temp));
    assert!(!list.text.contains("password_hash"));
    let audit: Vec<String> = sqlx::query_scalar("SELECT COALESCE(after,'') FROM audit_log")
        .fetch_all(&app.st.db)
        .await
        .unwrap();
    assert!(audit.iter().all(|a| !a.contains(temp)));
}

#[tokio::test]
async fn login_repetido_nome_invalido_e_perfil_integracao_sao_recusados() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    app.create_user(&admin, "ana", "viewer").await;

    let dup = app
        .post(
            "/api/v1/users",
            json!({"username": "ana", "display_name": "Ana 2", "role": "viewer"}),
            &admin,
        )
        .await;
    dup.expect(422);
    assert!(dup.text.contains("DUPLICATE"));
    let bad = app.post("/api/v1/users", json!({"username": "Ana Lima", "display_name": "", "email": "x", "role": "integration"}), &admin).await;
    bad.expect(422);
    assert_eq!(
        bad.json["errors"].as_array().unwrap().len(),
        4,
        "{}",
        bad.text
    );
}

#[tokio::test]
async fn alterar_exige_if_match_e_detecta_edicao_concorrente() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let (id, _) = app.create_user(&admin, "ana", "viewer").await;
    let path = format!("/api/v1/users/{id}");

    let none = call_if(
        &app,
        Method::PATCH,
        &path,
        Some(json!({"role": "operator"})),
        &admin,
        None,
    )
    .await;
    none.expect(428);

    let ok = call_if(
        &app,
        Method::PATCH,
        &path,
        Some(json!({"role": "operator"})),
        &admin,
        Some("\"1\""),
    )
    .await;
    ok.expect(200);
    assert_eq!(ok.json["role"], "operator");
    assert_eq!(ok.headers["etag"], "\"2\"");

    let stale = call_if(
        &app,
        Method::PATCH,
        &path,
        Some(json!({"display_name": "Outra"})),
        &admin,
        Some("\"1\""),
    )
    .await;
    stale.expect(412);
    assert_eq!(stale.code(), "VERSION_MISMATCH");
    assert_eq!(stale.json["current_version"], 2);
}

#[tokio::test]
async fn mudar_perfil_derruba_as_sessoes_do_usuario() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let op = app.user(&admin, "oper", "operator").await;
    let id = app.get("/api/v1/auth/me", &op).await.json["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let v = app.get(&format!("/api/v1/users/{id}"), &admin).await.json["version"]
        .as_i64()
        .unwrap();

    call_if(
        &app,
        Method::PATCH,
        &format!("/api/v1/users/{id}"),
        Some(json!({"role": "viewer"})),
        &admin,
        Some(&v.to_string()),
    )
    .await
    .expect(200);

    app.get("/api/v1/auth/me", &op).await.expect(401);
}

#[tokio::test]
async fn ultimo_admin_nao_pode_ser_excluido_nem_rebaixado() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let me = app.get("/api/v1/auth/me", &admin).await.json["user"].clone();
    let path = format!("/api/v1/users/{}", me["id"].as_str().unwrap());

    let del = call_if(&app, Method::DELETE, &path, None, &admin, Some("1")).await;
    del.expect(409);
    assert_eq!(del.code(), "LAST_ADMIN");
    let demote = call_if(
        &app,
        Method::PATCH,
        &path,
        Some(json!({"role": "viewer"})),
        &admin,
        Some("1"),
    )
    .await;
    demote.expect(409);

    // com um segundo admin, pode
    app.create_user(&admin, "admin2", "admin").await;
    call_if(
        &app,
        Method::PATCH,
        &path,
        Some(json!({"role": "engineering"})),
        &admin,
        Some("1"),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn excluir_usuario_encerra_a_sessao_e_libera_o_login() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let op = app.user(&admin, "oper", "operator").await;
    let id = app.get("/api/v1/auth/me", &op).await.json["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/api/v1/users/{id}");
    let v = app.get(&path, &admin).await.json["version"]
        .as_i64()
        .unwrap();

    call_if(
        &app,
        Method::DELETE,
        &path,
        None,
        &admin,
        Some(&v.to_string()),
    )
    .await
    .expect(204);

    app.get(&path, &admin).await.expect(404);
    app.get("/api/v1/auth/me", &op).await.expect(401);
    app.create_user(&admin, "oper", "viewer").await; // o login fica livre de novo
}

#[tokio::test]
async fn reset_de_senha_e_desbloqueio() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let op = app.user(&admin, "oper", "operator").await;
    let id = app.get("/api/v1/auth/me", &op).await.json["user"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for _ in 0..5 {
        let _ = app.login("oper", "Errada#Senha99").await;
    }
    assert_eq!(
        app.get(&format!("/api/v1/users/{id}"), &admin).await.json["locked"],
        true
    );

    let u = app
        .call(
            Method::POST,
            &format!("/api/v1/users/{id}/actions/unlock"),
            None,
            &admin,
        )
        .await;
    u.expect(200);
    assert_eq!(u.json["locked"], false);
    assert!(app.login("oper", NEW_PW).await.is_ok());

    let r = app
        .call(
            Method::POST,
            &format!("/api/v1/users/{id}/actions/reset-password"),
            None,
            &admin,
        )
        .await;
    r.expect(200);
    let temp = r.json["temporary_password"].as_str().unwrap();
    app.get("/api/v1/auth/me", &op).await.expect(401); // sessões derrubadas
    assert!(app.login("oper", NEW_PW).await.is_err());
    let s = Auth::Session(app.login("oper", temp).await.unwrap());
    assert_eq!(
        app.get("/api/v1/users", &s).await.code(),
        "PASSWORD_CHANGE_REQUIRED"
    );
}
