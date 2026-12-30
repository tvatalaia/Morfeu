//! Utilitários dos testes de integração: API completa com banco em memória e relógio de teste.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use morfeu_api::clock::TestClock;
use morfeu_api::config::Config;
use morfeu_api::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

pub const ADMIN: &str = "admin";
pub const ADMIN_PW: &str = "Correta#Cavalo9";
pub const NEW_PW: &str = "Bateria#Grampo7";

/// Binário do worker, compilado junto pelo `cargo test --workspace`.
pub fn worker_bin() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let bin = exe
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("morfeu-worker");
    assert!(
        bin.exists(),
        "worker não encontrado em {}: rode `cargo build -p morfeu-worker`",
        bin.display()
    );
    bin
}

pub struct TestApp {
    pub st: AppState,
    pub clock: Arc<TestClock>,
    router: Router,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub cookie: String,
    pub csrf: String,
}

#[derive(Debug, Clone)]
pub enum Auth {
    None,
    Session(Session),
    SessionNoCsrf(Session),
    Bearer(String),
}

#[derive(Debug)]
pub struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub json: Value,
    pub text: String,
}

impl Resp {
    pub fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or("")
    }
    #[track_caller]
    pub fn expect(&self, status: u16) -> &Self {
        assert_eq!(self.status.as_u16(), status, "corpo: {}", self.text);
        self
    }
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(f: impl FnOnce(&mut Config)) -> Self {
        let mut cfg = Config::for_tests();
        // curto: o caminho do socket Unix tem limite de 108 bytes
        let dir =
            std::path::PathBuf::from(format!("/tmp/mfa-{}", morfeu_api::util::random_token(6)));
        cfg.run_dir = dir.join("run");
        cfg.data_dir = dir.join("data");
        cfg.worker_bin = worker_bin();
        f(&mut cfg);
        let clock = Arc::new(TestClock::new());
        let t0 = std::time::Instant::now();
        let st = morfeu_api::build_state(cfg, clock.clone()).await.unwrap();
        let built = t0.elapsed();
        // falha intermitente na CI (500 aqui depois de ~64 s): mostra o erro do banco e
        // quanto tempo cada passo levou
        if let Err(e) = sqlx::query("SELECT 1").execute(&st.db).await {
            panic!(
                "banco indisponível logo depois de montar o estado ({built:?} para montar, {:?} no total): {e}",
                t0.elapsed()
            );
        }
        if let Err(e) = morfeu_api::routes::channels::detect_hardware(&st).await {
            panic!(
                "detect_hardware falhou ({built:?} para montar, {:?} no total): {e:?}",
                t0.elapsed()
            );
        }
        let router = morfeu_api::router(st.clone());
        Self { st, clock, router }
    }

    pub fn router(&self) -> Router {
        self.router.clone()
    }

    pub async fn call(&self, method: Method, path: &str, body: Option<Value>, auth: &Auth) -> Resp {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("x-real-ip", "10.0.0.50");
        match auth {
            Auth::None => {}
            Auth::Session(s) => {
                b = b
                    .header(header::COOKIE, &s.cookie)
                    .header("x-morfeu-csrf", &s.csrf);
            }
            Auth::SessionNoCsrf(s) => b = b.header(header::COOKIE, &s.cookie),
            Auth::Bearer(t) => b = b.header(header::AUTHORIZATION, format!("Bearer {t}")),
        }
        let req = match body {
            Some(v) => b
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(v.to_string())),
            None => b.body(Body::empty()),
        }
        .unwrap();
        self.send(req).await
    }

    pub async fn send(&self, req: Request<Body>) -> Resp {
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).to_string();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Resp {
            status,
            headers,
            json,
            text,
        }
    }

    pub async fn get(&self, path: &str, auth: &Auth) -> Resp {
        self.call(Method::GET, path, None, auth).await
    }

    pub async fn post(&self, path: &str, body: Value, auth: &Auth) -> Resp {
        self.call(Method::POST, path, Some(body), auth).await
    }

    /// Conclui o assistente com o Admin padrão.
    pub async fn setup(&self) {
        self.post(
            "/api/v1/setup",
            json!({"admin": {"username": ADMIN, "display_name": "Administrador", "password": ADMIN_PW}}),
            &Auth::None,
        )
        .await
        .expect(201);
    }

    pub async fn login(&self, username: &str, password: &str) -> Result<Session, Resp> {
        let r = self
            .post(
                "/api/v1/auth/login",
                json!({"username": username, "password": password}),
                &Auth::None,
            )
            .await;
        if r.status != StatusCode::OK {
            return Err(r);
        }
        let cookie = r
            .headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with("morfeu_session="))
            .map(|v| v.split(';').next().unwrap().to_string())
            .expect("cookie de sessão");
        Ok(Session {
            cookie,
            csrf: r.json["csrf_token"].as_str().unwrap().to_string(),
        })
    }

    /// Setup + login do Admin.
    pub async fn admin(&self) -> Auth {
        self.setup().await;
        Auth::Session(self.login(ADMIN, ADMIN_PW).await.unwrap())
    }

    /// Cria um usuário e devolve (id, senha temporária).
    pub async fn create_user(&self, admin: &Auth, username: &str, role: &str) -> (String, String) {
        let r = self
            .post(
                "/api/v1/users",
                json!({"username": username, "display_name": username, "role": role}),
                admin,
            )
            .await;
        r.expect(201);
        (
            r.json["user"]["id"].as_str().unwrap().into(),
            r.json["temporary_password"].as_str().unwrap().into(),
        )
    }

    /// Cria um usuário, troca a senha temporária e devolve a sessão pronta.
    pub async fn user(&self, admin: &Auth, username: &str, role: &str) -> Auth {
        let (_, temp) = self.create_user(admin, username, role).await;
        let s = Auth::Session(self.login(username, &temp).await.unwrap());
        self.post(
            "/api/v1/auth/password",
            json!({"current_password": temp, "new_password": NEW_PW}),
            &s,
        )
        .await
        .expect(204);
        s
    }

    pub async fn audit_actions(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT action FROM audit_log ORDER BY seq")
            .fetch_all(&self.st.db)
            .await
            .unwrap()
    }
}
