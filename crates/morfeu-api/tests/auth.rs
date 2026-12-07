//! Login, sessão, CSRF, bloqueio e troca de senha (T3.3 a T3.5, US-11.1).
mod common;

use std::time::Duration;

use axum::http::{header, Method};
use common::*;
use serde_json::json;

#[tokio::test]
async fn login_define_cookie_seguro_e_token_csrf() {
    let app = TestApp::new().await;
    app.setup().await;

    let r = app
        .post(
            "/api/v1/auth/login",
            json!({"username": ADMIN, "password": ADMIN_PW}),
            &Auth::None,
        )
        .await;

    r.expect(200);
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    for flag in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=604800"] {
        assert!(cookie.contains(flag), "faltou {flag}: {cookie}");
    }
    assert!(r.json["csrf_token"].as_str().unwrap().len() >= 32);
    assert!(r.json["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "user.manage"));
    assert!(r.json["user"].get("password_hash").is_none());
}

#[tokio::test]
async fn em_producao_o_cookie_e_secure() {
    let app = TestApp::with(|c| c.cookie_secure = true).await;
    app.setup().await;
    let r = app
        .post(
            "/api/v1/auth/login",
            json!({"username": ADMIN, "password": ADMIN_PW}),
            &Auth::None,
        )
        .await;
    assert!(r.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Secure"));
}

#[tokio::test]
async fn usuario_inexistente_e_senha_errada_tem_a_mesma_resposta() {
    let app = TestApp::new().await;
    app.setup().await;

    let a = app.login("nao-existe", ADMIN_PW).await.unwrap_err();
    let b = app.login(ADMIN, "Errada#Senha99").await.unwrap_err();

    assert_eq!(a.status, b.status);
    assert_eq!(a.json["detail"], b.json["detail"]);
    assert_eq!(a.json["detail"], "Usuário ou senha inválidos");
    let actions = app.audit_actions().await;
    assert_eq!(
        actions.iter().filter(|a| *a == "auth.login_failed").count(),
        2
    );
}

#[tokio::test]
async fn alteracao_sem_csrf_e_recusada_mas_leitura_passa() {
    let app = TestApp::new().await;
    app.setup().await;
    let s = app.login(ADMIN, ADMIN_PW).await.unwrap();

    app.get("/api/v1/users", &Auth::SessionNoCsrf(s.clone()))
        .await
        .expect(200);
    let r = app
        .post(
            "/api/v1/users",
            json!({"username": "ana", "display_name": "Ana", "role": "operator"}),
            &Auth::SessionNoCsrf(s.clone()),
        )
        .await;
    r.expect(403);
    assert_eq!(r.code(), "CSRF_INVALID");

    let wrong = Session {
        csrf: "x".repeat(32),
        ..s
    };
    app.post(
        "/api/v1/users",
        json!({"username": "ana", "display_name": "Ana", "role": "operator"}),
        &Auth::Session(wrong),
    )
    .await
    .expect(403);
}

#[tokio::test]
async fn cinco_falhas_em_10_minutos_bloqueiam_por_15_minutos() {
    let app = TestApp::new().await;
    app.setup().await;

    for _ in 0..4 {
        assert_eq!(
            app.login(ADMIN, "Errada#Senha99").await.unwrap_err().status,
            401
        );
    }
    let fifth = app.login(ADMIN, "Errada#Senha99").await.unwrap_err();
    fifth.expect(423);
    assert_eq!(fifth.code(), "ACCOUNT_LOCKED");
    assert_eq!(fifth.json["locked_until"], "2026-12-06T12:15:00.000Z");

    // nem a senha certa entra durante o bloqueio
    app.login(ADMIN, ADMIN_PW).await.unwrap_err().expect(423);

    app.clock.advance(Duration::from_secs(15 * 60));
    assert!(app.login(ADMIN, ADMIN_PW).await.is_ok());
    assert!(app
        .audit_actions()
        .await
        .contains(&"auth.account_locked".to_string()));
}

#[tokio::test]
async fn falhas_espalhadas_por_mais_de_10_minutos_nao_bloqueiam() {
    let app = TestApp::new().await;
    app.setup().await;
    for _ in 0..4 {
        app.login(ADMIN, "Errada#Senha99")
            .await
            .unwrap_err()
            .expect(401);
    }
    app.clock.advance(Duration::from_secs(11 * 60));

    app.login(ADMIN, "Errada#Senha99")
        .await
        .unwrap_err()
        .expect(401);
    assert!(app.login(ADMIN, ADMIN_PW).await.is_ok());
}

#[tokio::test]
async fn sessao_expira_apos_12_horas_sem_uso_e_7_dias_no_total() {
    let app = TestApp::new().await;
    app.setup().await;
    let s = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());

    app.clock.advance(Duration::from_secs(11 * 3600));
    app.get("/api/v1/auth/me", &s).await.expect(200);
    app.clock.advance(Duration::from_secs(11 * 3600)); // 11 h desde o último uso
    app.get("/api/v1/auth/me", &s).await.expect(200);
    app.clock.advance(Duration::from_secs(12 * 3600 + 1));
    let r = app.get("/api/v1/auth/me", &s).await;
    r.expect(401);
    assert_eq!(r.json["detail"], "Sessão expirada; entre novamente");

    // limite absoluto, mesmo com uso contínuo
    let s = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());
    for _ in 0..15 {
        app.clock.advance(Duration::from_secs(11 * 3600)); // até 165 h: dentro dos 7 dias (168 h)
        app.get("/api/v1/auth/me", &s).await.expect(200);
    }
    app.clock.advance(Duration::from_secs(11 * 3600)); // 176 h: passou de 7 dias
    app.get("/api/v1/auth/me", &s).await.expect(401);
}

