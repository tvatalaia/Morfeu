//! Estimativa de capacidade do servidor (T2.8, US-9.3).
//!
//! Antes de salvar ou iniciar um canal, a API soma o custo estimado de todos os
//! canais e compara com o hardware: CPU até 70% (PRD §4.1) e sessões NVENC até o
//! limite da GPU.
//!
//! ⚠️ **Custos provisórios.** A tabela [`CostModel::provisional`] parte da PoC
//! (x264 `superfast` em 720p30 ≈ 0,6 núcleo) e de estimativas conservadoras.
//! Ela será recalibrada com o teste de carga no servidor (T1.10).

use serde::Serialize;

use morfeu_proto::config::{ChannelType, EncoderChoice, Scan, VideoCodec, VideoConfig};
use morfeu_proto::io::{ChannelSpec, OutputKind};

/// Fração máxima de CPU que os canais podem ocupar (PRD §4.1).
pub const MAX_CPU_FRACTION: f64 = 0.70;

/// Hardware disponível.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hardware {
    /// Núcleos lógicos de CPU.
    pub cpu_cores: f64,
    /// GPU NVIDIA, se houver.
    pub gpu: Option<Gpu>,
}

/// Capacidades da GPU (detectadas na inicialização; ver T1.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gpu {
    /// Máximo de sessões NVENC simultâneas; `None` = sem limite de licença (linha profissional).
    pub nvenc_max_sessions: Option<u32>,
    /// O NVENC codifica vídeo entrelaçado (ADR-005).
    pub nvenc_interlaced: bool,
}

/// Codificador efetivamente usado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    /// GPU.
    Nvenc,
    /// x264 (CPU).
    X264,
    /// x265 (CPU).
    X265,
}

/// Custos por operação.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CostModel {
    /// Núcleos por megapixel/s no x264 (preset de produção).
    pub x264_cores_per_mpx: f64,
    /// Núcleos por megapixel/s no x265.
    pub x265_cores_per_mpx: f64,
    /// Núcleos de CPU por sessão NVENC (envio de quadros, escala).
    pub nvenc_session_cores: f64,
    /// Núcleos por megapixel/s de decodificação em CPU.
    pub cpu_decode_cores_per_mpx: f64,
    /// Núcleos por sessão NVDEC.
    pub nvdec_session_cores: f64,
    /// Núcleos por faixa de áudio codificada.
    pub audio_track_cores: f64,
    /// Núcleos fixos por canal (mux, saídas, preview, IPC).
    pub channel_base_cores: f64,
    /// Núcleos por saída SDI (conversão e embutimento de áudio).
    pub sdi_output_cores: f64,
}

impl CostModel {
    /// Tabela provisória (a recalibrar no T1.10).
    #[must_use]
    pub fn provisional() -> Self {
        Self {
            // PoC: superfast 720p30 (27,6 Mpx/s) ≈ 0,6 núcleo → 0,022; produção usa preset
            // mais lento (veryfast/faster): o dobro, por segurança.
            x264_cores_per_mpx: 0.045,
            x265_cores_per_mpx: 0.15,
            nvenc_session_cores: 0.25,
            cpu_decode_cores_per_mpx: 0.006,
            nvdec_session_cores: 0.1,
            audio_track_cores: 0.03,
            channel_base_cores: 0.15,
            sdi_output_cores: 0.2,
        }
    }
}

/// Carga estimada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Load {
    /// Núcleos de CPU.
    pub cpu_cores: f64,
    /// Sessões NVENC.
    pub nvenc_sessions: u32,
    /// Sessões NVDEC.
    pub nvdec_sessions: u32,
}

impl std::ops::Add for Load {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self {
            cpu_cores: self.cpu_cores + o.cpu_cores,
            nvenc_sessions: self.nvenc_sessions + o.nvenc_sessions,
            nvdec_sessions: self.nvdec_sessions + o.nvdec_sessions,
        }
    }
}

impl std::iter::Sum for Load {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), |a, b| a + b)
    }
}

/// Falta de capacidade (`CAPACITY_EXCEEDED`, `API_SPEC.md` §3).
#[derive(Debug, Clone, PartialEq, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct CapacityError {
    /// `cpu` ou `nvenc_sessions`.
    pub resource: &'static str,
    /// Uso dos outros canais.
    pub used: f64,
    /// O que o canal novo precisa.
    pub needed: f64,
    /// Limite.
    pub limit: f64,
    /// Mensagem em português.
    pub message: String,
}

