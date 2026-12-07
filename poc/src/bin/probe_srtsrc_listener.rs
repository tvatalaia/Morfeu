//! Sonda (M7): o srtsrc listener sobrevive à saída do caller?
use gst::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
fn main() {
    gst::init().unwrap();
    let t0 = Instant::now();
    let rx = gst::parse::launch("srtsrc name=r authentication=true uri=\"srt://:9611?mode=listener\" ! fakesink name=f").unwrap().downcast::<gst::Pipeline>().unwrap();
    let n = Arc::new(AtomicU64::new(0));
    let n2 = n.clone();
    rx.by_name("f").unwrap().static_pad("sink").unwrap().add_probe(gst::PadProbeType::BUFFER, move |_, i| { if let Some(b) = i.buffer() { n2.fetch_add(b.size() as u64, Ordering::Relaxed); } gst::PadProbeReturn::Ok });
    rx.set_state(gst::State::Playing).unwrap();
    for round in 0..2 {
        let tx = gst::parse::launch("videotestsrc is-live=1 ! x264enc tune=zerolatency bitrate=500 ! mpegtsmux ! srtsink uri=\"srt://127.0.0.1:9611?mode=caller\" wait-for-connection=false").unwrap().downcast::<gst::Pipeline>().unwrap();
        tx.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        println!("{:>5.2} round {round}: rx bytes {}", t0.elapsed().as_secs_f32(), n.load(Ordering::Relaxed));
        tx.set_state(gst::State::Null).unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Some(m) = rx.bus().unwrap().timed_pop(gst::ClockTime::from_mseconds(100)) {
                match m.view() {
                    gst::MessageView::Eos(_) => println!("{:>5.2} EOS", t0.elapsed().as_secs_f32()),
                    gst::MessageView::Error(e) => println!("{:>5.2} ERROR {}", t0.elapsed().as_secs_f32(), e.error()),
                    gst::MessageView::Warning(e) => println!("{:>5.2} WARN {}", t0.elapsed().as_secs_f32(), e.error()),
                    _ => {}
                }
            }
        }
        println!("{:>5.2} after caller gone: {:?}", t0.elapsed().as_secs_f32(), rx.current_state());
    }
    println!("final bytes {}", n.load(Ordering::Relaxed));
    rx.set_state(gst::State::Null).unwrap();
}
