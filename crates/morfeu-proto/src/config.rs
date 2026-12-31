//! Configuração de codificação de um canal (`channel.config`, ver `DATABASE_SCHEMA.md` §3.3).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Versão do esquema de `channel.config`. Sobe a cada mudança incompatível.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Tipo do canal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    /// SDI → IP.
    Encoder,
    /// IP → SDI (IRD).
    Decoder,
    /// IP → IP.
    Transcoder,
}

/// Configuração completa de codificação do canal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelConfig {
    /// Vídeo principal.
    pub video: VideoConfig,
    /// Faixas de áudio (até 8).
    #[serde(default)]
    pub audio: Vec<AudioTrack>,
    /// Transport stream.
    pub ts: TsConfig,
    /// SCTE-35.
    #[serde(default)]
    pub scte: ScteConfig,
    /// Closed caption.
    #[serde(default)]
    pub captions: CaptionsConfig,
    /// Comportamento na perda de entrada.
    #[serde(default)]
    pub input_loss: InputLossConfig,
    /// Programa 1seg (PIP), tirado da mesma entrada, num TS próprio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oneseg: Option<OneSegConfig>,
}

impl ChannelConfig {
    /// Legenda nos quadros (a do sinal ou a automática): vira SEI e, no ISDB-Tb, ABNT.
    #[must_use]
    pub fn captions_in_video(&self) -> bool {
        self.captions.passthrough_608_708 || self.captions.auto != AutoCaptions::Off
    }
}

/// Programa 1seg (PIP), como o "PIP Transport Stream" dos encoders de mercado: vídeo
/// reduzido (progressivo, na taxa de quadros do principal, para a legenda acompanhar),
/// um áudio estéreo e a mesma legenda, com PIDs e PMT próprios, num TS separado que as
/// saídas escolhem com `program: "oneseg"` e o MPTS junta ao principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OneSegConfig {
    /// Largura (1seg: até 320).
    #[serde(default = "oneseg_width")]
    pub width: u32,
    /// Altura (1seg: até 240).
    #[serde(default = "oneseg_height")]
    pub height: u32,
    /// Vídeo H.264 baseline, CBR, em kbit/s.
    pub video_bitrate_kbps: u32,
    /// GOP em quadros.
    #[serde(default = "oneseg_gop")]
    pub gop_frames: u32,
    /// Faixa do principal de onde vem o áudio (0 = a primeira); sai em estéreo.
    #[serde(default)]
    pub audio_track: usize,
    /// Codec do áudio (1seg: HE-AAC v2 ou v1).
    #[serde(default = "oneseg_audio_codec")]
    pub audio_codec: AudioCodec,
    /// Áudio em kbit/s.
    pub audio_bitrate_kbps: u32,
    /// Service ID (número do programa).
    pub service_id: u16,
    /// Nome do serviço.
    #[serde(default)]
    pub service_name: String,
    /// PID da PMT (ISDB-Tb: 0x1FC8 a 0x1FCF para o 1seg).
    pub pmt_pid: u16,
    /// PID do vídeo.
    pub video_pid: u16,
    /// PID do PCR (sem ele, o PCR vai no vídeo; a tabela da Hitachi usa 512 no 1seg).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcr_pid: Option<u16>,
    /// PID do áudio.
    pub audio_pid: u16,
    /// PID da legenda ABNT (com legenda no vídeo e perfil ISDB-Tb).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_pid: Option<u16>,
    /// Taxa total do TS do 1seg em kbit/s (CBR).
    pub mux_rate_kbps: u32,
}

const fn oneseg_width() -> u32 {
    320
}
const fn oneseg_height() -> u32 {
    180
}
const fn oneseg_gop() -> u32 {
    30
}
const fn oneseg_audio_codec() -> AudioCodec {
    AudioCodec::HeAacV2
}

/// Codec de vídeo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    /// H.264/AVC.
    H264,
    /// H.265/HEVC.
    Hevc,
}

/// Codificador a usar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderChoice {
    /// Escolhido pelo sistema conforme a capacidade (ADR-005).
    #[default]
    Auto,
    /// GPU NVIDIA.
    Nvenc,
    /// x264 na CPU.
    X264,
    /// x265 na CPU.
    X265,
}

/// Perfil do codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoProfile {
    /// Baseline (sem B-frames).
    Baseline,
    /// Main.
    Main,
    /// High (4:2:0, 8 bits).
    High,
}

