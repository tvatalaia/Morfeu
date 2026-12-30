//! Closed caption no worker (marco M10).
//!
//! - **Entrada:** no servidor, a `decklinkvideosrc` com `output-cc` põe o CEA-608/708
//!   do VANC em cada quadro (`GstVideoCaptionMeta`); na emulação, uma legenda de teste
//!   em *roll-up* entra pelo `cccombiner`.
//! - **Saída no TS:** o x264 (e o NVENC no servidor) grava a legenda como SEI A/53.
//! - **Presença:** quadros com legenda alimentam a métrica `captions_present` e o
//!   alarme `CC_AUSENTE` (T10.3).
//! - **WebVTT:** o HLS decodifica o CC1 e grava um `.vtt` por segmento (T10.2).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use morfeu_core::cea608::{cc_data_triplet, field1_pairs, rollup_line, Decoder, NULL_PAIR};
use morfeu_core::hls::Cue;

use crate::pipeline::{make, BuildError};
use crate::shared::{lock, Shared};

/// O quadro traz legenda CEA-608/708?
#[must_use]
pub fn has_captions(buf: &gst::BufferRef) -> bool {
    buf.iter_meta::<gst_video::VideoCaptionMeta>()
        .next()
        .is_some()
}

/// `cc_data` (CEA-708) de um quadro, se houver.
#[must_use]
pub fn cc_data(buf: &gst::BufferRef) -> Vec<u8> {
    let mut out = Vec::new();
    for m in buf.iter_meta::<gst_video::VideoCaptionMeta>() {
        match m.caption_type() {
            gst_video::VideoCaptionType::Cea708Raw => out.extend_from_slice(m.data()),
            gst_video::VideoCaptionType::Cea608Raw => {
                for p in m.data().chunks_exact(2) {
                    out.extend_from_slice(&[0xFC, p[0], p[1]]);
                }
            }
            _ => {}
        }
    }
    out
}

/// Tira a legenda de um quadro (o congelado não pode repetir a última legenda).
pub fn strip(buf: &mut gst::BufferRef) {
    buf.foreach_meta_mut(|mut meta| {
        if meta.downcast_ref::<gst_video::VideoCaptionMeta>().is_some() {
            std::ops::ControlFlow::Continue(gst::buffer::BufferMetaForeachAction::Remove)
        } else {
            std::ops::ControlFlow::Continue(gst::buffer::BufferMetaForeachAction::Keep)
        }
    });
}

/// Emulação: `cccombiner` com uma legenda de teste a cada 2 s ("MORFEU 12:34:56").
///
/// # Errors
/// Elemento ausente.
pub fn emulated_source(
    pipeline: &gst::Pipeline,
    video: &gst::Element,
    fps: morfeu_proto::config::Rational,
    sh: &Arc<Shared>,
) -> Result<gst::Element, BuildError> {
    let comb = make("cccombiner", "cc_comb")?;
    let src = gst_app::AppSrc::builder()
        .name("cc_src")
        .caps(
            &gst::Caps::builder("closedcaption/x-cea-708")
                .field("format", "cc_data")
                .field(
                    "framerate",
                    gst::Fraction::new(
                        i32::try_from(fps.num).unwrap_or(30),
                        i32::try_from(fps.den).unwrap_or(1),
                    ),
                )
                .build(),
        )
        .is_live(true)
        .format(gst::Format::Time)
        .do_timestamp(true)
        .build();
    pipeline.add_many([&comb, src.upcast_ref()])?;
    video.link(&comb)?;
    let cap_pad = comb
        .request_pad_simple("caption")
        .ok_or_else(|| BuildError::Gst("cccombiner sem pad de legenda".into()))?;
    src.static_pad("src")
        .ok_or_else(|| BuildError::Gst("appsrc sem src".into()))?
        .link(&cap_pad)?;
    let frame = Duration::from_secs_f64(fps.as_f64().recip());
    let sh2 = Arc::clone(sh);
    let h = std::thread::spawn(move || {
        let sh = sh2;
        let mut queue: std::collections::VecDeque<[u8; 2]> = std::collections::VecDeque::new();
        let mut next_line = Instant::now();
        let mut tick = Instant::now();
        while !sh.shutdown.load(Ordering::SeqCst) {
            if Instant::now() >= next_line {
                let t = time::OffsetDateTime::now_utc();
                queue.extend(rollup_line(&format!(
                    "MORFEU {:02}:{:02}:{:02}",
                    t.hour(),
                    t.minute(),
                    t.second()
                )));
                next_line += Duration::from_secs(2);
            }
            let pair = queue.pop_front().unwrap_or(NULL_PAIR);
            let buf = gst::Buffer::from_slice(cc_data_triplet(pair));
            if src.push_buffer(buf).is_err() {
                break;
            }
            tick += frame;
            std::thread::sleep(tick.saturating_duration_since(Instant::now()));
        }
    });
    lock(&sh.side_threads).push(h);
    Ok(comb)
}

/// Presença de legenda (métrica e alarme `CC_AUSENTE`).
#[derive(Debug)]
pub struct Presence {
    last: Mutex<Option<Instant>>,
    /// Segundos sem legenda para alarmar (0 = desligado); muda a quente.
    alarm_after_s: std::sync::atomic::AtomicU32,
    started: Instant,
}

