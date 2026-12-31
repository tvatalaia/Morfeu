//! Validação de canais (T2.4 a T2.6).
//!
//! Devolve **todos** os problemas de uma vez, cada um com o caminho do campo
//! (ex.: `outputs[1].srt.latency_ms`), um código estável e uma mensagem em português,
//! no formato de `API_SPEC.md` §3. Avisos não impedem o salvamento.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use serde::Serialize;

use morfeu_proto::config::{
    AudioCodec, AudioTrack, ChannelConfig, ChannelType, EncoderChoice, LatencyMode, OneSegConfig,
    RateControl, Rational, Scan, TsConfig, VideoCodec, VideoConfig, VideoProfile,
};
use morfeu_proto::io::{
    BissMode, BissSettings, ChannelSpec, HlsSettings, Input, OutputKind, SdiOutputSettings,
    SrtMode, SrtSettings, TsProgram, UdpSettings, MAX_OUTPUTS_PER_CHANNEL,
};

/// Menor PID utilizável (0x0000–0x001F são reservados, ISO/IEC 13818-1 e ETSI EN 300 468).
pub const PID_MIN: u16 = 0x0020;
/// Maior PID utilizável (0x1FFF é o PID nulo).
pub const PID_MAX: u16 = 0x1FFE;
/// Folga mínima do mux sobre o conteúdo (ADR-006).
pub const MUX_HEADROOM: f64 = 0.10;
/// Reserva fixa para tabelas PSI/SI, PCR e SCTE-35, em kbit/s.
pub const MUX_TABLES_KBPS: u32 = 50;
/// Taxa máxima do TS, em kbit/s.
pub const MUX_MAX_KBPS: u32 = 100_000;
/// Bitrate assumido para áudio em pass-through (pior caso AC-3 5.1), em kbit/s.
pub const PASSTHROUGH_ASSUMED_KBPS: u32 = 640;
/// Máximo de faixas de áudio por canal (US-2.2).
pub const MAX_AUDIO_TRACKS: usize = 8;
/// Máximo de perfis HLS (US-5.1).
pub const MAX_RENDITIONS: usize = 4;
/// Formatos aceitos na saída SDI.
pub const SDI_FORMATS: &[&str] = &[
    "1080i59.94",
    "1080i50",
    "1080p29.97",
    "1080p25",
    "720p59.94",
    "720p50",
];
/// Taxas de quadros aceitas.
const FPS_ALLOWED: &[(u32, u32)] = &[
    (24000, 1001),
    (24, 1),
    (25, 1),
    (30000, 1001),
    (30, 1),
    (50, 1),
    (60000, 1001),
    (60, 1),
];

/// Gravidade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Impede o salvamento.
    Error,
    /// Só alerta.
    Warning,
}

/// Problema encontrado num campo.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldIssue {
    /// Caminho do campo (ex.: `video.bitrate_kbps`).
    pub field: String,
    /// Código estável (ex.: `OUT_OF_RANGE`).
    pub code: &'static str,
    /// Mensagem em português.
    pub message: String,
    /// Limite inferior, quando houver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Limite superior, quando houver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Gravidade.
    #[serde(skip)]
    pub severity: Severity,
}

/// Resultado da validação.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    /// Erros (impedem o salvamento).
    pub errors: Vec<FieldIssue>,
    /// Avisos.
    pub warnings: Vec<FieldIssue>,
}

impl Report {
    /// Sem erros.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// Há erro neste campo com este código (útil em testes e na interface).
    #[must_use]
    pub fn has(&self, field: &str, code: &str) -> bool {
        self.errors
            .iter()
            .chain(&self.warnings)
            .any(|e| e.field == field && e.code == code)
    }

    fn push(&mut self, issue: FieldIssue) {
        match issue.severity {
            Severity::Error => self.errors.push(issue),
            Severity::Warning => self.warnings.push(issue),
        }
    }

    fn error(&mut self, field: impl Into<String>, code: &'static str, message: impl Into<String>) {
        self.push(FieldIssue {
            field: field.into(),
            code,
            message: message.into(),
            min: None,
            max: None,
            severity: Severity::Error,
        });
    }

    fn warn(&mut self, field: impl Into<String>, code: &'static str, message: impl Into<String>) {
        self.push(FieldIssue {
            field: field.into(),
            code,
            message: message.into(),
            min: None,
            max: None,
            severity: Severity::Warning,
        });
    }

    /// Erro `OUT_OF_RANGE` se `value` estiver fora de `[min, max]`.
    fn range<T: Into<f64> + Copy + PartialOrd>(
        &mut self,
        field: impl Into<String>,
        value: T,
        min: T,
        max: T,
        context: &str,
    ) {
        if value < min || value > max {
            let (lo, hi) = (min.into(), max.into());
            self.push(FieldIssue {
                field: field.into(),
                code: "OUT_OF_RANGE",
                message: format!("{context}, use de {lo} a {hi}"),
                min: Some(lo),
                max: Some(hi),
                severity: Severity::Error,
            });
        }
    }
}

/// Valida um canal completo.
#[must_use]
pub fn validate_channel(spec: &ChannelSpec) -> Report {
    let mut r = Report::default();

    let name = spec.name.trim();
    if name.is_empty() {
        r.error("name", "REQUIRED", "Informe o nome do canal");
    } else if name.chars().count() > 64 {
        r.error("name", "TOO_LONG", "O nome pode ter até 64 caracteres");
    }

    validate_input(&mut r, spec);
    validate_config(&mut r, &spec.config);
    validate_outputs(&mut r, spec);
    if spec.config.oneseg.is_some() && spec.channel_type == ChannelType::Decoder {
        r.error(
            "oneseg",
            "INCOMPATIBLE",
            "O programa 1seg é para canais encoder e transcoder",
        );
    }
    r
}

