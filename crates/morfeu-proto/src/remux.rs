//! Configuração do processo de re-mux de BTS (`morfeu-worker remux <config.json>`, ADR-009).

use serde::{Deserialize, Serialize};

use crate::io::UdpSettings;

/// Versão do formato.
pub const REMUX_CONFIG_VERSION: u32 = 1;

/// O que muda na NIT para o novo canal (`None` = fica como veio).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NitPatch {
    /// Canal físico (7 a 13, 14 a 51): vira a frequência do descritor de entrega terrestre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// Código de área (12 bits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_code: Option<u16>,
    /// Canal virtual (`remote_control_key_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_control_key: Option<u8>,
    /// Nome do TS (`TS_information_descriptor`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts_name: Option<String>,
    /// Nome da rede (`network_name_descriptor`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_name: Option<String>,
}

/// O que a NIT traz sobre o canal (o "de/para" do painel).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NitInfo {
    /// `network_id`.
    pub network_id: u16,
    /// Versão.
    pub version: u8,
    /// Frequência em Hz (primeira do descritor de entrega terrestre).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<u64>,
    /// Canal físico dessa frequência.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// Código de área.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_code: Option<u16>,
    /// Canal virtual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_control_key: Option<u8>,
    /// Nome do TS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts_name: Option<String>,
    /// Nome da rede.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_name: Option<String>,
}

/// Configuração do processo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemuxConfig {
    /// Versão do formato.
    pub version: u32,
    /// Re-mux (para os relatórios).
    pub remux_id: String,
    /// De onde vem o BTS (multicast ou unicast; com ou sem RTP).
    pub input: UdpSettings,
    /// Para onde vai o BTS novo.
    pub output: UdpSettings,
    /// Saída com cabeçalho RTP (tipo 33).
    #[serde(default)]
    pub output_rtp: bool,
    /// O que muda na NIT.
    #[serde(default)]
    pub patch: NitPatch,
}

/// Relatório de 1 em 1 s (uma linha JSON na saída padrão).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RemuxStats {
    /// Taxa de entrada (Mbit/s, pacotes de 204 bytes).
    pub in_mbps: f64,
    /// Taxa de saída (Mbit/s).
    pub out_mbps: f64,
    /// Recebeu no último segundo.
    pub receiving: bool,
    /// O que chega não é BTS (pacotes de 188 bytes ou desalinhados).
    pub not_bts: bool,
    /// A entrada vem com RTP.
    pub input_rtp: bool,
    /// Pacotes processados desde o início.
    pub packets: u64,
    /// Seções da NIT reescritas que saíram.
    pub nit_sections: u64,
    /// Pacotes nulos usados para a NIT maior.
    pub nit_overflow: u64,
    /// Seções que não couberam.
    pub nit_dropped: u64,
    /// Paridade da entrada: verdadeira (RS) ou enchimento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parity: Option<bool>,
    /// NIT da entrada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nit_in: Option<NitInfo>,
    /// NIT da saída.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nit_out: Option<NitInfo>,
}
