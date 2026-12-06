//! Testes de ponta a ponta do worker encoder em modo emulação (marco M4).
//!
//! Cada teste põe um canal no ar de verdade, captura o UDP e confere o TS.
//! Os testes rodam um de cada vez (trava global) para não disputar a CPU.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::cast_precision_loss)]

use std::io::{BufRead, BufReader, Write};
use std::net::UdpSocket;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use morfeu_proto::ipc::{encode_line, Command, Envelope, Event, Reply, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_proto::worker::WorkerConfig;
use morfeu_worker::runtime::{self, Exit, StartError};
use serde_json::json;

static SERIAL: Mutex<()> = Mutex::new(());
static PORT: AtomicU16 = AtomicU16::new(15_100);

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn run_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("morfeu-teste-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Canal 640x360, H.264 1,5 Mbit/s, AAC 128 kbit/s, TS 2 Mbit/s, saída UDP local.
fn config(tag: &str, edit: impl FnOnce(&mut serde_json::Value)) -> (WorkerConfig, u16) {
    let port = PORT.fetch_add(2, Ordering::SeqCst);
    let mut v = json!({
        "v": 1, "channel_id": tag, "emulation": true, "run_dir": run_dir(tag),
        "spec": {"name": tag, "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
          "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 7, "pmt_pid": 4096, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000},
            "input_loss": {"freeze_ms": 500, "then": "slate"}},
          "outputs": [{"id": "udp1", "name": "Local", "kind": "udp", "udp": {"address": "127.0.0.1", "port": port}}]}
    });
    edit(&mut v);
    (serde_json::from_value(v).unwrap(), port)
}

/// Captura o UDP por `secs` segundos numa thread.
fn capture(port: u16, secs: f64) -> thread::JoinHandle<Vec<u8>> {
    let sock = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 65_536];
        while Instant::now() < end {
            if let Ok(n) = sock.recv(&mut buf) {
                out.extend_from_slice(&buf[..n]);
            }
        }
        out
    })
}

/// Roda o verificador TR 101 290 do repositório.
fn tr101290(ts: &[u8], tag: &str) -> serde_json::Value {
    let f = std::env::temp_dir().join(format!("morfeu-{}-{tag}.ts", std::process::id()));
    std::fs::write(&f, ts).unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tr101290.py");
    let out = std::process::Command::new("python3")
        .arg("-I")
        .arg(script)
        .arg(&f)
        .arg("--json")
        .output()
        .expect("python3");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
}

/// Cliente IPC simples.
struct Ipc {
    w: UnixStream,
    r: BufReader<UnixStream>,
}