#[tokio::test]
async fn logout_invalida_a_sessao_e_apaga_o_cookie() {
    let app = TestApp::new().await;
    app.setup().await;
    let s = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());

    let r = app
        .call(Method::POST, "/api/v1/auth/logout", None, &s)
        .await;

    r.expect(204);
    assert!(r.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .contains("Max-Age=0"));
    app.get("/api/v1/auth/me", &s).await.expect(401);
}

#[tokio::test]
async fn primeiro_acesso_exige_troca_de_senha() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let (_, temp) = app.create_user(&admin, "ana", "engineering").await;
    let s = Auth::Session(app.login("ana", &temp).await.unwrap());

    let me = app.get("/api/v1/auth/me", &s).await;
    me.expect(200);
    assert_eq!(me.json["user"]["must_change_password"], true);
    let blocked = app.get("/api/v1/users", &s).await;
    blocked.expect(401);
    assert_eq!(blocked.code(), "PASSWORD_CHANGE_REQUIRED");

    let weak = app
        .post(
            "/api/v1/auth/password",
            json!({"current_password": temp, "new_password": "curta"}),
            &s,
        )
        .await;
    weak.expect(422);
    let same = app
        .post(
            "/api/v1/auth/password",
            json!({"current_password": temp, "new_password": temp}),
            &s,
        )
        .await;
    assert!(same.text.contains("SAME_AS_CURRENT"), "{}", same.text);
    let wrong = app
        .post(
            "/api/v1/auth/password",
            json!({"current_password": "x", "new_password": NEW_PW}),
            &s,
        )
        .await;
    wrong.expect(422);

    app.post(
        "/api/v1/auth/password",
        json!({"current_password": temp, "new_password": NEW_PW}),
        &s,
    )
    .await
    .expect(204);
    assert_eq!(
        app.get("/api/v1/auth/me", &s).await.json["user"]["must_change_password"],
        false
    );
}

#[tokio::test]
async fn trocar_senha_encerra_as_outras_sessoes() {
    let app = TestApp::new().await;
    app.setup().await;
    let a = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());
    let b = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());

    app.post(
        "/api/v1/auth/password",
        json!({"current_password": ADMIN_PW, "new_password": NEW_PW}),
        &a,
    )
    .await
    .expect(204);

    app.get("/api/v1/auth/me", &a).await.expect(200);
    app.get("/api/v1/auth/me", &b).await.expect(401);
    assert!(app.login(ADMIN, NEW_PW).await.is_ok());
}

#[tokio::test]
async fn login_por_ip_tem_limite_por_minuto() {
    let app = TestApp::with(|c| c.login_per_ip_per_min = 3).await;
    app.setup().await;
    for _ in 0..3 {
        app.login(ADMIN, "Errada#Senha99").await.unwrap_err();
    }
    let r = app.login(ADMIN, ADMIN_PW).await.unwrap_err();
    r.expect(429);
    assert!(r.headers.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn auth_me_devolve_o_csrf_da_sessao_para_o_painel_recarregado() {
    let app = TestApp::new().await;
    let admin = app.admin().await;
    let Auth::Session(s) = &admin else {
        unreachable!()
    };
    let r = app.get("/api/v1/auth/me", &admin).await;
    r.expect(200);
    assert_eq!(r.json["csrf_token"].as_str(), Some(s.csrf.as_str()));
}
