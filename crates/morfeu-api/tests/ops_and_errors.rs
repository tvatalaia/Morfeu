//! Rotas operacionais e formato dos erros (T3.2).
mod common;

use axum::body::Body;
use axum::http::{Method, Request};
use common::*;
use serde_json::json;

#[tokio::test]
async fn healthz_e_readyz_respondem() {
    let app = TestApp::new().await;
    let r = app.get("/healthz", &Auth::None).await;
    r.expect(200);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["version"], morfeu_core::VERSION);
    app.get("/readyz", &Auth::None).await.expect(200);
}

#[tokio::test]
async fn erro_tem_formato_rfc9457_e_request_id_igual_ao_cabecalho() {
    let app = TestApp::new().await;
    app.setup().await;

    let r = app.get("/api/v1/users", &Auth::None).await;

    r.expect(401);
    assert_eq!(r.headers["content-type"], "application/problem+json");
    assert_eq!(r.json["code"], "UNAUTHENTICATED");
    assert_eq!(r.json["status"], 401);
    assert_eq!(
        r.json["type"],
        "https://morfeu.local/errors/unauthenticated"
    );
    let rid = r.headers["x-request-id"].to_str().unwrap();
    assert_eq!(r.json["request_id"], rid);
}

#[tokio::test]
async fn rota_inexistente_devolve_404_no_formato_da_api() {
    let app = TestApp::new().await;
    for path in ["/nao-existe", "/api/v1/nao-existe"] {
        let r = app.get(path, &Auth::None).await;
        if path.starts_with("/api") {
            // antes do setup, o portão responde primeiro
            assert_eq!(r.code(), "SETUP_REQUIRED");
        } else {
            r.expect(404);
            assert_eq!(r.code(), "NOT_FOUND");
        }
    }
}

#[tokio::test]
async fn json_malformado_e_tipo_errado_viram_problem_details() {
    let app = TestApp::new().await;

    let bad = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/setup")
        .header("content-type", "application/json")
        .body(Body::from("{nao é json"))
        .unwrap();
    let r = app.send(bad).await;
    r.expect(400);
    assert_eq!(r.code(), "BAD_REQUEST");

    let no_ct = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/setup")
        .body(Body::from("{}"))
        .unwrap();
    let r = app.send(no_ct).await;
    r.expect(415);

    let r = app
        .post(
            "/api/v1/setup",
            json!({"admin": {"username": "a"}, "extra": 1}),
            &Auth::None,
        )
        .await;
    r.expect(422);
    assert_eq!(r.code(), "VALIDATION_FAILED");
}