/// Valida só a configuração de codificação.
#[must_use]
pub fn validate_config_only(cfg: &ChannelConfig) -> Report {
    let mut r = Report::default();
    validate_config(&mut r, cfg);
    r
}

fn validate_config(r: &mut Report, cfg: &ChannelConfig) {
    validate_video(r, &cfg.video);
    validate_audio(r, &cfg.audio);
    validate_ts(r, cfg);
    if let Some(o) = &cfg.oneseg {
        validate_oneseg(r, cfg, o);
    }

    if cfg.captions.webvtt && !cfg.captions.passthrough_608_708 {
        r.error(
            "captions.webvtt",
            "INCOMPATIBLE",
            "O WebVTT é gerado a partir do closed caption: ligue também o repasse de CC 608/708",
        );
    }
    r.range(
        "captions.absence_alarm_s",
        cfg.captions.absence_alarm_s,
        0,
        3600,
        "Tempo para o alarme de CC ausente",
    );
    r.range(
        "input_loss.freeze_ms",
        cfg.input_loss.freeze_ms,
        0,
        10_000,
        "Tempo de congelamento",
    );
}

// ---------------------------------------------------------------- vídeo (T2.4)

fn validate_video(r: &mut Report, v: &VideoConfig) {
    video_shape(r, v);
    video_codec_rules(r, v);
    video_rate(r, v);
}

fn video_shape(r: &mut Report, v: &VideoConfig) {
    r.range("video.width", v.width, 128, 1920, "Largura");
    r.range("video.height", v.height, 96, 1080, "Altura");
    if v.width % 2 != 0 {
        r.error(
            "video.width",
            "INVALID_VALUE",
            "A largura precisa ser par (vídeo 4:2:0)",
        );
    }
    if v.height % 2 != 0 {
        r.error(
            "video.height",
            "INVALID_VALUE",
            "A altura precisa ser par (vídeo 4:2:0)",
        );
    }

    if !FPS_ALLOWED.contains(&(v.fps.num, v.fps.den)) {
        r.error(
            "video.fps",
            "INVALID_VALUE",
            "Taxa de quadros não suportada; use 23.976, 24, 25, 29.97, 30, 50, 59.94 ou 60",
        );
    }

    if v.scan == Scan::Interlaced {
        if v.codec != VideoCodec::H264 {
            r.error(
                "video.scan",
                "INCOMPATIBLE",
                "Vídeo entrelaçado só é suportado em H.264",
            );
        }
        if v.fps != (Rational { num: 25, den: 1 }) && v.fps != Rational::NTSC {
            r.error(
                "video.fps",
                "INCOMPATIBLE",
                "Vídeo entrelaçado usa 25 (50i) ou 29.97 (59.94i) quadros por segundo",
            );
        }
        if ![1080, 576, 480].contains(&v.height) {
            r.error(
                "video.height",
                "INCOMPATIBLE",
                "Vídeo entrelaçado usa altura de 1080, 576 ou 480",
            );
        }
        if v.encoder == EncoderChoice::Nvenc {
            r.warn(
                "video.encoder",
                "MAY_BE_UNSUPPORTED",
                "O NVENC pode não codificar vídeo entrelaçado nesta GPU (ADR-005); prefira \"auto\"",
            );
        }
    }
}

fn video_codec_rules(r: &mut Report, v: &VideoConfig) {
    match (v.encoder, v.codec) {
        (EncoderChoice::X264, VideoCodec::Hevc) => {
            r.error(
                "video.encoder",
                "INCOMPATIBLE",
                "O x264 só codifica H.264; use x265 ou NVENC para HEVC",
            );
        }
        (EncoderChoice::X265, VideoCodec::H264) => {
            r.error(
                "video.encoder",
                "INCOMPATIBLE",
                "O x265 só codifica HEVC; use x264 ou NVENC para H.264",
            );
        }
        _ => {}
    }

    r.range("video.b_frames", v.b_frames, 0, 4, "B-frames");
    if v.b_frames > 0 && v.latency_mode == LatencyMode::Low {
        r.error(
            "video.b_frames",
            "INCOMPATIBLE",
            "O modo baixa latência não usa B-frames",
        );
    }
    if v.b_frames > 0 && v.profile == VideoProfile::Baseline {
        r.error(
            "video.b_frames",
            "INCOMPATIBLE",
            "O perfil Baseline não aceita B-frames",
        );
    }
    if v.codec == VideoCodec::Hevc && v.profile == VideoProfile::Baseline {
        r.error(
            "video.profile",
            "INCOMPATIBLE",
            "HEVC não tem perfil Baseline; use Main",
        );
    }
    if let Some(level) = &v.level {
        let ok = level.split_once('.').map_or_else(
            || level.len() == 1 && level.chars().all(|c| c.is_ascii_digit()),
            |(a, b)| {
                a.len() == 1
                    && b.len() == 1
                    && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit())
            },
        );
        if !ok {
            r.error(
                "video.level",
                "INVALID_VALUE",
                "Nível no formato \"4.0\" ou \"4\"",
            );
        }
    }
}

