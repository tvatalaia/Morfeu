//! Configuração do processo de re-mux de BTS (`morfeu-worker remux <config.json>`, ADR-009).

use serde::{Deserialize, Serialize};

use crate::io::{SrtSettings, UdpSettings};
use crate::secret::SecretField;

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

/// Modulação de uma camada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modulation {
    /// DQPSK.
    #[serde(rename = "DQPSK")]
    Dqpsk,
    /// QPSK.
    #[serde(rename = "QPSK")]
    Qpsk,
    /// 16QAM.
    #[serde(rename = "16QAM")]
    Qam16,
    /// 64QAM.
    #[serde(rename = "64QAM")]
    Qam64,
}

/// Taxa do código convolucional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeRate {
    /// 1/2.
    #[serde(rename = "1/2")]
    R1_2,
    /// 2/3.
    #[serde(rename = "2/3")]
    R2_3,
    /// 3/4.
    #[serde(rename = "3/4")]
    R3_4,
    /// 5/6.
    #[serde(rename = "5/6")]
    R5_6,
    /// 7/8.
    #[serde(rename = "7/8")]
    R7_8,
}

/// Intervalo de guarda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Guard {
    /// 1/4.
    #[serde(rename = "1/4")]
    G1_4,
    /// 1/8.
    #[serde(rename = "1/8")]
    G1_8,
    /// 1/16.
    #[serde(rename = "1/16")]
    G1_16,
    /// 1/32.
    #[serde(rename = "1/32")]
    G1_32,
}

/// Uma camada da transmissão nova.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerConfig {
    /// Segmentos (1 a 13).
    pub segments: u8,
    /// Modulação.
    pub modulation: Modulation,
    /// Código.
    pub code_rate: CodeRate,
    /// Entrelaçamento temporal (modo 1: 0, 4, 8, 16; modo 2: 0, 2, 4, 8; modo 3: 0, 1, 2, 4).
    pub interleaving: u8,
    /// Camada da entrada cujo conteúdo esta camada leva ("A", "B" ou "C"; vazio = só nulos).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Configuração da transmissão nova (H2): o BTS é remontado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// Modo (1, 2 ou 3).
    pub mode: u8,
    /// Intervalo de guarda.
    pub guard: Guard,
    /// Recepção parcial (1SEG na camada A, com 1 segmento).
    pub partial: bool,
    /// Camadas A, B e C, nessa ordem (1 a 3).
    pub layers: Vec<LayerConfig>,
}

/// TMCC lido do IIP da entrada.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmccInfo {
    /// Modo.
    pub mode: u8,
    /// Intervalo de guarda.
    pub guard: Guard,
    /// Recepção parcial.
    pub partial: bool,
    /// Camadas em uso.
    pub layers: Vec<LayerConfig>,
}

/// Uso de uma camada (Mbit/s de conteúdo, sem nulos).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LayerUse {
    /// "A", "B" ou "C".
    pub layer: String,
    /// Conteúdo que chega na entrada.
    pub in_mbps: f64,
    /// Capacidade na saída (H2), se houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity_mbps: Option<f64>,
    /// Conteúdo que sai (H2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_mbps: Option<f64>,
    /// Pacotes descartados porque não couberam (H2).
    #[serde(default)]
    pub dropped: u64,
}

/// Configuração do processo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Transmissão nova (H2): sem ela, o BTS só troca a NIT (H1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
    /// Saída por SRT até a retransmissora (H3); sem ela, a saída é UDP em `output`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_srt: Option<SrtSettings>,
    /// Senha AES do SRT, em claro só no arquivo do processo (`/run`, 0600).
    #[serde(default, with = "crate::secret::reveal")]
    pub srt_passphrase: SecretField,
}

/// Uma ponta SRT do re-mux ou do Edge (H3). Contadores acumulados desde que o processo
/// subiu; `loss_pct` é do último segundo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SrtLinkStats {
    /// Há conexão SRT.
    pub connected: bool,
    /// Tempo de ida e volta (ms).
    pub rtt_ms: f64,
    /// Taxa do SRT (Mbit/s).
    pub rate_mbps: f64,
    /// Pacotes SRT (enviados ou recebidos).
    pub packets: u64,
    /// Perdidos no enlace (pedidos de novo).
    pub lost: u64,
    /// Reenviados (emissora) ou recebidos de novo (retransmissora): o que foi recuperado.
    pub retransmitted: u64,
    /// Chegaram tarde demais e foram descartados: o que **não** foi recuperado.
    pub dropped: u64,
    /// Perda no último segundo (%).
    pub loss_pct: f64,
    /// Quedas de conexão desde que o processo subiu.
    #[serde(default)]
    pub reconnects: u64,
}

/// Versão do formato do Morfeu Edge.
pub const EDGE_CONFIG_VERSION: u32 = 1;

/// Configuração do Morfeu Edge (`morfeu-worker edge <config.json>`): recebe o BTS por SRT e
/// entrega por UDP ao transmissor da retransmissora (H3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeConfig {
    /// Versão do formato.
    pub version: u32,
    /// Nome (relatórios).
    #[serde(default)]
    pub name: String,
    /// Entrada SRT (normalmente listener; a emissora chama).
    pub input: SrtSettings,
    /// Senha AES do SRT, em claro.
    #[serde(default, with = "crate::secret::reveal")]
    pub passphrase: SecretField,
    /// Entrada BTS Ethernet do transmissor.
    pub output: UdpSettings,
    /// Saída com cabeçalho RTP (tipo 33).
    #[serde(default)]
    pub output_rtp: bool,
    /// Pacotes de 204 bytes por datagrama (1 a 7).
    #[serde(default = "default_per_datagram")]
    pub per_datagram: u8,
    /// Onde responder `GET /status` (ex.: `0.0.0.0:8090`); vazio = sem status por HTTP.
    #[serde(default)]
    pub status_listen: Option<String>,
}

const fn default_per_datagram() -> u8 {
    7
}

/// Relatório do Morfeu Edge (uma linha JSON por segundo e `GET /status`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EdgeStats {
    /// Nome.
    #[serde(default)]
    pub name: String,
    /// Versão do programa.
    #[serde(default)]
    pub version: String,
    /// Segundos no ar.
    pub uptime_s: u64,
    /// Chegou BTS no último segundo.
    pub receiving: bool,
    /// Chega TS de 188 bytes, não BTS.
    pub not_bts: bool,
    /// Taxa que chega pelo SRT (Mbit/s).
    pub in_mbps: f64,
    /// Taxa entregue ao transmissor (Mbit/s).
    pub out_mbps: f64,
    /// Pacotes de 204 bytes entregues.
    pub packets: u64,
    /// Saltos do contador TSP (pacotes que faltaram de verdade na saída), acumulado.
    pub tsp_gaps: u64,
    /// Saltos no último segundo.
    pub tsp_gaps_last: u64,
    /// O SRT da entrada.
    pub srt: SrtLinkStats,
}

/// Relatório de 1 em 1 s (uma linha JSON na saída padrão). Os indicadores são independentes
/// (o JSON é o contrato com a API e a tela), por isso ficam como campos à parte.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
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
    /// TMCC que chega (IIP da entrada).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmcc_in: Option<TmccInfo>,
    /// Conteúdo (sem nulos) que chega em cada camada da entrada, em Mbit/s.
    #[serde(default)]
    pub input_layers: Vec<LayerUse>,
    /// Uso de cada camada.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LayerUse>,
    /// A saída é remontada com relógio próprio (H2).
    #[serde(default)]
    pub rebuilt: bool,
    /// A saída SRT (H3), visto da emissora.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srt: Option<SrtLinkStats>,
}