impl Ipc {
    fn connect(path: &std::path::Path) -> Self {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(s) = UnixStream::connect(path) {
                s.set_read_timeout(Some(Duration::from_millis(300)))
                    .unwrap();
                return Self {
                    r: BufReader::new(s.try_clone().unwrap()),
                    w: s,
                };
            }
            assert!(Instant::now() < deadline, "socket não apareceu");
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn send(&mut self, id: &str, cmd: Command) {
        self.w
            .write_all(&encode_line(&Envelope::new(Some(id.into()), cmd)).unwrap())
            .unwrap();
    }
    /// Lê mensagens até `pred` aceitar uma, ou o prazo vencer.
    fn until(
        &mut self,
        secs: f64,
        mut pred: impl FnMut(&Envelope<WorkerMessage>) -> bool,
    ) -> Option<Envelope<WorkerMessage>> {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        let mut line = String::new();
        while Instant::now() < end {
            line.clear();
            if self.r.read_line(&mut line).is_ok() && !line.is_empty() {
                if let Ok(m) =
                    morfeu_proto::ipc::decode_line::<WorkerMessage>(line.trim_end().as_bytes())
                {
                    if pred(&m) {
                        return Some(m);
                    }
                }
            }
        }
        None
    }
    fn wait_state(&mut self, s: ChannelState, secs: f64) -> bool {
        self.until(
            secs,
            |m| matches!(&m.body, WorkerMessage::Event(Event::State { state, .. }) if *state == s),
        )
        .is_some()
    }
}

// ------------------------------------------------------------ leitura do TS

fn packets(ts: &[u8]) -> impl Iterator<Item = &[u8]> {
    ts.chunks_exact(188).filter(|p| p[0] == 0x47)
}

fn pid(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

fn payload(p: &[u8]) -> &[u8] {
    let afc = (p[3] >> 4) & 3;
    if afc & 1 == 0 {
        return &[];
    }
    let start = if afc & 2 != 0 {
        5 + usize::from(p[4])
    } else {
        4
    };
    if start >= 188 {
        &[]
    } else {
        &p[start..]
    }
}

/// Primeira seção PSI de um PID (cabe num pacote nos nossos testes).
fn first_section(ts: &[u8], want: u16) -> Vec<u8> {
    let p = packets(ts)
        .find(|p| pid(p) == want && p[1] & 0x40 != 0)
        .expect("seção PSI");
    let pl = payload(p);
    let sec = &pl[1 + usize::from(pl[0])..];
    let len = (usize::from(sec[1] & 0x0F) << 8) | usize::from(sec[2]);
    sec[..3 + len].to_vec()
}

struct Program {
    number: u16,
    pmt_pid: u16,
    pcr_pid: u16,
    streams: Vec<(u8, u16)>,
}

fn program(ts: &[u8]) -> Program {
    let pat = first_section(ts, 0);
    let number = (u16::from(pat[8]) << 8) | u16::from(pat[9]);
    let pmt_pid = (u16::from(pat[10] & 0x1F) << 8) | u16::from(pat[11]);
    let pmt = first_section(ts, pmt_pid);
    let pcr_pid = (u16::from(pmt[8] & 0x1F) << 8) | u16::from(pmt[9]);
    let mut i = 12 + ((usize::from(pmt[10] & 0x0F) << 8) | usize::from(pmt[11]));
    let mut streams = Vec::new();
    while i + 5 <= pmt.len() - 4 {
        streams.push((
            pmt[i],
            (u16::from(pmt[i + 1] & 0x1F) << 8) | u16::from(pmt[i + 2]),
        ));
        i += 5 + ((usize::from(pmt[i + 3] & 0x0F) << 8) | usize::from(pmt[i + 4]));
    }
    Program {
        number,
        pmt_pid,
        pcr_pid,
        streams,
    }
}

/// Lê o SPS do H.264: (`profile_idc`, `chroma_format_idc`, `frame_mbs_only_flag`).
fn sps(ts: &[u8], video_pid: u16) -> (u8, u32, u32) {
    let es: Vec<u8> = packets(ts)
        .filter(|p| pid(p) == video_pid)
        .flat_map(payload)
        .copied()
        .collect();
    let pos = es
        .windows(4)
        .position(|w| w[..3] == [0, 0, 1] && w[3] & 0x1F == 7)
        .expect("SPS no vídeo");
    // remove os bytes de prevenção de emulação (00 00 03)
    let mut rbsp = Vec::new();
    let mut zeros = 0;
    for &b in &es[pos + 4..pos + 64] {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
    let mut r = Bits { d: &rbsp, i: 0 };
    let profile = u8::try_from(r.u(8)).unwrap();
    r.u(16); // constraint flags + level
    r.ue(); // seq_parameter_set_id
    let mut chroma = 1;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
        chroma = r.ue();
        if chroma == 3 {
            r.u(1);
        }
        r.ue();
        r.ue();
        r.u(1);
        assert_eq!(
            r.u(1),
            0,
            "matriz de escala no SPS não é tratada neste teste"
        );
    }
    r.ue(); // log2_max_frame_num
    match r.ue() {
        0 => {
            r.ue();
        }
        2 => {}
        t => panic!("pic_order_cnt_type {t} não tratado"),
    }
    r.ue(); // max_num_ref_frames
    r.u(1);
    r.ue();
    r.ue();
    let frame_mbs_only = r.u(1);
    (profile, chroma, frame_mbs_only)
}

struct Bits<'a> {
    d: &'a [u8],
    i: usize,
}

impl Bits<'_> {
    fn u(&mut self, n: usize) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | u32::from((self.d[self.i / 8] >> (7 - self.i % 8)) & 1);
            self.i += 1;
        }
        v
    }
    fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while self.u(1) == 0 {
            zeros += 1;
        }
        (1 << zeros) - 1 + self.u(zeros)
    }
}

/// Põe no ar, captura `secs` e encerra; devolve o TS recebido.
fn run_and_capture(cfg: &WorkerConfig, port: u16, warmup: f64, secs: f64) -> Vec<u8> {
    let h = runtime::start(cfg).unwrap();
    thread::sleep(Duration::from_secs_f64(warmup));
    let cap = capture(port, secs);
    let ts = cap.join().unwrap();
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
    ts
}

// ------------------------------------------------------------ testes

#[test]
fn canal_no_ar_gera_ts_conforme_com_programa_e_pids_configurados() {
    let _g = serial();
    let (cfg, port) = config("conforme", |_| {});

    let ts = run_and_capture(&cfg, port, 1.0, 6.0);

    let r = tr101290(&ts, "conforme");
    assert_eq!(r["ok"], true, "{r:#}");
    let p = program(&ts);
    assert_eq!(p.number, 7);
    assert_eq!(p.pmt_pid, 4096);
    assert_eq!(p.pcr_pid, 257);
    assert_eq!(
        p.streams,
        vec![(0x1B, 257), (0x0F, 258)],
        "H.264 no 257 e AAC no 258"
    );
}

