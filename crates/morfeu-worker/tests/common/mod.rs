//! Ajudantes dos testes de ponta a ponta do worker (emulação).
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_precision_loss
)]

use std::io::{BufRead, BufReader, Write};
use std::net::UdpSocket;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use morfeu_proto::ipc::{encode_line, Command, Envelope, Event, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_proto::worker::WorkerConfig;
use morfeu_worker::runtime::{self, Exit};
use serde_json::json;

pub static SERIAL: Mutex<()> = Mutex::new(());
pub static PORT: AtomicU16 = AtomicU16::new(15_100);

pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn run_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("morfeu-teste-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Canal 640x360, H.264 1,5 Mbit/s, AAC 128 kbit/s, TS 2 Mbit/s, saída UDP local.
pub fn config(tag: &str, edit: impl FnOnce(&mut serde_json::Value)) -> (WorkerConfig, u16) {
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
pub fn capture(port: u16, secs: f64) -> thread::JoinHandle<Vec<u8>> {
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
pub fn tr101290(ts: &[u8], tag: &str) -> serde_json::Value {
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
pub struct Ipc {
    pub w: UnixStream,
    pub r: BufReader<UnixStream>,
}

impl Ipc {
    pub fn connect(path: &std::path::Path) -> Self {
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
    pub fn send(&mut self, id: &str, cmd: Command) {
        self.w
            .write_all(&encode_line(&Envelope::new(Some(id.into()), cmd)).unwrap())
            .unwrap();
    }
    /// Lê mensagens até `pred` aceitar uma, ou o prazo vencer.
    pub fn until(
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
    pub fn wait_state(&mut self, s: ChannelState, secs: f64) -> bool {
        self.until(
            secs,
            |m| matches!(&m.body, WorkerMessage::Event(Event::State { state, .. }) if *state == s),
        )
        .is_some()
    }
}

// ------------------------------------------------------------ leitura do TS

pub fn packets(ts: &[u8]) -> impl Iterator<Item = &[u8]> {
    ts.chunks_exact(188).filter(|p| p[0] == 0x47)
}

pub fn pid(p: &[u8]) -> u16 {
    (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2])
}

pub fn payload(p: &[u8]) -> &[u8] {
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
pub fn first_section(ts: &[u8], want: u16) -> Vec<u8> {
    let p = packets(ts)
        .find(|p| pid(p) == want && p[1] & 0x40 != 0)
        .expect("seção PSI");
    let pl = payload(p);
    let sec = &pl[1 + usize::from(pl[0])..];
    let len = (usize::from(sec[1] & 0x0F) << 8) | usize::from(sec[2]);
    sec[..3 + len].to_vec()
}

pub struct Program {
    pub number: u16,
    pub pmt_pid: u16,
    pub pcr_pid: u16,
    pub streams: Vec<(u8, u16)>,
}

pub fn program(ts: &[u8]) -> Program {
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
pub fn sps(ts: &[u8], video_pid: u16) -> (u8, u32, u32) {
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

pub struct Bits<'a> {
    d: &'a [u8],
    i: usize,
}

impl Bits<'_> {
    pub fn u(&mut self, n: usize) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | u32::from((self.d[self.i / 8] >> (7 - self.i % 8)) & 1);
            self.i += 1;
        }
        v
    }
    pub fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while self.u(1) == 0 {
            zeros += 1;
        }
        (1 << zeros) - 1 + self.u(zeros)
    }
}

/// Põe no ar, captura `secs` e encerra; devolve o TS recebido.
pub fn run_and_capture(cfg: &WorkerConfig, port: u16, warmup: f64, secs: f64) -> Vec<u8> {
    let h = runtime::start(cfg).unwrap();
    thread::sleep(Duration::from_secs_f64(warmup));
    let cap = capture(port, secs);
    let ts = cap.join().unwrap();
    h.request_shutdown();
    assert_eq!(h.wait(), Exit::Stopped);
    ts
}
