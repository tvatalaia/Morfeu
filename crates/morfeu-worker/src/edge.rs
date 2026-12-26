//! Morfeu Edge (ADR-009, H3): na retransmissora, recebe o BTS por SRT e entrega por UDP
//! (ou RTP) à entrada BTS Ethernet do transmissor.
//!
//! O SRT entrega cada mensagem no instante em que ela saiu da emissora mais a latência
//! configurada, então o ritmo do relógio do re-mux chega intacto: o Edge só alinha os
//! pacotes de 204 bytes, refaz os datagramas no tamanho que o transmissor espera e conta o
//! que faltou (saltos do contador TSP). Um relatório JSON por segundo sai na saída padrão e,
//! se configurado, em `GET /status`.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use morfeu_core::bts::{frame_head, tsp_counter, BTS};
use morfeu_proto::remux::{EdgeConfig, EdgeStats};

use crate::bts_srt::SrtIn;
use crate::remux::{open_output, round2, Aligner, RemuxError, Sender};
use crate::shared::lock;

/// Conta os pacotes que faltaram pelo contador TSP (sobe de 1 em 1 e volta a 0 no início
/// de cada quadro).
#[derive(Debug, Default)]
pub struct GapCounter {
    prev: Option<u16>,
    /// Saltos acumulados.
    pub gaps: u64,
}

impl GapCounter {
    /// Confere um pacote de 204 bytes.
    pub fn check(&mut self, p: &[u8]) {
        let c = tsp_counter(p);
        if let Some(prev) = self.prev {
            let ok = if frame_head(p) {
                c == 0
            } else {
                c == prev.wrapping_add(1) & 0x1FFF
            };
            if !ok {
                self.gaps += 1;
            }
        }
        self.prev = Some(c);
    }
}

/// Responde `GET /status` com o último relatório.
fn serve_status(
    addr: &str,
    last: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
) -> Result<(), RemuxError> {
    let l = TcpListener::bind(addr).map_err(|e| RemuxError(format!("status em {addr}: {e}")))?;
    let _ = l.set_nonblocking(true);
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match l.accept() {
                Ok((mut s, _)) => {
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 1024];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (code, body) = if req.starts_with("GET /status") {
                        ("200 OK", lock(&last).clone())
                    } else {
                        (
                            "404 Not Found",
                            "{\"error\":\"use GET /status\"}".to_string(),
                        )
                    };
                    let _ = write!(
                        s,
                        "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    });
    Ok(())
}

/// Roda até `stop` ficar verdadeiro.
///
/// # Errors
/// Saída UDP ou porta de status que não abrem.
pub fn run(cfg: &EdgeConfig, stop: &Arc<AtomicBool>) -> Result<(), RemuxError> {
    let (sock, dest) = open_output(&cfg.output)?;
    let mut sender =
        Sender::udp(sock, dest, cfg.output_rtp, usize::from(cfg.per_datagram)).batched();
    let last: Arc<Mutex<String>> = Arc::new(Mutex::new("{}".into()));
    if let Some(addr) = cfg
        .status_listen
        .as_deref()
        .filter(|a| !a.trim().is_empty())
    {
        serve_status(addr.trim(), Arc::clone(&last), Arc::clone(stop))?;
    }
    let pass = cfg.passphrase.value().map(|p| p.expose().to_string());
    let (srt, rx) = SrtIn::spawn(&cfg.input, pass, Arc::clone(stop));
    let mut align = Aligner::default();
    let mut gaps = GapCounter::default();
    let t0 = Instant::now();
    let mut tick = Instant::now();
    let (mut in_bytes, mut got, mut packets, mut prev_gaps) = (0u64, false, 0u64, 0u64);
    while !stop.load(Ordering::SeqCst) {
        if let Ok(msg) = rx.recv_timeout(Duration::from_millis(100)) {
            got = true;
            in_bytes += msg.len() as u64;
            let p = align.push(&msg);
            for x in p.chunks_exact(BTS) {
                gaps.check(x);
            }
            packets += (p.len() / BTS) as u64;
            sender.send(&p);
        }
        sender.tick();
        if tick.elapsed() >= Duration::from_secs(1) {
            let secs = tick.elapsed().as_secs_f64();
            #[allow(clippy::cast_precision_loss)]
            let st = EdgeStats {
                name: cfg.name.clone(),
                version: morfeu_core::VERSION.to_string(),
                uptime_s: t0.elapsed().as_secs(),
                receiving: got,
                not_bts: align.ts188,
                in_mbps: round2(in_bytes as f64 * 8.0 / secs / 1e6),
                out_mbps: round2(sender.bytes as f64 * 8.0 / secs / 1e6),
                packets,
                tsp_gaps: gaps.gaps,
                tsp_gaps_last: gaps.gaps - prev_gaps,
                srt: srt.stats(),
            };
            prev_gaps = gaps.gaps;
            if let Ok(line) = serde_json::to_string(&st) {
                let mut o = std::io::stdout().lock();
                let _ = writeln!(o, "{line}");
                let _ = o.flush();
                *lock(&last) = line;
            }
            (in_bytes, got, sender.bytes) = (0, false, 0);
            tick = Instant::now();
        }
    }
    drop(srt);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_core::bts::test_signal;

    #[test]
    fn contador_tsp_acusa_so_o_que_faltou() {
        let s = test_signal(2, false);
        let pk: Vec<&[u8]> = s.chunks_exact(BTS).collect();
        let mut g = GapCounter::default();
        for p in &pk {
            g.check(p);
        }
        assert_eq!(g.gaps, 0, "sinal inteiro, inclusive a virada do quadro");
        let mut g = GapCounter::default();
        for (i, p) in pk.iter().enumerate() {
            if i != 100 && i != 4352 {
                g.check(p);
            }
        }
        assert_eq!(g.gaps, 2, "um pacote no meio e o início do quadro");
    }
}
