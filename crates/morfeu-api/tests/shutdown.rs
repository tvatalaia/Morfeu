//! A API em emulação, encerrada por SIGTERM (`kill`, systemd, Docker), leva os workers
//! filhos junto. Antes só o Ctrl+C fazia isso e o `kill` deixava workers órfãos no ar.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::too_many_lines
)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PORT: u16 = 18_190;

fn curl(cookies: &Path, args: &[&str]) -> Value {
    let out = Command::new("curl")
        .args([
            "-s",
            "-b",
            cookies.to_str().unwrap(),
            "-c",
            cookies.to_str().unwrap(),
        ])
        .args(args)
        .output()
        .expect("curl");
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

fn alive(pid: u64) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .unwrap_or_default()
            .contains(") Z ")
}

#[test]
fn sigterm_na_api_em_emulacao_para_os_workers() {
    if Command::new("curl").arg("--version").output().is_err() {
        eprintln!("curl ausente: teste pulado");
        return;
    }
    let d = std::env::temp_dir().join(format!("morfeu-sigterm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("master.key"), [7u8; 32]).unwrap();
    let exe = std::env::current_exe().unwrap();
    let bin_dir = exe.parent().unwrap().parent().unwrap();
    let mut api = Command::new(env!("CARGO_BIN_EXE_morfeu-api"))
        .env("MORFEU_DB_PATH", d.join("morfeu.db"))
        .env("MORFEU_LISTEN", format!("127.0.0.1:{PORT}"))
        .env("MORFEU_INSECURE_COOKIE", "1")
        .env("MORFEU_EMULATION", "1")
        .env("MORFEU_SUPERVISION", "filhos")
        .env("MORFEU_WORKER_BIN", bin_dir.join("morfeu-worker"))
        .env("MORFEU_RUN_DIR", d.join("run"))
        .env("MORFEU_DATA_DIR", d.join("data"))
        .env("MORFEU_MASTER_KEY_PATH", d.join("master.key"))
        .env("MORFEU_LOG", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let b = format!("http://127.0.0.1:{PORT}/api/v1");
    let c = d.join("cookies");
    let j = "Content-Type: application/json";

    let end = Instant::now() + Duration::from_secs(10);
    while curl(&c, &[&format!("http://127.0.0.1:{PORT}/healthz")]).is_null() {
        assert!(Instant::now() < end, "API não subiu");
        thread::sleep(Duration::from_millis(200));
    }
    let admin = json!({"admin": {"username": "john", "display_name": "John", "password": "Correta#Cavalo9"}});
    curl(
        &c,
        &["-H", j, "-d", &admin.to_string(), &format!("{b}/setup")],
    );
    let login = curl(
        &c,
        &[
            "-H",
            j,
            "-d",
            r#"{"username":"john","password":"Correta#Cavalo9"}"#,
            &format!("{b}/auth/login"),
        ],
    );
    let csrf = format!("X-Morfeu-CSRF: {}", login["csrf_token"].as_str().unwrap());
    let ch = json!({
        "name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19_191}}]
    });
    let created = curl(
        &c,
        &[
            "-H",
            j,
            "-H",
            &csrf,
            "-d",
            &ch.to_string(),
            &format!("{b}/channels"),
        ],
    );
    let id = created["id"].as_str().expect("canal criado").to_string();
    curl(
        &c,
        &[
            "-H",
            &csrf,
            "-X",
            "POST",
            &format!("{b}/channels/{id}/actions/start"),
        ],
    );
    let end = Instant::now() + Duration::from_secs(15);
    let pid = loop {
        let s = curl(&c, &[&format!("{b}/channels/{id}/status")]);
        if s["state"] == "on_air" {
            break s["pid"].as_u64().expect("pid do worker");
        }
        assert!(Instant::now() < end, "canal não entrou no ar: {s}");
        thread::sleep(Duration::from_millis(200));
    };
    assert!(alive(pid));

    let st = Command::new("kill")
        .args(["-TERM", &api.id().to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    let end = Instant::now() + Duration::from_secs(10);
    while api.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "API não encerrou com SIGTERM");
        thread::sleep(Duration::from_millis(100));
    }
    let end = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        if Instant::now() >= end {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
            panic!("worker {pid} ficou órfão no ar");
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_dir_all(&d);
}
