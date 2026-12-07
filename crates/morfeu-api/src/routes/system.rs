//! Sistema: hardware e capacidade (US-1.1, US-9.3; `API_SPEC.md` §5.3).

use axum::extract::State;
use axum::Json;
use morfeu_core::capacity::{estimate, CostModel, Hardware, Load, MAX_CPU_FRACTION};
use serde_json::{json, Value};

use crate::channels;
use crate::error::ApiResult;
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// `GET /system/hardware`.
pub async fn hardware(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let ports: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT id, model, present FROM sdi_port ORDER BY id")
            .fetch_all(&st.db)
            .await?;
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let used: Vec<(String, String)> = all
        .iter()
        .flat_map(|c| {
            morfeu_core::conflicts::usages_of(&c.spec)
                .into_iter()
                .map(move |u| (u, c.spec.name.clone()))
        })
        .filter_map(|(u, name)| match u.resource {
            morfeu_core::conflicts::Resource::Sdi(p) => Some((p, name)),
            morfeu_core::conflicts::Resource::Net(_) => None,
        })
        .collect();
    let ports: Vec<Value> = ports
        .into_iter()
        .map(|(id, model, present)| {
            let channel = used.iter().find(|(p, _)| *p == id).map(|(_, n)| n.clone());
            json!({"id": id, "model": model, "present": present != 0, "used_by": channel})
        })
        .collect();
    Ok(Json(json!({
        "emulation": st.cfg.emulation,
        "cpu_cores": st.cfg.cpu_cores,
        "gpu": null,
        "sdi_ports": ports,
    })))
}

/// `GET /system/capacity`.
pub async fn capacity(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let running = st.manager.running().await;
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let hw = Hardware {
        cpu_cores: st.cfg.cpu_cores,
        gpu: None,
    };
    let m = CostModel::provisional();
    let used: Load = all
        .iter()
        .filter(|c| running.contains_key(&c.id))
        .map(|c| estimate(&c.spec, &hw, &m))
        .sum();
    let limit = hw.cpu_cores * MAX_CPU_FRACTION;
    Ok(Json(json!({
        "cpu": {"used_cores": used.cpu_cores, "limit_cores": limit, "total_cores": hw.cpu_cores},
        "nvenc_sessions": {"used": used.nvenc_sessions, "limit": null},
        "running_channels": running.len(),
        "model": "provisório (recalibrar no T1.10)",
    })))
}