impl Presence {
    /// `absence_alarm_s` = 0 desliga o alarme.
    #[must_use]
    pub fn new(absence_alarm_s: u32) -> Self {
        Self {
            last: Mutex::new(None),
            alarm_after_s: std::sync::atomic::AtomicU32::new(absence_alarm_s),
            started: Instant::now(),
        }
    }

    /// Troca o tempo do alarme com o canal no ar (0 desliga e fecha o alarme aberto).
    pub fn set_alarm(&self, absence_alarm_s: u32, sh: &Shared) {
        self.alarm_after_s.store(absence_alarm_s, Ordering::SeqCst);
        if absence_alarm_s == 0 {
            sh.alarm(
                "CC_AUSENTE",
                None,
                morfeu_core::srt::AlarmChange::Cleared,
                "",
            );
        }
    }

    /// Quadro ao vivo com legenda.
    pub fn seen(&self) {
        *lock(&self.last) = Some(Instant::now());
    }

    /// Legenda nos últimos 2 s.
    #[must_use]
    pub fn present(&self) -> bool {
        lock(&self.last).is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }

    /// Avaliação de 1 em 1 s: só com sinal ao vivo (no slate, legenda ausente é normal).
    pub fn tick(&self, sh: &Shared) {
        use morfeu_core::srt::AlarmChange;
        let secs = self.alarm_after_s.load(Ordering::SeqCst);
        if secs == 0 {
            return;
        }
        let after = Duration::from_secs(u64::from(secs));
        if !sh.input_present.load(Ordering::SeqCst) {
            sh.alarm("CC_AUSENTE", None, AlarmChange::Cleared, "");
            return;
        }
        let since = (*lock(&self.last)).unwrap_or(self.started);
        if since.elapsed() >= after {
            #[allow(clippy::cast_precision_loss)]
            let secs = since.elapsed().as_secs() as f64;
            sh.alarm(
                "CC_AUSENTE",
                None,
                AlarmChange::Raised(secs),
                &format!(
                    "Sinal no ar sem closed caption há mais de {} s",
                    after.as_secs()
                ),
            );
        } else {
            sh.alarm("CC_AUSENTE", None, AlarmChange::Cleared, "");
        }
    }
}

/// Janela em que uma linha que só ganha letras continua na mesma deixa.
const TYPING_NS: u64 = 1_000_000_000;

/// Legendas de uma saída HLS: decodifica o CC1 e acumula as deixas.
#[derive(Debug, Default)]
pub struct VttTrack {
    dec: Decoder,
    /// Texto em tela desde (tempo de execução).
    open: Option<(u64, String)>,
    /// Deixas fechadas.
    pub cues: Vec<Cue>,
}

impl VttTrack {
    /// Quadro do vídeo do HLS, no tempo de execução `rt`.
    pub fn frame(&mut self, rt: u64, cc: &[u8]) {
        for pair in field1_pairs(cc) {
            if let Some(text) = self.dec.feed(pair) {
                // roll-up/paint-on "digitando": a deixa cresce sem virar uma por letra
                if let Some((start, prev)) = &mut self.open {
                    if !prev.is_empty()
                        && text.starts_with(prev.as_str())
                        && rt.saturating_sub(*start) < TYPING_NS
                    {
                        *prev = text;
                        continue;
                    }
                }
                if let Some((start, prev)) = self.open.take() {
                    if !prev.is_empty() && rt > start {
                        self.cues.push(Cue {
                            start,
                            end: rt,
                            text: prev,
                        });
                    }
                }
                self.open = Some((rt, text));
            }
        }
    }

    /// Deixas até `until` (a aberta entra cortada em `until`), descartando as antigas.
    #[must_use]
    pub fn cues_until(&mut self, from: u64, until: u64) -> Vec<Cue> {
        self.cues.retain(|c| c.end > from);
        let mut v = self.cues.clone();
        if let Some((start, text)) = &self.open {
            if !text.is_empty() && *start < until {
                v.push(Cue {
                    start: *start,
                    end: until,
                    text: text.clone(),
                });
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alimenta uma linha de roll-up, um par por quadro (33 ms), a partir de `t0`.
    fn type_line(track: &mut VttTrack, t0: u64, text: &str) -> u64 {
        let mut rt = t0;
        for pair in rollup_line(text) {
            track.frame(rt, &cc_data_triplet(pair));
            rt += 33_000_000;
        }
        rt
    }

    #[test]
    fn roll_up_digitado_vira_uma_deixa_por_linha() {
        let mut t = VttTrack::default();
        let end = type_line(&mut t, 0, "MORFEU 11:19:08");
        let end2 = type_line(&mut t, 2_000_000_000, "MORFEU 11:19:10");
        let cues = t.cues_until(0, end2 + 1_000_000_000);
        assert!(end < 2_000_000_000);
        assert_eq!(cues.len(), 2, "{cues:?}");
        assert_eq!(cues[0].text, "MORFEU 11:19:08");
        assert!(cues[1].text.ends_with("MORFEU 11:19:10"), "{cues:?}");
    }
}
