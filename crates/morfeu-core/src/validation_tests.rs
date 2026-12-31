//! Testes das validações. Cada caso de borda das US-2.1 a 2.4, 2.2, 3.1, 5.1 e 8.1
//! tem pelo menos um teste.

use super::*;
use morfeu_proto::config::{AudioCodec, AudioTrack, RateControl, Scan, VideoCodec};
use morfeu_proto::io::{
    BissMode, BissSettings, ChannelSpec, HlsSettings, Input, Output, OutputKind, Rendition,
    SdiOutputSettings, SrtMode, UdpSettings,
};
use morfeu_proto::secret::SecretField;

/// Encoder 1080i válido: H.264 12 Mbit/s, AAC 192 kbit/s, TS 14 Mbit/s, saída UDP.
fn encoder() -> ChannelSpec {
    serde_json::from_str(
        r#"{
      "name": "Programa", "type": "encoder",
      "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
      "config": {
        "video": {"codec": "h264", "profile": "high", "width": 1920, "height": 1080,
                  "scan": "interlaced", "fps": "30000/1001", "bitrate_kbps": 12000,
                  "gop_frames": 30, "b_frames": 0, "latency_mode": "low"},
        "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 192, "lang": "por", "pid": 258}],
        "ts": {"service_id": 1, "service_name": "TV Atalaia", "pmt_pid": 256, "pcr_pid": 257,
               "video_pid": 257, "scte35_pid": 500, "mux_rate_kbps": 14000},
        "scte": {"from_scte104": true}
      },
      "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "239.1.1.1", "port": 5000}}]
    }"#,
    )
    .unwrap()
}

fn decoder() -> ChannelSpec {
    let mut s = encoder();
    s.name = "Externa 1".into();
    s.channel_type = ChannelType::Decoder;
    s.input = Input::Srt {
        srt: srt(SrtMode::Listener, ""),
        service_id: None,
        biss: None,
    };
    s.outputs = vec![Output {
        program: morfeu_proto::io::TsProgram::Main,
        id: None,
        name: "Switcher".into(),
        enabled: true,
        kind: OutputKind::Sdi {
            sdi: SdiOutputSettings {
                sdi_port_id: "decklink:0:3".into(),
                format: "1080i59.94".into(),
                genlock: true,
            },
        },
    }];
    s
}

fn srt(mode: SrtMode, address: &str) -> SrtSettings {
    serde_json::from_value(serde_json::json!({
        "mode": mode, "address": address, "port": 9001,
        "passphrase": {"value": "senha-de-teste-1234"}
    }))
    .unwrap()
}

fn output(kind: OutputKind) -> Output {
    Output {
        program: morfeu_proto::io::TsProgram::Main,
        id: None,
        name: "Saída".into(),
        enabled: true,
        kind,
    }
}

fn hls(renditions: &[(u32, u32, u32)]) -> OutputKind {
    OutputKind::Hls {
        hls: HlsSettings {
            segment_s: 4,
            playlist_size: 6,
            webvtt: false,
            renditions: renditions
                .iter()
                .map(|&(width, height, bitrate_kbps)| Rendition {
                    width,
                    height,
                    bitrate_kbps,
                })
                .collect(),
        },
    }
}

fn assert_ok(r: &Report) {
    assert!(r.is_ok(), "esperava sem erros, veio: {:#?}", r.errors);
}

#[track_caller]
fn assert_has(r: &Report, field: &str, code: &str) {
    assert!(
        r.has(field, code),
        "esperava {code} em {field}; veio: {r:#?}"
    );
}

// ------------------------------------------------------------ casos válidos

#[test]
fn encoder_de_referencia_e_valido() {
    assert_ok(&validate_channel(&encoder()));
}

#[test]
fn decoder_de_referencia_e_valido() {
    assert_ok(&validate_channel(&decoder()));
}

// ------------------------------------------------------------ vídeo (US-2.1)

