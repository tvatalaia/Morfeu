//! Alarmes do Morfeu (M12, US-9.2): liga o motor puro (`morfeu_core::alarm`) aos sinais
//! dos workers, ao estado dos canais e à saúde do servidor; grava `alarm_event`, publica
//! no WebSocket e enfileira as notificações no `notification_outbox`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use morfeu_core::alarm::{Definition, Key, Severity, Tracker, Transition};
use morfeu_proto::state::ChannelState;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::sync::broadcast::error::RecvError;

use crate::clock::{iso, Clock};
use crate::manager::{LiveEvent, Manager};
use crate::util::new_id;

/// Carência para confirmar alarmes que estavam abertos quando a API reiniciou.
pub const RESTORE_GRACE: Duration = Duration::from_secs(20);
/// Intervalo de avaliação do motor.
pub const TICK: Duration = Duration::from_millis(250);

/// Serviço de alarmes.
#[derive(Debug)]
pub struct Alarms {
    db: SqlitePool,
    clock: Arc<dyn Clock>,
    manager: Arc<Manager>,
    tracker: StdMutex<Tracker>,
    restarts: StdMutex<HashMap<String, u32>>,
    server: String,
    apply_lock: tokio::sync::Mutex<()>,
}

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Nome do servidor nas notificações.
#[must_use]
pub fn server_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "morfeu".into())
}

/// Lê as definições do banco.
///
/// # Errors
/// Erro do banco.
pub async fn load_definitions(db: &SqlitePool) -> Result<Vec<Definition>, sqlx::Error> {
    let rows: Vec<(String, String, Option<f64>, i64, i64, i64)> = sqlx::query_as(
        "SELECT code, severity, threshold, persistence_ms, clear_persistence_ms, enabled
         FROM alarm_definition",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(code, sev, threshold, p, c, en)| Definition {
            code,
            severity: sev.parse().unwrap_or(Severity::Major),
            threshold,
            persistence_ms: u64::try_from(p).unwrap_or(0),
            clear_persistence_ms: u64::try_from(c).unwrap_or(0),
            enabled: en != 0,
        })
        .collect())
}

impl Alarms {
    /// Cria o serviço, restaura os alarmes abertos e começa a ouvir o supervisor.
    ///
    /// # Errors
    /// Erro do banco.
    pub async fn start(
        db: SqlitePool,
        clock: Arc<dyn Clock>,
        manager: Arc<Manager>,
    ) -> Result<Arc<Self>, sqlx::Error> {
        let mut tracker = Tracker::new(load_definitions(&db).await?);
        let open: Vec<(String, Option<String>, Option<String>, String)> = sqlx::query_as(
            "SELECT code, channel_id, output_id, severity FROM alarm_event WHERE cleared_at IS NULL",
        )
        .fetch_all(&db)
        .await?;
        let now = ms(clock.now());
        let grace = now + u64::try_from(RESTORE_GRACE.as_millis()).unwrap_or(20_000);
        for (code, ch, oid, sev) in open {
            tracker.restore(
                &Key::new(&code, ch.as_deref(), oid.as_deref()),
                sev.parse().unwrap_or(Severity::Major),
                now,
                grace,
            );
        }
        let me = Arc::new(Self {
            db,
            clock,
            tracker: StdMutex::new(tracker),
            restarts: StdMutex::default(),
            server: server_name(),
            apply_lock: tokio::sync::Mutex::new(()),
            manager,
        });
        tokio::spawn(Arc::clone(&me).listen());
        tokio::spawn(Arc::clone(&me).ticker());
        Ok(me)
    }

    fn now_ms(&self) -> u64 {
        ms(self.clock.now())
    }

    /// Relê as definições (alteradas pela API).
    ///
    /// # Errors
    /// Erro do banco.
    pub async fn reload_definitions(&self) -> Result<(), sqlx::Error> {
        let defs = load_definitions(&self.db).await?;
        lock(&self.tracker).set_definitions(defs);
        self.tick_now().await;
        Ok(())
    }