fn video_rate(r: &mut Report, v: &VideoConfig) {
    let hd = v.height >= 720;
    let codec_name = match v.codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::Hevc => "HEVC",
    };
    let min = match (v.codec, hd) {
        (VideoCodec::H264, true) => 1000,
        (VideoCodec::Hevc, true) => 700,
        (_, false) => 150,
    };
    let ctx = format!("Para {codec_name} {}", if hd { "HD" } else { "SD" });
    r.range("video.bitrate_kbps", v.bitrate_kbps, min, 80_000, &ctx);

    match (v.rate_control, v.max_bitrate_kbps) {
        (RateControl::CappedVbr, None) => {
            r.error(
                "video.max_bitrate_kbps",
                "REQUIRED",
                "Informe o teto de bitrate no modo VBR com teto",
            );
        }
        (RateControl::CappedVbr, Some(max)) => {
            r.range(
                "video.max_bitrate_kbps",
                max,
                v.bitrate_kbps.max(min),
                80_000,
                "O teto deve ser maior ou igual ao bitrate",
            );
        }
        (RateControl::Cbr, Some(_)) => {
            r.warn(
                "video.max_bitrate_kbps",
                "IGNORED",
                "O teto só é usado no modo VBR com teto",
            );
        }
        (RateControl::Cbr, None) => {}
    }

    r.range("video.gop_frames", v.gop_frames, 1, 300, "Tamanho do GOP");
    if v.latency_mode == LatencyMode::Low && f64::from(v.gop_frames) > 2.0 * v.fps.as_f64() + 0.5 {
        r.warn(
            "video.gop_frames",
            "HIGH_LATENCY",
            "GOP acima de 2 s aumenta o tempo de entrada no ar do receptor",
        );
    }
}

// ---------------------------------------------------------------- áudio (T2.6)

/// Faixa de bitrate (kbit/s) e máximo de pares por codec.
fn audio_limits(codec: AudioCodec) -> Option<(u32, u32, usize)> {
    match codec {
        AudioCodec::AacLc => Some((32, 576, 3)),
        AudioCodec::HeAacV1 => Some((24, 192, 3)),
        AudioCodec::HeAacV2 => Some((16, 64, 1)),
        AudioCodec::Mp2 => Some((64, 384, 1)),
        AudioCodec::Passthrough => None,
    }
}

fn audio_codec_name(codec: AudioCodec) -> &'static str {
    match codec {
        AudioCodec::AacLc => "AAC-LC",
        AudioCodec::HeAacV1 => "HE-AAC v1",
        AudioCodec::HeAacV2 => "HE-AAC v2",
        AudioCodec::Mp2 => "MPEG-1 Layer II",
        AudioCodec::Passthrough => "pass-through",
    }
}

fn validate_audio(r: &mut Report, tracks: &[AudioTrack]) {
    if tracks.len() > MAX_AUDIO_TRACKS {
        r.error(
            "audio",
            "TOO_MANY",
            format!("Até {MAX_AUDIO_TRACKS} faixas de áudio por canal"),
        );
    }
    for (i, t) in tracks.iter().enumerate() {
        let f = |s: &str| format!("audio[{i}].{s}");
        let name = audio_codec_name(t.codec);

        if t.pairs.is_empty() {
            r.error(
                f("pairs"),
                "REQUIRED",
                "Escolha pelo menos um par de áudio de origem",
            );
        }
        for (j, &p) in t.pairs.iter().enumerate() {
            r.range(
                format!("audio[{i}].pairs[{j}]"),
                p,
                1,
                8,
                "Par de áudio do SDI",
            );
        }
        let mut seen = HashSet::new();
        if t.pairs.iter().any(|p| !seen.insert(p)) {
            r.error(
                f("pairs"),
                "DUPLICATE",
                "O mesmo par aparece duas vezes na faixa",
            );
        }

        match (audio_limits(t.codec), t.bitrate_kbps) {
            (Some((lo, hi, max_pairs)), Some(b)) => {
                r.range(f("bitrate_kbps"), b, lo, hi, &format!("Para {name}"));
                if t.pairs.len() > max_pairs {
                    let msg = if max_pairs == 1 {
                        format!("{name} é estéreo: use 1 par")
                    } else {
                        format!("{name} aceita até {max_pairs} pares (5.1)")
                    };
                    r.error(f("pairs"), "TOO_MANY", msg);
                }
            }
            (Some(_), None) => r.error(
                f("bitrate_kbps"),
                "REQUIRED",
                format!("Informe o bitrate do {name}"),
            ),
            (None, Some(_)) => {
                r.error(
                    f("bitrate_kbps"),
                    "NOT_ALLOWED",
                    "Pass-through repassa o áudio como chega: não informe bitrate",
                );
            }
            (None, None) => {
                if t.pairs.len() > 1 {
                    r.error(
                        f("pairs"),
                        "TOO_MANY",
                        "Pass-through usa 1 par (o fluxo Dolby em SMPTE 337)",
                    );
                }
            }
        }

        if let Some(lang) = &t.lang {
            if lang.len() != 3 || !lang.chars().all(|c| c.is_ascii_lowercase()) {
                r.error(
                    f("lang"),
                    "INVALID_VALUE",
                    "Idioma com 3 letras minúsculas, ISO 639-2 (ex.: \"por\")",
                );
            }
        }
    }
}

// ---------------------------------------------------------------- TS e PIDs (T2.5)