/// Número com uma casa decimal e vírgula (pt-BR).
fn br1(x: f64) -> String {
    format!("{x:.1}").replace('.', ",")
}

/// Megapixels por segundo do vídeo.
#[must_use]
pub fn mpx_per_s(v: &VideoConfig) -> f64 {
    f64::from(v.width) * f64::from(v.height) * v.fps.as_f64() / 1e6
}

/// Codificador que o modo `auto` escolhe para este hardware (ADR-005).
#[must_use]
pub fn resolve_encoder(v: &VideoConfig, hw: &Hardware) -> Encoder {
    let cpu = match v.codec {
        VideoCodec::H264 => Encoder::X264,
        VideoCodec::Hevc => Encoder::X265,
    };
    match v.encoder {
        EncoderChoice::Nvenc => Encoder::Nvenc,
        EncoderChoice::X264 => Encoder::X264,
        EncoderChoice::X265 => Encoder::X265,
        EncoderChoice::Auto => match &hw.gpu {
            Some(g) if v.scan == Scan::Progressive || g.nvenc_interlaced => Encoder::Nvenc,
            _ => cpu,
        },
    }
}

fn encode_load(e: Encoder, mpx: f64, m: &CostModel, cpu: f64) -> Load {
    match e {
        Encoder::Nvenc => Load {
            cpu_cores: m.nvenc_session_cores,
            nvenc_sessions: 1,
            nvdec_sessions: 0,
        },
        Encoder::X264 => Load {
            cpu_cores: mpx * m.x264_cores_per_mpx * cpu,
            ..Load::default()
        },
        Encoder::X265 => Load {
            cpu_cores: mpx * m.x265_cores_per_mpx * cpu,
            ..Load::default()
        },
    }
}

/// Carga estimada de um canal.
#[must_use]
pub fn estimate(spec: &ChannelSpec, hw: &Hardware, m: &CostModel) -> Load {
    let v = &spec.config.video;
    let mut load = Load {
        cpu_cores: m.channel_base_cores,
        ..Load::default()
    };
    let has_ip_output = spec
        .outputs
        .iter()
        .any(|o| !matches!(o.kind, OutputKind::Sdi { .. } | OutputKind::Hls { .. }));

    // decodificação da entrada IP (decoder e transcoder); a resolução é estimada pela configuração
    if spec.channel_type != ChannelType::Encoder {
        load = load
            + if hw.gpu.is_some() {
                Load {
                    cpu_cores: m.nvdec_session_cores,
                    nvenc_sessions: 0,
                    nvdec_sessions: 1,
                }
            } else {
                Load {
                    cpu_cores: mpx_per_s(v) * m.cpu_decode_cores_per_mpx,
                    ..Load::default()
                }
            };
    }

    // codificação principal: encoder e transcoder sempre; decoder só se tiver saída IP
    if spec.channel_type != ChannelType::Decoder || has_ip_output {
        load = load
            + encode_load(
                resolve_encoder(v, hw),
                mpx_per_s(v),
                m,
                v.cpu_usage.cost_factor(),
            );
        load.cpu_cores += m.audio_track_cores
            * f64::from(u8::try_from(spec.config.audio.len()).unwrap_or(u8::MAX));
    }

    // programa 1seg: sempre no x264 (processador), mais um áudio
    if let Some(o) = &spec.config.oneseg {
        let ov = VideoConfig {
            width: o.width,
            height: o.height,
            scan: Scan::Progressive,
            ..v.clone()
        };
        load = load + encode_load(Encoder::X264, mpx_per_s(&ov), m, ov.cpu_usage.cost_factor());
        load.cpu_cores += m.audio_track_cores;
    }

    for o in &spec.outputs {
        match &o.kind {
            OutputKind::Hls { hls } => {
                for r in &hls.renditions {
                    let rv = VideoConfig {
                        width: r.width,
                        height: r.height,
                        scan: Scan::Progressive,
                        ..v.clone()
                    };
                    let e = if hw.gpu.is_some() {
                        Encoder::Nvenc
                    } else {
                        resolve_encoder(&rv, hw)
                    };
                    load = load + encode_load(e, mpx_per_s(&rv), m, rv.cpu_usage.cost_factor());
                }
            }
            OutputKind::Sdi { .. } => load.cpu_cores += m.sdi_output_cores,
            _ => {}
        }
    }
    load
}

