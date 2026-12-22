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
    /// Tabela de PIDs (filtro e remapeamento); sem ela vale o deslocamento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routes: Option<Vec<MptsRoute>>,
    /// Nome do serviço na SDT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    /// `service_type` na SDT (1 TV, 192 dados/1SEG).
    #[serde(default = "tv")]
    pub service_type: u8,
    /// Versão da PMT na saída (sem ela, a do canal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pmt_version: Option<u8>,
}

const fn tv() -> u8 {
    1
}

const fn one() -> u16 {
    1
}

/// Uma linha da tabela de PIDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MptsRoute {
    /// PID no TS do canal.
    pub in_pid: u16,
    /// PID no MPTS.
    pub out_pid: u16,
    /// Component tag na PMT (sem ela, a do canal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_tag: Option<u8>,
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
    /// `original_network_id` (SDT).
    #[serde(default = "one")]
    pub onid: u16,
    /// Versão da PAT.
    #[serde(default)]
    pub pat_version: u8,
    /// Versão da SDT.
    #[serde(default)]
    pub sdt_version: u8,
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