    /// Condição do sistema ligada ou desligada (ex.: `NOTIFICACAO_FALHOU`).
    pub fn signal_system(&self, code: &str, output_id: Option<&str>, active: bool, message: &str) {
        let now = self.now_ms();
        lock(&self.tracker).signal(&Key::new(code, None, output_id), active, None, message, now);
    }

    /// Valor medido do sistema comparado com o limite (CPU, memória, disco, temperatura).
    pub fn observe_system(&self, code: &str, value: f64, message: &str) {
        let now = self.now_ms();
        lock(&self.tracker).observe(&Key::new(code, None, None), value, message, now);
    }

    /// Canal excluído ou parado: as condições dele voltam ao normal.
    pub fn reset_channel(&self, channel_id: &str) {
        let now = self.now_ms();
        lock(&self.tracker).reset_channel(channel_id, now);
    }

    /// Avalia agora (o laço faz isso a cada 250 ms; testes e a API chamam direto).
    pub async fn tick_now(&self) {
        let _g = self.apply_lock.lock().await;
        let transitions = {
            let now = self.now_ms();
            lock(&self.tracker).tick(now)
        };
        for t in transitions {
            if let Err(e) = self.apply(&t).await {
                tracing::warn!(code = %t.key().code, "alarme não gravado: {e}");
            }
        }
    }

    async fn ticker(self: Arc<Self>) {
        let mut iv = tokio::time::interval(TICK);
        loop {
            iv.tick().await;
            self.tick_now().await;
        }
    }

    async fn listen(self: Arc<Self>) {
        let mut rx = self.manager.subscribe();
        loop {
            match rx.recv().await {
                Ok(ev) => self.on_event(&ev),
                Err(RecvError::Lagged(n)) => tracing::warn!("{n} eventos perdidos pelos alarmes"),
                Err(RecvError::Closed) => break,
            }
        }
    }

    fn on_event(&self, ev: &LiveEvent) {
        let now = self.now_ms();
        match ev {
            LiveEvent::ChannelEvent {
                channel_id,
                kind,
                data,
                ..
            } => {
                let active = match kind.as_str() {
                    "alarm_raised" => true,
                    "alarm_cleared" => false,
                    _ => return,
                };
                let Some(code) = data["code"].as_str() else {
                    return;
                };
                let key = Key::new(code, Some(channel_id), data["output_id"].as_str());
                lock(&self.tracker).signal(
                    &key,
                    active,
                    data["value"].as_f64(),
                    data["message"].as_str().unwrap_or_default(),
                    now,
                );
            }
            LiveEvent::Status { channel_id, live } => {
                let st = live.state;
                if matches!(st, ChannelState::Stopped) {
                    lock(&self.tracker).reset_channel(channel_id, now);
                    lock(&self.restarts).remove(channel_id);
                    return;
                }
                let restarted = {
                    let mut r = lock(&self.restarts);
                    let before = r.insert(channel_id.clone(), live.restarts).unwrap_or(0);
                    live.restarts > before
                };
                let reason = live.reason.clone().unwrap_or_default();
                let mut t = lock(&self.tracker);
                let key = |c: &str| Key::new(c, Some(channel_id), None);
                t.signal(
                    &key("ENTRADA_PERDIDA"),
                    matches!(st, ChannelState::NoInput),
                    None,
                    "Canal sem sinal de entrada",
                    now,
                );
                t.signal(
                    &key("CANAL_FALHOU"),
                    matches!(st, ChannelState::Failed),
                    None,
                    &reason,
                    now,
                );
                if restarted {
                    t.signal(
                        &key("CANAL_REINICIADO"),
                        true,
                        Some(f64::from(live.restarts)),
                        &format!(
                            "Processo de mídia reiniciado ({} desde o início)",
                            live.restarts
                        ),
                        now,
                    );
                } else if matches!(st, ChannelState::OnAir) {
                    t.signal(&key("CANAL_REINICIADO"), false, None, "", now);
                }
            }
            _ => {}
        }
    }

