//! Conexão com o `SQLite` e migrations (`DATABASE_SCHEMA.md` §1).

use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

/// Abre o banco com os PRAGMAs do projeto e aplica as migrations.
///
/// # Errors
/// Falha ao abrir o banco ou ao migrar.
pub async fn connect(url: &str) -> anyhow::Result<SqlitePool> {
    let memory = url.contains(":memory:");
    let mut opts = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .synchronous(SqliteSynchronous::Normal);
    if !memory {
        opts = opts.journal_mode(SqliteJournalMode::Wal);
    }
    // Banco em memória: uma conexão só, que nunca fecha (senão o banco some).
    let pool = SqlitePoolOptions::new()
        .max_connections(if memory { 1 } else { 8 })
        .min_connections(u32::from(memory))
        .idle_timeout(if memory {
            None
        } else {
            Some(Duration::from_secs(600))
        })
        .max_lifetime(if memory {
            None
        } else {
            Some(Duration::from_secs(3600))
        })
        .connect_with(opts)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}
