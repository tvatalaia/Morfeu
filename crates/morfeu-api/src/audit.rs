//! Auditoria somente de inclusão com cadeia de hashes (US-11.2, `DATABASE_SCHEMA.md` §3.6).
//!
//! Cada linha guarda o hash da anterior. Alterar ou apagar uma linha fora da
//! aplicação quebra a cadeia, e [`verify`] aponta onde.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, SqliteConnection, Transaction};

/// Hash da "linha zero".
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Quem executou a ação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// `user`, `token`, `system` ou `anonymous`.
    pub kind: &'static str,
    /// Identificador.
    pub id: Option<String>,
    /// Nome no momento da ação.
    pub name: Option<String>,
    /// IP de origem.
    pub ip: Option<String>,
}

impl Actor {
    /// O próprio sistema.
    #[must_use]
    pub fn system() -> Self {
        Self {
            kind: "system",
            id: None,
            name: Some("sistema".into()),
            ip: None,
        }
    }

    /// Alguém não autenticado (ex.: login com falha).
    #[must_use]
    pub fn anonymous(name: Option<String>, ip: Option<String>) -> Self {
        Self {
            kind: "anonymous",
            id: None,
            name,
            ip,
        }
    }
}

/// Registro a gravar.
#[derive(Debug)]
pub struct Entry<'a> {
    /// Ação (ex.: `user.create`).
    pub action: &'a str,
    /// Tipo do objeto.
    pub object_type: Option<&'a str>,
    /// Id do objeto.
    pub object_id: Option<&'a str>,
    /// Valores antes.
    pub before: Option<Value>,
    /// Valores depois.
    pub after: Option<Value>,
}

/// Campos que nunca entram na auditoria.
const SECRET_KEYS: &[&str] = &[
    "password",
    "password_hash",
    "secret",
    "secret_hash",
    "passphrase",
    "temporary_password",
    "csrf_token",
    "token",
];