    async fn apply(&self, t: &Transition) -> Result<(), sqlx::Error> {
        let at = iso(self.clock.now());
        let key = t.key();
        let mut tx = self.db.begin().await?;
        let (id, transition, notify, severity) = match t {
            Transition::Open {
                severity,
                value,
                message,
                notify,
                ..
            } => {
                let Some(id) = open_event(&mut tx, key, *severity, *value, message, &at).await?
                else {
                    return tx.commit().await;
                };
                (id, "open", *notify, *severity)
            }
            Transition::Clear {
                severity, notify, ..
            } => {
                let id: Option<String> = sqlx::query_scalar(
                    "UPDATE alarm_event SET cleared_at = ? WHERE code = ? AND IFNULL(channel_id, '') = ?
                     AND IFNULL(output_id, '') = ? AND cleared_at IS NULL RETURNING id",
                )
                .bind(&at)
                .bind(&key.code)
                .bind(key.channel_id.as_deref().unwrap_or_default())
                .bind(key.output_id.as_deref().unwrap_or_default())
                .fetch_optional(&mut *tx)
                .await?;
                let Some(id) = id else {
                    return tx.commit().await;
                };
                (id, "clear", *notify, *severity)
            }
        };
        let alarm = fetch(&mut tx, &id).await?;
        if notify {
            let name = alarm["channel_name"].as_str().map(str::to_string);
            enqueue(
                &mut tx,
                &alarm,
                transition,
                severity,
                name.as_deref(),
                &self.server,
                &at,
            )
            .await?;
        }
        tx.commit().await?;
        self.manager.publish(if transition == "open" {
            LiveEvent::AlarmOpened { alarm }
        } else {
            LiveEvent::AlarmCleared { alarm }
        });
        Ok(())
    }
}

/// Grava a abertura; `None` quando já estava aberto ou o canal não existe mais.
async fn open_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    key: &Key,
    severity: Severity,
    value: Option<f64>,
    message: &str,
    at: &str,
) -> Result<Option<String>, sqlx::Error> {
    // código que o worker trouxe e ainda não tem cadastro: entra com o padrão
    sqlx::query(
        "INSERT OR IGNORE INTO alarm_definition (code, severity, description) VALUES (?, 'major', '')",
    )
    .bind(&key.code)
    .execute(&mut **tx)
    .await?;
    let exists: Option<String> = sqlx::query_scalar(
        "SELECT id FROM alarm_event WHERE code = ? AND IFNULL(channel_id, '') = ?
         AND IFNULL(output_id, '') = ? AND cleared_at IS NULL",
    )
    .bind(&key.code)
    .bind(key.channel_id.as_deref().unwrap_or_default())
    .bind(key.output_id.as_deref().unwrap_or_default())
    .fetch_optional(&mut **tx)
    .await?;
    if exists.is_some() {
        return Ok(None);
    }
    // canal removido de vez no meio do caminho: não há a quem atribuir
    if let Some(c) = &key.channel_id {
        let known: Option<String> = sqlx::query_scalar("SELECT id FROM channel WHERE id = ?")
            .bind(c)
            .fetch_optional(&mut **tx)
            .await?;
        if known.is_none() {
            return Ok(None);
        }
    }
    let id = new_id();
    sqlx::query(
        "INSERT INTO alarm_event (id, code, channel_id, output_id, severity, opened_at, value, detail)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&key.code)
    .bind(&key.channel_id)
    .bind(&key.output_id)
    .bind(severity.as_str())
    .bind(at)
    .bind(value)
    .bind(json!({"message": message}).to_string())
    .execute(&mut **tx)
    .await?;
    Ok(Some(id))
}

/// Instante em milissegundos desde a época.
fn ms(t: time::OffsetDateTime) -> u64 {
    u64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(0)
}

/// Linha de `alarm_event` como JSON da API.
///
/// # Errors
/// Erro do banco.
pub async fn fetch(conn: &mut sqlx::SqliteConnection, id: &str) -> Result<Value, sqlx::Error> {
    let r: AlarmRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT_ALARM} WHERE a.id = ?"
    )))
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(r.json())
}