/// Bitrate mínimo do TS (kbit/s) para o conteúdo, com a folga do ADR-006.
#[must_use]
pub fn min_mux_rate_kbps(cfg: &ChannelConfig) -> u32 {
    let audio: u32 = cfg
        .audio
        .iter()
        .map(|t| t.bitrate_kbps.unwrap_or(PASSTHROUGH_ASSUMED_KBPS))
        .sum();
    let content = f64::from(cfg.video.peak_kbps() + audio);
    // O resultado cabe em u32: as entradas já são u32 limitados pela validação.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let with_headroom = (content * (1.0 + MUX_HEADROOM)).ceil() as u32;
    with_headroom + MUX_TABLES_KBPS
}

/// PIDs sugeridos (US-2.4): PMT 0x100, vídeo/PCR 0x101, áudios a partir de 0x102, SCTE-35 0x1F4.
#[must_use]
pub fn suggest_pids(audio_tracks: usize) -> SuggestedPids {
    let audio_count = u16::try_from(audio_tracks.min(MAX_AUDIO_TRACKS)).unwrap_or(8);
    SuggestedPids {
        pmt: 0x100,
        video: 0x101,
        pcr: 0x101,
        audio: (0..audio_count).map(|i| 0x102 + i).collect(),
        scte35: 0x1F4,
    }
}

/// PIDs sugeridos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SuggestedPids {
    /// PMT.
    pub pmt: u16,
    /// Vídeo.
    pub video: u16,
    /// PCR.
    pub pcr: u16,
    /// Áudios, na ordem das faixas.
    pub audio: Vec<u16>,
    /// SCTE-35.
    pub scte35: u16,
}

fn validate_ts(r: &mut Report, cfg: &ChannelConfig) {
    let ts: &TsConfig = &cfg.ts;

    if ts.service_id == 0 {
        r.error(
            "ts.service_id",
            "OUT_OF_RANGE",
            "O Service ID começa em 1 (0 é reservado para a NIT)",
        );
    }
    for (field, text) in [
        ("ts.service_name", &ts.service_name),
        ("ts.provider", &ts.provider),
    ] {
        if text.chars().count() > 64 {
            r.error(field, "TOO_LONG", "Até 64 caracteres");
        }
    }

    // PIDs: faixa e duplicidade
    let mut pids: Vec<(String, u16)> = vec![
        ("ts.pmt_pid".into(), ts.pmt_pid),
        ("ts.video_pid".into(), ts.video_pid),
    ];
    pids.extend(
        cfg.audio
            .iter()
            .enumerate()
            .map(|(i, t)| (format!("audio[{i}].pid"), t.pid)),
    );
    if let Some(p) = ts.scte35_pid {
        pids.push(("ts.scte35_pid".into(), p));
    }
    if let (true, Some(p)) = (ts.isdb_tb, ts.caption_pid) {
        pids.push(("ts.caption_pid".into(), p));
    }
    let mut owner: HashMap<u16, &str> = HashMap::new();
    for (field, pid) in &pids {
        if !(PID_MIN..=PID_MAX).contains(pid) {
            r.push(FieldIssue {
                field: field.clone(),
                code: "RESERVED_PID",
                message: format!("PID {pid} é reservado; use de {PID_MIN} a {PID_MAX}"),
                min: Some(f64::from(PID_MIN)),
                max: Some(f64::from(PID_MAX)),
                severity: Severity::Error,
            });
        } else if let Some(other) = owner.get(pid) {
            r.error(
                field.clone(),
                "DUPLICATE_PID",
                format!("PID {pid} já usado por {}", short_name(other)),
            );
        } else {
            owner.insert(*pid, field);
        }
    }

    // PCR: no vídeo ou num PID dedicado livre
    if !(PID_MIN..=PID_MAX).contains(&ts.pcr_pid) {
        r.error(
            "ts.pcr_pid",
            "RESERVED_PID",
            format!(
                "PID {} é reservado; use de {PID_MIN} a {PID_MAX}",
                ts.pcr_pid
            ),
        );
    } else if ts.pcr_pid != ts.video_pid {
        if let Some(other) = owner.get(&ts.pcr_pid) {
            r.error(
                "ts.pcr_pid",
                "INVALID_VALUE",
                format!(
                    "O PCR fica no PID do vídeo ou num PID próprio; {} já é de {}",
                    ts.pcr_pid,
                    short_name(other)
                ),
            );
        }
    }

    validate_isdb(r, cfg);

    if cfg.scte.enabled() && ts.scte35_pid.is_none() {
        r.error(
            "ts.scte35_pid",
            "REQUIRED",
            "Com SCTE ligado, informe o PID do SCTE-35",
        );
    }

    validate_mux_rate(r, cfg);
}

