//! Entradas e saídas de um canal (`channel_input`, `channel_output`).

use serde::{Deserialize, Serialize};

use crate::config::{ChannelConfig, ChannelType};
use crate::secret::SecretField;

/// Máximo de saídas por canal (US-2.3).
pub const MAX_OUTPUTS_PER_CHANNEL: usize = 6;

/// Especificação de um canal como chega na API (sem campos de servidor).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSpec {
    /// Nome único.
    pub name: String,
    /// Tipo.
    #[serde(rename = "type")]
    pub channel_type: ChannelType,
    /// Canal protegido (US-10.2).
    #[serde(default)]
    pub protected: bool,
    /// Volta ao ar sozinho após reinício do servidor (US-10.3).
    #[serde(default = "yes")]
    pub autostart: bool,
    /// Entrada.
    pub input: Input,
    /// Codificação.
    pub config: ChannelConfig,
    /// Saídas.
    #[serde(default)]
    pub outputs: Vec<Output>,
}

const fn yes() -> bool {
    true
}

/// Modo SRT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SrtMode {
    /// Escuta conexões.
    Listener,
    /// Conecta num listener.
    Caller,
    /// Os dois lados chamam.
    Rendezvous,
}

/// Parâmetros SRT comuns a entradas e saídas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SrtSettings {
    /// Modo.
    pub mode: SrtMode,
    /// Endereço remoto (caller/rendezvous) ou local de escuta (listener; vazio = todos).
    #[serde(default)]
    pub address: String,
    /// Porta.
    pub port: u16,
    /// Latência SRT em ms.
    #[serde(default = "default_srt_latency")]
    pub latency_ms: u32,
    /// Stream ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
    /// Passphrase (AES).
    #[serde(default)]
    pub passphrase: SecretField,
    /// Tamanho da chave AES em bytes (16, 24 ou 32).
    #[serde(default = "default_key_len")]
    pub key_length: u8,
    /// IPs ou redes CIDR aceitos (listener). Vazio = qualquer origem.
    #[serde(default)]
    pub allowed_sources: Vec<String>,
    /// Overhead máximo de banda para retransmissão, em %.
    #[serde(default = "default_overhead")]
    pub max_overhead_pct: u8,
    /// Listener aceita mais de um caller ao mesmo tempo.
    #[serde(default)]
    pub allow_multiple_callers: bool,
}

const fn default_srt_latency() -> u32 {
    120
}
const fn default_key_len() -> u8 {
    32
}
const fn default_overhead() -> u8 {
    25
}

/// Destino ou origem UDP/RTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UdpSettings {
    /// Endereço (unicast ou multicast).
    pub address: String,
    /// Porta.
    pub port: u16,
    /// Interface de rede (deve ter o papel "mídia").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// TTL (saídas multicast).
    #[serde(default = "default_ttl")]
    pub ttl: u8,
}

const fn default_ttl() -> u8 {
    16
}

/// Modo BISS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BissMode {
    /// BISS-1: palavra de sessão de 12 dígitos hexadecimais.
    #[serde(rename = "1")]
    Biss1,
    /// BISS-E: palavra cifrada de 16 dígitos hexadecimais + ID.
    #[serde(rename = "E")]
    BissE,
}

/// Criptografia BISS (EBU Tech 3292).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BissSettings {
    /// Modo.
    pub mode: BissMode,
    /// Palavra de sessão (BISS-1) ou palavra cifrada (BISS-E).
    pub key: SecretField,
    /// ID do usuário (BISS-E).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<SecretField>,
    /// PIDs cifrados; vazio = todos os elementares (EBU R 139).
    #[serde(default)]
    pub pids: Vec<u16>,
}

