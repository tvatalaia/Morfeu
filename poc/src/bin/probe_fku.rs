//! Sonda (M9): IDR pedido por evento upstream GstForceKeyUnit com running-time.
use gst::prelude::*;
use std::time::Duration;
fn main() {
    gst::init().unwrap();
    let p = gst::parse::launch("videotestsrc is-live=1 ! video/x-raw,framerate=30/1 ! x264enc name=e tune=zerolatency key-int-max=300 ! fakesink name=s").unwrap().downcast::<gst::Pipeline>().unwrap();
    let s = p.by_name("s").unwrap();
    s.static_pad("sink").unwrap().add_probe(gst::PadProbeType::BUFFER, |_, i| {
        let b = i.buffer().unwrap();
        if !b.flags().contains(gst::BufferFlags::DELTA_UNIT) { println!("keyframe pts={:?}", b.pts()); }
        gst::PadProbeReturn::Ok
    });
    p.set_state(gst::State::Playing).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let rt = p.current_running_time().unwrap();
    let target = rt + gst::ClockTime::from_mseconds(1500);
    println!("now rt={rt:?} target={target:?}");
    let ev = gst::event::CustomUpstream::new(gst::Structure::builder("GstForceKeyUnit").field("running-time", target.nseconds()).field("all-headers", true).field("count", 0u32).build());
    println!("sent: {}", p.by_name("e").unwrap().static_pad("src").unwrap().send_event(ev));
    std::thread::sleep(Duration::from_secs(3));
    p.set_state(gst::State::Null).unwrap();
}