#[test]
fn video_sai_em_high_4_2_0_progressivo() {
    let _g = serial();
    let (cfg, port) = config("perfil", |_| {});
    let ts = run_and_capture(&cfg, port, 1.0, 3.0);
    assert_eq!(
        sps(&ts, 257),
        (100, 1, 1),
        "High (100), 4:2:0 (1), progressivo (1)"
    );
}

#[test]
fn entrelacado_480i_sai_codificado_por_campos_e_conforme() {
    let _g = serial();
    let (cfg, port) = config("entrelacado", |v| {
        let video = &mut v["spec"]["config"]["video"];
        video["width"] = json!(720);
        video["height"] = json!(480);
        video["scan"] = json!("interlaced");
    });
    let ts = run_and_capture(&cfg, port, 1.0, 4.0);
    assert_eq!(
        sps(&ts, 257),
        (100, 1, 0),
        "frame_mbs_only_flag = 0: codificação entrelaçada"
    );
    assert_eq!(tr101290(&ts, "entrelacado")["ok"], true);
}

#[test]
fn taxa_do_ts_e_constante() {
    let _g = serial();
    let (cfg, port) = config("cbr", |_| {});
    let ts = run_and_capture(&cfg, port, 1.0, 6.0);
    let r = tr101290(&ts, "cbr");
    let dur = r["duration_s"].as_f64().unwrap();
    let kbps = r["packets"].as_f64().unwrap() * 188.0 * 8.0 / dur / 1000.0;
    assert!(
        (kbps - 2000.0).abs() < 2000.0 * 0.02,
        "taxa medida {kbps:.1} kbit/s"
    );
}

#[test]
fn ipc_responde_ping_e_publica_estado_e_metricas() {
    let _g = serial();
    let (cfg, port) = config("ipc", |_| {});
    let sock = UdpSocket::bind(("127.0.0.1", port)).unwrap(); // evita ICMP de porta fechada
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);

    assert!(c.wait_state(ChannelState::OnAir, 5.0), "não entrou no ar");
    c.send("p1", Command::Ping);
    let pong = c
        .until(2.0, |m| m.id.as_deref() == Some("p1"))
        .expect("pong");
    assert_eq!(pong.body, WorkerMessage::Reply(Reply::Pong));

    // a 2ª métrica já tem um período inteiro de medição
    let mut seen = 0;
    let m = c
        .until(4.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_))) && {
                seen += 1;
                seen == 2
            }
        })
        .expect("métricas");
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert!((m.fps - 29.97).abs() < 3.0, "fps {}", m.fps);
    assert!(m.input_present);
    let out = &m.outputs["udp1"];
    assert!(
        (out.bitrate_kbps - 2000.0).abs() < 300.0,
        "saída {} kbit/s",
        out.bitrate_kbps
    );
    assert!(
        m.audio_peak_dbfs[0] > -30.0 && m.audio_peak_dbfs[0] < 0.0,
        "pico {}",
        m.audio_peak_dbfs[0]
    );

    c.send(
        "x",
        Command::Splice {
            direction: morfeu_proto::ipc::SpliceDirection::Out,
            duration_ms: None,
            event_id: 1,
        },
    );
    let r = c.until(2.0, |m| m.id.as_deref() == Some("x")).unwrap();
    assert!(
        matches!(r.body, WorkerMessage::Reply(Reply::Error { ref code, .. }) if code == "NOT_IMPLEMENTED")
    );

    c.send("s", Command::Shutdown);
    assert_eq!(h.wait(), Exit::Stopped);
    assert!(
        !cfg.socket_path().exists(),
        "socket removido no encerramento"
    );
    drop(sock);
}

#[test]
fn queda_de_entrada_congela_vai_para_o_slate_e_volta_sem_quebrar_o_ts() {
    let _g = serial();
    let (cfg, port) = config("queda", |_| {});
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 5.0));

    let cap = capture(port, 5.0);
    thread::sleep(Duration::from_millis(500));
    let t0 = Instant::now();
    c.send("q", Command::EmulateInput { present: false });
    assert!(
        c.wait_state(ChannelState::NoInput, 2.0),
        "não detectou a queda"
    );
    let to_no_input = t0.elapsed();
    thread::sleep(Duration::from_secs(2)); // congelamento (500 ms) e depois slate
    let t1 = Instant::now();
    c.send("v", Command::EmulateInput { present: true });
    assert!(c.wait_state(ChannelState::OnAir, 2.0), "não voltou");
    let back = t1.elapsed();
    let ts = cap.join().unwrap();

    assert!(
        to_no_input < Duration::from_secs(1),
        "troca em {to_no_input:?} (meta ≤ 1 s)"
    );
    assert!(back < Duration::from_millis(500), "volta em {back:?}");
    let r = tr101290(&ts, "queda");
    assert_eq!(r["ok"], true, "TS quebrou durante a queda: {r:#}");

    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