/// Consulta-base das listas de alarmes.
pub const SELECT_ALARM: &str =
    "SELECT a.id, a.code, a.channel_id, c.name AS channel_name, a.output_id,
    a.severity, a.opened_at, a.cleared_at, a.value, a.detail, a.acked_by, a.acked_at
    FROM alarm_event a LEFT JOIN channel c ON c.id = a.channel_id";

/// Linha de alarme.
#[derive(Debug, sqlx::FromRow)]
pub struct AlarmRow {
    id: String,
    code: String,
    channel_id: Option<String>,
    channel_name: Option<String>,
    output_id: Option<String>,
    severity: String,
    opened_at: String,
    cleared_at: Option<String>,
    value: Option<f64>,
    detail: String,
    acked_by: Option<String>,
    acked_at: Option<String>,
}

impl AlarmRow {
    /// JSON da API.
    #[must_use]
    pub fn json(&self) -> Value {
        let detail: Value = serde_json::from_str(&self.detail).unwrap_or_else(|_| json!({}));
        let duration_s = self.cleared_at.as_deref().and_then(|c| {
            let a = crate::clock::parse_iso(&self.opened_at)?;
            let b = crate::clock::parse_iso(c)?;
            Some((b - a).as_seconds_f64())
        });
        json!({
            "id": self.id,
            "code": self.code,
            "severity": self.severity,
            "channel_id": self.channel_id,
            "channel_name": self.channel_name,
            "output_id": self.output_id,
            "opened_at": self.opened_at,
            "cleared_at": self.cleared_at,
            "duration_s": duration_s,
            "value": self.value,
            "message": detail["message"].as_str().unwrap_or_default(),
            "acked_by": self.acked_by,
            "acked_at": self.acked_at,
        })
    }

    /// Id (cursor das listas).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Abertura (cursor das listas).
    #[must_use]
    pub fn opened_at(&self) -> &str {
        &self.opened_at
    }
}

/// Corpo da notificação (`API_SPEC.md` §8).
#[must_use]
pub fn payload(event: &str, alarm: &Value, channel_name: Option<&str>, server: &str) -> Value {
    json!({
        "event": event,
        "alarm": {
            "id": alarm["id"],
            "code": alarm["code"],
            "severity": alarm["severity"],
            "opened_at": alarm["opened_at"],
            "cleared_at": alarm["cleared_at"],
            "value": alarm["value"],
            "message": alarm["message"],
            "output_id": alarm["output_id"],
        },
        "channel": alarm["channel_id"].as_str().map(|id| json!({"id": id, "name": channel_name})),
        "server": server,
    })
}

/// Enfileira a notificação para cada destino ligado que aceita a severidade.
async fn enqueue(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    alarm: &Value,
    transition: &str,
    severity: Severity,
    channel_name: Option<&str>,
    server: &str,
    at: &str,
) -> Result<(), sqlx::Error> {
    let targets: Vec<(String, String)> =
        sqlx::query_as("SELECT id, min_severity FROM notification_target WHERE enabled = 1")
            .fetch_all(&mut **tx)
            .await?;
    let event = if transition == "open" {
        "alarm.opened"
    } else {
        "alarm.cleared"
    };
    let body = payload(event, alarm, channel_name, server).to_string();
    for (tid, min) in targets {
        if !severity.at_least(min.parse().unwrap_or(Severity::Warning)) {
            continue;
        }
        sqlx::query(
            "INSERT INTO notification_outbox (delivery_id, target_id, alarm_event_id, transition, payload,
                                              next_attempt_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(new_id())
        .bind(&tid)
        .bind(alarm["id"].as_str())
        .bind(transition)
        .bind(&body)
        .bind(at)
        .bind(at)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}
