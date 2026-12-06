//! T1.4 — Latência do SRT em loopback, no mesmo processo (mesmo relógio).
//! Casa os quadros pelo PTS do PES dentro do TS: saída do mux (transmissor) × chegada no srtsrc (receptor).
//! Também mede a latência do encoder (entrada x264 → saída h264parse) e do decoder.
//! Uso: poc_srt <segundos> <latencia_srt_ms> [passphrase]
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use gst::prelude::*;

type Times = Arc<Mutex<HashMap<u64, f64>>>;

/// Extrai o PTS (90 kHz) de PES de vídeo (stream_id 0xE0) em pacotes TS alinhados.
fn video_pts(data: &[u8]) -> Vec<u64> {
    let mut out = Vec::new();
    for p in data.chunks_exact(188) {
        if p[0] != 0x47 || p[1] & 0x40 == 0 {
            continue;
        }
        let afc = (p[3] >> 4) & 3;
        if afc & 1 == 0 {
            continue;
        }
        let start = if afc & 2 != 0 { 5 + p[4] as usize } else { 4 };
        if start + 14 > 188 {
            continue;
        }
        let pl = &p[start..];
        if pl[0..3] != [0, 0, 1] || pl[3] != 0xE0 || pl[7] & 0x80 == 0 {
            continue;
        }
        let b = &pl[9..14];
        let pts = (((b[0] as u64 >> 1) & 7) << 30) | ((b[1] as u64) << 22) | ((b[2] as u64 >> 1) << 15) | ((b[3] as u64) << 7) | (b[4] as u64 >> 1);
        out.push(pts);
    }
    out
}

fn ts_probe(el: &gst::Element, pad: &str, times: Times, t0: Instant) {
    el.static_pad(pad).unwrap().add_probe(gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST, move |_, info| {
        let now = t0.elapsed().as_secs_f64();
        let mut record = |buf: &gst::BufferRef| {
            let map = buf.map_readable().unwrap();
            let mut tm = times.lock().unwrap();
            for pts in video_pts(&map) {
                tm.entry(pts).or_insert(now);
            }
        };
        match &info.data {
            Some(gst::PadProbeData::Buffer(b)) => record(b),
            Some(gst::PadProbeData::BufferList(l)) => l.iter().for_each(|b| record(b)),
            _ => {}
        }
        gst::PadProbeReturn::Ok
    });
}

fn pts_probe(el: &gst::Element, pad: &str, times: Times, t0: Instant) {
    el.static_pad(pad).unwrap().add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(pts) = info.buffer().and_then(|b| b.pts()) {
            times.lock().unwrap().entry(pts.nseconds()).or_insert(t0.elapsed().as_secs_f64());
        }
        gst::PadProbeReturn::Ok
    });
}

fn by_rank(m: &HashMap<u64, f64>) -> HashMap<u64, f64> {
    let mut v: Vec<_> = m.iter().collect();
    v.sort_by_key(|(k, _)| **k);
    v.into_iter().enumerate().map(|(i, (_, t))| (i as u64, *t)).collect()
}

