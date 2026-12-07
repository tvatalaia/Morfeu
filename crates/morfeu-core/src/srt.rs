//! Regras de SRT sem E/S (US-3.1, US-3.2): exposição à internet, lista de origens,
//! espera entre tentativas de reconexão, perda alta e entrada instável.
//!
//! O relógio entra como argumento (milissegundos desde um ponto qualquer), para que
//! tudo seja testável sem esperar.

use std::collections::VecDeque;
use std::net::IpAddr;

use morfeu_proto::io::{SrtMode, SrtSettings};

/// Primeira espera entre tentativas de reconexão (User Flow 6).
pub const BACKOFF_FIRST_MS: u64 = 1_000;
/// Espera máxima entre tentativas.
pub const BACKOFF_MAX_MS: u64 = 30_000;
/// Limite padrão do alarme `SRT_PERDA_ALTA`: 1% (US-3.1).
pub const LOSS_THRESHOLD_PCT: f64 = 1.0;
/// Janela do alarme `SRT_PERDA_ALTA`: 10 s (US-3.1).
pub const LOSS_WINDOW_MS: u64 = 10_000;
/// Mais de 5 quedas em 1 minuto = `ENTRADA_INSTAVEL` (US-3.2).
pub const FLAP_LIMIT: usize = 5;
/// Janela do alarme `ENTRADA_INSTAVEL`.
pub const FLAP_WINDOW_MS: u64 = 60_000;

/// Espera antes da tentativa `n` (1, 2, 4… até 30 s).
#[must_use]
pub fn backoff_ms(failures: u32) -> u64 {
    let shift = failures.saturating_sub(1).min(16);
    (BACKOFF_FIRST_MS << shift).min(BACKOFF_MAX_MS)
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.is_private() || v.is_loopback() || v.is_link_local() || {
                // 100.64.0.0/10 (CGNAT, comum em links 4G de operadora)
                let o = v.octets();
                o[0] == 100 && (o[1] & 0xC0) == 64
            }
        }
        IpAddr::V6(v) => {
            v.is_loopback()
                || (v.segments()[0] & 0xfe00) == 0xfc00 // ULA
                || (v.segments()[0] & 0xffc0) == 0xfe80 // link-local
        }
    }
}

/// O IP cabe na rede (`ip` ou `ip/bits`)?
#[must_use]
pub fn ip_in(ip: IpAddr, net: &str) -> bool {
    let (base, bits) = match net.split_once('/') {
        None => (net, None),
        Some((b, n)) => (b, n.parse::<u32>().ok()),
    };
    let Ok(base) = base.parse::<IpAddr>() else {
        return false;
    };
    match (ip, base) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let bits = bits.unwrap_or(32).min(32);
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            u32::from(a) & mask == u32::from(b) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let bits = bits.unwrap_or(128).min(128);
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            u128::from(a) & mask == u128::from(b) & mask
        }
        _ => false,
    }
}

/// Origem aceita pela lista do listener (vazia = qualquer uma).
#[must_use]
pub fn source_allowed(ip: IpAddr, allowed: &[String]) -> bool {
    // IPv4 mapeado em IPv6 (::ffff:a.b.c.d) conta como IPv4
    let ip = match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    };
    allowed.is_empty() || allowed.iter().any(|n| ip_in(ip, n))
}

/// Motivo de uma conexão recusada pelo listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Origem fora da lista.
    Source,
    /// Stream ID diferente do configurado.
    StreamId,
}

/// Decide se um caller pode entrar (antes da troca de chaves; a passphrase é
/// conferida depois, pela própria biblioteca SRT).
///
/// # Errors
/// [`Refusal`] com o motivo.
pub fn admit(s: &SrtSettings, ip: Option<IpAddr>, stream_id: Option<&str>) -> Result<(), Refusal> {
    if !s.allowed_sources.is_empty() && !ip.is_some_and(|ip| source_allowed(ip, &s.allowed_sources))
    {
        return Err(Refusal::Source);
    }
    if let Some(want) = s.stream_id.as_deref().filter(|x| !x.is_empty()) {
        if stream_id != Some(want) {
            return Err(Refusal::StreamId);
        }
    }
    Ok(())
}

/// A ponta SRT fica alcançável pela internet? (regra T6.7: passphrase obrigatória)
///
/// - listener em todos os endereços ou num IP público, a menos que a lista de
///   origens só tenha redes privadas;
/// - caller ou rendezvous para um IP público ou um nome (que pode ser público).
#[must_use]
pub fn exposed(s: &SrtSettings) -> bool {
    match s.mode {
        SrtMode::Listener => {
            let bind_private = s
                .address
                .parse::<IpAddr>()
                .is_ok_and(|ip| is_private(ip) && !ip.is_unspecified());
            if bind_private {
                return false;
            }
            let only_private_sources = !s.allowed_sources.is_empty()
                && s.allowed_sources.iter().all(|n| {
                    let base = n.split_once('/').map_or(n.as_str(), |(b, _)| b);
                    base.parse::<IpAddr>().is_ok_and(is_private)
                });
            !only_private_sources
        }
        SrtMode::Caller | SrtMode::Rendezvous => {
            !s.address.trim().parse::<IpAddr>().is_ok_and(is_private)
        }
    }
}