#[test]
fn bitrate_h264_hd_abaixo_de_1_mbit_e_recusado_com_limites() {
    let mut s = encoder();
    s.config.video.bitrate_kbps = 900;

    let r = validate_channel(&s);

    assert_has(&r, "video.bitrate_kbps", "OUT_OF_RANGE");
    let e = r
        .errors
        .iter()
        .find(|e| e.field == "video.bitrate_kbps")
        .unwrap();
    assert_eq!((e.min, e.max), (Some(1000.0), Some(80_000.0)));
    assert_eq!(e.message, "Para H.264 HD, use de 1000 a 80000");
}

#[test]
fn bitrate_acima_de_80_mbit_e_recusado() {
    let mut s = encoder();
    s.config.video.bitrate_kbps = 80_001;
    s.config.ts.mux_rate_kbps = 99_000;
    assert_has(&validate_channel(&s), "video.bitrate_kbps", "OUT_OF_RANGE");
}

#[test]
fn sd_aceita_bitrate_baixo() {
    let mut s = encoder();
    s.config.video.width = 720;
    s.config.video.height = 480;
    s.config.video.bitrate_kbps = 600;
    s.config.ts.mux_rate_kbps = 1200;
    assert_ok(&validate_channel(&s));
}

#[test]
fn entrelacado_exige_h264_e_cadencia_de_tv() {
    let mut s = encoder();
    s.config.video.codec = VideoCodec::Hevc;
    s.config.video.profile = morfeu_proto::config::VideoProfile::Main;
    s.config.video.fps = "60".parse().unwrap();

    let r = validate_channel(&s);

    assert_has(&r, "video.scan", "INCOMPATIBLE");
    assert_has(&r, "video.fps", "INCOMPATIBLE");
}

#[test]
fn nvenc_entrelacado_gera_so_aviso() {
    let mut s = encoder();
    s.config.video.encoder = EncoderChoice::Nvenc;

    let r = validate_channel(&s);

    assert_ok(&r);
    assert_has(&r, "video.encoder", "MAY_BE_UNSUPPORTED");
}

#[test]
fn x264_com_hevc_e_recusado() {
    let mut s = encoder();
    s.config.video.scan = Scan::Progressive;
    s.config.video.codec = VideoCodec::Hevc;
    s.config.video.encoder = EncoderChoice::X264;
    assert_has(&validate_channel(&s), "video.encoder", "INCOMPATIBLE");
}

#[test]
fn baixa_latencia_nao_aceita_b_frames() {
    let mut s = encoder();
    s.config.video.b_frames = 2;
    assert_has(&validate_channel(&s), "video.b_frames", "INCOMPATIBLE");
}

#[test]
fn vbr_com_teto_exige_teto_maior_que_o_bitrate() {
    let mut s = encoder();
    s.config.video.rate_control = RateControl::CappedVbr;
    assert_has(&validate_channel(&s), "video.max_bitrate_kbps", "REQUIRED");

    s.config.video.max_bitrate_kbps = Some(10_000);
    assert_has(
        &validate_channel(&s),
        "video.max_bitrate_kbps",
        "OUT_OF_RANGE",
    );
}

#[test]
fn resolucao_impar_e_taxa_estranha_sao_recusadas() {
    let mut s = encoder();
    s.config.video.scan = Scan::Progressive;
    s.config.video.width = 1281;
    s.config.video.fps = "15".parse().unwrap();

    let r = validate_channel(&s);

    assert_has(&r, "video.width", "INVALID_VALUE");
    assert_has(&r, "video.fps", "INVALID_VALUE");
}

#[test]
fn nivel_mal_formatado_e_recusado() {
    let mut s = encoder();
    s.config.video.level = Some("4.10".into());
    assert_has(&validate_channel(&s), "video.level", "INVALID_VALUE");
}

#[test]
fn gop_longo_em_baixa_latencia_gera_aviso() {
    let mut s = encoder();
    s.config.video.gop_frames = 120;
    let r = validate_channel(&s);
    assert_ok(&r);
    assert_has(&r, "video.gop_frames", "HIGH_LATENCY");
}

// ------------------------------------------------------------ áudio (US-2.2)

#[test]
fn he_aac_v2_a_256_kbit_e_recusado() {
    let mut s = encoder();
    s.config.audio[0].codec = AudioCodec::HeAacV2;
    s.config.audio[0].bitrate_kbps = Some(256);

    let r = validate_channel(&s);

    assert_has(&r, "audio[0].bitrate_kbps", "OUT_OF_RANGE");
}

