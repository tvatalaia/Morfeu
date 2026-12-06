//! Conflitos de rede e de portas SDI entre canais (T2.7, US-2.1, US-2.3, US-3.1).
//!
//! Regras:
//! - SRT roda sobre UDP: escutas SRT e recepções UDP unicast **na mesma porta**
//!   conflitam entre si, a menos que estejam ligadas a IPs locais diferentes.
//! - Duas saídas para o **mesmo grupo multicast e porta** conflitam.
//! - Duas entradas no mesmo grupo multicast **não** conflitam (dois decoders podem
//!   receber o mesmo sinal).
//! - Uma porta SDI atende um único canal, como entrada ou como saída.
//!
//! O banco reforça as mesmas regras com índices de unicidade (`DATABASE_SCHEMA.md` §3.2);
//! aqui elas viram mensagens claras, com o campo e o canal em conflito.

use std::net::IpAddr;

use serde::Serialize;

use morfeu_proto::io::{ChannelSpec, Input, OutputKind, SrtMode, SrtSettings, UdpSettings};

/// Uso de rede que precisa ser exclusivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    /// Socket UDP escutando numa porta local (SRT listener/rendezvous, UDP unicast).
    Listen {
        /// IP local; `None` = todos.
        addr: Option<IpAddr>,
        /// Porta.
        port: u16,
    },
    /// Envio para grupo multicast.
    MulticastSend {
        /// Grupo.
        group: IpAddr,
        /// Porta.
        port: u16,
    },
}

/// Uso registrado, com o campo que o originou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// Caminho do campo (ex.: `outputs[0].srt.port`).
    pub field: String,
    /// Uso de rede ou de porta SDI.
    pub resource: Resource,
}

/// Recurso exclusivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    /// Rede.
    Net(Binding),
    /// Porta SDI (`decklink:0:2`).
    Sdi(String),
}

/// Canal já existente, com seus usos.
#[derive(Debug, Clone)]
pub struct ExistingChannel {
    /// Identificador.
    pub id: String,
    /// Nome, para a mensagem.
    pub name: String,
    /// Usos.
    pub usages: Vec<Usage>,
}

/// Conflito encontrado.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conflict {
    /// Campo do canal novo.
    pub field: String,
    /// `CONFLICT_BINDING` ou `CONFLICT_SDI_PORT` (`API_SPEC.md` §3).
    pub code: &'static str,
    /// Mensagem em português.
    pub message: String,
    /// Canal com quem conflita; `None` = conflito dentro do próprio canal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflicting_channel: Option<String>,
}

/// Endereço multicast (IPv4 `224.0.0.0/4` ou IPv6 `ff00::/8`).
#[must_use]
pub fn is_multicast(addr: &IpAddr) -> bool {
    addr.is_multicast()
}

fn listen_addr(s: &SrtSettings) -> Option<IpAddr> {
    s.address.parse().ok()
}

fn srt_usage(field: &str, s: &SrtSettings) -> Option<Usage> {
    // caller usa porta local efêmera; listener e rendezvous ocupam a porta configurada
    match s.mode {
        SrtMode::Caller => None,
        SrtMode::Listener => Some(Usage {
            field: format!("{field}.port"),
            resource: Resource::Net(Binding::Listen {
                addr: listen_addr(s),
                port: s.port,
            }),
        }),
        SrtMode::Rendezvous => Some(Usage {
            field: format!("{field}.port"),
            resource: Resource::Net(Binding::Listen {
                addr: None,
                port: s.port,
            }),
        }),
    }
}

fn udp_receive_usage(field: &str, u: &UdpSettings) -> Option<Usage> {
    let addr: IpAddr = u.address.parse().ok()?;
    if is_multicast(&addr) {
        return None; // recepção multicast é compartilhável
    }
    let local = if addr.is_unspecified() {
        None
    } else {
        Some(addr)
    };
    Some(Usage {
        field: format!("{field}.port"),
        resource: Resource::Net(Binding::Listen {
            addr: local,
            port: u.port,
        }),
    })
}

