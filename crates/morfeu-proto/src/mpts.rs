//! Configuração do processo de MPTS (`morfeu-worker mpts <config.json>`, US-2.5).

use serde::{Deserialize, Serialize};

use crate::io::UdpSettings;

/// Versão do formato.
pub const MPTS_CONFIG_VERSION: u32 = 1;

/// Um membro: porta local onde o canal entrega o seu TS, deslocamento de PID e
/// Service ID na saída.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MptsMemberConfig {
    /// Canal (para os relatórios).
    pub channel_id: String,
    /// Porta UDP em 127.0.0.1.
    pub port: u16,
    /// Deslocamento de PID.
    pub pid_offset: u16,
    /// Service ID de saída.
    pub service_id: u16,
}

/// Configuração completa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MptsConfig {
    /// Versão do formato.
    pub v: u32,
    /// Id do MPTS.
    pub mux_id: String,
    /// `transport_stream_id`.
    pub tsid: u16,
    /// Taxa total, com enchimento (kbit/s).
    pub mux_rate_kbps: u32,
    /// Membros (2 a 4).
    pub members: Vec<MptsMemberConfig>,
    /// Destino.
    pub output: UdpSettings,
}

/// Relatório de 1 em 1 s, uma linha JSON na saída padrão.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MptsStats {
    /// Taxa de saída (kbit/s).
    pub out_kbps: f64,
    /// Por membro: taxa recebida (kbit/s) e se chegou algo no último segundo.
    pub members: Vec<MptsMemberStats>,
}

/// Estatística de um membro.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MptsMemberStats {
    /// Canal.
    pub channel_id: String,
    /// Taxa recebida (kbit/s).
    pub in_kbps: f64,
    /// Recebeu no último segundo.
    pub receiving: bool,
}