#[test]
fn he_aac_v2_e_mp2_sao_so_estereo() {
    let mut s = encoder();
    s.config.audio[0] = AudioTrack {
        pairs: vec![1, 2],
        codec: AudioCodec::Mp2,
        bitrate_kbps: Some(192),
        lang: None,
        pid: 258,
        component_tag: None,
    };
    assert_has(&validate_channel(&s), "audio[0].pairs", "TOO_MANY");
}

#[test]
fn passthrough_nao_aceita_bitrate_e_usa_um_par() {
    let mut s = encoder();
    s.config.audio[0].codec = AudioCodec::Passthrough;
    assert_has(
        &validate_channel(&s),
        "audio[0].bitrate_kbps",
        "NOT_ALLOWED",
    );

    s.config.audio[0].bitrate_kbps = None;
    s.config.audio[0].pairs = vec![3, 4];
    assert_has(&validate_channel(&s), "audio[0].pairs", "TOO_MANY");
}

#[test]
fn par_fora_de_1_a_8_idioma_invalido_e_par_repetido() {
    let mut s = encoder();
    s.config.audio[0].pairs = vec![9];
    s.config.audio[0].lang = Some("PT".into());
    let r = validate_channel(&s);
    assert_has(&r, "audio[0].pairs[0]", "OUT_OF_RANGE");
    assert_has(&r, "audio[0].lang", "INVALID_VALUE");

    s.config.audio[0].pairs = vec![1, 1];
    assert_has(&validate_channel(&s), "audio[0].pairs", "DUPLICATE");
}

#[test]
fn mais_de_8_faixas_e_recusado() {
    let mut s = encoder();
    s.config.ts.mux_rate_kbps = 20_000;
    s.config.audio = (0..9)
        .map(|i| AudioTrack {
            pairs: vec![1],
            codec: AudioCodec::AacLc,
            bitrate_kbps: Some(96),
            lang: None,
            pid: 300 + i,
            component_tag: None,
        })
        .collect();
    assert_has(&validate_channel(&s), "audio", "TOO_MANY");
}

#[test]
fn faixa_sem_bitrate_e_sem_par_e_recusada() {
    let mut s = encoder();
    s.config.audio[0].bitrate_kbps = None;
    s.config.audio[0].pairs = vec![];
    let r = validate_channel(&s);
    assert_has(&r, "audio[0].bitrate_kbps", "REQUIRED");
    assert_has(&r, "audio[0].pairs", "REQUIRED");
}

// ------------------------------------------------------------ TS e PIDs (US-2.4)

#[test]
fn pid_duplicado_aponta_o_dono() {
    let mut s = encoder();
    s.config.audio[0].pid = 257;

    let r = validate_channel(&s);

    assert_has(&r, "audio[0].pid", "DUPLICATE_PID");
    let e = r.errors.iter().find(|e| e.code == "DUPLICATE_PID").unwrap();
    assert_eq!(e.message, "PID 257 já usado por o vídeo");
}

#[test]
fn pid_reservado_e_recusado() {
    for pid in [0x0000, 0x0011, 0x001F, 0x1FFF] {
        let mut s = encoder();
        s.config.ts.pmt_pid = pid;
        assert_has(&validate_channel(&s), "ts.pmt_pid", "RESERVED_PID");
    }
}

#[test]
fn pcr_em_pid_de_audio_e_recusado_mas_pid_proprio_e_aceito() {
    let mut s = encoder();
    s.config.ts.pcr_pid = 258;
    assert_has(&validate_channel(&s), "ts.pcr_pid", "INVALID_VALUE");

    s.config.ts.pcr_pid = 0x1F0;
    assert_ok(&validate_channel(&s));
}

#[test]
fn scte_ligado_exige_pid() {
    let mut s = encoder();
    s.config.ts.scte35_pid = None;
    assert_has(&validate_channel(&s), "ts.scte35_pid", "REQUIRED");
}

