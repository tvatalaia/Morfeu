//! Sonda (M10): cccombiner + x264enc grava o CEA-608 como SEI A/53 no H.264?
use gst::prelude::*;

fn par(b: u8) -> u8 { if b.count_ones() % 2 == 0 { b | 0x80 } else { b } }
fn main() {
    gst::init().unwrap();
    let p = gst::parse::launch("videotestsrc num-buffers=150 ! video/x-raw,framerate=30/1,width=320,height=240 ! cccombiner name=c ! x264enc ! h264parse ! mpegtsmux ! filesink location=/tmp/cc.ts appsrc name=cc ! c.caption").unwrap().downcast::<gst::Pipeline>().unwrap();
    let src = p.by_name("cc").unwrap().downcast::<gst_app::AppSrc>().unwrap();
    src.set_caps(Some(&gst::Caps::builder("closedcaption/x-cea-708").field("format", "cc_data").field("framerate", gst::Fraction::new(30, 1)).build()));
    src.set_format(gst::Format::Time);
    // RU2, RU2, CR, CR, PAC (linha 15), texto "MORFEU OK", CR
    let mut pairs: Vec<[u8; 2]> = vec![[0x14, 0x25], [0x14, 0x25], [0x14, 0x2D], [0x14, 0x2D], [0x14, 0x70], [0x14, 0x70]];
    for ch in b"MORFEU OK".chunks(2) { pairs.push([ch[0], *ch.get(1).unwrap_or(&0)]); }
    pairs.push([0x14, 0x2D]); pairs.push([0x14, 0x2D]);
    let p2 = p.clone();
    std::thread::spawn(move || {
        for i in 0..150u64 {
            let pr = pairs.get(i as usize % 60).copied().unwrap_or([0, 0]);
            let data = vec![0xFC, par(pr[0]), par(pr[1])];
            let mut b = gst::Buffer::from_mut_slice(data);
            { let b = b.get_mut().unwrap(); b.set_pts(gst::ClockTime::from_nseconds(i * 1_000_000_000 / 30)); b.set_duration(gst::ClockTime::from_nseconds(1_000_000_000 / 30)); }
            if src.push_buffer(b).is_err() { break; }
        }
        let _ = src.end_of_stream();
        let _ = p2;
    });
    p.set_state(gst::State::Playing).unwrap();
    let bus = p.bus().unwrap();
    for m in bus.iter_timed(gst::ClockTime::from_seconds(20)) {
        match m.view() { gst::MessageView::Eos(_) => break, gst::MessageView::Error(e) => { println!("erro {}", e.error()); break } _ => {} }
    }
    p.set_state(gst::State::Null).unwrap();
}