/// Mudança de um alarme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlarmChange {
    /// Abriu, com o valor que disparou.
    Raised(f64),
    /// Fechou.
    Cleared,
}

/// `SRT_PERDA_ALTA`: perda média acima do limite durante a janela inteira.
#[derive(Debug, Clone, Default)]
pub struct LossMonitor {
    samples: VecDeque<(u64, u64, u64)>, // (instante, pacotes, perdidos)
    active: bool,
}

impl LossMonitor {
    /// Registra uma amostra (contadores **acumulados** do SRT) e diz se o alarme mudou.
    pub fn sample(&mut self, now_ms: u64, packets: u64, lost: u64) -> Option<AlarmChange> {
        // contador zerado = nova conexão: recomeça a janela
        if self
            .samples
            .back()
            .is_some_and(|&(_, p, l)| packets < p || lost < l)
        {
            self.samples.clear();
        }
        self.samples.push_back((now_ms, packets, lost));
        while self
            .samples
            .get(1)
            .is_some_and(|&(t, _, _)| now_ms.saturating_sub(t) >= LOSS_WINDOW_MS)
        {
            self.samples.pop_front();
        }
        let &(t0, p0, l0) = self.samples.front()?;
        let full = now_ms.saturating_sub(t0) >= LOSS_WINDOW_MS;
        let dp = packets.saturating_sub(p0);
        let dl = lost.saturating_sub(l0);
        #[allow(clippy::cast_precision_loss)]
        let pct = if dp + dl == 0 {
            0.0
        } else {
            dl as f64 * 100.0 / (dp + dl) as f64
        };
        match (self.active, full && pct > LOSS_THRESHOLD_PCT) {
            (false, true) => {
                self.active = true;
                Some(AlarmChange::Raised(pct))
            }
            // histerese: fecha só quando a janela inteira ficar abaixo do limite
            (true, false) if full => {
                self.active = false;
                Some(AlarmChange::Cleared)
            }
            _ => None,
        }
    }

    /// Conexão caiu: o alarme de perda deixa de fazer sentido (vira desconexão).
    pub fn reset(&mut self) -> Option<AlarmChange> {
        self.samples.clear();
        std::mem::take(&mut self.active).then_some(AlarmChange::Cleared)
    }
}

/// `ENTRADA_INSTAVEL`: mais de [`FLAP_LIMIT`] quedas em [`FLAP_WINDOW_MS`].
#[derive(Debug, Clone, Default)]
pub struct FlapDetector {
    drops: VecDeque<u64>,
    active: bool,
}

impl FlapDetector {
    /// Registra uma queda.
    pub fn dropped(&mut self, now_ms: u64) -> Option<AlarmChange> {
        self.drops.push_back(now_ms);
        self.tick(now_ms)
    }