/// Programa 1seg (PIP): tamanho, taxas, áudio e PIDs (próprios e sem repetir os do
/// principal, para o MPTS juntar os dois sem remapear).
#[allow(clippy::too_many_lines)]
fn validate_oneseg(r: &mut Report, cfg: &ChannelConfig, o: &OneSegConfig) {
    r.range("oneseg.width", o.width, 96, 320, "Largura do 1seg");
    r.range("oneseg.height", o.height, 64, 240, "Altura do 1seg");
    for (f, v) in [("oneseg.width", o.width), ("oneseg.height", o.height)] {
        if v % 2 != 0 {
            r.error(f, "INVALID_VALUE", "Use um número par");
        }
    }
    r.range(
        "oneseg.video_bitrate_kbps",
        o.video_bitrate_kbps,
        64,
        1000,
        "Vídeo do 1seg",
    );
    r.range("oneseg.gop_frames", o.gop_frames, 1, 300, "GOP do 1seg");
    r.range(
        "oneseg.audio_bitrate_kbps",
        o.audio_bitrate_kbps,
        16,
        128,
        "Áudio do 1seg",
    );
    if !matches!(
        o.audio_codec,
        AudioCodec::HeAacV2 | AudioCodec::HeAacV1 | AudioCodec::AacLc
    ) {
        r.error(
            "oneseg.audio_codec",
            "INVALID_VALUE",
            "No 1seg o áudio é AAC (HE-AAC v2, v1 ou LC)",
        );
    }
    if o.audio_track >= cfg.audio.len() {
        r.error(
            "oneseg.audio_track",
            "INVALID_VALUE",
            "Escolha uma das faixas de áudio do canal",
        );
    }
    if o.service_id == 0 {
        r.error(
            "oneseg.service_id",
            "OUT_OF_RANGE",
            "O Service ID começa em 1",
        );
    } else if o.service_id == cfg.ts.service_id {
        r.error(
            "oneseg.service_id",
            "DUPLICATE",
            "O 1seg precisa de um Service ID diferente do principal",
        );
    }
    if o.service_name.chars().count() > 64 {
        r.error("oneseg.service_name", "TOO_LONG", "Até 64 caracteres");
    }
    // PIDs do principal: o 1seg não repete nenhum
    let mut owner: HashMap<u16, String> = HashMap::new();
    owner.insert(cfg.ts.pmt_pid, "ts.pmt_pid".into());
    owner.insert(cfg.ts.video_pid, "ts.video_pid".into());
    owner.insert(cfg.ts.pcr_pid, "ts.pcr_pid".into());
    for (i, a) in cfg.audio.iter().enumerate() {
        owner.insert(a.pid, format!("audio[{i}].pid"));
    }
    for p in cfg.ts.scte35_pid.iter().chain(cfg.ts.caption_pid.iter()) {
        owner.insert(*p, "PID do principal".into());
    }
    let mut pids = vec![
        ("oneseg.pmt_pid", o.pmt_pid),
        ("oneseg.video_pid", o.video_pid),
        ("oneseg.audio_pid", o.audio_pid),
    ];
    if let Some(p) = o.caption_pid {
        pids.push(("oneseg.caption_pid", p));
    }
    if let Some(p) = o.pcr_pid.filter(|p| *p != o.video_pid) {
        pids.push(("oneseg.pcr_pid", p));
    }
    for (field, pid) in pids {
        if !(PID_MIN..=PID_MAX).contains(&pid) {
            r.error(
                field,
                "RESERVED_PID",
                format!("PID {pid} é reservado; use de {PID_MIN} a {PID_MAX}"),
            );
        } else if let Some(other) = owner.get(&pid) {
            r.error(
                field,
                "DUPLICATE_PID",
                format!("PID {pid} já usado por {}", short_name(other)),
            );
        } else {
            owner.insert(pid, field.into());
        }
    }
    if o.caption_pid.is_some() && cfg.ts.isdb_tb && !cfg.captions_in_video() {
        r.error(
            "oneseg.caption_pid",
            "NEEDS_CC",
            "A legenda do 1seg sai do CC do vídeo: ligue o repasse de CEA-608/708 ou a legenda automática",
        );
    }
    let content = f64::from(o.video_bitrate_kbps + o.audio_bitrate_kbps);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let min = (content * (1.0 + MUX_HEADROOM)).ceil() as u32 + MUX_TABLES_KBPS;
    if o.mux_rate_kbps < min || o.mux_rate_kbps > MUX_MAX_KBPS {
        r.push(FieldIssue {
            field: "oneseg.mux_rate_kbps".into(),
            code: "MUX_RATE_INSUFFICIENT",
            message: format!(
                "Taxa do TS do 1seg: mínimo {min} kbit/s (vídeo, áudio, folga e tabelas)"
            ),
            min: Some(f64::from(min)),
            max: Some(f64::from(MUX_MAX_KBPS)),
            severity: Severity::Error,
        });
    }
}

/// Taxa do mux (ADR-006).
fn validate_mux_rate(r: &mut Report, cfg: &ChannelConfig) {
    let ts = &cfg.ts;
    let min = min_mux_rate_kbps(cfg);
    if ts.mux_rate_kbps > MUX_MAX_KBPS {
        r.range(
            "ts.mux_rate_kbps",
            ts.mux_rate_kbps,
            min,
            MUX_MAX_KBPS,
            "Taxa do TS",
        );
    } else if ts.mux_rate_kbps < min {
        r.push(FieldIssue {
            field: "ts.mux_rate_kbps".into(),
            code: "MUX_RATE_INSUFFICIENT",
            message: format!(
                "Bitrate de TS insuficiente: mínimo {min} kbit/s (vídeo, áudios, {}% de folga e tabelas)",
                (MUX_HEADROOM * 100.0).round()
            ),
            min: Some(f64::from(min)),
            max: Some(f64::from(MUX_MAX_KBPS)),
            severity: Severity::Error,
        });
    }
}

fn short_name(field: &str) -> String {
    match field {
        "ts.pmt_pid" => "a PMT".into(),
        "ts.video_pid" => "o vídeo".into(),
        "ts.scte35_pid" => "o SCTE-35".into(),
        other => other.trim_end_matches(".pid").to_string(),
    }
}