#[test]
fn bitrate_de_ts_insuficiente_informa_o_minimo() {
    let mut s = encoder();
    s.config.ts.mux_rate_kbps = 13_000;

    let r = validate_channel(&s);

    let e = r
        .errors
        .iter()
        .find(|e| e.code == "MUX_RATE_INSUFFICIENT")
        .unwrap();
    // (12000 + 192) × 1,10 = 13411,2 → 13412 + 50 de tabelas
    assert_eq!(e.min, Some(13_462.0));
    assert!(
        e.message
            .starts_with("Bitrate de TS insuficiente: mínimo 13462"),
        "{}",
        e.message
    );
}

#[test]
fn minimo_do_mux_considera_teto_vbr_e_passthrough() {
    let mut s = encoder();
    s.config.video.rate_control = RateControl::CappedVbr;
    s.config.video.max_bitrate_kbps = Some(15_000);
    s.config.audio[0].codec = AudioCodec::Passthrough;
    s.config.audio[0].bitrate_kbps = None;

    // (15000 + 640) × 1,10 = 17204 → + 50
    assert_eq!(min_mux_rate_kbps(&s.config), 17_254);
}

#[test]
fn service_id_zero_e_nomes_longos_sao_recusados() {
    let mut s = encoder();
    s.config.ts.service_id = 0;
    s.config.ts.provider = "x".repeat(65);
    let r = validate_channel(&s);
    assert_has(&r, "ts.service_id", "OUT_OF_RANGE");
    assert_has(&r, "ts.provider", "TOO_LONG");
}

#[test]
fn pids_sugeridos_nao_conflitam() {
    let p = suggest_pids(3);
    assert_eq!(
        (p.pmt, p.video, p.pcr, p.scte35),
        (0x100, 0x101, 0x101, 0x1F4)
    );
    assert_eq!(p.audio, vec![0x102, 0x103, 0x104]);

    let mut s = encoder();
    s.config.ts.pmt_pid = p.pmt;
    s.config.ts.video_pid = p.video;
    s.config.ts.pcr_pid = p.pcr;
    s.config.ts.scte35_pid = Some(p.scte35);
    s.config.audio[0].pid = p.audio[0];
    assert_ok(&validate_channel(&s));
}

// ------------------------------------------------------------ CC e perda de entrada

#[test]
fn webvtt_exige_repasse_de_cc() {
    let mut s = encoder();
    s.config.captions.webvtt = true;
    assert_has(&validate_channel(&s), "captions.webvtt", "INCOMPATIBLE");
}

#[test]
fn congelamento_acima_de_10_s_e_recusado() {
    let mut s = encoder();
    s.config.input_loss.freeze_ms = 15_000;
    assert_has(
        &validate_channel(&s),
        "input_loss.freeze_ms",
        "OUT_OF_RANGE",
    );
}

// ------------------------------------------------------------ tipo de canal × entrada e saídas

#[test]
fn encoder_com_entrada_ip_e_decoder_com_entrada_sdi_sao_recusados() {
    let mut s = encoder();
    s.input = decoder().input;
    assert_has(&validate_channel(&s), "input.kind", "INCOMPATIBLE");

    let mut d = decoder();
    d.input = Input::Sdi {
        sdi_port_id: "decklink:0:1".into(),
    };
    assert_has(&validate_channel(&d), "input.kind", "INCOMPATIBLE");
}

#[test]
fn porta_sdi_mal_formatada_e_recusada() {
    let mut s = encoder();
    s.input = Input::Sdi {
        sdi_port_id: "sdi1".into(),
    };
    assert_has(&validate_channel(&s), "input.sdi_port_id", "INVALID_VALUE");
}

#[test]
fn decoder_sem_saida_sdi_e_encoder_com_saida_sdi_sao_recusados() {
    let mut d = decoder();
    d.outputs.clear();
    assert_has(&validate_channel(&d), "outputs", "REQUIRED");

    let mut s = encoder();
    s.outputs.push(decoder().outputs[0].clone());
    assert_has(&validate_channel(&s), "outputs[1].kind", "INCOMPATIBLE");
}

#[test]
fn formato_sdi_desconhecido_e_recusado() {
    let mut d = decoder();
    if let OutputKind::Sdi { sdi } = &mut d.outputs[0].kind {
        sdi.format = "1080p60".into();
    }
    assert_has(
        &validate_channel(&d),
        "outputs[0].sdi.format",
        "INVALID_VALUE",
    );
}

