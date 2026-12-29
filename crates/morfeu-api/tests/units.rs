//! Canais como unidades do systemd (ADR-004, T5.14), com um `systemctl` de mentira
//! (`tests/fake-systemd`) que imita a `morfeu-worker@.service` do pacote.
//!
//! O que importa no ar: reiniciar ou atualizar a API **não derruba o canal**; a nova
//! API se reconecta ao mesmo processo. E quando o canal cai, quem o religa é o systemd.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::many_single_char_names
)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PORT: u16 = 18_193;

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

/// API que morre junto com o teste, mesmo se ele falhar no meio.
struct Api(Child);

impl Drop for Api {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Desliga as unidades de mentira no fim (o laço delas é destacado do teste).
struct Units<'a>(&'a Env);

impl Drop for Units<'_> {
    fn drop(&mut self) {
        if let Ok(dir) = std::fs::read_dir(self.0.d.join("systemd")) {
            for e in dir.flatten() {
                self.0
                    .systemctl(&["stop", &e.file_name().to_string_lossy()]);
            }
        }
        let _ = std::fs::remove_dir_all(&self.0.d);
    }
}

struct Env {
    port: u16,
    systemctl: Option<PathBuf>,
    d: PathBuf,
    fake: PathBuf,
    worker: PathBuf,
}