// ---------------------------------------------------------------- entrada e saídas

fn validate_input(r: &mut Report, spec: &ChannelSpec) {
    match (spec.channel_type, &spec.input) {
        (ChannelType::Encoder, Input::Sdi { sdi_port_id }) => {
            sdi_port(r, "input.sdi_port_id", sdi_port_id);
        }
        (ChannelType::Encoder, _) => {
            r.error(
                "input.kind",
                "INCOMPATIBLE",
                "Canal encoder recebe sinal SDI; para entrada IP use transcoder",
            );
        }
        (_, Input::Sdi { .. }) => {
            r.error(
                "input.kind",
                "INCOMPATIBLE",
                "Canais decoder e transcoder recebem sinal por rede (SRT, UDP ou RTP)",
            );
        }
        (
            _,
            Input::Srt {
                srt,
                service_id,
                biss,
            },
        ) => {
            srt_settings(r, "input.srt", srt, true);
            if *service_id == Some(0) {
                r.error(
                    "input.service_id",
                    "OUT_OF_RANGE",
                    "O Service ID começa em 1",
                );
            }
            if let Some(b) = biss {
                biss_settings(r, "input.biss", b, None);
            }
        }
        (
            _,
            Input::Udp {
                udp,
                service_id,
                biss,
            }
            | Input::Rtp {
                udp,
                service_id,
                biss,
            },
        ) => {
            udp_settings(r, "input.udp", udp);
            if *service_id == Some(0) {
                r.error(
                    "input.service_id",
                    "OUT_OF_RANGE",
                    "O Service ID começa em 1",
                );
            }
            if let Some(b) = biss {
                biss_settings(r, "input.biss", b, None);
            }
        }
    }
}

fn validate_outputs(r: &mut Report, spec: &ChannelSpec) {
    let outs = &spec.outputs;
    if outs.len() > MAX_OUTPUTS_PER_CHANNEL {
        r.error(
            "outputs",
            "TOO_MANY",
            format!("Até {MAX_OUTPUTS_PER_CHANNEL} saídas por canal"),
        );
    }
    let mut names = HashSet::new();
    let es_pids: HashSet<u16> = std::iter::once(spec.config.ts.video_pid)
        .chain(spec.config.audio.iter().map(|a| a.pid))
        .collect();
    let mut has_sdi = false;
    let mut sdi_format: Option<&str> = None;

    for (i, o) in outs.iter().enumerate() {
        let base = format!("outputs[{i}]");
        if o.program == TsProgram::Oneseg {
            if spec.config.oneseg.is_none() {
                r.error(
                    format!("{base}.program"),
                    "INVALID_VALUE",
                    "Ligue o programa 1seg do canal (aba 1seg) para usar nesta saída",
                );
            }
            if !matches!(
                o.kind,
                OutputKind::Srt { biss: None, .. }
                    | OutputKind::Udp { biss: None, .. }
                    | OutputKind::Rtp { biss: None, .. }
            ) {
                r.error(
                    format!("{base}.program"),
                    "INCOMPATIBLE",
                    "O 1seg sai só em SRT, UDP ou RTP, sem BISS",
                );
            }
        }
        let n = o.name.trim();
        if n.is_empty() {
            r.error(
                format!("{base}.name"),
                "REQUIRED",
                "Informe o nome da saída",
            );
        } else if !names.insert(n.to_lowercase()) {
            r.error(
                format!("{base}.name"),
                "DUPLICATE",
                "Já existe uma saída com esse nome neste canal",
            );
        }
        match &o.kind {
            OutputKind::Srt { srt, biss } => {
                srt_settings(r, &format!("{base}.srt"), srt, false);
                if let Some(b) = biss {
                    biss_settings(r, &format!("{base}.biss"), b, Some(&es_pids));
                }
            }
            OutputKind::Udp { udp, biss } | OutputKind::Rtp { udp, biss } => {
                udp_settings(r, &format!("{base}.udp"), udp);
                if let Some(b) = biss {
                    biss_settings(r, &format!("{base}.biss"), b, Some(&es_pids));
                }
            }
            OutputKind::Hls { hls } => hls_settings(r, &format!("{base}.hls"), hls, &spec.config),
            OutputKind::Sdi { sdi } => {
                has_sdi = true;
                // o decoder converte uma vez para o formato da saída (M7)
                match sdi_format {
                    None => sdi_format = Some(sdi.format.as_str()),
                    Some(f) if f != sdi.format => r.error(
                        format!("{base}.sdi.format"),
                        "INCOMPATIBLE",
                        format!("Todas as saídas SDI do canal usam o mesmo formato ({f})"),
                    ),
                    Some(_) => {}
                }
                if spec.channel_type != ChannelType::Decoder {
                    r.error(
                        format!("{base}.kind"),
                        "INCOMPATIBLE",
                        "Só canais decoder têm saída SDI",
                    );
                }
                sdi_output(r, &format!("{base}.sdi"), sdi);
            }
        }
    }

    if spec.channel_type == ChannelType::Decoder && !has_sdi {
        r.error(
            "outputs",
            "REQUIRED",
            "Um canal decoder precisa de pelo menos uma saída SDI",
        );
    }
}

fn sdi_port(r: &mut Report, field: &str, id: &str) {
    let ok = id
        .strip_prefix("decklink:")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(a, b)| a.parse::<u8>().is_ok() && b.parse::<u8>().is_ok());
    if !ok {
        r.error(
            field,
            "INVALID_VALUE",
            "Porta SDI no formato \"decklink:placa:porta\"",
        );
    }
}

