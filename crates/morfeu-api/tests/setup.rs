//! Assistente de configuração inicial (T3.9, US-1.1).
mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn antes_do_setup_so_o_assistente_responde() {
    let app = TestApp::new().await;

    let s = app.get("/api/v1/setup", &Auth::None).await;
    s.expect(200);
    assert_eq!(s.json["completed"], false);

    for path in ["/api/v1/users", "/api/v1/auth/me", "/api/v1/audit"] {
        let r = app.get(path, &Auth::None).await;
        r.expect(409);
        assert_eq!(r.code(), "SETUP_REQUIRED", "{path}");
    }
    app.get("/healthz", &Auth::None).await.expect(200);
}

#[tokio::test]
async fn senha_fraca_no_setup_e_recusada_por_campo() {
    let app = TestApp::new().await;

    let r = app
        .post(
            "/api/v1/setup",
            json!({"admin": {"username": "admin", "display_name": "A", "password": "admin123"}}),
            &Auth::None,
        )
        .await;

    r.expect(422);
    let fields: Vec<_> = r.json["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap().to_string())
        .collect();
    assert!(fields.contains(&"TOO_SHORT".to_string()), "{fields:?}");
    assert!(fields.contains(&"MISSING_SYMBOL".to_string()), "{fields:?}");
    assert!(
        fields.contains(&"CONTAINS_USERNAME".to_string()),
        "{fields:?}"
    );
}

#[tokio::test]
async fn setup_conclui_uma_vez_e_o_admin_entra_sem_trocar_senha() {
    let app = TestApp::new().await;
    app.setup().await;

    assert_eq!(
        app.get("/api/v1/setup", &Auth::None).await.json["completed"],
        true
    );
    let again = app
        .post(
            "/api/v1/setup",
            json!({"admin": {"username": "outro", "display_name": "O", "password": ADMIN_PW}}),
            &Auth::None,
        )
        .await;
    again.expect(409);
    assert_eq!(again.code(), "SETUP_ALREADY_DONE");

    let s = Auth::Session(app.login(ADMIN, ADMIN_PW).await.unwrap());
    let me = app.get("/api/v1/auth/me", &s).await;
    me.expect(200);
    assert_eq!(me.json["user"]["role"], "admin");
    assert_eq!(me.json["user"]["must_change_password"], false);
    assert!(app
        .audit_actions()
        .await
        .contains(&"setup.complete".to_string()));
}

#[tokio::test]
async fn duas_abas_concluindo_ao_mesmo_tempo_criam_um_admin_so() {
    let app = TestApp::new().await;
    let body = |u: &str| json!({"admin": {"username": u, "display_name": u, "password": ADMIN_PW}});

    let (a, b) = tokio::join!(
        app.post("/api/v1/setup", body("primeiro"), &Auth::None),
        app.post("/api/v1/setup", body("segundo"), &Auth::None)
    );

    let mut codes = [a.status.as_u16(), b.status.as_u16()];
    codes.sort_unstable();
    assert_eq!(codes, [201, 409]);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user")
        .fetch_one(&app.st.db)
        .await
        .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn assistente_mostra_o_hardware_encontrado_so_antes_de_concluir() {
    // US-1.1: a etapa de hardware lista cada DeckLink (modelo e portas) e cada GPU
    let app = TestApp::new().await;
    let s = app.get("/api/v1/setup", &Auth::None).await;
    s.expect(200);
    let hw = &s.json["hardware"];
    let cards = hw["decklink"].as_array().expect("lista de placas");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["model"], "DeckLink (emulada)");
    assert_eq!(cards[0]["ports"], 4);
    assert!(hw["gpus"].is_array());
    assert_eq!(hw["emulation"], true);

    app.setup().await;
    let s = app.get("/api/v1/setup", &Auth::None).await;
    assert_eq!(s.json["completed"], true);
    assert!(
        s.json.get("hardware").is_none(),
        "depois do setup, nada de hardware sem login"
    );
}
