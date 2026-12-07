//! Sonda (M6): o sinal caller-connecting do srtsrc recusa por Stream ID/IP?
use gst::prelude::*;
use gio::prelude::*;
use std::time::Duration;
fn main() {
    gst::init().unwrap();
    let rx = gst::parse::launch("srtsrc name=r authentication=true uri=\"srt://:9557?mode=listener\" passphrase=abcdefghij123 pbkeylen=32 ! fakesink").unwrap().downcast::<gst::Pipeline>().unwrap();
    let r = rx.by_name("r").unwrap();
    r.connect("caller-connecting", false, |v| {
        let addr = v[1].get::<gio::SocketAddress>().ok();
        let sid = v[2].get::<Option<String>>().ok().flatten();
        let ip = addr.and_then(|a| a.downcast::<gio::InetSocketAddress>().ok()).map(|a| a.address().to_string());
        println!("connecting ip={ip:?} sid={sid:?}");
        Some((sid.as_deref() == Some("ok")).to_value())
    });
    r.connect("caller-rejected", false, |v| { println!("rejected {:?}", v[2].get::<Option<String>>()); None });
    r.connect("caller-added", false, |_| { println!("added"); None });
    rx.set_state(gst::State::Playing).unwrap();
    for (sid, pw) in [("bad", "abcdefghij123"), ("ok", "wrongpassword1"), ("ok", "abcdefghij123")] {
        let tx = gst::parse::launch(&format!("videotestsrc is-live=1 ! x264enc tune=zerolatency bitrate=500 ! mpegtsmux ! srtsink name=s uri=\"srt://127.0.0.1:9557?mode=caller\" streamid={sid} passphrase={pw} pbkeylen=32 wait-for-connection=false")).unwrap().downcast::<gst::Pipeline>().unwrap();
        tx.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let s: gst::Structure = tx.by_name("s").unwrap().property("stats");
        println!("{sid}/{pw}: sent={:?}", s.get::<i64>("packets-sent").ok());
        while let Some(m) = tx.bus().unwrap().pop() { match m.view() { gst::MessageView::Error(e) => println!("  tx ERROR {}", e.error()), gst::MessageView::Warning(w) => println!("  tx WARN {}", w.error()), _ => {} } }
        while let Some(m) = rx.bus().unwrap().pop() { match m.view() { gst::MessageView::Error(e) => println!("  rx ERROR {}", e.error()), gst::MessageView::Warning(w) => println!("  rx WARN {}", w.error()), _ => {} } }
        tx.set_state(gst::State::Null).unwrap();
        std::thread::sleep(Duration::from_millis(500));
    }
}