fn sdi_output(r: &mut Report, base: &str, s: &SdiOutputSettings) {
    sdi_port(r, &format!("{base}.sdi_port_id"), &s.sdi_port_id);
    if !SDI_FORMATS.contains(&s.format.as_str()) {
        r.error(
            format!("{base}.format"),
            "INVALID_VALUE",
            format!("Formato SDI não suportado; use {}", SDI_FORMATS.join(", ")),
        );
    }
}

fn srt_settings(r: &mut Report, base: &str, s: &SrtSettings, is_input: bool) {
    r.range(format!("{base}.port"), s.port, 1024, u16::MAX, "Porta");
    r.range(
        format!("{base}.latency_ms"),
        s.latency_ms,
        20,
        8000,
        "Latência SRT",
    );
    r.range(
        format!("{base}.max_overhead_pct"),
        s.max_overhead_pct,
        5,
        100,
        "Overhead de retransmissão",
    );
    if ![16, 24, 32].contains(&s.key_length) {
        r.error(
            format!("{base}.key_length"),
            "INVALID_VALUE",
            "Chave AES de 16, 24 ou 32 bytes (128, 192 ou 256 bits)",
        );
    }
    if let Some(p) = s.passphrase.value() {
        let len = p.expose().chars().count();
        if !(10..=79).contains(&len) {
            r.push(FieldIssue {
                field: format!("{base}.passphrase"),
                code: "OUT_OF_RANGE",
                message: "A passphrase SRT tem de 10 a 79 caracteres".into(),
                min: Some(10.0),
                max: Some(79.0),
                severity: Severity::Error,
            });
        }
    }
    if s.stream_id.as_ref().is_some_and(|id| id.len() > 512) {
        r.error(
            format!("{base}.stream_id"),
            "TOO_LONG",
            "O Stream ID pode ter até 512 caracteres",
        );
    }
    if crate::srt::exposed(s) && !s.passphrase.is_set() {
        r.error(
            format!("{base}.passphrase"),
            "REQUIRED",
            "Ponta SRT alcançável pela internet exige passphrase (ou restrinja a origens da rede interna)",
        );
    }
    srt_mode_rules(r, base, s, is_input);
}

fn srt_mode_rules(r: &mut Report, base: &str, s: &SrtSettings, is_input: bool) {
    match s.mode {
        SrtMode::Caller | SrtMode::Rendezvous => {
            if s.address.trim().is_empty() {
                r.error(
                    format!("{base}.address"),
                    "REQUIRED",
                    "Informe o endereço do outro lado",
                );
            }
            if !s.allowed_sources.is_empty() {
                r.warn(
                    format!("{base}.allowed_sources"),
                    "IGNORED",
                    "A lista de origens só vale no modo listener",
                );
            }
        }
        SrtMode::Listener => {
            if !s.address.is_empty() && s.address.parse::<IpAddr>().is_err() {
                r.error(
                    format!("{base}.address"),
                    "INVALID_VALUE",
                    "No modo listener, o endereço é um IP local (ou vazio para todos)",
                );
            }
        }
    }
    for (i, src) in s.allowed_sources.iter().enumerate() {
        if !is_ip_or_cidr(src) {
            r.error(
                format!("{base}.allowed_sources[{i}]"),
                "INVALID_VALUE",
                "Use um IP ou uma rede CIDR (ex.: 200.1.2.0/24)",
            );
        }
    }
    if s.allow_multiple_callers && (s.mode != SrtMode::Listener || is_input) {
        r.error(
            format!("{base}.allow_multiple_callers"),
            "NOT_ALLOWED",
            "Vários callers só numa saída em modo listener",
        );
    }
}

/// Endereço IP ou rede CIDR.
#[must_use]
pub fn is_ip_or_cidr(s: &str) -> bool {
    match s.split_once('/') {
        None => s.parse::<IpAddr>().is_ok(),
        Some((ip, bits)) => match (ip.parse::<IpAddr>(), bits.parse::<u8>()) {
            (Ok(IpAddr::V4(_)), Ok(b)) => b <= 32,
            (Ok(IpAddr::V6(_)), Ok(b)) => b <= 128,
            _ => false,
        },
    }
}

fn udp_settings(r: &mut Report, base: &str, u: &UdpSettings) {
    if u.address.parse::<IpAddr>().is_err() {
        r.error(
            format!("{base}.address"),
            "INVALID_VALUE",
            "Endereço IP inválido",
        );
    }
    r.range(format!("{base}.port"), u.port, 1024, u16::MAX, "Porta");
    if u.ttl == 0 {
        r.error(
            format!("{base}.ttl"),
            "OUT_OF_RANGE",
            "O TTL vai de 1 a 255",
        );
    }
}

