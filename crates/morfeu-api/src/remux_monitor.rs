//! Vigia dos re-mux no ar (ADR-009, H3): consulta o Morfeu Edge de cada retransmissora
//! (`GET /status`) e abre ou fecha os alarmes `REMUX_*` a cada 2 s.

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use morfeu_proto::remux::{EdgeStats, RemuxStats};
use serde::Serialize;

use crate::state::AppState;

/// Intervalo da vigia.
pub const EVERY: Duration = Duration::from_secs(2);

/// O que a emissora sabe do Edge de uma retransmissora.
#[derive(Debug, Clone, Default, Serialize)]
pub struct EdgeView {
    /// Respondeu na última consulta.
    pub reachable: bool,
    /// Quando foi a última consulta.
    pub checked_at: Option<String>,
    /// Por que não respondeu.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// O último relatório do Edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<EdgeStats>,
}

#[derive(Debug, Default)]
struct Track {
    view: EdgeView,
    dropped: Option<u64>,
}

/// Estado da vigia por re-mux.
#[derive(Debug, Default)]
pub struct Edges(StdMutex<HashMap<String, Track>>);

impl Edges {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Track>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// O Edge do re-mux, se houver endereço de status.
    #[must_use]
    pub fn view(&self, id: &str) -> Option<EdgeView> {
        self.lock()
            .get(id)
            .map(|t| t.view.clone())
            .filter(|v| v.checked_at.is_some())
    }
}

const CODES: [&str; 4] = [
    "REMUX_SEM_ENTRADA",
    "REMUX_SRT_DESCONECTADO",
    "REMUX_PERDA_NAO_RECUPERADA",
    "REMUX_RETRANSMISSORA_SEM_RESPOSTA",
];

/// Re-mux parado ou removido: as condições dele voltam ao normal.
pub fn clear(st: &AppState, id: &str) {
    for c in CODES {
        st.alarms.signal_system(c, Some(id), false, "");
    }
    st.edges.lock().remove(id);
}

/// Consulta o Edge.
async fn fetch(client: &reqwest::Client, url: &str) -> Result<EdgeStats, String> {
    let r = client.get(url).send().await.map_err(|e| {
        if e.is_timeout() {
            "sem resposta".into()
        } else {
            e.to_string()
        }
    })?;
    if !r.status().is_success() {
        return Err(format!("respondeu {}", r.status()));
    }
    let body = r.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice::<EdgeStats>(&body)
        .map_err(|_| "a resposta não é o status do Morfeu Edge".into())
}

/// Condições de um re-mux no ar, pelo relatório do processo e pelo Edge.
#[derive(Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // um alarme por condição, independentes
pub struct Conditions {
    /// Sem o BTS do mux.
    pub no_input: bool,
    /// SRT sem conexão.
    pub srt_down: bool,
    /// Perda que não foi recuperada.
    pub unrecovered: bool,
    /// Edge sem resposta ou sem receber.
    pub edge_down: bool,
}

/// Avalia (`prev_dropped`: descartados no SRT na passada anterior).
#[must_use]
pub fn conditions(
    stats: Option<&RemuxStats>,
    prev_dropped: Option<u64>,
    edge: Option<&EdgeView>,
) -> Conditions {
    let srt = stats.and_then(|s| s.srt.as_ref());
    let dropped_now = srt.map(|s| s.dropped);
    Conditions {
        no_input: stats.is_some_and(|s| !s.receiving),
        srt_down: srt.is_some_and(|s| !s.connected),
        unrecovered: matches!((prev_dropped, dropped_now), (Some(a), Some(b)) if b > a)
            || edge
                .and_then(|e| e.stats.as_ref())
                .is_some_and(|e| e.tsp_gaps_last > 0),
        edge_down: edge
            .is_some_and(|e| !e.reachable || e.stats.as_ref().is_some_and(|s| !s.receiving)),
    }
}