#[test]
fn mais_de_6_saidas_e_nomes_repetidos_sao_recusados() {
    let mut s = encoder();
    s.outputs = (0..7)
        .map(|i| {
            let mut o = output(OutputKind::Udp {
                udp: UdpSettings {
                    address: "239.1.1.1".into(),
                    port: 5000 + i,
                    interface: None,
                    ttl: 16,
                },
                biss: None,
            });
            o.name = if i == 6 {
                "saída 0".into()
            } else {
                format!("Saída {i}")
            };
            o
        })
        .collect();

    let r = validate_channel(&s);

    assert_has(&r, "outputs", "TOO_MANY");
    assert_has(&r, "outputs[6].name", "DUPLICATE");
}

// ------------------------------------------------------------ SRT (US-3.1)

#[test]
fn srt_fora_das_faixas() {
    let mut s = encoder();
    let mut cfg = srt(SrtMode::Caller, "200.1.2.3");
    cfg.latency_ms = 10;
    cfg.port = 80;
    cfg.key_length = 20;
    cfg.passphrase = SecretField::with_value("curta");
    s.outputs.push(output(OutputKind::Srt {
        srt: cfg,
        biss: None,
    }));

    let r = validate_channel(&s);

    for (f, c) in [
        ("outputs[1].srt.latency_ms", "OUT_OF_RANGE"),
        ("outputs[1].srt.port", "OUT_OF_RANGE"),
        ("outputs[1].srt.key_length", "INVALID_VALUE"),
        ("outputs[1].srt.passphrase", "OUT_OF_RANGE"),
    ] {
        assert_has(&r, f, c);
    }
}

#[test]
fn passphrase_obrigatoria_em_ponta_exposta() {
    let mut d = decoder();
    if let Input::Srt { srt, .. } = &mut d.input {
        srt.passphrase = SecretField::default();
    }
    assert_has(&validate_channel(&d), "input.srt.passphrase", "REQUIRED");
    // só origens internas: dispensa
    if let Input::Srt { srt, .. } = &mut d.input {
        srt.allowed_sources = vec!["10.0.0.0/8".into()];
    }
    assert_ok(&validate_channel(&d));

    let mut s = encoder();
    let mut cfg = srt(SrtMode::Caller, "200.1.2.3");
    cfg.passphrase = SecretField::default();
    s.outputs.push(output(OutputKind::Srt {
        srt: cfg.clone(),
        biss: None,
    }));
    assert_has(
        &validate_channel(&s),
        "outputs[1].srt.passphrase",
        "REQUIRED",
    );
    cfg.address = "192.168.10.20".into();
    s.outputs[1].kind = OutputKind::Srt {
        srt: cfg,
        biss: None,
    };
    assert_ok(&validate_channel(&s));
}

#[test]
fn srt_caller_exige_endereco() {
    let mut s = encoder();
    s.outputs.push(output(OutputKind::Srt {
        srt: srt(SrtMode::Caller, " "),
        biss: None,
    }));
    assert_has(&validate_channel(&s), "outputs[1].srt.address", "REQUIRED");
}

#[test]
fn passphrase_salva_no_cofre_nao_e_revalidada() {
    let mut s = encoder();
    let mut cfg = srt(SrtMode::Listener, "");
    cfg.passphrase = SecretField::stored("AB12");
    s.outputs.push(output(OutputKind::Srt {
        srt: cfg,
        biss: None,
    }));
    assert_ok(&validate_channel(&s));
}

#[test]
fn lista_de_origens_aceita_ip_e_cidr() {
    let mut d = decoder();
    if let Input::Srt { srt, .. } = &mut d.input {
        srt.allowed_sources = vec![
            "200.1.2.3".into(),
            "10.0.0.0/8".into(),
            "2001:db8::/32".into(),
        ];
    }
    assert_ok(&validate_channel(&d));

    if let Input::Srt { srt, .. } = &mut d.input {
        srt.allowed_sources = vec!["10.0.0.0/33".into(), "rede-da-externa".into()];
    }
    let r = validate_channel(&d);
    assert_has(&r, "input.srt.allowed_sources[0]", "INVALID_VALUE");
    assert_has(&r, "input.srt.allowed_sources[1]", "INVALID_VALUE");
}