/// Varredura.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    /// Progressivo.
    #[default]
    Progressive,
    /// Entrelaçado.
    Interlaced,
}

/// Controle de taxa.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateControl {
    /// Taxa constante.
    #[default]
    Cbr,
    /// Taxa variável com teto (`max_bitrate_kbps`).
    CappedVbr,
}

/// Modo de latência (ARCHITECTURE §3.6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatencyMode {
    /// Contribuição ao vivo: sem B-frames, GOP curto.
    #[default]
    Low,
    /// Distribuição e OTT.
    Quality,
}

/// Taxa de quadros como fração (`"30000/1001"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    /// Numerador.
    pub num: u32,
    /// Denominador (nunca zero).
    pub den: u32,
}

impl Rational {
    /// 29,97 quadros por segundo.
    pub const NTSC: Self = Self {
        num: 30000,
        den: 1001,
    };

    /// Valor aproximado em ponto flutuante.
    #[must_use]
    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

/// Erro ao interpretar uma taxa de quadros.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("taxa de quadros inválida: use \"número/número\", por exemplo \"30000/1001\"")]
pub struct RationalParseError;

impl FromStr for Rational {
    type Err = RationalParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (n, d) = s.split_once('/').unwrap_or((s, "1"));
        let num = n.trim().parse().map_err(|_| RationalParseError)?;
        let den: u32 = d.trim().parse().map_err(|_| RationalParseError)?;
        if den == 0 || num == 0 {
            return Err(RationalParseError);
        }
        Ok(Self { num, den })
    }
}

impl Serialize for Rational {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rational {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Configuração de vídeo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoConfig {
    /// Codec.
    pub codec: VideoCodec,
    /// Codificador.
    #[serde(default)]
    pub encoder: EncoderChoice,
    /// Perfil.
    pub profile: VideoProfile,
    /// Nível (ex.: "4.0"); `None` = automático.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// Largura de saída.
    pub width: u32,
    /// Altura de saída.
    pub height: u32,
    /// Varredura.
    #[serde(default)]
    pub scan: Scan,
    /// Taxa de quadros.
    pub fps: Rational,
    /// Controle de taxa.
    #[serde(default)]
    pub rate_control: RateControl,
    /// Bitrate alvo em kbit/s.
    pub bitrate_kbps: u32,
    /// Teto em kbit/s (obrigatório em `capped_vbr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bitrate_kbps: Option<u32>,
    /// Tamanho do GOP em quadros.
    pub gop_frames: u32,
    /// Número de B-frames.
    #[serde(default)]
    pub b_frames: u32,
    /// Modo de latência.
    #[serde(default)]
    pub latency_mode: LatencyMode,
    /// Desentrelaçamento da entrada recebida (canal transcoder, US-12.1).
    #[serde(default)]
    pub deinterlace: Deinterlace,
    /// Quanto do processador a codificação pode usar quando não há GPU (x264/x265).
    #[serde(default)]
    pub cpu_usage: CpuUsage,
}

/// Uso do processador pela codificação x264/x265 (sem efeito no NVENC). Quanto mais
/// leve, menos processador e um pouco menos de qualidade na mesma taxa.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuUsage {
    /// Padrão (`veryfast`).
    #[default]
    Normal,
    /// Economia (`superfast`): de 20% a 40% menos processador, conforme a imagem.
    Economico,
    /// Mínimo (`ultrafast`): cerca de 60% menos; perda de qualidade visível em cena com
    /// muito movimento.
    Minimo,
}

impl CpuUsage {
    /// `speed-preset` do x264/x265.
    #[must_use]
    pub fn preset(self) -> &'static str {
        match self {
            Self::Normal => "veryfast",
            Self::Economico => "superfast",
            Self::Minimo => "ultrafast",
        }
    }

    /// Fração do custo do `veryfast` (estimativa de capacidade).
    #[must_use]
    pub fn cost_factor(self) -> f64 {
        match self {
            Self::Normal => 1.0,
            Self::Economico => 0.7,
            Self::Minimo => 0.4,
        }
    }
}

/// Desentrelaçamento da entrada no transcoder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deinterlace {
    /// Desentrelaça só o que chega entrelaçado, quando a saída é progressiva.
    #[default]
    Adaptive,
    /// Não desentrelaça.
    None,
}

