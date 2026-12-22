//! Processo do MPTS (US-2.5): recebe o TS de cada canal membro em 127.0.0.1, junta com
//! o `morfeu_core::mpts::Remuxer`, completa com nulos até a taxa do MPTS e envia por UDP
//! em datagramas de 7 pacotes. Um relatório JSON por segundo sai na saída padrão.

use std::io::Write as _;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use morfeu_core::mpts::{null_packet, Member, Remuxer, Route, Tables};
use morfeu_proto::mpts::{MptsConfig, MptsMemberConfig, MptsMemberStats, MptsStats};

/// Pacotes por datagrama.
const PER_DATAGRAM: usize = 7;
/// Intervalo da PAT e das PMTs.
const PSI_EVERY: Duration = Duration::from_millis(100);

/// Erro ao abrir os sockets.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MptsError(pub String);

fn open_output(cfg: &MptsConfig) -> Result<(UdpSocket, SocketAddr), MptsError> {
    let dest = (cfg.output.address.as_str(), cfg.output.port)
        .to_socket_addrs()
        .map_err(|e| MptsError(format!("destino inválido: {e}")))?
        .next()
        .ok_or_else(|| MptsError("destino sem endereço".into()))?;
    let sock = UdpSocket::bind(if dest.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .map_err(|e| MptsError(format!("socket de saída: {e}")))?;
    if dest.ip().is_multicast() {
        let _ = sock.set_multicast_ttl_v4(u32::from(cfg.output.ttl.max(1)));
    }
    Ok((sock, dest))
}

/// Parâmetros das tabelas.
#[must_use]
pub fn tables(cfg: &MptsConfig) -> Tables {
    Tables {
        tsid: cfg.tsid,
        onid: cfg.onid,
        pat_version: cfg.pat_version,
        sdt_version: cfg.sdt_version,
    }
}

/// Membro do remultiplexador.
#[must_use]
pub fn member(m: &MptsMemberConfig) -> Member {
    Member {
        pid_offset: m.pid_offset,
        service_id: m.service_id,
        routes: m.routes.as_ref().map(|r| {
            r.iter()
                .map(|r| Route {
                    in_pid: r.in_pid,
                    out_pid: r.out_pid,
                    component_tag: r.component_tag,
                })
                .collect()
        }),
        service_name: m.service_name.clone(),
        service_type: m.service_type,
        pmt_version: m.pmt_version,
    }
}

/// Roda até `stop` ficar verdadeiro.
///
/// # Errors
/// Porta de membro ocupada ou destino inválido.
pub fn run(cfg: &MptsConfig, stop: &Arc<AtomicBool>) -> Result<(), MptsError> {
    let inputs: Vec<UdpSocket> = cfg
        .members
        .iter()
        .map(|m| {
            let s = UdpSocket::bind(("127.0.0.1", m.port))
                .map_err(|e| MptsError(format!("porta {} do membro: {e}", m.port)))?;
            s.set_nonblocking(true)
                .map_err(|e| MptsError(e.to_string()))?;
            Ok(s)
        })
        .collect::<Result<_, MptsError>>()?;
    let (out_sock, dest) = open_output(cfg)?;
    let mut remux = Remuxer::new(tables(cfg), cfg.members.iter().map(member).collect());
    let rate_bps = f64::from(cfg.mux_rate_kbps) * 1000.0;
    // no máximo 1 s de enchimento de uma vez (pacotes por segundo)
    let max_fill = u64::from(cfg.mux_rate_kbps) * 1000 / 1504;
    let start = Instant::now();
    let mut sent_packets: u64 = 0;
    let mut pending: Vec<[u8; 188]> = Vec::with_capacity(64);
    let mut last_psi: Option<Instant> = None;
    let mut buf = vec![0u8; 65_536];
    let mut in_bytes = vec![0u64; inputs.len()];
    let mut report_at = Instant::now();
    let mut out_bytes_window: u64 = 0;
    let null = null_packet();
    let mut out = std::io::stdout();

    while !stop.load(Ordering::SeqCst) {
        let mut got = false;
        for (i, s) in inputs.iter().enumerate() {
            while let Ok(n) = s.recv(&mut buf) {
                got = true;
                in_bytes[i] += n as u64;
                remux.feed(i, &buf[..n], &mut pending);
            }
        }
        if last_psi.is_none_or(|t| t.elapsed() >= PSI_EVERY) {
            last_psi = Some(Instant::now());
            let psi = remux.psi();
            // PSI vai na frente do que chegou junto
            pending.splice(0..0, psi);
        }
        // enchimento: o total enviado acompanha a taxa do MPTS
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let due = (start.elapsed().as_secs_f64() * rate_bps / (188.0 * 8.0)) as u64;
        let have = sent_packets + pending.len() as u64;
        // sem dados demais na fila, completa com nulos até o devido (no máximo 1 s)
        let fill = due.saturating_sub(have).min(max_fill);
        for _ in 0..fill {
            pending.push(null);
        }
        while pending.len() >= PER_DATAGRAM || (!pending.is_empty() && !got) {
            let n = pending.len().min(PER_DATAGRAM);
            let mut dgram = Vec::with_capacity(n * 188);
            for p in pending.drain(..n) {
                dgram.extend_from_slice(&p);
            }
            let _ = out_sock.send_to(&dgram, dest);
            sent_packets += n as u64;
            out_bytes_window += (n * 188) as u64;
        }
        if report_at.elapsed() >= Duration::from_secs(1) {
            report(
                cfg,
                report_at.elapsed(),
                out_bytes_window,
                &mut in_bytes,
                &mut out,
            );
            report_at = Instant::now();
            out_bytes_window = 0;
        }
        if !got {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    Ok(())
}

/// Uma linha JSON com as taxas do último intervalo; zera os contadores de entrada.
fn report(
    cfg: &MptsConfig,
    elapsed: Duration,
    out_bytes: u64,
    in_bytes: &mut [u64],
    out: &mut std::io::Stdout,
) {
    let secs = elapsed.as_secs_f64().max(0.001);
    #[allow(clippy::cast_precision_loss)]
    let stats = MptsStats {
        out_kbps: out_bytes as f64 * 8.0 / secs / 1000.0,
        members: cfg
            .members
            .iter()
            .zip(in_bytes.iter_mut())
            .map(|(m, b)| {
                let s = MptsMemberStats {
                    channel_id: m.channel_id.clone(),
                    in_kbps: *b as f64 * 8.0 / secs / 1000.0,
                    receiving: *b > 0,
                };
                *b = 0;
                s
            })
            .collect(),
    };
    if let Ok(line) = serde_json::to_string(&stats) {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}