    /// Avança o relógio (fecha o alarme depois de 1 minuto calmo).
    pub fn tick(&mut self, now_ms: u64) -> Option<AlarmChange> {
        while self
            .drops
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) >= FLAP_WINDOW_MS)
        {
            self.drops.pop_front();
        }
        let n = self.drops.len();
        match (self.active, n > FLAP_LIMIT) {
            (false, true) => {
                self.active = true;
                #[allow(clippy::cast_precision_loss)]
                Some(AlarmChange::Raised(n as f64))
            }
            (true, false) if n == 0 => {
                self.active = false;
                Some(AlarmChange::Cleared)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_proto::secret::SecretField;

    fn settings(mode: SrtMode, address: &str, allowed: &[&str]) -> SrtSettings {
        SrtSettings {
            mode,
            address: address.into(),
            port: 9001,
            latency_ms: 120,
            stream_id: None,
            passphrase: SecretField::default(),
            key_length: 32,
            allowed_sources: allowed.iter().map(|s| (*s).to_string()).collect(),
            max_overhead_pct: 25,
            allow_multiple_callers: false,
        }
    }

    #[test]
    fn espera_dobra_ate_30_s() {
        let v: Vec<u64> = (1..=8).map(backoff_ms).collect();
        assert_eq!(v, [1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
        assert_eq!(backoff_ms(0), 1000);
        assert_eq!(backoff_ms(u32::MAX), 30000);
    }

    #[test]
    fn redes_cidr() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(ip_in(ip("200.1.2.77"), "200.1.2.0/24"));
        assert!(!ip_in(ip("200.1.3.1"), "200.1.2.0/24"));
        assert!(ip_in(ip("10.9.9.9"), "10.0.0.0/8"));
        assert!(ip_in(ip("1.2.3.4"), "0.0.0.0/0"));
        assert!(ip_in(ip("200.1.2.3"), "200.1.2.3"));
        assert!(ip_in(ip("2001:db8::5"), "2001:db8::/32"));
        assert!(!ip_in(ip("10.0.0.1"), "2001:db8::/32"));
        assert!(!ip_in(ip("10.0.0.1"), "lixo/8"));
        // IPv4 mapeado em IPv6 bate com a regra IPv4
        assert!(source_allowed(
            ip("::ffff:10.1.1.1"),
            &["10.0.0.0/8".into()]
        ));
        assert!(source_allowed(ip("8.8.8.8"), &[]));
    }

    #[test]
    fn admissao_por_origem_e_stream_id() {
        let mut s = settings(SrtMode::Listener, "", &["200.1.2.0/24"]);
        s.stream_id = Some("externa1".into());
        let ok = Some("200.1.2.9".parse().unwrap());
        assert_eq!(admit(&s, ok, Some("externa1")), Ok(()));
        assert_eq!(
            admit(&s, Some("8.8.8.8".parse().unwrap()), Some("externa1")),
            Err(Refusal::Source)
        );
        assert_eq!(admit(&s, None, Some("externa1")), Err(Refusal::Source));
        assert_eq!(admit(&s, ok, Some("outra")), Err(Refusal::StreamId));
        assert_eq!(admit(&s, ok, None), Err(Refusal::StreamId));
        s.stream_id = None;
        assert_eq!(admit(&s, ok, Some("qualquer")), Ok(()));
    }

    #[test]
    fn exposicao_a_internet() {
        use SrtMode::{Caller, Listener, Rendezvous};
        // listener em todos os endereços, sem lista: exposto
        assert!(exposed(&settings(Listener, "", &[])));
        assert!(exposed(&settings(Listener, "0.0.0.0", &[])));
        assert!(exposed(&settings(Listener, "200.1.2.3", &[])));
        // listener num IP interno, ou só com origens internas: não exposto
        assert!(!exposed(&settings(Listener, "10.0.0.5", &[])));
        assert!(!exposed(&settings(
            Listener,
            "",
            &["10.0.0.0/8", "192.168.1.7"]
        )));
        // basta uma origem pública na lista para ficar exposto
        assert!(exposed(&settings(
            Listener,
            "",
            &["10.0.0.0/8", "200.1.2.0/24"]
        )));
        // caller/rendezvous
        assert!(exposed(&settings(Caller, "200.1.2.3", &[])));
        assert!(exposed(&settings(Caller, "srt.embratel.com.br", &[])));
        assert!(!exposed(&settings(Caller, "172.16.4.4", &[])));
        assert!(!exposed(&settings(Rendezvous, "100.70.1.1", &[])));
        assert!(!exposed(&settings(Caller, "::1", &[])));
    }

    #[test]
    fn perda_alta_depois_de_10_s_e_fecha_com_histerese() {
        let mut m = LossMonitor::default();
        // 1000 pacotes/s, 3% de perda: só abre quando a janela de 10 s fecha
        let mut ev = vec![];
        for s in 0..=12u64 {
            if let Some(c) = m.sample(s * 1000, s * 1000, s * 30) {
                ev.push((s, c));
            }
        }
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].0, 10);
        assert!(matches!(ev[0].1, AlarmChange::Raised(p) if (p - 2.91).abs() < 0.1));
        // perda some: fecha quando a janela inteira estiver limpa
        let mut cleared_at = None;
        for s in 13..=30u64 {
            if m.sample(s * 1000, s * 1000, 12 * 30) == Some(AlarmChange::Cleared) {
                cleared_at = Some(s);
            }
        }
        // ≤1% na janela: 1 de cada 100 pacotes perdidos nos 10 s anteriores
        assert!(cleared_at.is_some_and(|s| s <= 22), "{cleared_at:?}");
    }

    #[test]
    fn perda_baixa_nao_abre_e_queda_reinicia() {
        let mut m = LossMonitor::default();
        for s in 0..=20u64 {
            assert_eq!(m.sample(s * 1000, s * 1000, s * 5), None); // 0,5%
        }
        assert_eq!(m.reset(), None);
        let mut m = LossMonitor::default();
        for s in 0..=10u64 {
            m.sample(s * 1000, s * 100, s * 10);
        }
        assert_eq!(m.reset(), Some(AlarmChange::Cleared));
        // contador recomeçou do zero (nova conexão): não conta perda negativa
        assert_eq!(m.sample(11_000, 5, 0), None);
    }

    #[test]
    fn entrada_instavel_com_mais_de_5_quedas_por_minuto() {
        let mut f = FlapDetector::default();
        for i in 0..5u64 {
            assert_eq!(f.dropped(i * 5_000), None);
        }
        assert!(
            matches!(f.dropped(25_000), Some(AlarmChange::Raised(n)) if (n - 6.0).abs() < 1e-9)
        );
        assert_eq!(f.dropped(26_000), None);
        assert_eq!(f.tick(60_000), None); // ainda há quedas na janela
        assert_eq!(f.tick(86_000), Some(AlarmChange::Cleared));
        // 5 quedas espaçadas não abrem
        let mut f = FlapDetector::default();
        for i in 0..20u64 {
            assert_eq!(f.dropped(i * 13_000), None);
        }
    }
}