impl VideoConfig {
    /// Bitrate máximo que o vídeo pode ocupar no TS.
    #[must_use]
    pub fn peak_kbps(&self) -> u32 {
        match self.rate_control {
            RateControl::Cbr => self.bitrate_kbps,
            RateControl::CappedVbr => self.max_bitrate_kbps.unwrap_or(self.bitrate_kbps),
        }
    }
}

/// Codec de áudio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    /// AAC-LC.
    AacLc,
    /// HE-AAC v1.
    HeAacV1,
    /// HE-AAC v2 (só estéreo).
    HeAacV2,
    /// MPEG-1 Layer II.
    Mp2,
    /// Repasse sem recodificar (ex.: Dolby em SMPTE 337).
    Passthrough,
}

/// Faixa de áudio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioTrack {
    /// Pares de áudio de origem (1 a 8, numerados a partir de 1).
    pub pairs: Vec<u8>,
    /// Codec.
    pub codec: AudioCodec,
    /// Bitrate em kbit/s; não se aplica a `passthrough`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Idioma ISO 639-2 (ex.: "por").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// PID no TS.
    pub pid: u16,
    /// Component tag (`stream_identifier_descriptor`) na PMT, como na tabela do mux.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_tag: Option<u8>,
}

/// Configuração do transport stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TsConfig {
    /// Transport stream ID.
    #[serde(default = "one")]
    pub tsid: u16,
    /// Original network ID.
    #[serde(default = "one")]
    pub onid: u16,
    /// Service ID (número do programa).
    pub service_id: u16,
    /// Nome do serviço.
    #[serde(default)]
    pub service_name: String,
    /// Nome do provedor.
    #[serde(default)]
    pub provider: String,
    /// PID da PMT.
    pub pmt_pid: u16,
    /// PID do PCR (normalmente igual ao de vídeo).
    pub pcr_pid: u16,
    /// PID do vídeo.
    pub video_pid: u16,
    /// PID do SCTE-35 (obrigatório se SCTE estiver ligado).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scte35_pid: Option<u16>,
    /// Taxa total do TS em kbit/s (CBR).
    pub mux_rate_kbps: u32,
    /// Perfil ISDB-Tb (ADR-007): áudio AAC em LATM, PMT com component tags e sem
    /// descritores que o mux não declara. Para alimentar o mux Hitachi.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub isdb_tb: bool,
    /// Component tag do vídeo na PMT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_component_tag: Option<u8>,
    /// PID da legenda ABNT (perfil ISDB-Tb), gerada do CC1 da entrada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_pid: Option<u16>,
    /// Component tag da legenda: 0x30 no full-seg, 0x87 no 1SEG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_component_tag: Option<u8>,
}

const fn one() -> u16 {
    1
}

/// SCTE-35.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScteConfig {
    /// Converte SCTE-104 do VANC em SCTE-35.
    #[serde(default)]
    pub from_scte104: bool,
    /// Gera o retorno automático quando a duração do break vence.
    #[serde(default = "yes")]
    pub auto_return: bool,
    /// Aceita breaks manuais e pela API.
    #[serde(default)]
    pub manual: bool,
}

impl Default for ScteConfig {
    fn default() -> Self {
        Self {
            from_scte104: false,
            auto_return: true,
            manual: false,
        }
    }
}

impl ScteConfig {
    /// Algum mecanismo de SCTE ligado (exige `ts.scte35_pid`).
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.from_scte104 || self.manual
    }
}

const fn yes() -> bool {
    true
}

/// Closed caption.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptionsConfig {
    /// Repassa CEA-608/708 para o stream.
    #[serde(default)]
    pub passthrough_608_708: bool,
    /// Gera WebVTT nas saídas HLS.
    #[serde(default)]
    pub webvtt: bool,
    /// Segundos sem CC para abrir o alarme `CC_AUSENTE` (0 = desligado).
    #[serde(default)]
    pub absence_alarm_s: u32,
    /// Legenda automática pelo áudio (Calíope).
    #[serde(default)]
    pub auto: AutoCaptions,
}

/// Legenda gerada pelo reconhecimento de fala do áudio (Calíope).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoCaptions {
    /// Desligada.
    #[default]
    Off,
    /// Só quando o sinal chega sem legenda (a legenda que vem no sinal tem prioridade).
    WhenMissing,
    /// Sempre (troca a legenda que vier no sinal pela gerada).
    Always,
}

