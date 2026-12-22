//! Perfil ISDB-Tb de ponta a ponta (ADR-007): o canal sai como a tabela do mux Hitachi.
//!
//! Põe no ar o serviço HD do backup (`docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml`) e
//! confere com `scripts/qa/confere_isdb.py`: PMT (PIDs, `stream_type`, component tags), PCR no
//! PID 768, todo quadro de áudio em LATM e a legenda ABNT no PID 278. Também passa no TR 101 290.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::PathBuf;

use common::*;
use serde_json::json;

fn hitachi_hd(v: &mut serde_json::Value) {
    let c = &mut v["spec"]["config"];
    c["video"]["bitrate_kbps"] = json!(1000);
    c["audio"] = json!((0..4)
        .map(
            |i| json!({"pairs": [i + 1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por",
                        "pid": 274 + i, "component_tag": 0x10 + i})
        )
        .collect::<Vec<_>>());
    c["ts"] = json!({"tsid": 2305, "onid": 2305, "service_id": 8224, "pmt_pid": 257, "pcr_pid": 768,
                     "video_pid": 273, "mux_rate_kbps": 2600, "isdb_tb": true, "video_component_tag": 0});
}

#[test]
fn servico_hd_sai_igual_a_tabela_da_hitachi() {
    let _g = serial();
    let (cfg, port) = config("isdb", hitachi_hd);
    let ts = run_and_capture(&cfg, port, 1.5, 6.0);

    let r = tr101290(&ts, "isdb");
    assert_eq!(r["ok"], true, "{r:#}");

    let f = std::env::temp_dir().join(format!("morfeu-{}-isdb.ts", std::process::id()));
    std::fs::write(&f, &ts).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::process::Command::new("python3")
        .arg("-I")
        .arg(root.join("scripts/qa/confere_isdb.py"))
        .arg(root.join("docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml"))
        .arg(&f)
        .output()
        .expect("python3");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("PCR no PID 768"), "{text}");
    assert!(text.contains("PID 277 com"), "{text}");
}

#[test]
fn legenda_do_sdi_sai_em_abnt_no_pid_278() {
    // F5: o CC1 que chega no SDI (aqui, a legenda de teste da emulação) vira legenda ABNT
    let _g = serial();
    let (cfg, port) = config("isdbcc", |v| {
        hitachi_hd(v);
        let c = &mut v["spec"]["config"];
        c["ts"]["caption_pid"] = json!(278);
        c["ts"]["caption_component_tag"] = json!(0x30);
        c["captions"]["passthrough_608_708"] = json!(true);
    });
    let ts = run_and_capture(&cfg, port, 1.5, 7.0);

    let r = tr101290(&ts, "isdbcc");
    assert_eq!(r["ok"], true, "{r:#}");
    let f = std::env::temp_dir().join(format!("morfeu-{}-isdbcc.ts", std::process::id()));
    std::fs::write(&f, &ts).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::process::Command::new("python3")
        .arg("-I")
        .arg(root.join("scripts/qa/confere_isdb.py"))
        .arg(root.join("docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml"))
        .arg(&f)
        .output()
        .expect("python3");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("legenda no PID 278"), "{text}");
    assert!(
        text.contains("MORFEU "),
        "o texto da legenda de teste: {text}"
    );
}

#[test]
fn sem_o_perfil_a_saida_continua_como_antes() {
    // canais que não alimentam a Hitachi não mudam: ADTS (0x0F) e PCR no vídeo
    let _g = serial();
    let (cfg, port) = config("semisdb", |_| {});
    let ts = run_and_capture(&cfg, port, 1.0, 3.0);
    let p = program(&ts);
    assert_eq!(p.pcr_pid, 257);
    assert_eq!(p.streams, vec![(0x1B, 257), (0x0F, 258)]);
}