#[test]
fn miniatura_jpeg_e_gerada_e_atualizada() {
    let _g = serial();
    let (cfg, _) = config("miniatura", |_| {});
    let h = runtime::start(&cfg).unwrap();
    thread::sleep(Duration::from_secs(3));
    let path = cfg.thumbnail_path();
    let a = std::fs::read(&path).expect("miniatura");
    let t_a = std::fs::metadata(&path).unwrap().modified().unwrap();
    thread::sleep(Duration::from_secs(2));
    let t_b = std::fs::metadata(&path).unwrap().modified().unwrap();
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);

    assert_eq!(&a[..2], &[0xFF, 0xD8], "JPEG");
    assert!(a.len() > 500);
    assert!(t_b > t_a, "miniatura não foi atualizada");
}

#[test]
fn configuracoes_ainda_nao_suportadas_dao_erro_claro() {
    let _g = serial();
    let (he, _) = config("heaac", |v| {
        v["spec"]["config"]["audio"][0]["codec"] = json!("he_aac_v1");
    });
    let err = runtime::start(&he).unwrap_err();
    assert!(matches!(err, StartError::Build(_)));
    assert!(err.to_string().contains("fdkaacenc"), "{err}");

    let (dec, _) = config("decoder", |v| v["spec"]["type"] = json!("decoder"));
    assert!(runtime::start(&dec).unwrap_err().to_string().contains("M7"));
}

#[test]
fn saida_ainda_nao_suportada_fica_em_erro_sem_derrubar_o_canal() {
    let _g = serial();
    let (cfg, port) = config("srt", |v| {
        v["spec"]["outputs"].as_array_mut().unwrap().push(json!(
            {"id": "srt1", "name": "SRT", "kind": "srt", "srt": {"mode": "listener", "port": 9999}}));
    });
    let _sock = UdpSocket::bind(("127.0.0.1", port)).unwrap();
    let h = runtime::start(&cfg).unwrap();
    let mut c = Ipc::connect(&h.socket);
    assert!(c.wait_state(ChannelState::OnAir, 5.0));
    let m = c
        .until(3.0, |m| {
            matches!(m.body, WorkerMessage::Event(Event::Metrics(_)))
        })
        .unwrap();
    let WorkerMessage::Event(Event::Metrics(m)) = m.body else {
        unreachable!()
    };
    assert_eq!(
        m.outputs["srt1"].state,
        morfeu_proto::ipc::OutputState::Error
    );
    assert_eq!(
        m.outputs["udp1"].state,
        morfeu_proto::ipc::OutputState::Sending
    );
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
}

/// ADR-006: o mux não pode travar em nenhuma combinação permitida pela validação.
#[test]
fn matriz_do_mux_adr006_nao_trava_e_gera_ts_conforme() {
    let _g = serial();
    for (i, (video, mux)) in [(800u32, 1100u32), (1500, 1900), (3000, 3600), (4000, 4700)]
        .into_iter()
        .enumerate()
    {
        let tag = format!("matriz{i}");
        let (cfg, port) = config(&tag, |v| {
            v["spec"]["config"]["video"]["bitrate_kbps"] = json!(video);
            v["spec"]["config"]["ts"]["mux_rate_kbps"] = json!(mux);
            v["spec"]["config"]["audio"] = json!([]);
        });
        assert!(
            morfeu_core::validation::validate_channel(&cfg.spec).is_ok(),
            "{video}/{mux} deveria ser válido"
        );
        let ts = run_and_capture(&cfg, port, 0.8, 2.5);
        let r = tr101290(&ts, &tag);
        assert_eq!(r["ok"], true, "vídeo {video} / mux {mux}: {r:#}");
    }
}

#[test]
fn elementos_de_emulacao_estao_instalados() {
    let report = morfeu_worker::check_elements(morfeu_worker::REQUIRED_EMULATION).unwrap();
    assert!(report.missing.is_empty(), "ausentes: {:?}", report.missing);
}

#[test]
fn pipeline_sintetico_termina_com_eos() {
    morfeu_worker::run_smoke_pipeline(30).unwrap();
}