impl Env {
    fn api(&self) -> Api {
        Api(Command::new(env!("CARGO_BIN_EXE_morfeu-api"))
            .env("MORFEU_DB_PATH", self.d.join("morfeu.db"))
            .env("MORFEU_LISTEN", format!("127.0.0.1:{}", self.port))
            .env("MORFEU_INSECURE_COOKIE", "1")
            .env("MORFEU_EMULATION", "1")
            .env("MORFEU_SUPERVISION", "systemd")
            .env(
                "MORFEU_SYSTEMCTL",
                self.systemctl
                    .clone()
                    .unwrap_or_else(|| self.fake.join("systemctl")),
            )
            .env("MORFEU_JOURNALCTL", self.fake.join("journalctl"))
            .env("MORFEU_WORKER_BIN", &self.worker)
            .env("MORFEU_RUN_DIR", self.d.join("run"))
            .env("MORFEU_DATA_DIR", self.d.join("data"))
            .env("MORFEU_MASTER_KEY_PATH", self.d.join("master.key"))
            .env("MORFEU_LOG", "warn")
            .env("FAKE_SYSTEMD_DIR", self.d.join("systemd"))
            .env("FAKE_WORKER_BIN", &self.worker)
            .env("FAKE_RUN_DIR", self.d.join("run"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap())
    }

    fn systemctl(&self, args: &[&str]) -> String {
        let out = Command::new(self.fake.join("systemctl"))
            .args(args)
            .env("FAKE_SYSTEMD_DIR", self.d.join("systemd"))
            .env("FAKE_WORKER_BIN", &self.worker)
            .env("FAKE_RUN_DIR", self.d.join("run"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

fn wait_up(c: &Path, port: u16) {
    let end = Instant::now() + Duration::from_secs(10);
    while curl(c, &[&format!("http://127.0.0.1:{port}/healthz")]).is_null() {
        assert!(Instant::now() < end, "API não subiu");
        thread::sleep(Duration::from_millis(200));
    }
}

fn sigterm(api: &mut Api) {
    let api = &mut api.0;
    assert!(Command::new("kill")
        .args(["-TERM", &api.id().to_string()])
        .status()
        .unwrap()
        .success());
    let end = Instant::now() + Duration::from_secs(10);
    while api.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "API não encerrou com SIGTERM");
        thread::sleep(Duration::from_millis(100));
    }
}

fn wait_state(c: &Path, b: &str, id: &str, want: &str, secs: u64) -> Value {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = curl(c, &[&format!("{b}/channels/{id}/status")]);
        if s["state"] == want {
            return s;
        }
        assert!(Instant::now() < end, "canal não chegou a {want}: {s}");
        thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn canal_segue_no_ar_quando_a_api_reinicia_e_o_systemd_religa_quando_cai() {
    if Command::new("curl").arg("--version").output().is_err()
        || Command::new("setsid").arg("--version").output().is_err()
    {
        eprintln!("curl ou setsid ausente: teste pulado");
        return;
    }
    let d = std::env::temp_dir().join(format!("morfeu-units-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("systemd")).unwrap();
    std::fs::write(d.join("master.key"), [7u8; 32]).unwrap();
    let exe = std::env::current_exe().unwrap();
    let env = Env {
        port: PORT,
        systemctl: None,
        d: d.clone(),
        fake: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-systemd"),
        worker: exe
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("morfeu-worker"),
    };
    let _cleanup = Units(&env);
    let mut api = env.api();
    let b = format!("http://127.0.0.1:{PORT}/api/v1");
    let c = d.join("cookies");
    let j = "Content-Type: application/json";
    wait_up(&c, PORT);
    let admin = json!({"admin": {"username": "john", "display_name": "John", "password": "Correta#Cavalo9"}});
    curl(
        &c,
        &["-H", j, "-d", &admin.to_string(), &format!("{b}/setup")],
    );
    let login = json!({"username": "john", "password": "Correta#Cavalo9"}).to_string();
    let csrf_of = |v: &Value| format!("X-Morfeu-CSRF: {}", v["csrf_token"].as_str().unwrap());
    let csrf = csrf_of(&curl(
        &c,
        &["-H", j, "-d", &login, &format!("{b}/auth/login")],
    ));
    // sem autostart: mesmo assim a API nova tem de reconectar (o canal está no ar)
    let ch = json!({
        "name": "PGM", "type": "encoder", "autostart": false,
        "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19_193}}]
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
    let unit = format!("morfeu-worker@{id}.service");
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
    let pid = wait_state(&c, &b, &id, "on_air", 20)["pid"]
        .as_u64()
        .expect("pid do worker");
    assert!(env
        .systemctl(&["show", &unit])
        .contains("ActiveState=active"));

    // 1) a API para (atualização): o canal segue no ar, no mesmo processo
    sigterm(&mut api);
    thread::sleep(Duration::from_millis(800));
    assert!(alive(pid), "o canal caiu junto com a API");

    // 2) a API volta e se reconecta ao mesmo processo
    let mut api = env.api();
    wait_up(&c, PORT);
    let csrf = csrf_of(&curl(
        &c,
        &["-H", j, "-d", &login, &format!("{b}/auth/login")],
    ));
    let s = wait_state(&c, &b, &id, "on_air", 20);
    assert_eq!(
        s["pid"].as_u64(),
        Some(pid),
        "a API nova religou o canal: {s}"
    );

    // 3) o canal cai: o systemd religa e a API mostra o reinício
    assert!(Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap()
        .success());
    let end = Instant::now() + Duration::from_secs(20);
    let s = loop {
        let s = curl(&c, &[&format!("{b}/channels/{id}/status")]);
        if s["state"] == "on_air" && s["pid"].as_u64().is_some_and(|p| p != pid) {
            break s;
        }
        assert!(Instant::now() < end, "canal não voltou: {s}");
        thread::sleep(Duration::from_millis(150));
    };
    assert!(s["restarts"].as_u64().unwrap() >= 1, "{s}");
    let pid2 = s["pid"].as_u64().unwrap();

    // 4) parar pela API desliga a unidade (o systemd não religa)
    let r = curl(
        &c,
        &[
            "-H",
            j,
            "-H",
            &csrf,
            "-d",
            r#"{"confirm_name":"PGM"}"#,
            &format!("{b}/channels/{id}/actions/stop"),
        ],
    );
    assert!(r.get("code").is_none(), "{r}");
    wait_state(&c, &b, &id, "stopped", 15);
    thread::sleep(Duration::from_millis(1500));
    assert!(!alive(pid2), "o worker continuou no ar depois de parar");
    assert!(env
        .systemctl(&["show", &unit])
        .contains("ActiveState=inactive"));

    // 5) unidade no ar sem estar prevista (canal parado no banco): a API nova desliga
    env.systemctl(&["start", &unit]);
    assert!(env
        .systemctl(&["show", &unit])
        .contains("ActiveState=active"));
    sigterm(&mut api);
    let mut api = env.api();
    wait_up(&c, PORT);
    let end = Instant::now() + Duration::from_secs(10);
    while !env
        .systemctl(&["show", &unit])
        .contains("ActiveState=inactive")
    {
        assert!(Instant::now() < end, "unidade órfã ficou no ar");
        thread::sleep(Duration::from_millis(200));
    }

    sigterm(&mut api);
}

#[test]
fn sem_systemd_o_canal_entra_no_ar_como_processo_filho() {
    if Command::new("curl").arg("--version").output().is_err() {
        eprintln!("curl ausente: teste pulado");
        return;
    }
    let port = PORT + 1;
    let d = std::env::temp_dir().join(format!("morfeu-units-sem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("systemd")).unwrap();
    std::fs::write(d.join("master.key"), [7u8; 32]).unwrap();
    let exe = std::env::current_exe().unwrap();
    let env = Env {
        port,
        systemctl: Some(d.join("nao-existe")),
        d: d.clone(),
        fake: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-systemd"),
        worker: exe
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("morfeu-worker"),
    };
    let _cleanup = Units(&env);
    let mut api = env.api();
    let b = format!("http://127.0.0.1:{port}/api/v1");
    let c = d.join("cookies");
    let j = "Content-Type: application/json";
    wait_up(&c, port);
    let admin = json!({"admin": {"username": "john", "display_name": "John", "password": "Correta#Cavalo9"}});
    curl(
        &c,
        &["-H", j, "-d", &admin.to_string(), &format!("{b}/setup")],
    );
    let login = json!({"username": "john", "password": "Correta#Cavalo9"}).to_string();
    let l = curl(&c, &["-H", j, "-d", &login, &format!("{b}/auth/login")]);
    let csrf = format!("X-Morfeu-CSRF: {}", l["csrf_token"].as_str().unwrap());
    let ch = json!({
        "name": "PGM", "type": "encoder",
        "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {
            "video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
                      "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
        "outputs": []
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
    let pid = wait_state(&c, &b, &id, "on_air", 20)["pid"]
        .as_u64()
        .unwrap();
    assert!(alive(pid));
    // processo filho: para junto com a API
    sigterm(&mut api);
    let end = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        assert!(Instant::now() < end, "worker filho ficou órfão");
        thread::sleep(Duration::from_millis(100));
    }
}