fn udp_send_usage(field: &str, u: &UdpSettings) -> Option<Usage> {
    let addr: IpAddr = u.address.parse().ok()?;
    is_multicast(&addr).then(|| Usage {
        field: format!("{field}.address"),
        resource: Resource::Net(Binding::MulticastSend {
            group: addr,
            port: u.port,
        }),
    })
}

/// Usos exclusivos de um canal.
#[must_use]
pub fn usages_of(spec: &ChannelSpec) -> Vec<Usage> {
    let mut out = Vec::new();
    match &spec.input {
        Input::Sdi { sdi_port_id } => out.push(Usage {
            field: "input.sdi_port_id".into(),
            resource: Resource::Sdi(sdi_port_id.clone()),
        }),
        Input::Srt { srt, .. } => out.extend(srt_usage("input.srt", srt)),
        Input::Udp { udp, .. } | Input::Rtp { udp, .. } => {
            out.extend(udp_receive_usage("input.udp", udp));
        }
    }
    for (i, o) in spec.outputs.iter().enumerate() {
        let base = format!("outputs[{i}]");
        match &o.kind {
            OutputKind::Srt { srt, .. } => out.extend(srt_usage(&format!("{base}.srt"), srt)),
            OutputKind::Udp { udp, .. } | OutputKind::Rtp { udp, .. } => {
                out.extend(udp_send_usage(&format!("{base}.udp"), udp));
            }
            OutputKind::Sdi { sdi } => out.push(Usage {
                field: format!("{base}.sdi.sdi_port_id"),
                resource: Resource::Sdi(sdi.sdi_port_id.clone()),
            }),
            OutputKind::Hls { .. } => {}
        }
    }
    out
}

fn overlaps(a: &Resource, b: &Resource) -> bool {
    match (a, b) {
        (Resource::Sdi(x), Resource::Sdi(y)) => x == y,
        (
            Resource::Net(Binding::Listen { addr: a1, port: p1 }),
            Resource::Net(Binding::Listen { addr: a2, port: p2 }),
        ) => p1 == p2 && (a1.is_none() || a2.is_none() || a1 == a2),
        (
            Resource::Net(Binding::MulticastSend {
                group: g1,
                port: p1,
            }),
            Resource::Net(Binding::MulticastSend {
                group: g2,
                port: p2,
            }),
        ) => g1 == g2 && p1 == p2,
        _ => false,
    }
}

/// Descrição do recurso já com o verbo concordando em gênero.
fn describe(r: &Resource) -> String {
    match r {
        Resource::Sdi(id) => format!("A porta SDI {id} já é usada"),
        Resource::Net(Binding::Listen { port, .. }) => {
            format!("A porta {port} (UDP/SRT) já é usada")
        }
        Resource::Net(Binding::MulticastSend { group, port }) => {
            format!("O destino multicast {group}:{port} já é usado")
        }
    }
}

fn code(r: &Resource) -> &'static str {
    match r {
        Resource::Sdi(_) => "CONFLICT_SDI_PORT",
        Resource::Net(_) => "CONFLICT_BINDING",
    }
}

