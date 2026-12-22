//! Erros no formato Problem Details (RFC 9457), conforme `API_SPEC.md` §3.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Map, Value};

/// Tipo MIME dos erros.
pub const PROBLEM_JSON: &str = "application/problem+json";

/// Problema num campo (mesmo formato de `morfeu_core::validation::FieldIssue`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct FieldError {
    /// Campo.
    pub field: String,
    /// Código.
    pub code: String,
    /// Mensagem.
    pub message: String,
    /// Limite inferior.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Limite superior.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

/// Erro da API. O conteúdo fica numa `Box` para o `Result` das rotas continuar pequeno.
#[derive(Debug)]
pub struct ApiError(Box<Problem>);

#[derive(Debug)]
struct Problem {
    status: StatusCode,
    code: &'static str,
    title: &'static str,
    detail: Option<String>,
    errors: Vec<FieldError>,
    extra: Map<String, Value>,
    retry_after: Option<u64>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, title: &'static str) -> Self {
        Self(Box::new(Problem {
            status,
            code,
            title,
            detail: None,
            errors: Vec::new(),
            extra: Map::new(),
            retry_after: None,
        }))
    }

    /// Mensagens legíveis: o detalhe e "campo: mensagem" de cada erro de campo.
    #[must_use]
    pub fn messages(&self) -> Vec<String> {
        let mut v: Vec<String> = self.0.detail.iter().cloned().collect();
        v.extend(
            self.0
                .errors
                .iter()
                .map(|e| format!("{}: {}", e.field, e.message)),
        );
        if v.is_empty() {
            v.push(self.0.title.to_string());
        }
        v
    }

    /// O primeiro campo com erro e a mensagem (sem campo: o detalhe ou o título).
    #[must_use]
    pub fn first_field(&self) -> (Option<String>, String) {
        match self.0.errors.first() {
            Some(e) => (Some(e.field.clone()), e.message.clone()),
            None => (
                None,
                self.0
                    .detail
                    .clone()
                    .unwrap_or_else(|| self.0.title.to_string()),
            ),
        }
    }

    /// Acrescenta o detalhe.
    #[must_use]
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.0.detail = Some(d.into());
        self
    }

    /// Acrescenta um campo extra no corpo.
    #[must_use]
    pub fn with(mut self, key: &str, v: impl Serialize) -> Self {
        self.0
            .extra
            .insert(key.into(), serde_json::to_value(v).unwrap_or(Value::Null));
        self
    }

    /// Código estável.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.0.code
    }

    /// 400.
    #[must_use]
    pub fn bad_request(d: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "BAD_REQUEST",
            "Requisição inválida",
        )
        .detail(d)
    }
    /// 401.
    #[must_use]
    pub fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "Autenticação necessária",
        )
    }
    /// 401 com mensagem genérica de login.
    #[must_use]
    pub fn invalid_credentials() -> Self {
        Self::unauthenticated().detail("Usuário ou senha inválidos")
    }
    /// 401: troca de senha obrigatória.
    #[must_use]
    pub fn password_change_required() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "PASSWORD_CHANGE_REQUIRED",
            "Troca de senha obrigatória",
        )
        .detail("Troque a senha antes de continuar")
    }
    /// 403.
    #[must_use]
    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", "Sem permissão")
            .detail("Seu perfil não tem permissão para esta ação")
    }
    /// 403: CSRF.
    #[must_use]
    pub fn csrf() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "CSRF_INVALID",
            "Token CSRF ausente ou inválido",
        )
        .detail("Envie o cabeçalho X-Morfeu-CSRF recebido no login")
    }
    /// 403: canal protegido.
    #[must_use]
    pub fn channel_protected() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "CHANNEL_PROTECTED",
            "Canal protegido",
        )
        .detail("Este canal está protegido: só Engenharia ou Admin pode pará-lo")
    }
    /// 413.
    #[must_use]
    pub fn payload_too_large(d: impl Into<String>) -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "Arquivo grande demais",
        )
        .detail(d)
    }
    /// 415.
    #[must_use]
    pub fn unsupported_media(d: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "UNSUPPORTED_MEDIA_TYPE",
            "Tipo de conteúdo não aceito",
        )
        .detail(d)
    }
    /// 404.
    #[must_use]
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Não encontrado")
    }
    /// 409 com código próprio.
    #[must_use]
    pub fn conflict(code: &'static str, d: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, "Conflito").detail(d)
    }
    /// 503: o worker do canal não respondeu.
    #[must_use]
    pub fn service_unavailable(d: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "WORKER_UNAVAILABLE",
            "Worker indisponível",
        )
        .detail(d)
    }
    /// 409: configuração inicial pendente.
    #[must_use]
    pub fn setup_required() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "SETUP_REQUIRED",
            "Configuração inicial pendente",
        )
        .detail("Conclua o assistente em /api/v1/setup")
    }
    /// 412.
    #[must_use]
    pub fn version_mismatch(current: i64, updated_at: &str) -> Self {
        Self::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "Versão desatualizada",
        )
        .detail(format!(
            "O registro foi alterado em {updated_at}; recarregue antes de salvar"
        ))
        .with("current_version", current)
        .with("updated_at", updated_at)
    }
    /// 422 de validação.
    #[must_use]
    pub fn validation(errors: Vec<FieldError>) -> Self {
        let n = errors.len();
        let mut e = Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "Dados inválidos",
        )
        .detail(if n == 1 {
            "1 campo inválido".to_string()
        } else {
            format!("{n} campos inválidos")
        });
        e.0.errors = errors;
        e
    }
    /// 422 de um campo só.
    #[must_use]
    pub fn field(field: &str, code: &str, message: impl Into<String>) -> Self {
        Self::validation(vec![FieldError {
            field: field.into(),
            code: code.into(),
            message: message.into(),
            ..FieldError::default()
        }])
    }
    /// 423.
    #[must_use]
    pub fn locked(until: &str) -> Self {
        Self::new(StatusCode::LOCKED, "ACCOUNT_LOCKED", "Conta bloqueada")
            .detail(format!(
                "Muitas tentativas de login; tente novamente após {until}"
            ))
            .with("locked_until", until)
    }
    /// 428.
    #[must_use]
    pub fn precondition_required() -> Self {
        Self::new(
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
            "If-Match obrigatório",
        )
        .detail("Envie If-Match com o ETag recebido na leitura")
    }
    /// 429.
    #[must_use]
    pub fn rate_limited(retry_after_s: u64) -> Self {
        let mut e = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Requisições demais",
        )
        .detail(format!("Tente novamente em {retry_after_s} s"));
        e.0.retry_after = Some(retry_after_s);
        e
    }
    /// 500 (o detalhe vai só para o log).
    #[must_use]
    pub fn internal(err: &dyn std::fmt::Display) -> Self {
        tracing::error!(error = %err, "erro interno");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            "Erro interno",
        )
        .detail("Erro inesperado; informe o request_id ao suporte")
    }
    /// 503.
    #[must_use]
    pub fn unavailable(d: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "UNAVAILABLE",
            "Indisponível",
        )
        .detail(d)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let p = *self.0;
        let mut body = Map::new();
        body.insert(
            "type".into(),
            Value::String(format!(
                "https://morfeu.local/errors/{}",
                p.code.to_lowercase()
            )),
        );
        body.insert("title".into(), Value::String(p.title.into()));
        body.insert("status".into(), Value::from(p.status.as_u16()));
        body.insert("code".into(), Value::String(p.code.into()));
        if let Some(d) = p.detail {
            body.insert("detail".into(), Value::String(d));
        }
        if !p.errors.is_empty() {
            body.insert(
                "errors".into(),
                serde_json::to_value(&p.errors).unwrap_or_default(),
            );
        }
        body.extend(p.extra);
        let mut res = (p.status, serde_json::to_vec(&body).unwrap_or_default()).into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
        if let Some(s) = p.retry_after {
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(s));
        }
        res
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        Self::internal(&e)
    }
}

impl From<JsonRejection> for ApiError {
    fn from(r: JsonRejection) -> Self {
        match r {
            JsonRejection::JsonDataError(e) => Self::field("body", "INVALID_VALUE", e.body_text()),
            JsonRejection::MissingJsonContentType(_) => Self::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                "Tipo de conteúdo não aceito",
            )
            .detail("Use Content-Type: application/json"),
            // corpo acima do limite (2 MB; slates, 11 MB): 413, não 400
            other if other.status() == StatusCode::PAYLOAD_TOO_LARGE => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "Requisição grande demais",
            )
            .detail("O corpo passa do limite de 2 MB"),
            other => Self::bad_request(other.body_text()),
        }
    }
}

impl From<PathRejection> for ApiError {
    fn from(_: PathRejection) -> Self {
        Self::not_found()
    }
}

impl From<QueryRejection> for ApiError {
    fn from(r: QueryRejection) -> Self {
        Self::bad_request(r.body_text())
    }
}

/// Resultado das rotas.
pub type ApiResult<T> = Result<T, ApiError>;