/// Entrada do canal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    /// Porta SDI da DeckLink.
    Sdi {
        /// Identificador da porta (ex.: `decklink:0:2`).
        sdi_port_id: String,
    },
    /// SRT.
    Srt {
        /// Parâmetros SRT.
        srt: SrtSettings,
        /// Serviço a decodificar num MPTS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_id: Option<u16>,
        /// Decifração BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
    /// TS sobre UDP.
    Udp {
        /// Origem.
        udp: UdpSettings,
        /// Serviço a decodificar num MPTS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_id: Option<u16>,
        /// Decifração BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
    /// TS sobre RTP.
    Rtp {
        /// Origem.
        udp: UdpSettings,
        /// Serviço a decodificar num MPTS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_id: Option<u16>,
        /// Decifração BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
}

impl Input {
    /// Entrada por rede (não SDI).
    #[must_use]
    pub fn is_ip(&self) -> bool {
        !matches!(self, Self::Sdi { .. })
    }
}

/// Perfil de uma escada ABR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rendition {
    /// Largura.
    pub width: u32,
    /// Altura.
    pub height: u32,
    /// Bitrate em kbit/s.
    pub bitrate_kbps: u32,
}

/// Parâmetros HLS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HlsSettings {
    /// Duração do segmento em segundos.
    #[serde(default = "default_segment")]
    pub segment_s: u32,
    /// Segmentos na playlist.
    #[serde(default = "default_playlist")]
    pub playlist_size: u32,
    /// Faixa de legenda WebVTT.
    #[serde(default)]
    pub webvtt: bool,
    /// Perfis (1 a 4).
    pub renditions: Vec<Rendition>,
}

const fn default_segment() -> u32 {
    4
}
const fn default_playlist() -> u32 {
    6
}

/// Saída SDI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SdiOutputSettings {
    /// Porta.
    pub sdi_port_id: String,
    /// Formato (ex.: "1080i59.94").
    pub format: String,
    /// Travar na referência.
    #[serde(default)]
    pub genlock: bool,
}

/// Tipo e parâmetros de uma saída.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputKind {
    /// SRT.
    Srt {
        /// Parâmetros.
        srt: SrtSettings,
        /// BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
    /// UDP.
    Udp {
        /// Destino.
        udp: UdpSettings,
        /// BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
    /// RTP.
    Rtp {
        /// Destino.
        udp: UdpSettings,
        /// BISS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        biss: Option<BissSettings>,
    },
    /// HLS.
    Hls {
        /// Parâmetros.
        hls: HlsSettings,
    },
    /// SDI.
    Sdi {
        /// Parâmetros.
        sdi: SdiOutputSettings,
    },
}

/// Campos de saída que a API acrescenta na leitura e ignora na escrita.
pub const READ_ONLY_OUTPUT_FIELDS: &[&str] = &["url", "status"];

/// Qual TS do canal a saída leva.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsProgram {
    /// O programa principal.
    #[default]
    Main,
    /// O programa 1seg (PIP) do canal (`config.oneseg`).
    Oneseg,
}

impl TsProgram {
    /// `true` no principal (para não gravar o padrão).
    #[must_use]
    pub fn is_main(&self) -> bool {
        *self == Self::Main
    }
}

/// Saída do canal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Output {
    /// Identificador (definido pelo servidor; ausente na criação).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Nome de exibição.
    pub name: String,
    /// Ligada.
    pub enabled: bool,
    /// TS que a saída leva (só nas saídas de TS: SRT, UDP e RTP).
    #[serde(default, skip_serializing_if = "TsProgram::is_main")]
    pub program: TsProgram,
    /// Tipo e parâmetros.
    #[serde(flatten)]
    pub kind: OutputKind,
}

impl<'de> Deserialize<'de> for Output {
    /// Recusa campos desconhecidos, o que o serde não faz sozinho com `flatten`.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        #[derive(Deserialize)]
        struct Head {
            #[serde(default)]
            id: Option<String>,
            name: String,
            #[serde(default = "yes")]
            enabled: bool,
            #[serde(default)]
            program: TsProgram,
        }

