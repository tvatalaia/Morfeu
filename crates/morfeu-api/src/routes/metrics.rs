//! `GET /metrics` no formato do Prometheus (US-9.3, T12.8). Acesso com token de perfil
//! `viewer` (ou maior) ou a partir de um IP liberado em `MORFEU_METRICS_ALLOW`.

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use morfeu_core::prometheus::Exposition;
use morfeu_proto::state::ChannelState;

use crate::channels;
use crate::error::{ApiError, ApiResult};
use crate::principal::Principal;
use crate::rbac::Permission;
use crate::state::AppState;

fn state_name(s: ChannelState) -> &'static str {
    match s {
        ChannelState::Stopped => "stopped",
        ChannelState::Starting => "starting",
        ChannelState::OnAir => "on_air",
        ChannelState::NoInput => "no_input",
        ChannelState::Degraded => "degraded",
        ChannelState::Restarting => "restarting",
        ChannelState::Stopping => "stopping",
        ChannelState::Failed => "failed",
    }
}

const STATES: [ChannelState; 8] = [
    ChannelState::Stopped,
    ChannelState::Starting,
    ChannelState::OnAir,
    ChannelState::NoInput,
    ChannelState::Degraded,
    ChannelState::Restarting,
    ChannelState::Stopping,
    ChannelState::Failed,
];

fn b(v: bool) -> f64 {
    if v {
        1.0
    } else {
        0.0
    }
}

/// `GET /metrics`.
pub async fn metrics(
    State(st): State<AppState>,
    headers: HeaderMap,
    principal: Result<Principal, ApiError>,
) -> ApiResult<Response> {
    // o nginx informa o IP do cliente em X-Real-IP (o mesmo usado na auditoria)
    let ip_ok = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|ip| ip.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| st.cfg.metrics_allow_ips.contains(&ip));
    if !ip_ok {
        principal?.require(Permission::ChannelRead)?;
    }
    let mut e = Exposition::default();
    e.gauge(
        "morfeu_build_info",
        "Versão do Morfeu",
        &[("version", morfeu_core::VERSION)],
        1.0,
    );
    system(&mut e, &st.health.latest());
    let mut conn = st.db.acquire().await?;
    let all = channels::load_all(&mut conn).await?;
    let running = st.manager.running().await;
    for c in &all {
        channel(&mut e, c, running.get(&c.id));
    }
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT severity, COUNT(*) FROM alarm_event WHERE cleared_at IS NULL GROUP BY severity",
    )
    .fetch_all(&mut *conn)
    .await?;
    for sev in ["critical", "major", "minor", "warning", "info"] {
        let n = counts.iter().find(|(s, _)| s == sev).map_or(0, |(_, n)| *n);
        #[allow(clippy::cast_precision_loss)]
        e.gauge(
            "morfeu_alarms_active",
            "Alarmes abertos por severidade",
            &[("severity", sev)],
            n as f64,
        );
    }
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notification_outbox WHERE sent_at IS NULL AND gave_up_at IS NULL",
    )
    .fetch_one(&mut *conn)
    .await?;
    #[allow(clippy::cast_precision_loss)]
    e.gauge(
        "morfeu_notifications_pending",
        "Notificações na fila",
        &[],
        pending as f64,
    );

    Ok((
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        e.render(),
    )
        .into_response())
}

fn system(e: &mut Exposition, h: &crate::health::Snapshot) {
    let opt = |e: &mut Exposition, n: &str, help: &str, v: Option<f64>| {
        if let Some(v) = v {
            e.gauge(n, help, &[], v);
        }
    };
    opt(e, "morfeu_system_cpu_percent", "Uso de CPU (%)", h.cpu_pct);
    opt(
        e,
        "morfeu_system_load1",
        "Carga média de 1 minuto",
        h.load_1m,
    );
    opt(
        e,
        "morfeu_system_memory_percent",
        "Uso de memória (%)",
        h.mem_pct,
    );
    opt(
        e,
        "morfeu_system_disk_percent",
        "Uso do disco de dados (%)",
        h.disk_pct,
    );
    opt(
        e,
        "morfeu_system_temperature_celsius",
        "Maior temperatura (°C)",
        h.temp_c,
    );
    for g in &h.gpus {
        let idx = g.index.to_string();
        let l = [("gpu", idx.as_str()), ("model", g.name.as_str())];
        e.gauge(
            "morfeu_gpu_utilization_percent",
            "Uso da GPU (%)",
            &l,
            g.util_pct,
        );
        e.gauge(
            "morfeu_gpu_encoder_percent",
            "Uso do NVENC (%)",
            &l,
            g.encoder_pct,
        );
        e.gauge(
            "morfeu_gpu_memory_used_mib",
            "Memória da GPU usada (MiB)",
            &l,
            g.mem_used_mib,
        );
        if let Some(t) = g.temp_c {
            e.gauge(
                "morfeu_gpu_temperature_celsius",
                "Temperatura da GPU (°C)",
                &l,
                t,
            );
        }
    }
    for (iface, r) in &h.net {
        let l = [("interface", iface.as_str())];
        e.gauge(
            "morfeu_network_receive_mbps",
            "Recebido (Mbit/s)",
            &l,
            r.rx_mbps,
        );
        e.gauge(
            "morfeu_network_transmit_mbps",
            "Enviado (Mbit/s)",
            &l,
            r.tx_mbps,
        );
    }
}

