//! Canal transcoder de ponta a ponta em emulação (M14, US-12.1): encoder → UDP →
//! transcoder (outra resolução, outro serviço) com legenda e SCTE-35 preservados.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    clippy::too_many_lines
)]

mod common;

use std::process::Command as Proc;
use std::thread;
use std::time::Duration;

use common::*;
use morfeu_core::scte35::{decode, SpliceCommand};
use morfeu_proto::ipc::{Command, Event, SpliceDirection, WorkerMessage};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};
use serde_json::json;

const OUT_SCTE: u16 = 600;

fn sections(ts: &[u8], want: u16) -> Vec<Vec<u8>> {
    packets(ts)
        .filter(|p| pid(p) == want && p[1] & 0x40 != 0)
        .map(|p| {
            let pl = payload(p);
            pl[1 + usize::from(pl[0])..].to_vec()
        })
        .collect()
}

fn idr_pts(ts: &[u8], vpid: u16) -> Vec<u64> {
    let mut out = Vec::new();
    let mut cur: Option<(u64, Vec<u8>)> = None;
    let mut flush = |cur: &mut Option<(u64, Vec<u8>)>| {
        if let Some((pts, es)) = cur.take() {
            if es
                .windows(4)
                .any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1F == 5)
            {
                out.push(pts);
            }
        }
    };
    for p in packets(ts).filter(|p| pid(p) == vpid) {
        let pl = payload(p);
        if p[1] & 0x40 != 0 && pl.len() > 14 && pl[..3] == [0, 0, 1] && pl[7] & 0x80 != 0 {
            flush(&mut cur);
            let b = &pl[9..14];
            let pts = (u64::from(b[0] >> 1) & 0x07) << 30
                | u64::from(b[1]) << 22
                | (u64::from(b[2]) >> 1) << 15
                | u64::from(b[3]) << 7
                | u64::from(b[4]) >> 1;
            cur = Some((pts, pl[9 + usize::from(pl[8])..].to_vec()));
        } else if let Some((_, es)) = cur.as_mut() {
            es.extend_from_slice(pl);
        }
    }
    flush(&mut cur);
    out
}

fn ffmpeg_ok() -> bool {
    Proc::new("ffprobe").arg("-version").output().is_ok()
}

#[test]
fn transcoder_recodifica_e_preserva_legenda_e_scte() {
    let _g = serial();
    let (enc, enc_port) = config("tc-enc", |v| {
        v["spec"]["config"]["ts"]["scte35_pid"] = json!(500);
        v["spec"]["config"]["scte"] = json!({"manual": true, "auto_return": true});
        v["spec"]["config"]["captions"] = json!({"passthrough_608_708": true});
    });
    let (tr, out_port) = config("tc-tr", |v| {
        v["spec"]["type"] = json!("transcoder");
        v["spec"]["input"] = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": 0}});
        v["spec"]["config"]["video"]["width"] = json!(320);
        v["spec"]["config"]["video"]["height"] = json!(180);
        v["spec"]["config"]["video"]["bitrate_kbps"] = json!(600);
        v["spec"]["config"]["ts"]["service_id"] = json!(9);
        v["spec"]["config"]["ts"]["scte35_pid"] = json!(OUT_SCTE);
        v["spec"]["config"]["scte"] = json!({"manual": true, "auto_return": true});
        v["spec"]["config"]["captions"] = json!({"passthrough_608_708": true});
    });
    let mut tr = tr;
    let morfeu_proto::io::Input::Udp { udp, .. } = &mut tr.spec.input else {
        unreachable!()
    };
    udp.port = enc_port;

    let e = runtime::start(&enc).unwrap();
    let mut ce = Ipc::connect(&e.socket);
    assert!(ce.wait_state(ChannelState::OnAir, 10.0));
    let t = runtime::start(&tr).unwrap();
    let mut ct = Ipc::connect(&t.socket);
    assert!(
        ct.wait_state(ChannelState::OnAir, 15.0),
        "transcoder não entrou no ar"
    );
    // a entrada precisa estar chegando (não só o slate)
    assert!(
        ct.until(8.0, |m| matches!(&m.body, WorkerMessage::Event(Event::Metrics(x)) if x.input_present && x.captions_present))
            .is_some(),
        "transcoder sem entrada ou sem legenda"
    );

    let cap = capture(out_port, 10.0);
    thread::sleep(Duration::from_millis(1500));
    ce.send(
        "b1",
        Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: Some(4000),
            event_id: 55,
            preroll_ms: Some(3000),
            auto_return: Some(true),
        },
    );
    assert!(
        ct.until(
            6.0,
            |m| matches!(&m.body, WorkerMessage::Event(Event::Channel { kind, data })
            if kind == "scte35_relayed" && data["event_id"] == 55)
        )
        .is_some(),
        "corte não repassado"
    );
    let ts = cap.join().unwrap();
    t.request_shutdown();
    assert_eq!(t.wait(), Exit::Stopped);
    e.request_shutdown();
    assert_eq!(e.wait(), Exit::Stopped);

    // serviço e PIDs do transcoder
    let prog = program(&ts);
    assert_eq!(prog.number, 9);
    assert!(
        prog.streams.contains(&(0x86, OUT_SCTE)),
        "{:?}",
        prog.streams
    );
    // o break chegou com o mesmo id, duração e PTS num IDR do vídeo recodificado
    let inserts: Vec<_> = sections(&ts, OUT_SCTE)
        .into_iter()
        .filter_map(|s| {
            decode(&s[..3 + ((usize::from(s[1] & 0x0F) << 8) | usize::from(s[2]))]).ok()
        })
        .filter_map(|i| match i.command {
            SpliceCommand::Insert(x) if x.event_id == 55 && x.out_of_network => {
                Some((x, i.pts_adjustment))
            }
            _ => None,
        })
        .collect();
    assert!(!inserts.is_empty(), "sem splice_insert 55 na saída");
    let (ins, adj) = &inserts[0];
    assert_eq!(ins.duration.as_ref().map(|d| d.duration), Some(4000 * 90));
    let pts = (ins.pts_time.unwrap() + adj) & ((1 << 33) - 1);
    // ponto de corte = primeiro quadro com PTS ≥ splice_time (SCTE-35): tem de ser IDR
    let idrs = idr_pts(&ts, prog.pcr_pid);
    assert!(
        idrs.iter().any(|i| *i >= pts && *i - pts < 3003),
        "nenhum IDR no quadro do corte {pts}: {idrs:?}"
    );

    if ffmpeg_ok() {
        let f = std::env::temp_dir().join(format!("morfeu-tc-{}.ts", std::process::id()));
        std::fs::write(&f, &ts).unwrap();
        let probe = Proc::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height",
                "-of",
                "csv=p=0",
            ])
            .arg(&f)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&probe.stdout).contains("320,180"));
        let cc = Proc::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("movie={}[out0+subcc]", f.display()))
            .args(["-map", "0:s", "-f", "srt", "-"])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&f);
        assert!(
            String::from_utf8_lossy(&cc.stdout).contains("MORFEU"),
            "legenda perdida no transcoder"
        );
    }
}