        let mut map = serde_json::Map::deserialize(d)?;
        // campos que a API devolve só para leitura (`url` da Íris, `status` ao vivo):
        // quem lê o canal e manda as saídas de volta não pode ser recusado por eles
        for k in READ_ONLY_OUTPUT_FIELDS {
            map.remove(*k);
        }
        let kind = map
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let allowed: &[&str] = match kind {
            "srt" => &["srt", "biss"],
            "udp" | "rtp" => &["udp", "biss"],
            "hls" => &["hls"],
            "sdi" => &["sdi"],
            _ => &[],
        };
        if let Some(extra) = map.keys().find(|k| {
            !["id", "name", "enabled", "kind", "program"].contains(&k.as_str())
                && !allowed.contains(&k.as_str())
        }) {
            return Err(D::Error::custom(format!(
                "campo desconhecido `{extra}` na saída"
            )));
        }
        let head: Head = serde_json::from_value(serde_json::Value::Object(map.clone()))
            .map_err(D::Error::custom)?;
        for k in ["id", "name", "enabled", "program"] {
            map.remove(k);
        }
        let kind: OutputKind =
            serde_json::from_value(serde_json::Value::Object(map)).map_err(D::Error::custom)?;
        Ok(Self {
            id: head.id,
            name: head.name,
            enabled: head.enabled,
            program: head.program,
            kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canal_decoder_com_entrada_srt_e_saidas_sdi_e_hls() {
        let json = r#"{
          "name": "Externa 1", "type": "decoder",
          "input": {"kind": "srt", "srt": {"mode": "listener", "port": 9001,
                    "passphrase": {"value": "senha-de-teste-123"}, "stream_id": "externa1"}},
          "config": {"video": {"codec": "h264", "profile": "high", "width": 1920, "height": 1080,
                     "scan": "interlaced", "fps": "30000/1001", "bitrate_kbps": 8000, "gop_frames": 30},
                     "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257,
                            "mux_rate_kbps": 10000}},
          "outputs": [
            {"name": "Switcher", "kind": "sdi",
             "sdi": {"sdi_port_id": "decklink:0:3", "format": "1080i59.94", "genlock": true}},
            {"name": "Íris", "kind": "hls",
             "hls": {"renditions": [{"width": 1280, "height": 720, "bitrate_kbps": 3000}]}}
          ]
        }"#;

        let spec: ChannelSpec = serde_json::from_str(json).unwrap();

        assert_eq!(spec.channel_type, ChannelType::Decoder);
        assert!(spec.autostart);
        assert!(spec.input.is_ip());
        let Input::Srt { srt, .. } = &spec.input else {
            panic!("esperava SRT")
        };
        assert_eq!(srt.latency_ms, 120);
        assert_eq!(srt.key_length, 32);
        assert!(srt.passphrase.is_set());
        assert_eq!(spec.outputs.len(), 2);
        assert!(matches!(spec.outputs[1].kind, OutputKind::Hls { .. }));

        let back = serde_json::to_string(&spec).unwrap();
        assert!(!back.contains("senha-de-teste"), "segredo vazou: {back}");
    }

    #[test]
    fn biss_usa_os_rotulos_1_e_e() {
        let b: BissSettings =
            serde_json::from_str(r#"{"mode": "E", "key": {"value": "x"}, "id": {"value": "y"}}"#)
                .unwrap();
        assert_eq!(b.mode, BissMode::BissE);
        assert!(serde_json::from_str::<BissSettings>(r#"{"mode":"2","key":{}}"#).is_err());
    }

    #[test]
    fn erro_de_digitacao_na_saida_e_recusado() {
        let err = serde_json::from_str::<Output>(
            r#"{"name": "x", "enable": false, "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("enable"), "{err}");

        let err = serde_json::from_str::<Output>(
            r#"{"name": "x", "kind": "srt", "srt": {"mode": "caller", "port": 9000, "latencia": 200}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("latencia"), "{err}");
    }

    #[test]
    fn saida_ida_e_volta_mantem_id_e_estado() {
        let o: Output = serde_json::from_str(
            r#"{"id": "o1", "name": "Mux", "enabled": false, "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}}"#,
        )
        .unwrap();
        let back: Output = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(o, back);
        assert!(!back.enabled);
    }

    #[test]
    fn saida_lida_da_api_volta_sem_erro_e_sem_os_campos_de_leitura() {
        // GET devolve `url` e `status`; o painel manda a saída de volta como recebeu
        let o: Output = serde_json::from_str(
            r#"{"id": "o1", "name": "Íris", "kind": "hls", "hls": {"segment_s": 4, "playlist_size": 6,
                "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 800}]},
                "url": "/hls/c1/o1/master.m3u8", "status": {"state": "sending"}}"#,
        )
        .unwrap();
        let back = serde_json::to_value(&o).unwrap();
        assert!(back.get("url").is_none() && back.get("status").is_none());
        // erro de digitação continua recusado
        assert!(serde_json::from_str::<Output>(
            r#"{"name": "x", "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}, "urll": "x"}"#
        )
        .is_err());
    }

    #[test]
    fn saida_de_tipo_desconhecido_e_recusada() {
        let err = serde_json::from_str::<Output>(r#"{"name": "x", "kind": "rtmp"}"#);
        assert!(err.is_err());
    }
}