/// Procura conflitos do canal `spec` (id `self_id`, ou `None` se novo) com os existentes.
///
/// O próprio canal é ignorado na lista de existentes, para permitir a edição.
#[must_use]
pub fn find_conflicts(
    self_id: Option<&str>,
    spec: &ChannelSpec,
    existing: &[ExistingChannel],
) -> Vec<Conflict> {
    let mine = usages_of(spec);
    let mut out = Vec::new();

    // dentro do próprio canal
    for (i, a) in mine.iter().enumerate() {
        if let Some(b) = mine[..i]
            .iter()
            .find(|b| overlaps(&a.resource, &b.resource))
        {
            out.push(Conflict {
                field: a.field.clone(),
                code: code(&a.resource),
                message: format!(
                    "{} por {} neste mesmo canal",
                    describe(&a.resource),
                    b.field
                ),
                conflicting_channel: None,
            });
        }
    }

    // com os outros canais
    for u in &mine {
        let hit = existing
            .iter()
            .filter(|c| Some(c.id.as_str()) != self_id)
            .find(|c| c.usages.iter().any(|e| overlaps(&u.resource, &e.resource)));
        if let Some(c) = hit {
            out.push(Conflict {
                field: u.field.clone(),
                code: code(&u.resource),
                message: format!("{} pelo canal \"{}\"", describe(&u.resource), c.name),
                conflicting_channel: Some(c.id.clone()),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use morfeu_proto::io::Output;

    fn base(kind: &str) -> ChannelSpec {
        let input = if kind == "encoder" {
            r#"{"kind": "sdi", "sdi_port_id": "decklink:0:0"}"#
        } else {
            r#"{"kind": "srt", "srt": {"mode": "listener", "port": 9001}}"#
        };
        serde_json::from_str(&format!(
            r#"{{"name": "c", "type": "{kind}", "input": {input},
                "config": {{"video": {{"codec": "h264", "profile": "high", "width": 1280, "height": 720,
                            "fps": "50", "bitrate_kbps": 4000, "gop_frames": 50}},
                           "ts": {{"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257,
                                  "mux_rate_kbps": 5000}}}}}}"#
        ))
        .unwrap()
    }

    fn out(json: &str) -> Output {
        serde_json::from_str(json).unwrap()
    }

    fn existing(id: &str, name: &str, spec: &ChannelSpec) -> ExistingChannel {
        ExistingChannel {
            id: id.into(),
            name: name.into(),
            usages: usages_of(spec),
        }
    }

    #[test]
    fn mesma_porta_sdi_em_dois_canais_conflita() {
        let a = base("encoder");
        let b = base("encoder");

        let c = find_conflicts(None, &b, &[existing("a", "Programa", &a)]);

        assert_eq!(c.len(), 1);
        assert_eq!(c[0].field, "input.sdi_port_id");
        assert_eq!(c[0].code, "CONFLICT_SDI_PORT");
        assert_eq!(
            c[0].message,
            "A porta SDI decklink:0:0 já é usada pelo canal \"Programa\""
        );
        assert_eq!(c[0].conflicting_channel.as_deref(), Some("a"));
    }

    #[test]
    fn porta_sdi_usada_como_saida_por_outro_canal_conflita() {
        let mut dec = base("decoder");
        dec.outputs.push(out(
            r#"{"name": "SW", "kind": "sdi", "sdi": {"sdi_port_id": "decklink:0:0", "format": "720p50"}}"#,
        ));
        let enc = base("encoder");

        let c = find_conflicts(None, &enc, &[existing("d", "Externa", &dec)]);

        assert_eq!(c.len(), 1);
        assert_eq!(c[0].code, "CONFLICT_SDI_PORT");
    }

    #[test]
    fn dois_listeners_srt_na_mesma_porta_conflitam() {
        let a = base("decoder");
        let b = base("decoder");

        let c = find_conflicts(None, &b, &[existing("a", "Externa 1", &a)]);

        assert_eq!(c[0].field, "input.srt.port");
        assert_eq!(c[0].code, "CONFLICT_BINDING");
    }

    #[test]
    fn listeners_em_ips_locais_diferentes_nao_conflitam() {
        let mut a = base("decoder");
        let mut b = base("decoder");
        if let Input::Srt { srt, .. } = &mut a.input {
            srt.address = "10.0.0.1".into();
        }
        if let Input::Srt { srt, .. } = &mut b.input {
            srt.address = "10.0.0.2".into();
        }
        assert!(find_conflicts(None, &b, &[existing("a", "x", &a)]).is_empty());

        // mas "todos os IPs" conflita com qualquer IP específico
        if let Input::Srt { srt, .. } = &mut b.input {
            srt.address = String::new();
        }
        assert_eq!(find_conflicts(None, &b, &[existing("a", "x", &a)]).len(), 1);
    }

    #[test]
    fn srt_e_udp_unicast_na_mesma_porta_conflitam() {
        let a = base("decoder"); // SRT listener :9001
        let mut b = base("decoder");
        b.input =
            serde_json::from_str(r#"{"kind": "udp", "udp": {"address": "0.0.0.0", "port": 9001}}"#)
                .unwrap();

        assert_eq!(find_conflicts(None, &b, &[existing("a", "x", &a)]).len(), 1);
    }

    #[test]
    fn caller_nao_ocupa_porta_local() {
        let a = base("decoder");
        let mut b = base("decoder");
        if let Input::Srt { srt, .. } = &mut b.input {
            srt.mode = SrtMode::Caller;
            srt.address = "200.1.2.3".into();
        }
        assert!(find_conflicts(None, &b, &[existing("a", "x", &a)]).is_empty());
    }

    #[test]
    fn dois_canais_no_mesmo_grupo_multicast_de_saida_conflitam() {
        let mut a = base("encoder");
        a.input = Input::Sdi {
            sdi_port_id: "decklink:0:1".into(),
        };
        a.outputs.push(out(
            r#"{"name": "M", "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}}"#,
        ));
        let mut b = base("encoder");
        b.outputs.push(out(
            r#"{"name": "M", "kind": "rtp", "udp": {"address": "239.1.1.1", "port": 5000}}"#,
        ));

        let c = find_conflicts(None, &b, &[existing("a", "Sebrae", &a)]);

        assert_eq!(c.len(), 1);
        assert_eq!(c[0].field, "outputs[0].udp.address");
        assert_eq!(
            c[0].message,
            "O destino multicast 239.1.1.1:5000 já é usado pelo canal \"Sebrae\""
        );
    }

    #[test]
    fn mesmo_grupo_com_porta_diferente_e_unicast_repetido_nao_conflitam() {
        let mut a = base("encoder");
        a.input = Input::Sdi {
            sdi_port_id: "decklink:0:1".into(),
        };
        a.outputs.push(out(
            r#"{"name": "M", "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}}"#,
        ));
        a.outputs.push(out(
            r#"{"name": "U", "kind": "udp", "udp": {"address": "10.0.0.9", "port": 6000}}"#,
        ));
        let mut b = base("encoder");
        b.outputs.push(out(
            r#"{"name": "M", "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5002}}"#,
        ));
        b.outputs.push(out(
            r#"{"name": "U", "kind": "udp", "udp": {"address": "10.0.0.9", "port": 6000}}"#,
        ));

        assert!(find_conflicts(None, &b, &[existing("a", "x", &a)]).is_empty());
    }

    #[test]
    fn dois_decoders_no_mesmo_multicast_de_entrada_nao_conflitam() {
        let mut a = base("decoder");
        a.input = serde_json::from_str(
            r#"{"kind": "udp", "udp": {"address": "239.9.9.9", "port": 5000}}"#,
        )
        .unwrap();
        let b = a.clone();
        assert!(find_conflicts(None, &b, &[existing("a", "x", &a)]).is_empty());
    }

    #[test]
    fn conflito_dentro_do_proprio_canal() {
        let mut a = base("decoder");
        a.outputs.push(out(
            r#"{"name": "S", "kind": "srt", "srt": {"mode": "listener", "port": 9001}}"#,
        ));

        let c = find_conflicts(None, &a, &[]);

        assert_eq!(c.len(), 1);
        assert_eq!(c[0].field, "outputs[0].srt.port");
        assert!(c[0].conflicting_channel.is_none());
    }

    #[test]
    fn editar_o_proprio_canal_nao_conflita_consigo() {
        let a = base("decoder");
        assert!(find_conflicts(Some("a"), &a, &[existing("a", "x", &a)]).is_empty());
    }

    #[test]
    fn deteccao_de_multicast_ipv4_e_ipv6() {
        for (ip, m) in [
            ("239.1.1.1", true),
            ("224.0.0.1", true),
            ("10.0.0.1", false),
            ("ff05::1", true),
            ("2001:db8::1", false),
        ] {
            assert_eq!(is_multicast(&ip.parse().unwrap()), m, "{ip}");
        }
    }
}