/// Uma passada da vigia.
pub async fn check(st: &AppState, client: &reqwest::Client) {
    let rows: Vec<(String, String, String, Option<String>)> = match sqlx::query_as(
        "SELECT id, name, desired_state, edge_status_url FROM remux WHERE deleted_at IS NULL",
    )
    .fetch_all(&st.db)
    .await
    {
        Ok(r) => r,
        Err(_) => return,
    };
    for (id, name, desired, url) in rows {
        if desired != "running" {
            clear(st, &id);
            continue;
        }
        let edge = match url.as_deref().filter(|u| !u.is_empty()) {
            Some(u) => {
                let r = fetch(client, u).await;
                Some(EdgeView {
                    reachable: r.is_ok(),
                    checked_at: Some(st.now_iso()),
                    error: r.as_ref().err().cloned(),
                    stats: r.ok(),
                })
            }
            None => None,
        };
        let proc_status = st.remuxes.status(&id);
        let stats = proc_status
            .stats
            .as_ref()
            .filter(|_| proc_status.state == "running");
        let prev = st.edges.lock().get(&id).and_then(|t| t.dropped);
        let c = conditions(stats, prev, edge.as_ref());
        {
            let mut m = st.edges.lock();
            let t = m.entry(id.clone()).or_default();
            t.dropped = stats.and_then(|s| s.srt.as_ref()).map(|s| s.dropped);
            t.view = edge.clone().unwrap_or_default();
        }
        let a = &st.alarms;
        a.signal_system(
            "REMUX_SEM_ENTRADA",
            Some(&id),
            c.no_input,
            &format!("{name}: sem o BTS do mux da emissora"),
        );
        a.signal_system(
            "REMUX_SRT_DESCONECTADO",
            Some(&id),
            c.srt_down,
            &format!("{name}: sem conexão SRT com a retransmissora"),
        );
        a.signal_system(
            "REMUX_PERDA_NAO_RECUPERADA",
            Some(&id),
            c.unrecovered,
            &format!("{name}: pacotes perdidos no enlace que o SRT não recuperou a tempo"),
        );
        let why = edge
            .as_ref()
            .and_then(|e| e.error.clone())
            .unwrap_or_else(|| "não está recebendo o sinal".into());
        a.signal_system(
            "REMUX_RETRANSMISSORA_SEM_RESPOSTA",
            Some(&id),
            c.edge_down,
            &format!("{name}: Morfeu Edge da retransmissora {why}"),
        );
    }
}

/// Vigia a cada 2 s.
pub fn spawn(st: AppState) {
    tokio::spawn(async move {
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .build()
        else {
            return;
        };
        loop {
            check(&st, &client).await;
            tokio::time::sleep(EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_proto::remux::SrtLinkStats;

    fn stats(receiving: bool, srt: Option<(bool, u64)>) -> RemuxStats {
        RemuxStats {
            receiving,
            srt: srt.map(|(connected, dropped)| SrtLinkStats {
                connected,
                dropped,
                ..SrtLinkStats::default()
            }),
            ..RemuxStats::default()
        }
    }

    #[test]
    fn condicoes_do_re_mux_no_ar() {
        assert_eq!(conditions(None, None, None), Conditions::default());
        let c = conditions(Some(&stats(false, Some((false, 0)))), None, None);
        assert!(c.no_input && c.srt_down && !c.unrecovered && !c.edge_down);
        // descartados no SRT subiram desde a passada anterior
        assert!(conditions(Some(&stats(true, Some((true, 5)))), Some(3), None).unrecovered);
        assert!(!conditions(Some(&stats(true, Some((true, 5)))), Some(5), None).unrecovered);
        let off = EdgeView {
            reachable: false,
            checked_at: Some("x".into()),
            error: Some("sem resposta".into()),
            stats: None,
        };
        assert!(conditions(Some(&stats(true, None)), None, Some(&off)).edge_down);
        let gaps = EdgeView {
            reachable: true,
            checked_at: Some("x".into()),
            error: None,
            stats: Some(EdgeStats {
                receiving: true,
                tsp_gaps_last: 2,
                ..EdgeStats::default()
            }),
        };
        let c = conditions(Some(&stats(true, None)), None, Some(&gaps));
        assert!(c.unrecovered && !c.edge_down);
    }
}
