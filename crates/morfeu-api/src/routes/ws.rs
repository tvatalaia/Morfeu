//! WebSocket do painel (`API_SPEC.md` §6).
//!
//! O cliente manda `{"type": "subscribe", "topics": [...]}`. Tópicos:
//! `channels.status` (todos os canais), `channels.events`, `channel:<id>` (um canal),
//! `alarms` (`alarm.opened` e `alarm.cleared`) e `config`.

use std::collections::HashSet;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::broadcast::error::RecvError;

use crate::error::ApiResult;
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
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    p.require(Permission::ChannelRead)?;
    Ok(ws.on_upgrade(move |socket| session(st, socket)))
}

fn wanted(topics: &HashSet<String>, ev: &LiveEvent) -> bool {
    match ev {
        LiveEvent::Status { channel_id, .. } => {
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