#[test]
fn varios_callers_so_em_saida_listener() {
    let mut d = decoder();
    if let Input::Srt { srt, .. } = &mut d.input {
        srt.allow_multiple_callers = true;
    }
    assert_has(
        &validate_channel(&d),
        "input.srt.allow_multiple_callers",
        "NOT_ALLOWED",
    );

    let mut s = encoder();
    let mut cfg = srt(SrtMode::Listener, "");
    cfg.allow_multiple_callers = true;
    s.outputs.push(output(OutputKind::Srt {
        srt: cfg,
        biss: None,
    }));
    assert_ok(&validate_channel(&s));
}

// ------------------------------------------------------------ UDP

#[test]
fn udp_com_endereco_invalido_e_ttl_zero() {
    let mut s = encoder();
    s.outputs[0].kind = OutputKind::Udp {
        udp: UdpSettings {
            address: "239.1.1".into(),
            port: 5000,
            interface: None,
            ttl: 0,
        },
        biss: None,
    };
    let r = validate_channel(&s);
    assert_has(&r, "outputs[0].udp.address", "INVALID_VALUE");
    assert_has(&r, "outputs[0].udp.ttl", "OUT_OF_RANGE");
}

// ------------------------------------------------------------ HLS (US-5.1)

#[test]
fn hls_valido_com_tres_perfis() {
    let mut s = encoder();
    s.outputs.push(output(hls(&[
        (1920, 1080, 6000),
        (1280, 720, 3000),
        (640, 360, 800),
    ])));
    assert_ok(&validate_channel(&s));
}

#[test]
fn hls_perfil_maior_que_a_origem_gera_so_aviso() {
    let mut s = encoder();
    s.config.video.width = 1280;
    s.config.video.height = 720;
    s.config.video.scan = Scan::Progressive;
    s.outputs.push(output(hls(&[(1920, 1080, 6000)])));

    let r = validate_channel(&s);

    assert_ok(&r);
    assert_has(&r, "outputs[1].hls.renditions[0]", "UPSCALE");
}

#[test]
fn hls_sem_perfis_com_cinco_perfis_e_segmento_fora_da_faixa() {
    let mut s = encoder();
    s.outputs.push(output(hls(&[])));
    assert_has(
        &validate_channel(&s),
        "outputs[1].hls.renditions",
        "REQUIRED",
    );

    let mut s = encoder();
    let mut k = hls(&[
        (1920, 1080, 6000),
        (1280, 720, 3000),
        (960, 540, 1800),
        (640, 360, 800),
        (480, 270, 400),
    ]);
    if let OutputKind::Hls { hls } = &mut k {
        hls.segment_s = 12;
    }
    s.outputs.push(output(k));
    let r = validate_channel(&s);
    assert_has(&r, "outputs[1].hls.renditions", "TOO_MANY");
    assert_has(&r, "outputs[1].hls.segment_s", "OUT_OF_RANGE");
}

#[test]
fn hls_com_perfil_repetido_e_webvtt_sem_cc() {
    let mut s = encoder();
    let mut k = hls(&[(1280, 720, 3000), (1280, 720, 3000)]);
    if let OutputKind::Hls { hls } = &mut k {
        hls.webvtt = true;
    }
    s.outputs.push(output(k));
    let r = validate_channel(&s);
    assert_has(&r, "outputs[1].hls.renditions[1]", "DUPLICATE");
    assert_has(&r, "outputs[1].hls.webvtt", "INCOMPATIBLE");
}

// ------------------------------------------------------------ BISS (US-8.1)

#[allow(clippy::unnecessary_wraps)]
fn biss(mode: BissMode, key: &str, id: Option<&str>, pids: Vec<u16>) -> Option<BissSettings> {
    Some(BissSettings {
        mode,
        key: SecretField::with_value(key),
        id: id.map(SecretField::with_value),
        pids,
    })
}

