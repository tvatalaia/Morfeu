//! Processo do re-mux de BTS (ADR-009, H1): recebe o BTS por UDP (multicast ou unicast, com
//! ou sem RTP), troca a NIT do novo canal com o `morfeu_core::bts::Remux` e envia o BTS por
//! UDP (com ou sem RTP), 7 pacotes por datagrama, assim que processa: o ritmo é o da entrada.
//! Um relatório JSON por segundo sai na saída padrão.

// O carimbo do RTP dá a volta de propósito (32 bits); as contagens de bytes por segundo
// ficam muito abaixo de 2^52.
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use morfeu_core::bts::{Remux, BTS};
use morfeu_proto::io::UdpSettings;
use morfeu_proto::remux::{RemuxConfig, RemuxStats};

/// Pacotes por datagrama na saída (1428 bytes).
const PER_DATAGRAM: usize = 7;
/// Tipo do RTP para MPEG-2 TS.
const RTP_MP2T: u8 = 33;

/// Erro ao abrir os sockets.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RemuxError(pub String);

/// IPv4 da interface pelo nome (ex.: `eth1`).
fn interface_ipv4(name: &str) -> Option<Ipv4Addr> {
    nix::ifaddrs::getifaddrs().ok()?.find_map(|a| {
        (a.interface_name == name)
            .then(|| {
                a.address?
                    .as_sockaddr_in()
                    .map(nix::sys::socket::SockaddrIn::ip)
            })
            .flatten()
    })
}

fn open_input(i: &UdpSettings) -> Result<UdpSocket, RemuxError> {
    let group: Ipv4Addr = i
        .address
        .parse()
        .map_err(|_| RemuxError(format!("entrada: endereço IPv4 inválido \"{}\"", i.address)))?;
    let sock = if group.is_multicast() {
        let s = UdpSocket::bind((group, i.port))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, i.port)))
            .map_err(|e| RemuxError(format!("entrada na porta {}: {e}", i.port)))?;
        let iface = match &i.interface {
            Some(n) => interface_ipv4(n)
                .ok_or_else(|| RemuxError(format!("interface {n} sem endereço IPv4")))?,
            None => Ipv4Addr::UNSPECIFIED,
        };
        s.join_multicast_v4(&group, &iface)
            .map_err(|e| RemuxError(format!("entrar no grupo {group}: {e}")))?;
        s
    } else {
        UdpSocket::bind((group, i.port))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, i.port)))
            .map_err(|e| RemuxError(format!("entrada na porta {}: {e}", i.port)))?
    };
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|e| RemuxError(e.to_string()))?;
    Ok(sock)
}

fn open_output(o: &UdpSettings) -> Result<(UdpSocket, SocketAddr), RemuxError> {
    let dest = (o.address.as_str(), o.port)
        .to_socket_addrs()
        .map_err(|e| RemuxError(format!("saída inválida: {e}")))?
        .next()
        .ok_or_else(|| RemuxError("saída sem endereço".into()))?;
    // com interface, o socket sai pelo IP dela (origem dos datagramas)
    let local = o
        .interface
        .as_deref()
        .and_then(interface_ipv4)
        .unwrap_or(Ipv4Addr::UNSPECIFIED);
    let sock =
        UdpSocket::bind((local, 0)).map_err(|e| RemuxError(format!("socket de saída: {e}")))?;
    if dest.ip().is_multicast() {
        let _ = sock.set_multicast_ttl_v4(u32::from(o.ttl.max(1)));
    }
    Ok((sock, dest))
}

/// Tira o cabeçalho RTP (versão 2, com CSRC e extensão), se houver.
#[must_use]
pub fn strip_rtp(d: &[u8]) -> (&[u8], bool) {
    if d.len() >= 12 && d[0] >> 6 == 2 && d[0] != 0x47 {
        let mut off = 12 + 4 * usize::from(d[0] & 0x0F);
        if d[0] & 0x10 != 0 && d.len() >= off + 4 {
            off += 4 + 4 * usize::from(u16::from_be_bytes([d[off + 2], d[off + 3]]));
        }
        if off <= d.len() {
            return (&d[off..], true);
        }
    }
    (d, false)
}

/// Alinha os pacotes de 204 bytes que chegam (podem vir quebrados entre datagramas).
#[derive(Debug, Default)]
pub struct Aligner {
    buf: Vec<u8>,
    /// Já achou o alinhamento: o que vem depois começa num pacote.
    locked: bool,
    /// O último trecho parecia TS de 188 bytes.
    pub ts188: bool,
}