/// Remove segredos de um valor JSON, recursivamente.
#[must_use]
pub fn mask(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .map(|(k, v)| {
                    if SECRET_KEYS.contains(&k.as_str()) {
                        (k, Value::String("****".into()))
                    } else {
                        (k, mask(v))
                    }
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.into_iter().map(mask).collect()),
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
fn line_hash(
    prev: &str,
    at: &str,
    actor: &Actor,
    action: &str,
    object_type: Option<&str>,
    object_id: Option<&str>,
    before: Option<&str>,
    after: Option<&str>,
) -> String {
    let mut h = Sha256::new();
    for part in [
        Some(prev),
        Some(at),
        Some(actor.kind),
        actor.id.as_deref(),
        actor.name.as_deref(),
        actor.ip.as_deref(),
        Some(action),
        object_type,
        object_id,
        before,
        after,
    ] {
        // ausente e vazio geram hashes diferentes
        match part {
            Some(s) => {
                h.update([0x01]);
                h.update(s.as_bytes());
            }
            None => h.update([0x00]),
        }
        h.update([0x1f]);
    }
    hex::encode(h.finalize())
}

/// Grava um registro dentro da transação do chamador.
///
/// O chamador deve segurar o `write_lock` do estado antes de abrir a transação,
/// para que duas gravações não leiam o mesmo "hash anterior".
///
/// # Errors
/// Erro do banco.
pub async fn record(
    tx: &mut Transaction<'_, Sqlite>,
    at: &str,
    actor: &Actor,
    e: Entry<'_>,
) -> Result<(), sqlx::Error> {
    let conn: &mut SqliteConnection = tx;
    let prev: Option<String> =
        sqlx::query_scalar("SELECT hash FROM audit_log ORDER BY seq DESC LIMIT 1")
            .fetch_optional(&mut *conn)
            .await?;
    let prev = prev.unwrap_or_else(|| GENESIS.to_string());
    let before = e.before.map(|v| mask(v).to_string());
    let after = e.after.map(|v| mask(v).to_string());
    let hash = line_hash(
        &prev,
        at,
        actor,
        e.action,
        e.object_type,
        e.object_id,
        before.as_deref(),
        after.as_deref(),
    );
    sqlx::query(
        "INSERT INTO audit_log (at, actor_type, actor_id, actor_name, ip, action, object_type, object_id,
                                before, after, prev_hash, hash)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(at)
    .bind(actor.kind)
    .bind(&actor.id)
    .bind(&actor.name)
    .bind(&actor.ip)
    .bind(e.action)
    .bind(e.object_type)
    .bind(e.object_id)
    .bind(before)
    .bind(after)
    .bind(&prev)
    .bind(&hash)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Linha da auditoria.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Row {
    /// Sequência.
    pub seq: i64,
    /// Quando.
    pub at: String,
    /// Tipo do ator.
    pub actor_type: String,
    /// Id do ator.
    pub actor_id: Option<String>,
    /// Nome do ator.
    pub actor_name: Option<String>,
    /// IP.
    pub ip: Option<String>,
    /// Ação.
    pub action: String,
    /// Tipo do objeto.
    pub object_type: Option<String>,
    /// Id do objeto.
    pub object_id: Option<String>,
    /// Antes (JSON em texto).
    pub before: Option<String>,
    /// Depois (JSON em texto).
    pub after: Option<String>,
    /// Hash anterior.
    #[serde(skip)]
    pub prev_hash: String,
    /// Hash.
    #[serde(skip)]
    pub hash: String,
}

/// Resultado da verificação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verification {
    /// Cadeia íntegra.
    pub ok: bool,
    /// Linhas conferidas.
    pub checked: u64,
    /// Primeira linha com problema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_bad_seq: Option<i64>,
}

/// Confere a cadeia inteira. Se a retenção apagou o começo, parte do `prev_hash`
/// da primeira linha que restou.
///
/// # Errors
/// Erro do banco.
pub async fn verify(conn: &mut SqliteConnection) -> Result<Verification, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as("SELECT * FROM audit_log ORDER BY seq")
        .fetch_all(&mut *conn)
        .await?;
    let mut expected_prev: Option<String> = None;
    let mut checked = 0;
    for r in &rows {
        let prev_ok = expected_prev.as_ref().is_none_or(|p| *p == r.prev_hash);
        let actor = Actor {
            kind: match r.actor_type.as_str() {
                "user" => "user",
                "token" => "token",
                "system" => "system",
                _ => "anonymous",
            },
            id: r.actor_id.clone(),
            name: r.actor_name.clone(),
            ip: r.ip.clone(),
        };
        let h = line_hash(
            &r.prev_hash,
            &r.at,
            &actor,
            &r.action,
            r.object_type.as_deref(),
            r.object_id.as_deref(),
            r.before.as_deref(),
            r.after.as_deref(),
        );
        if !prev_ok || h != r.hash || actor.kind != r.actor_type {
            return Ok(Verification {
                ok: false,
                checked,
                first_bad_seq: Some(r.seq),
            });
        }
        expected_prev = Some(r.hash.clone());
        checked += 1;
    }
    Ok(Verification {
        ok: true,
        checked,
        first_bad_seq: None,
    })
}

/// Escapa um campo de CSV, neutralizando fórmulas de planilha (CSV injection, OWASP).
#[must_use]
pub fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mascara_segredos_em_qualquer_nivel() {
        let v = serde_json::json!({"username": "ana", "password": "x", "nested": [{"secret": "y", "ok": 1}]});
        let m = mask(v);
        assert_eq!(m["password"], "****");
        assert_eq!(m["nested"][0]["secret"], "****");
        assert_eq!(m["nested"][0]["ok"], 1);
        assert_eq!(m["username"], "ana");
    }

    #[test]
    fn csv_escapa_aspas_virgulas_e_formulas() {
        assert_eq!(csv_field("simples"), "simples");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("diz \"oi\""), "\"diz \"\"oi\"\"\"");
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("-1"), "'-1");
    }

    #[test]
    fn hash_muda_com_qualquer_campo() {
        let a = Actor::system();
        let base = line_hash(GENESIS, "t", &a, "x", None, None, None, None);
        assert_ne!(
            base,
            line_hash(GENESIS, "t", &a, "y", None, None, None, None)
        );
        assert_ne!(
            base,
            line_hash(GENESIS, "t", &a, "x", Some(""), None, None, None)
        );
        assert_eq!(
            base,
            line_hash(GENESIS, "t", &a, "x", None, None, None, None)
        );
    }
}