#[test]
fn biss1_aceita_12_hex_e_recusa_outros() {
    let mut s = encoder();
    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = biss(BissMode::Biss1, "A1B2C3D4E5F6", None, vec![]);
    }
    assert_ok(&validate_channel(&s));

    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = biss(BissMode::Biss1, "A1B2C3D4E5FZ", None, vec![]);
    }
    assert_has(
        &validate_channel(&s),
        "outputs[0].biss.key",
        "INVALID_VALUE",
    );
}

#[test]
fn bisse_exige_16_hex_e_id() {
    let mut s = encoder();
    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = biss(BissMode::BissE, "0123456789ABCDEF", None, vec![]);
    }
    assert_has(&validate_channel(&s), "outputs[0].biss.id", "REQUIRED");

    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = biss(
            BissMode::BissE,
            "0123456789ABCDEF",
            Some("00112233445566"),
            vec![],
        );
    }
    assert_ok(&validate_channel(&s));
}

#[test]
fn biss_com_pid_que_nao_e_do_canal_e_recusado() {
    let mut s = encoder();
    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = biss(BissMode::Biss1, "A1B2C3D4E5F6", None, vec![257, 999]);
    }
    assert_has(
        &validate_channel(&s),
        "outputs[0].biss.pids[1]",
        "INVALID_VALUE",
    );
}

#[test]
fn biss_sem_chave_e_recusado() {
    let mut s = encoder();
    if let OutputKind::Udp { biss: b, .. } = &mut s.outputs[0].kind {
        *b = Some(BissSettings {
            mode: BissMode::Biss1,
            key: SecretField::default(),
            id: None,
            pids: vec![],
        });
    }
    assert_has(&validate_channel(&s), "outputs[0].biss.key", "REQUIRED");
}

// ------------------------------------------------------------ geral

#[test]
fn nome_vazio_e_longo_sao_recusados() {
    let mut s = encoder();
    s.name = "  ".into();
    assert_has(&validate_channel(&s), "name", "REQUIRED");
    s.name = "x".repeat(65);
    assert_has(&validate_channel(&s), "name", "TOO_LONG");
}

#[test]
fn todos_os_erros_vem_de_uma_vez() {
    let mut s = encoder();
    s.name.clear();
    s.config.video.bitrate_kbps = 10;
    s.config.audio[0].pid = 1;

    let r = validate_channel(&s);

    assert!(r.errors.len() >= 3, "{:#?}", r.errors);
}

#[test]
fn relatorio_serializa_no_formato_da_api() {
    let mut s = encoder();
    s.config.video.bitrate_kbps = 900;
    let r = validate_channel(&s);

    let json = serde_json::to_value(&r.errors[0]).unwrap();

    assert_eq!(json["field"], "video.bitrate_kbps");
    assert_eq!(json["code"], "OUT_OF_RANGE");
    assert_eq!(json["min"], 1000.0);
    assert!(json.get("severity").is_none());
}

#[test]
fn saidas_sdi_do_decoder_no_mesmo_formato() {
    let mut d = decoder();
    d.outputs.push(Output {
        program: morfeu_proto::io::TsProgram::Main,
        id: None,
        name: "Monitor".into(),
        enabled: true,
        kind: OutputKind::Sdi {
            sdi: SdiOutputSettings {
                sdi_port_id: "decklink:0:2".into(),
                format: "720p59.94".into(),
                genlock: false,
            },
        },
    });
    assert_has(
        &validate_channel(&d),
        "outputs[1].sdi.format",
        "INCOMPATIBLE",
    );
    if let OutputKind::Sdi { sdi } = &mut d.outputs[1].kind {
        sdi.format = "1080i59.94".into();
    }
    assert_ok(&validate_channel(&d));
}

#[test]
fn perfil_isdb_tb_exige_aac_e_component_tags_unicas() {
    // ADR-007: a saída segue a tabela do mux Hitachi
    let mut s = encoder();
    s.config.ts.isdb_tb = true;
    s.config.ts.pcr_pid = 768;
    s.config.ts.video_component_tag = Some(0x00);
    s.config.audio[0].component_tag = Some(0x10);
    assert_ok(&validate_channel(&s));

    // LATM só existe para AAC
    s.config.audio[0].codec = AudioCodec::Mp2;
    assert_has(&validate_channel(&s), "audio[0].codec", "NOT_ISDB");
    s.config.audio[0].codec = AudioCodec::AacLc;

    // tag repetida no mesmo serviço
    s.config.audio[0].component_tag = Some(0x00);
    assert_has(&validate_channel(&s), "audio[0].component_tag", "DUPLICATE");

    // sem o perfil as tags ficam guardadas e não atrapalham
    s.config.ts.isdb_tb = false;
    s.config.audio[0].component_tag = Some(0x00);
    assert_ok(&validate_channel(&s));
}

