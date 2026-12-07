//! Sonda (M6): srtsink com auto-reconnect=false em pipeline próprio.
use gst::prelude::*;
use std::time::{Duration, Instant};
fn sub(port: u16, pass: &str) -> (gst::Pipeline, Instant, Result<gst::StateChangeSuccess, gst::StateChangeError>, Duration) {
    let p = gst::parse::launch(&format!("videotestsrc is-live=1 ! x264enc tune=zerolatency bitrate=500 ! mpegtsmux ! srtsink name=s uri=\"srt://127.0.0.1:{port}?mode=caller\" passphrase={pass} pbkeylen=32 wait-for-connection=false auto-reconnect=false sync=false")).unwrap().downcast::<gst::Pipeline>().unwrap();
    let t = Instant::now();
    let r = p.set_state(gst::State::Playing);
    let d = t.elapsed();
    (p, t, r, d)
}
fn wait_err(p: &gst::Pipeline, t: Instant, secs: u64) {
    let bus = p.bus().unwrap();
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Some(m) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match m.view() {
                gst::MessageView::Error(e) => { println!("  {:>5.2}s ERROR {}", t.elapsed().as_secs_f32(), e.error()); return; }
                gst::MessageView::Warning(w) => println!("  {:>5.2}s WARN {}", t.elapsed().as_secs_f32(), w.error()),
                gst::MessageView::StateChanged(s) if m.src().map(|s| s.name() == "s").unwrap_or(false) => println!("  {:>5.2}s state {:?}->{:?}", t.elapsed().as_secs_f32(), s.old(), s.current()),
                _ => {}
            }
        }
    }
    println!("  sem erro em {secs}s");
}
fn main() {
    gst::init().unwrap();
    println!("A) sem listener");
    let (p, t, r, d) = sub(9601, "abcdefghij123"); println!("  set_state {r:?} em {d:?}"); wait_err(&p, t, 6); p.set_state(gst::State::Null).unwrap();
    let rx = gst::parse::launch("srtsrc uri=\"srt://:9602?mode=listener\" passphrase=abcdefghij123 pbkeylen=32 ! fakesink").unwrap().downcast::<gst::Pipeline>().unwrap();
    rx.set_state(gst::State::Playing).unwrap();
    println!("B) passphrase errada");
    let (p, t, r, d) = sub(9602, "wrongpass1234"); println!("  set_state {r:?} em {d:?}"); wait_err(&p, t, 6); p.set_state(gst::State::Null).unwrap();
    println!("C) certa, depois o listener cai");
    let (p, t, r, d) = sub(9602, "abcdefghij123"); println!("  set_state {r:?} em {d:?}");
    std::thread::sleep(Duration::from_secs(2));
    let s: gst::Structure = p.by_name("s").unwrap().property("stats"); println!("  sent {:?}", s.get::<i64>("packets-sent").ok());
    rx.set_state(gst::State::Null).unwrap(); println!("  listener parado em {:?}", t.elapsed());
    wait_err(&p, t, 10); p.set_state(gst::State::Null).unwrap();
}
