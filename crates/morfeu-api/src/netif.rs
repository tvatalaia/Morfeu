//! Interfaces de rede e seus papéis (US-1.2): gestão, mídia ou sem uso.
//!
//! Lê `/sys/class/net` (configurável, para testes) e os endereços pelo `getifaddrs`.
//! O papel fica na tabela `network_interface`; interface sem linha é "sem uso".

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use morfeu_proto::io::{ChannelSpec, Input, OutputKind};
use serde::Serialize;

use crate::error::{ApiError, FieldError};
use crate::state::AppState;

/// Papéis aceitos.
pub const ROLES: [&str; 3] = ["management", "media", "unused"];

/// Interface encontrada no servidor.
#[derive(Debug, Clone, Serialize)]
pub struct Nic {
    /// Nome no Linux (ex.: `enp65s0f0`).
    pub name: String,
    /// Endereço MAC.
    pub mac: Option<String>,
    /// Endereços IP com prefixo.
    pub addresses: Vec<String>,
    /// Velocidade do link em Mbit/s (sem link: nada).
    pub speed_mbps: Option<u32>,
    /// Cabo conectado e link estabelecido.
    pub link: bool,
    /// Estado do Linux (`up`, `down`...).
    pub operstate: String,
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

/// Interfaces do servidor, em ordem de nome. Sem `lo`; as virtuais (bridge, veth, docker)
/// só entram com `include_virtual` (emulação, onde não há placa física).
#[must_use]
pub fn scan(root: &Path, include_virtual: bool) -> Vec<Nic> {
    let Ok(dir) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let addrs = addresses();
    let mut out: Vec<Nic> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name == "lo" {
                return None;
            }
            let path = e.path();
            let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !include_virtual && real.to_string_lossy().contains("/devices/virtual/") {
                return None;
            }
            let speed_mbps = read(&path.join("speed"))
                .and_then(|s| s.parse::<i64>().ok())
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v > 0);
            Some(Nic {
                mac: read(&path.join("address")),
                addresses: addrs.get(&name).cloned().unwrap_or_default(),
                speed_mbps,
                link: read(&path.join("carrier")).as_deref() == Some("1"),
                operstate: read(&path.join("operstate")).unwrap_or_else(|| "unknown".into()),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn prefix_len(mask: &[u8]) -> u32 {
    mask.iter().map(|b| b.count_ones()).sum()
}

fn addresses() -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let Ok(list) = nix::ifaddrs::getifaddrs() else {
        return map;
    };
    for ifa in list {
        let Some(addr) = ifa.address else { continue };
        let text = if let Some(v4) = addr.as_sockaddr_in() {
            let p = ifa
                .netmask
                .and_then(|m| m.as_sockaddr_in().map(|m| prefix_len(&m.ip().octets())));
            Some(format!("{}/{}", v4.ip(), p.unwrap_or(32)))
        } else if let Some(v6) = addr.as_sockaddr_in6() {
            let p = ifa
                .netmask
                .and_then(|m| m.as_sockaddr_in6().map(|m| prefix_len(&m.ip().octets())));
            Some(format!("{}/{}", v6.ip(), p.unwrap_or(128)))
        } else {
            None
        };
        if let Some(t) = text {
            map.entry(ifa.interface_name).or_default().push(t);
        }
    }
    map
}

/// Papéis gravados.
///
/// # Errors
/// Erro do banco.
pub async fn roles(db: &sqlx::SqlitePool) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT name, role FROM network_interface")
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().collect())
}

/// Interfaces do servidor configurado.
#[must_use]
pub fn scan_for(st: &AppState) -> Vec<Nic> {
    scan(&st.cfg.sysfs_net, st.cfg.emulation)
}

/// Interfaces UDP/RTP usadas pelo canal, com o caminho do campo.
fn udp_interfaces(spec: &ChannelSpec) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match &spec.input {
        Input::Udp { udp, .. } | Input::Rtp { udp, .. } => {
            if let Some(i) = &udp.interface {
                out.push(("input.udp.interface".to_string(), i.clone()));
            }
        }
        _ => {}
    }
    for (n, o) in spec.outputs.iter().enumerate() {
        if let OutputKind::Udp { udp, .. } | OutputKind::Rtp { udp, .. } = &o.kind {
            if let Some(i) = &udp.interface {
                out.push((format!("outputs[{n}].udp.interface"), i.clone()));
            }
        }
    }
    out
}

/// Entradas e saídas UDP/RTP só em interfaces de mídia, quando os papéis já foram definidos.
///
/// # Errors
/// 422 com o campo da interface errada.
pub async fn check_spec(st: &AppState, spec: &ChannelSpec) -> Result<(), ApiError> {
    let used = udp_interfaces(spec);
    if used.is_empty() {
        return Ok(());
    }
    let roles = roles(&st.db).await?;
    if roles.is_empty() {
        return Ok(()); // servidor recém-instalado: papéis ainda não definidos
    }
    let errors: Vec<FieldError> = used
        .into_iter()
        .filter(|(_, i)| roles.get(i).map(String::as_str) != Some("media"))
        .map(|(field, i)| FieldError {
            field,
            code: "NOT_MEDIA_INTERFACE".into(),
            message: format!(
                "A interface {i} não é de mídia. Escolha uma de mídia ou mude o papel em Sistema → Rede"
            ),
            ..FieldError::default()
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::validation(errors))
    }
}

/// Uma passada do monitor: interface de mídia sem link (ou que sumiu) abre `REDE_SEM_LINK`.
pub async fn check_links(st: &AppState) {
    let Ok(roles) = roles(&st.db).await else {
        return;
    };
    let nics = scan_for(st);
    for (name, role) in &roles {
        let nic = nics.iter().find(|n| &n.name == name);
        let down = role == "media" && !nic.is_some_and(|n| n.link);
        let message = if nic.is_some() {
            format!("Interface de mídia {name} sem link")
        } else {
            format!("Interface de mídia {name} não encontrada")
        };
        st.alarms
            .signal_system("REDE_SEM_LINK", Some(name), down, &message);
    }
}

/// Monitor de link, a cada segundo.
pub fn spawn_monitor(st: AppState) {
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(Duration::from_secs(1));
        loop {
            iv.tick().await;
            check_links(&st).await;
        }
    });
}