fn stats(name: &str, a: &HashMap<u64, f64>, b: &HashMap<u64, f64>) -> Option<(usize, f64, f64, f64)> {
    let mut d: Vec<f64> = a.iter().filter_map(|(k, ta)| b.get(k).map(|tb| (tb - ta) * 1000.0)).collect();
    if d.is_empty() {
        println!("{name}: sem quadros casados");
        return None;
    }
    d.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let med = d[d.len() / 2];
    let p95 = d[(d.len() as f64 * 0.95) as usize - 1];
    let max = *d.last().unwrap();
    println!("{name}: n={} mediana={med:.1} ms p95={p95:.1} ms max={max:.1} ms", d.len());
    Some((d.len(), med, p95, max))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let secs: u64 = args.get(1).context("segundos")?.parse()?;
    let lat: u32 = args.get(2).context("latência SRT")?.parse()?;
    let pass = args.get(3).map(|p| format!("&passphrase={p}&pbkeylen=32")).unwrap_or_default();
    morfeu_poc::init()?;
    let port = 7000 + lat % 1000;

    let tx = gst::parse::launch(&format!(
        "videotestsrc is-live=true pattern=ball ! video/x-raw,width=1280,height=720,framerate=30000/1001 \
         ! identity name=encin ! x264enc tune=zerolatency speed-preset=superfast bitrate=4000 key-int-max=30 bframes=0 \
         ! h264parse config-interval=-1 name=encout ! mpegtsmux name=mux alignment=7 pcr-interval=20 \
         ! srtsink uri=\"srt://:{port}?mode=listener&latency={lat}{pass}\" wait-for-connection=false sync=false"
    ))?.downcast::<gst::Pipeline>().unwrap();
    let rx = gst::parse::launch(&format!(
        "srtsrc name=src uri=\"srt://127.0.0.1:{port}?mode=caller&latency={lat}{pass}\" \
         ! tsdemux ! h264parse ! identity name=decin ! avdec_h264 ! identity name=decout ! fakesink sync=false"
    ))?.downcast::<gst::Pipeline>().unwrap();

    let t0 = Instant::now();
    let (enc_in, enc_out, mux_out, srt_in, dec_in, dec_out): (Times, Times, Times, Times, Times, Times) = Default::default();
    pts_probe(&tx.by_name("encin").unwrap(), "src", enc_in.clone(), t0);
    pts_probe(&tx.by_name("encout").unwrap(), "src", enc_out.clone(), t0);
    ts_probe(&tx.by_name("mux").unwrap(), "src", mux_out.clone(), t0);
    ts_probe(&rx.by_name("src").unwrap(), "src", srt_in.clone(), t0);
    pts_probe(&rx.by_name("decin").unwrap(), "src", dec_in.clone(), t0);
    pts_probe(&rx.by_name("decout").unwrap(), "src", dec_out.clone(), t0);

    tx.set_state(gst::State::Playing)?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    rx.set_state(gst::State::Playing)?;
    std::thread::sleep(std::time::Duration::from_secs(secs));

    for (name, p) in [("rx", &rx), ("tx", &tx)] {
        if let Some(bus) = p.bus() {
            while let Some(m) = bus.pop() {
                if let gst::MessageView::Error(e) = m.view() {
                    println!("erro {name}: {}", e.error());
                }
            }
        }
    }
    rx.set_state(gst::State::Null)?;
    tx.set_state(gst::State::Null)?;

    for (n, m) in [("enc_in", &enc_in), ("enc_out", &enc_out), ("mux_out", &mux_out), ("srt_in", &srt_in)] {
        let m = m.lock().unwrap();
        let mut k: Vec<_> = m.keys().copied().collect();
        k.sort();
        eprintln!("DEBUG {n}: {} entradas, primeiras {:?}", k.len(), &k[..k.len().min(3)]);
    }
    println!("== SRT latência configurada {lat} ms, criptografia={} ==", !pass.is_empty());
    let enc = stats("encoder (entrada x264 → saída h264parse)", &by_rank(&enc_in.lock().unwrap()), &by_rank(&enc_out.lock().unwrap()));
    let mux = stats("mux (saída h264parse → saída mpegtsmux)", &by_rank(&enc_out.lock().unwrap()), &by_rank(&mux_out.lock().unwrap()));
    let net = stats("mux → SRT → chegada no receptor", &mux_out.lock().unwrap(), &srt_in.lock().unwrap());
    let dec = stats("decoder (entrada avdec → saída)", &dec_in.lock().unwrap(), &dec_out.lock().unwrap());
    if let (Some(e), Some(n), Some(d)) = (enc, net, dec) {
        println!("RESULTADO lat={lat} soma_medianas_ms={:.1} (encoder+mux+rede/SRT+decoder; sem demux e sem exibição)", e.1 + mux.map_or(0.0, |m| m.1) + n.1 + d.1);
    }
    Ok(())
}