#[test]
fn transcoder_sem_entrada_fica_no_slate() {
    let _g = serial();
    let (mut tr, out_port) = config("tc-slate", |v| {
        v["spec"]["type"] = json!("transcoder");
        v["spec"]["input"] = json!({"kind": "udp", "udp": {"address": "127.0.0.1", "port": 0}});
    });
    let morfeu_proto::io::Input::Udp { udp, .. } = &mut tr.spec.input else {
        unreachable!()
    };
    udp.port = out_port + 1;
    let t = runtime::start(&tr).unwrap();
    let mut ct = Ipc::connect(&t.socket);
    assert!(ct.wait_state(ChannelState::NoInput, 15.0));
    let ts = capture(out_port, 2.0).join().unwrap();
    assert!(ts.len() > 100_000, "sem TS na saída: {} bytes", ts.len());
    t.request_shutdown();
    assert_eq!(t.wait(), Exit::Stopped);
}

/// Processo filho que morre junto com o teste.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Achado no servidor (29/12/2026): canal transcoder **entrelaçado** com entrada SRT caller
/// caía com `live_in: Internal data stream error` — o que chega (progressivo, ou entrelaçado
/// "misto" do `avdec_h264`) não negociava com as caps entrelaçadas do canal. Agora entra no
/// ar com fonte entrelaçada e com fonte progressiva, e a saída sai entrelaçada.
#[test]
fn transcoder_entrelacado_com_srt_caller_entra_no_ar() {
    let _g = serial();
    if !ffmpeg_ok() {
        eprintln!("ffprobe ausente: teste pulado");
        return;
    }
    for (name, interlaced) in [("entrelacada", true), ("progressiva", false)] {
        let port = 9771u16;
        let x264 = if interlaced { "interlaced=true " } else { "" };
        let pipe = format!(
            "videotestsrc is-live=true ! video/x-raw,width=720,height=480,framerate=30000/1001 \
             ! x264enc {x264}tune=zerolatency speed-preset=ultrafast key-int-max=30 ! h264parse \
             ! mpegtsmux name=m alignment=7 \
             ! srtsink uri=srt://:{port}?mode=listener wait-for-connection=false latency=200 \
             audiotestsrc is-live=true ! audio/x-raw,rate=48000,channels=2 ! avenc_aac ! aacparse ! m."
        );
        let _src = Child(
            Proc::new("gst-launch-1.0")
                .args(pipe.split_whitespace())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        thread::sleep(Duration::from_millis(1500));
        let (tr, out_port) = config(&format!("tc-i-{name}"), |v| {
            v["spec"]["type"] = json!("transcoder");
            v["spec"]["input"] = json!({"kind": "srt", "srt": {"mode": "caller",
                "address": "127.0.0.1", "port": port, "latency_ms": 500}});
            v["spec"]["config"]["video"]["width"] = json!(720);
            v["spec"]["config"]["video"]["height"] = json!(480);
            v["spec"]["config"]["video"]["scan"] = json!("interlaced");
        });
        let t = runtime::start(&tr).unwrap();
        let mut ct = Ipc::connect(&t.socket);
        assert!(
            ct.wait_state(ChannelState::OnAir, 15.0),
            "fonte {name}: transcoder entrelaçado não entrou no ar"
        );
        assert!(
            ct.until(
                8.0,
                |m| matches!(&m.body, WorkerMessage::Event(Event::Metrics(x)) if x.input_present)
            )
            .is_some(),
            "fonte {name}: sem entrada"
        );
        let ts = capture(out_port, 3.0).join().unwrap();
        t.request_shutdown();
        assert_eq!(t.wait(), Exit::Stopped, "fonte {name}");
        let file = std::env::temp_dir().join(format!("tc-i-{name}-{}.ts", std::process::id()));
        std::fs::write(&file, &ts).unwrap();
        let out = Proc::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height,field_order",
                "-of",
                "csv=p=0",
            ])
            .arg(&file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        let info = String::from_utf8_lossy(&out.stdout);
        assert!(info.starts_with("720,480,"), "fonte {name}: {info}");
        assert!(
            !info.contains("progressive"),
            "fonte {name}: a saída tem de ser entrelaçada: {info}"
        );
    }
}