fn channel(e: &mut Exposition, c: &channels::ChannelRecord, live: Option<&crate::manager::Live>) {
    let state = live.map_or(ChannelState::Stopped, |l| l.state);
    let kind = serde_json::to_value(c.spec.channel_type)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let base = [
        ("channel_id", c.id.as_str()),
        ("channel", c.spec.name.as_str()),
    ];
    e.gauge(
        "morfeu_channel_info",
        "Canal configurado",
        &[base[0], base[1], ("type", kind.as_str())],
        1.0,
    );
    for s in STATES {
        e.gauge(
            "morfeu_channel_state",
            "Estado do canal (1 no estado atual)",
            &[base[0], base[1], ("state", state_name(s))],
            b(s == state),
        );
    }
    let Some(l) = live else { return };
    e.counter(
        "morfeu_channel_restarts_total",
        "Reinícios automáticos desde o último início",
        &base,
        f64::from(l.restarts),
    );
    let Some(m) = &l.metrics else { return };
    e.gauge(
        "morfeu_channel_input_present",
        "Entrada com sinal",
        &base,
        b(m.input_present),
    );
    if let Some(v) = m.input_bitrate_kbps {
        e.gauge(
            "morfeu_channel_input_bitrate_kbps",
            "Taxa de entrada (kbit/s)",
            &base,
            v,
        );
    }
    e.gauge("morfeu_channel_fps", "Quadros por segundo", &base, m.fps);
    e.gauge(
        "morfeu_channel_captions_present",
        "Closed caption presente",
        &base,
        b(m.captions_present),
    );
    #[allow(clippy::cast_precision_loss)]
    {
        e.counter(
            "morfeu_channel_cc_errors_total",
            "Erros de continuidade no TS recebido",
            &base,
            m.cc_errors as f64,
        );
        e.counter(
            "morfeu_channel_dropped_frames_total",
            "Quadros descartados",
            &base,
            m.dropped_frames as f64,
        );
    }
    if let Some(s) = &m.input_srt {
        e.gauge(
            "morfeu_channel_input_srt_rtt_ms",
            "RTT da entrada SRT (ms)",
            &base,
            s.rtt_ms,
        );
        e.gauge(
            "morfeu_channel_input_srt_loss_percent",
            "Perda da entrada SRT (%)",
            &base,
            s.loss_pct,
        );
    }
    audio_and_outputs(e, &base, m);
}

fn audio_and_outputs(e: &mut Exposition, base: &[(&str, &str); 2], m: &morfeu_proto::ipc::Metrics) {
    for (i, peak) in m.audio_peak_dbfs.iter().enumerate() {
        let track = (i + 1).to_string();
        e.gauge(
            "morfeu_channel_audio_peak_dbfs",
            "Pico de áudio por faixa (dBFS)",
            &[base[0], base[1], ("track", track.as_str())],
            *peak,
        );
    }
    for (oid, o) in &m.outputs {
        let ol = [base[0], base[1], ("output_id", oid.as_str())];
        e.gauge(
            "morfeu_output_bitrate_kbps",
            "Taxa da saída (kbit/s)",
            &ol,
            o.bitrate_kbps,
        );
        if let Some(s) = &o.srt {
            e.gauge(
                "morfeu_output_srt_rtt_ms",
                "RTT da saída SRT (ms)",
                &ol,
                s.rtt_ms,
            );
            e.gauge(
                "morfeu_output_srt_loss_percent",
                "Perda da saída SRT (%)",
                &ol,
                s.loss_pct,
            );
        }
    }
}
