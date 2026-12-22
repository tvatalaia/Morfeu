//! MPTS de ponta a ponta em emulação (M14, US-2.5): dois encoders → processo MPTS →
//! um TS com dois serviços, PIDs deslocados, taxa constante e serviço mantido quando um
//! membro cai.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::cast_precision_loss)]

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use common::*;
use morfeu_proto::ipc::{Command, WorkerMessage};
use morfeu_proto::mpts::{MptsConfig, MptsMemberConfig, MPTS_CONFIG_VERSION};
use morfeu_proto::state::ChannelState;
use morfeu_worker::runtime::{self, Exit};

fn pat_programs(ts: &[u8]) -> Vec<(u16, u16)> {
    let pat = first_section(ts, 0);
    let len = 3 + ((usize::from(pat[1] & 0x0F) << 8) | usize::from(pat[2]));
    pat[8..len - 4]
        .chunks_exact(4)
        .map(|e| {
            (
                u16::from_be_bytes([e[0], e[1]]),
                (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]),
            )
        })
        .collect()
}

fn count_pid(ts: &[u8], want: u16) -> usize {
    packets(ts).filter(|p| pid(p) == want).count()
}

#[test]
fn dois_canais_num_mpts_com_servico_mantido() {
    let _g = serial();
    let (a, port_a) = config("mpts-a", |_| {});
    let (b, port_b) = config("mpts-b", |_| {});
    let (_, out_port) = config("mpts-out", |_| {});
    let ea = runtime::start(&a).unwrap();
    let eb = runtime::start(&b).unwrap();
    for h in [&ea, &eb] {
        assert!(Ipc::connect(&h.socket).wait_state(ChannelState::OnAir, 10.0));
    }
    let cfg = MptsConfig {
        v: MPTS_CONFIG_VERSION,
        mux_id: "teste".into(),
        tsid: 0x0A0A,
        onid: 1,
        pat_version: 0,
        sdt_version: 0,
        mux_rate_kbps: 5000,
        members: vec![
            MptsMemberConfig {
                channel_id: "a".into(),
                port: port_a,
                pid_offset: 0,
                service_id: 7,
                routes: None,
                service_name: None,
                service_type: 1,
                pmt_version: None,
            },
            MptsMemberConfig {
                channel_id: "b".into(),
                port: port_b,
                pid_offset: 0x100,
                service_id: 8,
                routes: None,
                service_name: None,
                service_type: 1,
                pmt_version: None,
            },
        ],
        output: serde_json::from_value(
            serde_json::json!({"address": "127.0.0.1", "port": out_port}),
        )
        .unwrap(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (s2, c2) = (Arc::clone(&stop), cfg.clone());
    let mux = thread::spawn(move || morfeu_worker::mpts::run(&c2, &s2));
    thread::sleep(Duration::from_secs(1));

    let ts = capture(out_port, 3.0).join().unwrap();
    // PMT dos membros em 4096 (config dos testes): 4096 e 4096 + 0x100
    assert_eq!(pat_programs(&ts), [(7, 4096), (8, 4352)]);
    let pmt_b = first_section(&ts, 4352);
    assert_eq!(&pmt_b[3..5], &[0, 8]);
    assert!(count_pid(&ts, 257) > 100, "vídeo do serviço 7");
    assert!(count_pid(&ts, 257 + 0x100) > 100, "vídeo do serviço 8");
    // taxa constante perto dos 5 Mbit/s (nulos completam)
    let kbps = ts.len() as f64 * 8.0 / 3.0 / 1000.0;
    assert!((4500.0..5500.0).contains(&kbps), "taxa {kbps:.0} kbit/s");
    assert!(count_pid(&ts, 0x1FFF) > 0);
    let report = tr101290(&ts, "mpts");
    // TR 101 290 prioridades 1 e 2 sem erros (PAT, PMT, CC, PCR)
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["priority1"], serde_json::json!({}), "{report}");
    assert_eq!(report["priority2"], serde_json::json!({}), "{report}");

    // o membro A perde a entrada: o serviço dele continua (slate) e o B não sente
    let mut ca = Ipc::connect(&ea.socket);
    ca.send("in0", Command::EmulateInput { present: false });
    assert!(ca.until(5.0, |m| matches!(&m.body, WorkerMessage::Event(morfeu_proto::ipc::Event::State { state, .. }) if *state == ChannelState::NoInput)).is_some());
    let ts = capture(out_port, 2.0).join().unwrap();
    assert!(count_pid(&ts, 257) > 50 && count_pid(&ts, 257 + 0x100) > 50);

    // o membro B para de vez: os dois serviços seguem listados, o A segue no ar
    eb.request_shutdown();
    assert_eq!(eb.wait(), Exit::Stopped);
    let ts = capture(out_port, 2.0).join().unwrap();
    assert_eq!(pat_programs(&ts).len(), 2);
    assert!(
        !first_section(&ts, 4352).is_empty(),
        "PMT do serviço parado sumiu"
    );
    assert!(count_pid(&ts, 257) > 50);
    assert_eq!(count_pid(&ts, 257 + 0x100), 0);

    stop.store(true, Ordering::SeqCst);
    mux.join().unwrap().unwrap();
    ea.request_shutdown();
    assert_eq!(ea.wait(), Exit::Stopped);
}
