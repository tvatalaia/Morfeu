//! Sistema: hardware e capacidade (US-1.1, US-9.3; `API_SPEC.md` §5.3).

use axum::extract::{Query, State};
use axum::Json;
use morfeu_core::capacity::{estimate, CostModel, Hardware, Load, MAX_CPU_FRACTION};
use serde_json::{json, Value};

use crate::channels;
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

/// `GET /system/hardware`.
pub async fn hardware(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let ports: Vec<(String, String, i64, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, model, present, can_input, can_output, persistent_id FROM sdi_port ORDER BY id",
    )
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
        .map(|(id, model, present, ci, co, pid)| {
            let channel = used.iter().find(|(p, _)| *p == id).map(|(_, n)| n.clone());
            json!({"id": id, "model": model, "present": present != 0, "used_by": channel,
                   "input": ci != 0, "output": co != 0, "persistent_id": pid})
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

/// `GET /system/health`: leitura instantânea do servidor.
pub async fn health(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    Ok(Json(
        serde_json::to_value(st.health.latest()).unwrap_or_default(),
    ))
}

/// Filtros do histórico.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    metric: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
}

/// `GET /system/health/history?metric=&scope=&from=&to=`: série de 1 minuto (padrão:
/// últimas 24 h do sistema; `scope` = id de um canal para as métricas dele).
pub async fn health_history(
    State(st): State<AppState>,
    p: Principal,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    if q.metric.is_empty() || q.metric.len() > 64 {
        return Err(ApiError::bad_request("metric inválida"));
    }
    let now = st.clock.now();
    let from = q
        .from
        .unwrap_or_else(|| crate::clock::iso(now - time::Duration::hours(24)));
    let to = q.to.unwrap_or_else(|| crate::clock::iso(now));
    let scope = q.scope.unwrap_or_else(|| "system".into());
    let rows: Vec<(String, f64, f64, f64)> = sqlx::query_as(
        "SELECT minute, avg, min, max FROM metric_minute
         WHERE scope = ? AND metric = ? AND minute >= ? AND minute <= ? ORDER BY minute LIMIT 10080",
    )
    .bind(&scope)
    .bind(&q.metric)
    .bind(&from)
    .bind(&to)
    .fetch_all(&st.db)
    .await?;
    let metrics: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT metric FROM metric_minute WHERE scope = ? ORDER BY metric",
    )
    .bind(&scope)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!({
        "scope": scope,
        "metric": q.metric,
        "from": from,
        "to": to,
        "points": rows.iter().map(|(m, a, lo, hi)| json!({"minute": m, "avg": a, "min": lo, "max": hi})).collect::<Vec<_>>(),
        "available": metrics,
    })))
}

// ------------------------------------------------------------------ rede (US-1.2)

/// Interface com o papel, para a tela Sistema → Rede.
fn network_view(
    nics: &[crate::netif::Nic],
    roles: &std::collections::BTreeMap<String, String>,
) -> Value {
    let mut items: Vec<Value> = nics
        .iter()
        .map(|n| {
            let mut v = serde_json::to_value(n).unwrap_or_default();
            v["role"] = json!(roles.get(&n.name).map_or("unused", String::as_str));
            v["present"] = json!(true);
            v
        })
        .collect();
    // papel gravado de uma placa que sumiu (cabo, driver): continua na lista
    for (name, role) in roles {
        if !nics.iter().any(|n| &n.name == name) && role != "unused" {
            items.push(json!({"name": name, "role": role, "present": false, "link": false,
                              "addresses": [], "speed_mbps": null, "mac": null, "operstate": "absent"}));
        }
    }
    json!({ "items": items })
}

/// `GET /system/network`: interfaces com IP, velocidade, link e papel.
pub async fn network(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelWrite)?;
    let roles = crate::netif::roles(&st.db).await?;
    Ok(Json(network_view(&crate::netif::scan_for(&st), &roles)))
}

/// Corpo do `PATCH /system/network`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkPatch {
    interfaces: Vec<RoleChange>,
}

/// Papel novo de uma interface.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleChange {
    name: String,
    role: String,
}

