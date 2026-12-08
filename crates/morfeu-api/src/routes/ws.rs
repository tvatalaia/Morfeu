//! WebSocket do painel (`API_SPEC.md` §6).
//!
//! O cliente manda `{"type": "subscribe", "topics": [...]}`. Tópicos:
//! `channels.status` (todos os canais), `channels.events`, `channel:<id>` (um canal),
//! `alarms` (`alarm.opened` e `alarm.cleared`) e `config`.

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;

use crate::error::{ApiError, ApiResult};
use crate::manager::LiveEvent;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientMsg {
    Subscribe { topics: Vec<String> },
    Pong,
}

/// `GET /ws`.
pub async fn upgrade(
    State(st): State<AppState>,
    p: Principal,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    p.require(Permission::ChannelRead)?;
    if !same_origin(&headers) {
        return Err(ApiError::forbidden());
    }
    let slot = WsSlot::take(&st, &p.id).ok_or_else(|| ApiError::rate_limited(5))?;
    Ok(ws.on_upgrade(move |socket| async move {
        session(st, socket).await;
        drop(slot);
    }))
}

/// Conexões WebSocket por usuário ou token. Cada aba aberta usa uma; uma sala de controle
/// pode usar a mesma conta em várias telas.
pub const WS_PER_PRINCIPAL: u32 = 20;

/// Vaga de WebSocket: devolvida quando a conexão termina.
struct WsSlot {
    map: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, u32>>>,
    id: String,
}

impl WsSlot {
    fn take(st: &AppState, id: &str) -> Option<Self> {
        let mut m = st
            .ws_open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = m.entry(id.to_string()).or_insert(0);
        if *n >= WS_PER_PRINCIPAL {
            return None;
        }
        *n += 1;
        Some(Self {
            map: st.ws_open.clone(),
            id: id.to_string(),
        })
    }
}

impl Drop for WsSlot {
    fn drop(&mut self) {
        let mut m = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = m.get_mut(&self.id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.id);
            }
        }
    }
}

/// O navegador manda `Origin` no WebSocket; se vier de outro site, recusa (sequestro de
/// WebSocket entre sites). O cookie `SameSite=Strict` já impede; isto é a segunda camada.
/// Cliente sem `Origin` (automação com token) passa.
pub(crate) fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let origin_host = origin.split_once("://").map_or("", |(_, rest)| rest);
    !host.is_empty() && origin_host.eq_ignore_ascii_case(host)
}

fn wanted(topics: &HashSet<String>, ev: &LiveEvent) -> bool {
    match ev {
        LiveEvent::Status { channel_id, .. } | LiveEvent::Audio { channel_id, .. } => {
            topics.contains("channels.status") || topics.contains(&format!("channel:{channel_id}"))
        }
        LiveEvent::ChannelEvent { channel_id, .. } => {
            topics.contains("channels.events") || topics.contains(&format!("channel:{channel_id}"))
        }
        LiveEvent::ConfigChanged { .. } => topics.contains("config"),
        LiveEvent::AlarmOpened { alarm } | LiveEvent::AlarmCleared { alarm } => {
            topics.contains("alarms")
                || alarm["channel_id"]
                    .as_str()
                    .is_some_and(|c| topics.contains(&format!("channel:{c}")))
        }
    }
}

async fn session(st: AppState, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let mut events = st.manager.subscribe();
    let mut topics: HashSet<String> = HashSet::new();
    let mut ping = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(15),
        Duration::from_secs(15),
    );
    let mut last_seen = tokio::time::Instant::now();
    loop {
        tokio::select! {
            msg = rx.next() => {
                let Some(Ok(msg)) = msg else { return };
                last_seen = tokio::time::Instant::now();
                if let Message::Text(t) = msg {
                    match serde_json::from_str::<ClientMsg>(&t) {
                        Ok(ClientMsg::Subscribe { topics: t }) => topics.extend(t),
                        Ok(ClientMsg::Pong) => {}
                        Err(_) => {
                            let _ = tx.send(Message::Text(r#"{"type":"error","message":"mensagem inválida"}"#.into())).await;
                        }
                    }
                }
            }
            ev = events.recv() => {
                match ev {
                    Ok(ev) if wanted(&topics, &ev) => {
                        let Ok(text) = serde_json::to_string(&ev) else { continue };
                        if tx.send(Message::Text(text.into())).await.is_err() {
                            return;
                        }
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
            _ = ping.tick() => {
                if last_seen.elapsed() > Duration::from_secs(30) {
                    return;
                }
                if tx.send(Message::Text(r#"{"type":"ping"}"#.into())).await.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(origin: Option<&str>, host: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(header::HOST, host.parse().unwrap());
        if let Some(o) = origin {
            m.insert(header::ORIGIN, o.parse().unwrap());
        }
        m
    }

    #[test]
    fn websocket_so_aceita_a_propria_origem() {
        assert!(same_origin(&h(
            Some("https://morfeu.atalaia"),
            "morfeu.atalaia"
        )));
        assert!(same_origin(&h(
            Some("https://localhost:8443"),
            "localhost:8443"
        )));
        assert!(
            same_origin(&h(None, "morfeu.atalaia")),
            "automação sem Origin"
        );
        assert!(!same_origin(&h(
            Some("https://site-malicioso.example"),
            "morfeu.atalaia"
        )));
        assert!(!same_origin(&h(Some("null"), "morfeu.atalaia")));
    }
}