fn hls_settings(r: &mut Report, base: &str, h: &HlsSettings, cfg: &ChannelConfig) {
    r.range(
        format!("{base}.segment_s"),
        h.segment_s,
        2,
        10,
        "Duração do segmento (s)",
    );
    r.range(
        format!("{base}.playlist_size"),
        h.playlist_size,
        3,
        30,
        "Segmentos na playlist",
    );
    if h.renditions.is_empty() {
        r.error(
            format!("{base}.renditions"),
            "REQUIRED",
            "Informe pelo menos um perfil",
        );
    }
    if h.renditions.len() > MAX_RENDITIONS {
        r.error(
            format!("{base}.renditions"),
            "TOO_MANY",
            format!("Até {MAX_RENDITIONS} perfis"),
        );
    }
    if h.webvtt && !cfg.captions.passthrough_608_708 {
        r.error(
            format!("{base}.webvtt"),
            "INCOMPATIBLE",
            "Ligue o repasse de CC 608/708 no canal para gerar WebVTT",
        );
    }
    let mut seen = HashSet::new();
    for (i, rd) in h.renditions.iter().enumerate() {
        let f = |s: &str| format!("{base}.renditions[{i}].{s}");
        r.range(f("width"), rd.width, 128, 1920, "Largura");
        r.range(f("height"), rd.height, 96, 1080, "Altura");
        if rd.width % 2 != 0 || rd.height % 2 != 0 {
            r.error(
                f("width"),
                "INVALID_VALUE",
                "Largura e altura precisam ser pares",
            );
        }
        r.range(
            f("bitrate_kbps"),
            rd.bitrate_kbps,
            150,
            20_000,
            "Bitrate do perfil",
        );
        if !seen.insert((rd.width, rd.height, rd.bitrate_kbps)) {
            r.error(
                format!("{base}.renditions[{i}]"),
                "DUPLICATE",
                "Perfil repetido",
            );
        }
        if rd.height > cfg.video.height || rd.width > cfg.video.width {
            r.warn(
                format!("{base}.renditions[{i}]"),
                "UPSCALE",
                "Perfil maior que o vídeo de origem; considere removê-lo",
            );
        }
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn biss_settings(r: &mut Report, base: &str, b: &BissSettings, es_pids: Option<&HashSet<u16>>) {
    if !b.key.is_set() {
        r.error(format!("{base}.key"), "REQUIRED", "Informe a chave BISS");
    }
    if let Some(k) = b.key.value() {
        let k = k.expose();
        match b.mode {
            BissMode::Biss1 if !is_hex(k, 12) => {
                r.error(
                    format!("{base}.key"),
                    "INVALID_VALUE",
                    "BISS-1 usa palavra de sessão de 12 dígitos hexadecimais",
                );
            }
            BissMode::BissE if !is_hex(k, 16) => {
                r.error(
                    format!("{base}.key"),
                    "INVALID_VALUE",
                    "BISS-E usa palavra cifrada de 16 dígitos hexadecimais",
                );
            }
            _ => {}
        }
    }
    match (b.mode, &b.id) {
        (BissMode::BissE, None) => r.error(format!("{base}.id"), "REQUIRED", "BISS-E exige o ID"),
        (BissMode::BissE, Some(id)) => {
            if let Some(v) = id.value() {
                let v = v.expose();
                // EBU Tech 3292: Injected ID de 56 bits = 14 dígitos hexadecimais
                if !is_hex(v, 14) {
                    r.error(
                        format!("{base}.id"),
                        "INVALID_VALUE",
                        "ID BISS-E (Injected ID) tem 14 dígitos hexadecimais",
                    );
                }
            }
        }
        (BissMode::Biss1, Some(_)) => {
            r.warn(format!("{base}.id"), "IGNORED", "O ID só é usado no BISS-E");
        }
        (BissMode::Biss1, None) => {}
    }
    if let Some(es) = es_pids {
        for (i, p) in b.pids.iter().enumerate() {
            if !es.contains(p) {
                r.error(
                    format!("{base}.pids[{i}]"),
                    "INVALID_VALUE",
                    format!("O PID {p} não é vídeo nem áudio deste canal"),
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;

/// Perfil ISDB-Tb (ADR-007): áudio só AAC (sai em LATM) e component tags únicas.
fn validate_isdb(r: &mut Report, cfg: &ChannelConfig) {
    let ts = &cfg.ts;
    let mut tags: Vec<(String, u8)> = Vec::new();
    if let Some(t) = ts.video_component_tag {
        tags.push(("ts.video_component_tag".into(), t));
    }
    for (i, a) in cfg.audio.iter().enumerate() {
        if let Some(t) = a.component_tag {
            tags.push((format!("audio[{i}].component_tag"), t));
        }
        if ts.isdb_tb
            && !matches!(
                a.codec,
                AudioCodec::AacLc | AudioCodec::HeAacV1 | AudioCodec::HeAacV2
            )
        {
            r.error(
                format!("audio[{i}].codec"),
                "NOT_ISDB",
                "No perfil ISDB-Tb o áudio é AAC (sai em LATM, como o mux espera)",
            );
        }
    }
    if let Some(t) = ts
        .caption_component_tag
        .filter(|_| ts.caption_pid.is_some())
    {
        tags.push(("ts.caption_component_tag".into(), t));
    }
    if !ts.isdb_tb {
        return; // sem o perfil as tags não vão para a PMT; ficam guardadas para quando ligar
    }
    if ts.caption_pid.is_some() && !cfg.captions_in_video() {
        r.error(
            "ts.caption_pid",
            "NEEDS_CC",
            "A legenda ABNT é gerada do CC do vídeo: ligue o repasse de CEA-608/708 ou a legenda automática",
        );
    }
    let mut seen: HashMap<u8, String> = HashMap::new();
    for (field, tag) in tags {
        if let Some(other) = seen.get(&tag) {
            r.error(
                field.clone(),
                "DUPLICATE",
                format!(
                    "Component tag 0x{tag:02X} já usada por {}",
                    short_name(other)
                ),
            );
        } else {
            seen.insert(tag, field);
        }
    }
}
