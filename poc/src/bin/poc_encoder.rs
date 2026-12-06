//! T1.2 — Encoder sintético → x264 CBR → mpegtsmux CBR → arquivo e UDP.
//! Uso: poc_encoder <segundos> <saida.ts> [largura altura]
use anyhow::{Context, Result};
use gst::prelude::*;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let secs: u64 = args.get(1).context("segundos")?.parse()?;
    let out = args.get(2).context("arquivo de saída")?;
    let w: u32 = args.get(3).map_or(Ok(1280), |s| s.parse())?;
    let h: u32 = args.get(4).map_or(Ok(720), |s| s.parse())?;
    morfeu_poc::init()?;
    let fps = 30000 / 1001;
    let frames = secs * 30000 / 1001;
    let desc = format!(
        "videotestsrc is-live=true pattern=smpte num-buffers={frames} \
           ! video/x-raw,width={w},height={h},framerate=30000/1001 \
           ! x264enc tune=zerolatency speed-preset=superfast bitrate=4000 vbv-buf-capacity=1000 \
             key-int-max=30 bframes=0 option-string=nal-hrd=cbr:force-cfr=1 \
           ! h264parse config-interval=-1 ! queue ! mux. \
         audiotestsrc is-live=true wave=sine freq=1000 num-buffers={abuf} \
           ! audio/x-raw,rate=48000,channels=2 ! audioconvert ! avenc_aac bitrate=128000 \
           ! aacparse ! queue ! mux. \
         mpegtsmux name=mux alignment=7 bitrate=5000000 pcr-interval=35 \
           ! tee name=t \
         t. ! queue ! filesink location={out} \
         t. ! queue ! udpsink host=127.0.0.1 port=5000 sync=false",
        abuf = secs * 48000 / 1024,
    );
    let _ = fps;
    let pipeline = gst::parse::launch(&desc)?.downcast::<gst::Pipeline>().unwrap();
    morfeu_poc::run_until_eos(&pipeline, secs + 30)?;
    println!("ok: {out}");
    Ok(())
}