/// `PATCH /system/network`: muda papéis. Sempre sobra pelo menos uma de gestão.
pub async fn set_network(
    State(st): State<AppState>,
    p: Principal,
    crate::extract::JsonBody(b): crate::extract::JsonBody<NetworkPatch>,
) -> ApiResult<Json<Value>> {
    use crate::error::FieldError;
    p.require(Permission::SystemConfigure)?;
    let nics = crate::netif::scan_for(&st);
    let mut errors = Vec::new();
    for (i, c) in b.interfaces.iter().enumerate() {
        if !crate::netif::ROLES.contains(&c.role.as_str()) {
            errors.push(FieldError {
                field: format!("interfaces[{i}].role"),
                code: "INVALID_VALUE".into(),
                message: "Use management (gestão), media (mídia) ou unused (sem uso)".into(),
                ..FieldError::default()
            });
        }
        if !nics.iter().any(|n| n.name == c.name) {
            errors.push(FieldError {
                field: format!("interfaces[{i}].name"),
                code: "NOT_FOUND".into(),
                message: format!("A interface {} não existe neste servidor", c.name),
                ..FieldError::default()
            });
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(errors));
    }

    let _g = st.write_lock.lock().await;
    let before = crate::netif::roles(&st.db).await?;
    let mut after = before.clone();
    for c in &b.interfaces {
        after.insert(c.name.clone(), c.role.clone());
    }
    let has_management = after
        .iter()
        .any(|(n, r)| r == "management" && nics.iter().any(|x| &x.name == n));
    if !has_management {
        return Err(ApiError::conflict(
            "LAST_MANAGEMENT_INTERFACE",
            "Deixe pelo menos uma interface de gestão: sem ela o painel fica inacessível",
        ));
    }
    let now = st.now_iso();
    let mut tx = st.db.begin().await?;
    for c in &b.interfaces {
        sqlx::query(
            "INSERT INTO network_interface (name, role, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(name) DO UPDATE SET role = excluded.role, updated_at = excluded.updated_at",
        )
        .bind(&c.name)
        .bind(&c.role)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    crate::audit::record(
        &mut tx,
        &now,
        &p.actor(),
        crate::audit::Entry {
            action: "system.network.update",
            object_type: Some("network"),
            object_id: None,
            before: Some(json!(before)),
            after: Some(json!(after)),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(network_view(&nics, &after)))
}

/// `GET /system/versions`: versão instalada, melhorias de cada versão e a última
/// conferência da atualização automática (com o backup feito antes de instalar).
pub async fn versions(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let file: Value = tokio::fs::read(&st.cfg.versions_file)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let installed = file["instalada"]
        .as_str()
        .map_or_else(|| morfeu_core::VERSION.to_string(), str::to_string);
    let items: Vec<Value> = file["versoes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    json!({
                        "version": e["versao"],
                        "date": e["data"],
                        "title": e["titulo"],
                        "improvements": e["melhorias"].as_array().cloned().unwrap_or_default(),
                        "installed": e["versao"].as_str() == Some(installed.as_str()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let update: Value = tokio::fs::read(st.cfg.data_dir.join("update-status.json"))
        .await
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map_or(Value::Null, |u| {
            json!({
                "checked_at": u["checked_at"],
                "result": u["result"],
                "latest": u["latest"],
                "message": u["message"],
                "backup": u.get("backup").filter(|b| b.as_str().is_some_and(|s| !s.is_empty())),
            })
        });
    Ok(Json(json!({
        "installed": installed,
        "items": items,
        "update": update,
    })))
}

/// `POST /system/hardware/detect`: procura de novo as placas DeckLink (depois de instalar
/// placa ou driver), sem reiniciar o Morfeu.
pub async fn detect(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::SystemConfigure)?;
    let probe = crate::routes::channels::detect_hardware(&st).await?;
    let hw = hardware(State(st), p).await?;
    let mut v = hw.0;
    v["probe"] = serde_json::to_value(probe).unwrap_or(Value::Null);
    Ok(Json(v))
}

/// `GET /system/captions`: legenda automática instalada, modelo e vocabulário.
pub async fn captions(State(st): State<AppState>, p: Principal) -> ApiResult<Json<Value>> {
    p.require(Permission::ChannelRead)?;
    let (model, device) = crate::caliope::model_and_device(&st.cfg);
    let vocab = crate::caliope::load(&st).await?;
    Ok(Json(json!({
        "installed": crate::caliope::installed(&st.cfg),
        "model": model,
        "device": device,
        "gpu": crate::caliope::has_nvidia(),
        "vocabulary": vocab,
    })))
}

/// `PUT /system/captions/vocabulary`: termos e correções da legenda automática. Vale na
/// hora nos canais no ar (o motor relê o arquivo).
pub async fn put_vocabulary(
    State(st): State<AppState>,
    p: Principal,
    Json(body): Json<crate::caliope::Vocabulary>,
) -> ApiResult<Json<Value>> {
    p.require(Permission::SystemConfigure)?;
    let v = crate::caliope::normalize(body);
    let now = st.now_iso();
    {
        let _g = st.write_lock.lock().await;
        let mut tx = st.db.begin().await?;
        let before = sqlx::query_as::<_, (String, String)>(
            "SELECT terms, fixes FROM caliope_vocab WHERE id = 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO caliope_vocab (id, terms, fixes, updated_at) VALUES (1, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET terms = excluded.terms, fixes = excluded.fixes,
               updated_at = excluded.updated_at",
        )
        .bind(serde_json::to_string(&v.terms).unwrap_or_default())
        .bind(serde_json::to_string(&v.fixes).unwrap_or_default())
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        crate::audit::record(
            &mut tx,
            &now,
            &p.actor(),
            crate::audit::Entry {
                action: "captions.vocabulary",
                object_type: None,
                object_id: None,
                before: before.map(|(t, f)| json!({"terms": t, "fixes": f})),
                after: Some(json!({"terms": v.terms.len(), "fixes": v.fixes.len()})),
            },
        )
        .await?;
        tx.commit().await?;
    }
    if let Err(e) = crate::caliope::write_file(&st.cfg, &v) {
        tracing::warn!(erro = %e, "vocabulário da legenda não gravado em disco");
    }
    Ok(Json(json!({ "vocabulary": v })))
}
