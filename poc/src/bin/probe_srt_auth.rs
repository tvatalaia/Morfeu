//! Sonda (M6): mensagens de passphrase errada nos dois lados e comportamento de reconexão.
use gst::prelude::*;
use std::time::{Duration, Instant};
fn drain(name: &str, p: &gst::Pipeline, t0: Instant) {
    while let Some(m) = p.bus().unwrap().pop() {
        match m.view() {
            gst::MessageView::Error(e) => println!("{:>6.2} {name} ERROR {} | {:?}", t0.elapsed().as_secs_f32(), e.error(), e.debug()),
            gst::MessageView::Warning(w) => println!("{:>6.2} {name} WARN {}", t0.elapsed().as_secs_f32(), w.error()),
            _ => {}
        }
    }
}
fn main() {
    gst::init().unwrap();
    let t0 = Instant::now();
    let rx = gst::parse::launch("srtsrc name=r authentication=true uri=\"srt://:9558?mode=listener\" passphrase=abcdefghij123 pbkeylen=32 ! fakesink").unwrap().downcast::<gst::Pipeline>().unwrap();
    rx.set_state(gst::State::Playing).unwrap();
    let tx = gst::parse::launch("videotestsrc is-live=1 ! x264enc tune=zerolatency bitrate=500 ! mpegtsmux ! queue leaky=downstream max-size-buffers=64 ! srtsink name=s uri=\"srt://127.0.0.1:9558?mode=caller\" passphrase=wrongpass123 pbkeylen=32 wait-for-connection=false").unwrap().downcast::<gst::Pipeline>().unwrap();
    let r = tx.set_state(gst::State::Playing);
    println!("tx set_state {r:?}");
    for _ in 0..4 { std::thread::sleep(Duration::from_secs(1)); drain("tx", &tx, t0); drain("rx", &rx, t0); }
    tx.set_state(gst::State::Null).unwrap();
    rx.set_state(gst::State::Null).unwrap();
    println!("--- caller sem listener");
    let tx = gst::parse::launch("videotestsrc is-live=1 ! x264enc tune=zerolatency bitrate=500 ! mpegtsmux ! queue leaky=downstream max-size-buffers=64 ! srtsink name=s uri=\"srt://127.0.0.1:9559?mode=caller\" wait-for-connection=false").unwrap().downcast::<gst::Pipeline>().unwrap();
    let r = tx.set_state(gst::State::Playing);
    println!("tx set_state {r:?} {:?}", tx.state(gst::ClockTime::from_seconds(5)));
    for _ in 0..4 { std::thread::sleep(Duration::from_secs(1)); drain("tx", &tx, t0); }
    tx.set_state(gst::State::Null).unwrap();
}