#[test]
fn legenda_abnt_precisa_do_cc_de_entrada_e_de_pid_e_tag_livres() {
    // ADR-007 / F5: legenda ABNT em PID próprio, gerada do CC1 que chega no SDI
    let mut s = encoder();
    s.config.ts.isdb_tb = true;
    s.config.ts.pcr_pid = 768;
    s.config.ts.video_component_tag = Some(0x00);
    s.config.captions.passthrough_608_708 = true;
    s.config.ts.caption_pid = Some(278);
    s.config.ts.caption_component_tag = Some(0x30);
    assert_ok(&validate_channel(&s));

    // o texto vem do CC da entrada
    s.config.captions.passthrough_608_708 = false;
    assert_has(&validate_channel(&s), "ts.caption_pid", "NEEDS_CC");
    s.config.captions.passthrough_608_708 = true;

    // PID e tag não podem repetir os do vídeo
    s.config.ts.caption_pid = Some(s.config.ts.video_pid);
    assert_has(&validate_channel(&s), "ts.caption_pid", "DUPLICATE_PID");
    s.config.ts.caption_pid = Some(278);
    s.config.ts.caption_component_tag = Some(0x00);
    assert_has(
        &validate_channel(&s),
        "ts.caption_component_tag",
        "DUPLICATE",
    );

    // sem o perfil a legenda ABNT não sai e não é cobrada
    s.config.ts.isdb_tb = false;
    s.config.captions.passthrough_608_708 = false;
    assert_ok(&validate_channel(&s));
}

fn oneseg() -> morfeu_proto::config::OneSegConfig {
    serde_json::from_value(serde_json::json!({
        "video_bitrate_kbps": 289, "audio_bitrate_kbps": 32, "service_id": 8248,
        "pmt_pid": 8136, "video_pid": 641, "pcr_pid": 512, "audio_pid": 643,
        "caption_pid": 530, "mux_rate_kbps": 2000
    }))
    .unwrap()
}

#[test]
fn programa_1seg_de_referencia_e_valido_e_a_saida_pode_escolher() {
    let mut s = encoder();
    s.config.oneseg = Some(oneseg());
    s.config.captions.passthrough_608_708 = true;
    s.outputs[0].program = morfeu_proto::io::TsProgram::Oneseg;
    assert_ok(&validate_channel(&s));
}

#[test]
fn programa_1seg_recusa_pid_do_principal_taxa_curta_e_faixa_inexistente() {
    let mut s = encoder();
    let mut o = oneseg();
    o.video_pid = s.config.ts.video_pid;
    o.mux_rate_kbps = 300;
    o.audio_track = 5;
    o.service_id = s.config.ts.service_id;
    s.config.oneseg = Some(o);
    let r = validate_channel(&s);
    assert_has(&r, "oneseg.video_pid", "DUPLICATE_PID");
    assert_has(&r, "oneseg.mux_rate_kbps", "MUX_RATE_INSUFFICIENT");
    assert_has(&r, "oneseg.audio_track", "INVALID_VALUE");
    assert_has(&r, "oneseg.service_id", "DUPLICATE");
}

#[test]
fn saida_do_1seg_sem_programa_ou_em_hls_e_recusada() {
    let mut s = encoder();
    s.outputs[0].program = morfeu_proto::io::TsProgram::Oneseg;
    assert_has(&validate_channel(&s), "outputs[0].program", "INVALID_VALUE");
    s.config.oneseg = Some(oneseg());
    s.outputs = vec![output(hls(&[(640, 360, 800)]))];
    s.outputs[0].program = morfeu_proto::io::TsProgram::Oneseg;
    assert_has(&validate_channel(&s), "outputs[0].program", "INCOMPATIBLE");
}