impl Aligner {
    /// Junta e devolve os pacotes completos e alinhados.
    pub fn push(&mut self, d: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(d);
        // procura o início em que 0x47 se repete a cada 204 bytes
        let mut start = (self.locked && self.buf.first() == Some(&0x47)).then_some(0);
        for i in 0..self.buf.len().min(BTS) {
            if start.is_some() {
                break;
            }
            if self.buf[i] == 0x47 && self.buf.len() >= i + 2 * BTS {
                if self.buf[i + BTS] == 0x47 && self.buf[i + 2 * BTS] == 0x47 {
                    start = Some(i);
                    break;
                }
            } else if self.buf[i] == 0x47 && self.buf.len() > i + BTS && self.buf[i + BTS] == 0x47 {
                start = Some(i);
                break;
            }
        }
        let Some(s) = start else {
            self.locked = false;
            self.ts188 = self.buf.len() >= 3 * 188
                && self.buf[0] == 0x47
                && self.buf[188] == 0x47
                && self.buf[376] == 0x47;
            if self.buf.len() > 4 * BTS {
                self.buf.clear();
            }
            return Vec::new();
        };
        self.ts188 = false;
        self.locked = true;
        let mut out = Vec::new();
        let mut i = s;
        while i + BTS <= self.buf.len() && self.buf[i] == 0x47 {
            out.extend_from_slice(&self.buf[i..i + BTS]);
            i += BTS;
        }
        self.buf.drain(..i);
        out
    }
}

/// Roda até `stop` ficar verdadeiro.
///
/// # Errors
/// Sockets que não abrem.
pub fn run(cfg: &RemuxConfig, stop: &Arc<AtomicBool>) -> Result<(), RemuxError> {
    if let Err((f, m)) = morfeu_core::bts::check_patch(&cfg.patch) {
        return Err(RemuxError(format!("{f}: {m}")));
    }
    let input = open_input(&cfg.input)?;
    let (out, dest) = open_output(&cfg.output)?;
    let mut remux = Remux::new(cfg.patch.clone());
    let mut align = Aligner::default();
    let mut buf = vec![0u8; 65_536];
    let (mut seq, ssrc, t0) = (0u16, rand_ssrc(), Instant::now());
    let mut last_report = Instant::now();
    let (mut in_bytes, mut out_bytes, mut got, mut rtp_in) = (0u64, 0u64, false, false);
    while !stop.load(Ordering::SeqCst) {
        match input.recv(&mut buf) {
            Ok(n) => {
                let (payload, rtp) = strip_rtp(&buf[..n]);
                rtp_in = rtp;
                got = true;
                let mut packets = align.push(payload);
                in_bytes += packets.len() as u64;
                remux.process(&mut packets);
                for chunk in packets.chunks(PER_DATAGRAM * BTS) {
                    let sent = if cfg.output_rtp {
                        let ts = (t0.elapsed().as_micros() * 9 / 100) as u32;
                        let mut d = Vec::with_capacity(12 + chunk.len());
                        d.extend_from_slice(&[0x80, RTP_MP2T]);
                        d.extend_from_slice(&seq.to_be_bytes());
                        d.extend_from_slice(&ts.to_be_bytes());
                        d.extend_from_slice(&ssrc.to_be_bytes());
                        d.extend_from_slice(chunk);
                        seq = seq.wrapping_add(1);
                        out.send_to(&d, dest)
                    } else {
                        out.send_to(chunk, dest)
                    };
                    if sent.is_ok() {
                        out_bytes += chunk.len() as u64;
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(RemuxError(format!("entrada: {e}"))),
        }
        if last_report.elapsed() >= Duration::from_secs(1) {
            let secs = last_report.elapsed().as_secs_f64();
            let c = remux.counters();
            let (nin, nout) = remux.nit();
            let s = RemuxStats {
                in_mbps: round2(in_bytes as f64 * 8.0 / secs / 1e6),
                out_mbps: round2(out_bytes as f64 * 8.0 / secs / 1e6),
                receiving: got,
                not_bts: align.ts188,
                input_rtp: rtp_in,
                packets: c.packets,
                nit_sections: c.nit_sections,
                nit_overflow: c.nit_overflow,
                nit_dropped: c.nit_dropped,
                parity: c.parity,
                nit_in: nin.cloned(),
                nit_out: nout.cloned(),
            };
            if let Ok(l) = serde_json::to_string(&s) {
                let mut o = std::io::stdout().lock();
                let _ = writeln!(o, "{l}");
                let _ = o.flush();
            }
            (in_bytes, out_bytes, got) = (0, 0, false);
            last_report = Instant::now();
        }
    }
    Ok(())
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn rand_ssrc() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    t ^ std::process::id().rotate_left(16)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn alinha_pacotes_quebrados_entre_datagramas() {
        let s = morfeu_core::bts::test_signal(1, false);
        let mut a = Aligner::default();
        let mut got = a.push(&s[100..1000]);
        got.extend(a.push(&s[1000..5000]));
        assert_eq!(got.len() % BTS, 0);
        assert_eq!(got[..], s[BTS..BTS + got.len()]);
        // TS comum (188) é avisado
        let mut b = Aligner::default();
        let ts: Vec<u8> = (0..10)
            .flat_map(|_| {
                let mut p = [0xFFu8; 188];
                p[0] = 0x47;
                p
            })
            .collect();
        assert!(b.push(&ts).is_empty());
        assert!(b.ts188);
    }

    #[test]
    fn tira_o_rtp() {
        let mut d = vec![0x80, 33, 0, 1, 0, 0, 0, 0, 1, 2, 3, 4];
        d.extend_from_slice(&[0x47; 10]);
        let (p, rtp) = strip_rtp(&d);
        assert!(rtp);
        assert_eq!(p, &[0x47; 10]);
        assert!(!strip_rtp(&[0x47; 20]).1);
    }
}
