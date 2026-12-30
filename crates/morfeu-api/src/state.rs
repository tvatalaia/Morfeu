//! Estado compartilhado pelas rotas.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::clock::{iso, Clock};
use crate::config::Config;
use crate::manager::Manager;
use crate::ratelimit::RateLimiter;
use crate::vault::Vault;

/// Estado da aplicação.
#[derive(Debug, Clone)]
pub struct AppState {
    /// Banco.
    pub db: SqlitePool,
    /// Configuração.
    pub cfg: Arc<Config>,
    /// Relógio.
    pub clock: Arc<dyn Clock>,
    /// Limitador de requisições.
    pub limiter: Arc<RateLimiter>,
    /// Conexões WebSocket abertas por usuário ou token.
    pub ws_open: Arc<std::sync::Mutex<std::collections::HashMap<String, u32>>>,
    /// Serializa as escritas (`SQLite` tem um escritor só; garante a cadeia da auditoria).
    pub write_lock: Arc<Mutex<()>>,
    /// Cache de "configuração inicial concluída".
    pub setup_done: Arc<AtomicBool>,
    /// Cofre de segredos.
    pub vault: Vault,
    /// Supervisor dos canais.
    pub manager: Arc<Manager>,
    /// Alarmes (M12).
    pub alarms: Arc<crate::alarms::Alarms>,
    /// Entrega de notificações (M12).
    pub notifier: Arc<crate::notify::Notifier>,
    /// Saúde do servidor e métricas por minuto (M12).
    pub health: Arc<crate::health::Health>,
    /// Processos de MPTS (M14).
    pub muxes: Arc<crate::mpts::Muxes>,
    /// Processos de re-mux de BTS (ADR-009).
    pub remuxes: Arc<crate::mpts::Remuxes>,
    /// Vigia dos re-mux: o Morfeu Edge de cada retransmissora (H3).
    pub edges: Arc<crate::remux_monitor::Edges>,
    /// Verificações do menu Diagnóstico rodando ao mesmo tempo (no máximo 2).
    pub diagnostics: Arc<tokio::sync::Semaphore>,
    /// Respostas por `Idempotency-Key` (breaks SCTE-35).
    pub idempotency: Arc<crate::routes::splices::IdempotencyStore>,
}

impl AppState {
    /// Agora, em ISO-8601.
    #[must_use]
    pub fn now_iso(&self) -> String {
        iso(self.clock.now())
    }

    /// A configuração inicial foi concluída?
    ///
    /// # Errors
    /// Erro do banco.
    pub async fn is_setup_done(&self) -> Result<bool, sqlx::Error> {
        if self.setup_done.load(Ordering::Acquire) {
            return Ok(true);
        }
        let done: Option<String> =
            sqlx::query_scalar("SELECT value FROM setting WHERE key = 'setup.completed'")
                .fetch_optional(&self.db)
                .await?;
        let done = done.is_some();
        if done {
            self.setup_done.store(true, Ordering::Release);
        }
        Ok(done)
    }
}