/// O que mostrar depois do congelamento.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterFreeze {
    /// Imagem de segurança.
    #[default]
    Slate,
    /// Preto e silêncio.
    Black,
}

/// Perda de entrada (US-4.1, US-10.4; achado A3 da PoC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputLossConfig {
    /// Tempo com o último quadro congelado, em ms.
    #[serde(default = "default_freeze")]
    pub freeze_ms: u32,
    /// O que entra depois.
    #[serde(default)]
    pub then: AfterFreeze,
}

const fn default_freeze() -> u32 {
    2000
}

impl Default for InputLossConfig {
    fn default() -> Self {
        Self {
            freeze_ms: default_freeze(),
            then: AfterFreeze::Slate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exemplo de `DATABASE_SCHEMA.md` §3.3 (com o campo `manual` do SCTE).
    pub(crate) const EXEMPLO: &str = r#"{
      "video": {"codec": "h264", "encoder": "auto", "profile": "high", "level": "4.0",
                "width": 1920, "height": 1080, "scan": "interlaced", "fps": "30000/1001",
                "rate_control": "cbr", "bitrate_kbps": 12000, "gop_frames": 30,
                "b_frames": 0, "latency_mode": "low"},
      "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 192, "lang": "por", "pid": 258}],
      "ts": {"tsid": 1, "onid": 1, "service_id": 1, "service_name": "TV Atalaia",
             "provider": "Sistema Atalaia", "pmt_pid": 256, "pcr_pid": 257,
             "video_pid": 257, "scte35_pid": 500, "mux_rate_kbps": 14000},
      "scte": {"from_scte104": true, "auto_return": true},
      "captions": {"passthrough_608_708": true, "webvtt": true, "absence_alarm_s": 30},
      "input_loss": {"freeze_ms": 2000, "then": "slate"}
    }"#;

    #[test]
    fn exemplo_da_documentacao_e_lido_e_regravado_sem_perdas() {
        let cfg: ChannelConfig = serde_json::from_str(EXEMPLO).unwrap();

        let again: ChannelConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();

        assert_eq!(cfg, again);
        assert_eq!(cfg.video.fps, Rational::NTSC);
        assert_eq!(cfg.video.scan, Scan::Interlaced);
        assert_eq!(cfg.ts.scte35_pid, Some(500));
        assert!(cfg.scte.enabled());
    }

    #[test]
    fn campo_com_erro_de_digitacao_e_recusado() {
        let bad = EXEMPLO.replace("\"gop_frames\"", "\"gop_frame\"");
        let err = serde_json::from_str::<ChannelConfig>(&bad)
            .unwrap_err()
            .to_string();
        assert!(err.contains("gop_frame"), "{err}");
    }

    #[test]
    fn padroes_sao_aplicados() {
        let cfg: ChannelConfig = serde_json::from_str(
            r#"{"video": {"codec": "hevc", "profile": "main", "width": 1280, "height": 720,
                          "fps": "50", "bitrate_kbps": 4000, "gop_frames": 50},
                "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257,
                       "mux_rate_kbps": 5000}}"#,
        )
        .unwrap();

        assert_eq!(cfg.video.encoder, EncoderChoice::Auto);
        assert_eq!(cfg.video.fps, Rational { num: 50, den: 1 });
        assert_eq!(cfg.ts.tsid, 1);
        assert!(cfg.scte.auto_return);
        assert!(!cfg.scte.enabled());
        assert_eq!(cfg.input_loss, InputLossConfig::default());
        assert!(cfg.audio.is_empty());
    }

    #[test]
    fn taxa_de_quadros_invalida_e_recusada() {
        for bad in ["0/1", "30/0", "abc", "30000/1001/2", ""] {
            assert!(bad.parse::<Rational>().is_err(), "{bad}");
        }
        assert_eq!("25".parse::<Rational>().unwrap().to_string(), "25/1");
    }

    #[test]
    fn pico_de_bitrate_considera_o_teto_em_vbr() {
        let mut cfg: ChannelConfig = serde_json::from_str(EXEMPLO).unwrap();
        assert_eq!(cfg.video.peak_kbps(), 12000);

        cfg.video.rate_control = RateControl::CappedVbr;
        cfg.video.max_bitrate_kbps = Some(15000);

        assert_eq!(cfg.video.peak_kbps(), 15000);
    }
}