/// Verifica se cabe mais um canal.
///
/// # Errors
/// [`CapacityError`] com o recurso que estourou.
pub fn check(current: Load, new: Load, hw: &Hardware) -> Result<(), CapacityError> {
    let cpu_limit = hw.cpu_cores * MAX_CPU_FRACTION;
    if current.cpu_cores + new.cpu_cores > cpu_limit {
        return Err(CapacityError {
            resource: "cpu",
            used: current.cpu_cores,
            needed: new.cpu_cores,
            limit: cpu_limit,
            message: format!(
                "CPU insuficiente: o canal precisa de ~{} núcleos, há {} em uso e o limite é {} ({}% de {:.0})",
                br1(new.cpu_cores),
                br1(current.cpu_cores),
                br1(cpu_limit),
                (MAX_CPU_FRACTION * 100.0).round(),
                hw.cpu_cores
            ),
        });
    }
    if new.nvenc_sessions > 0 || new.nvdec_sessions > 0 {
        let Some(gpu) = &hw.gpu else {
            return Err(CapacityError {
                resource: "nvenc_sessions",
                used: 0.0,
                needed: f64::from(new.nvenc_sessions),
                limit: 0.0,
                message: "Este canal usa a GPU, mas nenhuma GPU NVIDIA foi detectada".into(),
            });
        };
        if let Some(max) = gpu.nvenc_max_sessions {
            if current.nvenc_sessions + new.nvenc_sessions > max {
                return Err(CapacityError {
                    resource: "nvenc_sessions",
                    used: f64::from(current.nvenc_sessions),
                    needed: f64::from(new.nvenc_sessions),
                    limit: f64::from(max),
                    message: format!(
                        "Capacidade de GPU esgotada ({} de {max} sessões em uso; o canal precisa de {})",
                        current.nvenc_sessions, new.nvenc_sessions
                    ),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json_outputs: &str, scan: &str, w: u32, h: u32, fps: &str) -> ChannelSpec {
        serde_json::from_str(&format!(
            r#"{{"name": "c", "type": "encoder", "input": {{"kind": "sdi", "sdi_port_id": "decklink:0:0"}},
                "config": {{"video": {{"codec": "h264", "profile": "high", "width": {w}, "height": {h},
                            "scan": "{scan}", "fps": "{fps}", "bitrate_kbps": 12000, "gop_frames": 30}},
                           "audio": [{{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 192, "pid": 258}}],
                           "ts": {{"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257,
                                  "mux_rate_kbps": 14000}}}},
                "outputs": {json_outputs}}}"#
        ))
        .unwrap()
    }

    const HLS3: &str = r#"[{"name": "H", "kind": "hls", "hls": {"renditions": [
        {"width": 1280, "height": 720, "bitrate_kbps": 3000},
        {"width": 854, "height": 480, "bitrate_kbps": 1500},
        {"width": 640, "height": 360, "bitrate_kbps": 800}]}}]"#;

    fn hw(cores: f64, gpu: Option<Gpu>) -> Hardware {
        Hardware {
            cpu_cores: cores,
            gpu,
        }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn pro_gpu(interlaced: bool) -> Option<Gpu> {
        Some(Gpu {
            nvenc_max_sessions: None,
            nvenc_interlaced: interlaced,
        })
    }

    #[test]
    fn auto_usa_cpu_para_1080i_quando_o_nvenc_nao_suporta_entrelacado() {
        let s = spec("[]", "interlaced", 1920, 1080, "30000/1001");
        assert_eq!(
            resolve_encoder(&s.config.video, &hw(24.0, pro_gpu(false))),
            Encoder::X264
        );
        assert_eq!(
            resolve_encoder(&s.config.video, &hw(24.0, pro_gpu(true))),
            Encoder::Nvenc
        );
        assert_eq!(
            resolve_encoder(&s.config.video, &hw(24.0, None)),
            Encoder::X264
        );
    }

    #[test]
    fn auto_usa_nvenc_para_progressivo_com_gpu() {
        let s = spec("[]", "progressive", 1280, 720, "50");
        assert_eq!(
            resolve_encoder(&s.config.video, &hw(24.0, pro_gpu(false))),
            Encoder::Nvenc
        );
    }

    #[test]
    fn encoder_1080i_com_hls_de_3_perfis() {
        let s = spec(HLS3, "interlaced", 1920, 1080, "30000/1001");

        let l = estimate(&s, &hw(24.0, pro_gpu(false)), &CostModel::provisional());

        // x264 1080i: 62,1 Mpx/s × 0,045 ≈ 2,80; 3 NVENC × 0,25; áudio 0,03; base 0,15
        assert_eq!(l.nvenc_sessions, 3);
        assert!((l.cpu_cores - 3.73).abs() < 0.05, "{l:?}");
    }

    #[test]
    fn quatro_canais_1080i_cabem_em_24_nucleos_mas_nao_em_16() {
        let m = CostModel::provisional();
        let s = spec(HLS3, "interlaced", 1920, 1080, "30000/1001");

        for (cores, ok) in [(24.0, true), (16.0, false)] {
            let h = hw(cores, pro_gpu(false));
            let one = estimate(&s, &h, &m);
            let three: Load = std::iter::repeat_n(one, 3).sum();
            assert_eq!(check(three, one, &h).is_ok(), ok, "{cores} núcleos");
        }
    }

    #[test]
    fn limite_de_sessoes_nvenc_e_respeitado() {
        let m = CostModel::provisional();
        let h = hw(
            64.0,
            Some(Gpu {
                nvenc_max_sessions: Some(8),
                nvenc_interlaced: false,
            }),
        );
        let s = spec(HLS3, "interlaced", 1920, 1080, "30000/1001");
        let one = estimate(&s, &h, &m);
        let current = one + one; // 6 sessões

        let err = check(current, one, &h).unwrap_err();

        assert_eq!(err.resource, "nvenc_sessions");
        assert_eq!(
            err.message,
            "Capacidade de GPU esgotada (6 de 8 sessões em uso; o canal precisa de 3)"
        );
    }

    #[test]
    fn canal_que_exige_gpu_sem_gpu_e_recusado() {
        let mut s = spec("[]", "progressive", 1280, 720, "50");
        s.config.video.encoder = EncoderChoice::Nvenc;
        let h = hw(16.0, None);

        let err = check(
            Load::default(),
            estimate(&s, &h, &CostModel::provisional()),
            &h,
        )
        .unwrap_err();

        assert!(err.message.contains("nenhuma GPU"), "{}", err.message);
    }

    #[test]
    fn sem_gpu_tudo_vai_para_a_cpu() {
        let s = spec(HLS3, "progressive", 1280, 720, "50");
        let l = estimate(&s, &hw(16.0, None), &CostModel::provisional());
        assert_eq!(l.nvenc_sessions, 0);
        assert!(l.cpu_cores > 2.0, "{l:?}");
    }

    #[test]
    fn decoder_so_com_saida_sdi_nao_codifica() {
        let mut s = spec(
            r#"[{"name": "SW", "kind": "sdi", "sdi": {"sdi_port_id": "decklink:0:3", "format": "1080i59.94"}}]"#,
            "interlaced",
            1920,
            1080,
            "30000/1001",
        );
        s.channel_type = ChannelType::Decoder;

        let l = estimate(&s, &hw(24.0, pro_gpu(false)), &CostModel::provisional());

        assert_eq!((l.nvenc_sessions, l.nvdec_sessions), (0, 1));
        assert!((l.cpu_cores - 0.45).abs() < 0.01, "{l:?}"); // base + NVDEC + SDI
    }

    #[test]
    fn mensagem_de_cpu_informa_os_numeros() {
        let h = hw(4.0, None);
        let err = check(
            Load {
                cpu_cores: 2.0,
                ..Load::default()
            },
            Load {
                cpu_cores: 1.0,
                ..Load::default()
            },
            &h,
        )
        .unwrap_err();
        assert_eq!(
            err.message,
            "CPU insuficiente: o canal precisa de ~1,0 núcleos, há 2,0 em uso e o limite é 2,8 (70% de 4)"
        );
    }
}
