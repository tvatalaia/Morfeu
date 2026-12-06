//! T1.3 — Troca para slate com fallbackswitch.
//! A entrada principal "cai" entre 10 s e 20 s (probe descarta buffers).
//! Mede o tempo da queda até a troca e da volta até o retorno.
//! Uso: poc_slate <saida.ts> <timeout_ms>
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use gst::prelude::*;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).context("arquivo de saída")?;
    let timeout_ms: u64 = args.get(2).map_or(Ok(500), |s| s.parse())?;
    morfeu_poc::init()?;
    let caps = "video/x-raw,format=I420,width=1280,height=720,framerate=30000/1001";
    let desc = format!(
        "videotestsrc is-live=true pattern=ball ! {caps} ! identity name=cut ! fs.sink_0 \
         videotestsrc is-live=true pattern=smpte75 ! {caps} ! fs.sink_1 \
         fallbackswitch name=fs timeout={to} immediate-fallback=true \
           ! x264enc tune=zerolatency speed-preset=ultrafast bitrate=3000 key-int-max=30 bframes=0 \
             option-string=nal-hrd=cbr \
           ! h264parse config-interval=-1 ! mpegtsmux alignment=7 bitrate=4000000 pcr-interval=35 \
           ! filesink location={out}",
        to = timeout_ms * 1_000_000
    );
    let pipeline = gst::parse::launch(&desc)?.downcast::<gst::Pipeline>().unwrap();
    let start = Instant::now();
    let events: Arc<Mutex<Vec<(f64, String)>>> = Arc::default();

    // Queda da entrada principal entre 10 s e 20 s
    let cut = pipeline.by_name("cut").context("cut")?;
    let ev = events.clone();
    let down = std::sync::atomic::AtomicBool::new(false);
    cut.static_pad("src").context("pad")?.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        let t = start.elapsed().as_secs_f64();
        let drop = (10.0..20.0).contains(&t);
        if drop != down.swap(drop, std::sync::atomic::Ordering::SeqCst) {
            ev.lock().unwrap().push((t, if drop { "entrada_caiu" } else { "entrada_voltou" }.into()));
        }
        if drop { gst::PadProbeReturn::Drop } else { gst::PadProbeReturn::Ok }
    });

    // Registro da troca de pad ativo
    let fs = pipeline.by_name("fs").context("fs")?;
    let ev = events.clone();
    fs.connect_notify(Some("active-pad"), move |el, _| {
        let pad: Option<gst::Pad> = el.property("active-pad");
        let name = pad.map_or("nenhum".into(), |p| p.name().to_string());
        ev.lock().unwrap().push((start.elapsed().as_secs_f64(), format!("ativo={name}")));
    });

    pipeline.set_state(gst::State::Playing)?;
    std::thread::sleep(std::time::Duration::from_secs(30));
    pipeline.send_event(gst::event::Eos::new());
    let bus = pipeline.bus().context("bus")?;
    let _ = bus.timed_pop_filtered(gst::ClockTime::from_seconds(10), &[gst::MessageType::Eos, gst::MessageType::Error]);
    pipeline.set_state(gst::State::Null)?;

    let ev = events.lock().unwrap();
    for (t, e) in ev.iter() {
        println!("{t:8.3} s  {e}");
    }
    let find = |pred: &dyn Fn(&str) -> bool, after: f64| ev.iter().find(|(t, e)| *t >= after && pred(e)).map(|(t, _)| *t);
    let caiu = find(&|e| e == "entrada_caiu", 0.0).context("sem queda")?;
    let slate = find(&|e| e == "ativo=sink_1", caiu).context("sem troca para slate")?;
    let voltou = find(&|e| e == "entrada_voltou", slate).context("sem volta")?;
    let ao_vivo = find(&|e| e == "ativo=sink_0", voltou).context("sem retorno")?;
    println!("RESULTADO troca_para_slate_ms={:.0} retorno_ms={:.0}", (slate - caiu) * 1000.0, (ao_vivo - voltou) * 1000.0);
    Ok(())
}
