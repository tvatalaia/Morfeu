//! SCTE-35 no worker (marco M9): breaks pedidos pela API (e, no servidor, pelo playout
//! em SCTE-104), inseridos no TS no PID configurado, com IDR forçado no quadro do corte
//! no codificador principal e em toda a escada HLS, e as marcas `CUE-OUT`/`CUE-IN` para
//! as playlists.
//!
//! **Como o PTS bate:** o `mpegtsmux` gera o PTS a partir do tempo de execução mais 1 h
//! ([`morfeu_core::scte35::MUX_PTS_BASE`]). O corte é marcado num tempo de execução
//! futuro (agora + pré-rolagem); os codificadores recebem o pedido de IDR para esse
//! mesmo instante, e a seção leva o PTS correspondente.
//!
//! **Inserção:** a seção vai no lugar de pacotes nulos do TS CBR, depois do mux. Como o
//! mux também manda `splice_null` nesse PID, o contador de continuidade de todos os
//! pacotes do PID é renumerado aqui.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use serde_json::{json, Value};

use morfeu_core::scte35::{
    encode, packetize, running_time_to_pts, BreakDuration, SpliceCommand, SpliceInfo, SpliceInsert,
};
use morfeu_proto::ipc::SpliceDirection;

use crate::shared::{lock, Shared};

/// Pré-rolagem padrão (SCTE 67 recomenda pelo menos 4 s para o equipamento a jusante).
pub const DEFAULT_PREROLL_MS: u32 = 4000;
/// "Imediato" ainda precisa de um quadro que não foi codificado: corte daqui a 200 ms.
const IMMEDIATE_MARGIN_NS: u64 = 200_000_000;

/// Marca para as playlists HLS.
#[derive(Debug, Clone, PartialEq)]
pub enum CueKind {
    /// Início do break.
    Out {
        /// Duração em segundos, se conhecida.
        duration_s: Option<f64>,
    },
    /// Volta ao programa.
    In,
}

/// Marca num tempo de execução.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    /// Tempo de execução do corte (ns).
    pub rt: u64,
    /// Tipo.
    pub kind: CueKind,
}

#[derive(Debug, Clone)]
struct Break {
    event_id: u32,
    out_rt: u64,
    pts: u64,
    duration_ms: Option<u32>,
    auto_return: bool,
}

#[derive(Debug, Default)]
struct Inject {
    sections: VecDeque<Vec<u8>>,
    packets: VecDeque<[u8; 188]>,
    cc: u8,
}

/// Erro de comando de splice (vira `Reply::Error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpliceError {
    /// Código estável.
    pub code: &'static str,
    /// Mensagem.
    pub message: String,
}

/// SCTE-35 de um canal encoder.
#[derive(Debug)]
pub struct Scte {
    pid: u16,
    program_id: u16,
    pipeline: gst::Pipeline,
    default_auto_return: bool,
    inject: Mutex<Inject>,
    current: Mutex<Option<Break>>,
    /// Marcas para o HLS.
    pub cues: Mutex<Vec<Cue>>,
    /// Codificadores que recebem o IDR (o principal e os perfis HLS).
    pub encoders: Mutex<Vec<gst::Element>>,
    /// `splitmuxsink` de cada perfil HLS (corte de segmento no ponto do break).
    pub splitters: Mutex<Vec<gst::Element>>,
}

fn pid_of(p: &[u8]) -> u16 {
    u16::from(p[1] & 0x1F) << 8 | u16::from(p[2])
}

impl Scte {
    /// Novo, para o PID e o programa do canal.
    #[must_use]
    pub fn new(
        pid: u16,
        program_id: u16,
        pipeline: &gst::Pipeline,
        auto_return: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            pid,
            program_id,
            pipeline: pipeline.clone(),
            default_auto_return: auto_return,
            inject: Mutex::default(),
            current: Mutex::new(None),
            cues: Mutex::default(),
            encoders: Mutex::default(),
            splitters: Mutex::default(),
        })
    }

    /// Instala a inserção na saída do mux.
    pub fn install(self: &Arc<Self>, mux: &gst::Element) {
        let me = Arc::clone(self);
        if let Some(pad) = mux.static_pad("src") {
            pad.add_probe(
                gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
                move |_, info| {
                    match &mut info.data {
                        Some(gst::PadProbeData::Buffer(buf)) => me.inject_into(buf),
                        Some(gst::PadProbeData::BufferList(list)) => {
                            list.make_mut().foreach_mut(|mut b, _| {
                                me.inject_into(&mut b);
                                std::ops::ControlFlow::Continue(Some(b))
                            });
                        }
                        _ => {}
                    }
                    gst::PadProbeReturn::Ok
                },
            );
        }
    }

    /// Troca pacotes nulos pelos da seção pendente e renumera o PID do SCTE-35.
    fn inject_into(&self, buf: &mut gst::Buffer) {
        let inj = lock(&self.inject);
        let needs = {
            let Ok(map) = buf.map_readable() else { return };
            let pending = !inj.packets.is_empty() || !inj.sections.is_empty();
            map.chunks_exact(188).any(|p| {
                p[0] == 0x47 && (pid_of(p) == self.pid || (pending && pid_of(p) == 0x1FFF))
            })
        };
        if !needs {
            return;
        }
        drop(inj);
        let b = buf.make_mut();
        let Ok(mut map) = b.map_writable() else {
            return;
        };
        self.rewrite(&mut map);
    }

    fn rewrite(&self, data: &mut [u8]) {
        let mut inj = lock(&self.inject);
        for p in data.chunks_exact_mut(188) {
            if p[0] != 0x47 {
                continue;
            }
            let pid = pid_of(p);
            if pid == self.pid {
                // batimento do próprio mux: segue a nossa numeração
                p[3] = (p[3] & 0xF0) | inj.cc;
                inj.cc = (inj.cc + 1) & 0x0F;
            } else if pid == 0x1FFF {
                if inj.packets.is_empty() {
                    if let Some(sec) = inj.sections.pop_front() {
                        let mut cc = inj.cc;
                        let pk = packetize(&sec, self.pid, &mut cc);
                        inj.cc = cc;
                        inj.packets.extend(pk);
                    }
                }
                if let Some(pk) = inj.packets.pop_front() {
                    p.copy_from_slice(&pk);
                }
            }
        }
    }

    /// Tempo de execução atual do canal (ns).
    fn now_rt(&self) -> u64 {
        self.pipeline
            .current_running_time()
            .map_or(0, gst::ClockTime::nseconds)
    }

    /// IDR no quadro com tempo de execução `rt`, em todos os codificadores, e corte de
    /// segmento HLS no mesmo ponto.
    fn force_idr(&self, rt: u64) {
        let ev = || {
            gst::event::CustomUpstream::new(
                gst::Structure::builder("GstForceKeyUnit")
                    .field("running-time", rt)
                    .field("all-headers", true)
                    .field("count", 0u32)
                    .build(),
            )
        };
        for e in lock(&self.encoders).iter() {
            if let Some(pad) = e.static_pad("src") {
                let _ = pad.send_event(ev());
            }
        }
        for s in lock(&self.splitters).iter() {
            s.emit_by_name::<()>("split-at-running-time", &[&rt]);
        }
    }

    fn queue(&self, cmd: SpliceCommand) {
        lock(&self.inject)
            .sections
            .push_back(encode(&SpliceInfo::new(cmd)));
    }

    /// Break em andamento.
    #[must_use]
    pub fn current(&self) -> Option<Value> {
        lock(&self.current).as_ref().map(|b| self.describe(b))
    }

    fn describe(&self, b: &Break) -> Value {
        let now = self.now_rt();
        json!({
            "event_id": b.event_id,
            "pts": b.pts,
            "starts_in_ms": b.out_rt.saturating_sub(now) / 1_000_000,
            "duration_ms": b.duration_ms,
            "auto_return": b.auto_return,
        })
    }

    /// Pedido de break (`out`) ou de volta (`in`).
    ///
    /// # Errors
    /// [`SpliceError`] com break já em andamento ou volta sem break.
    pub fn splice(
        &self,
        sh: &Shared,
        direction: SpliceDirection,
        event_id: u32,
        duration_ms: Option<u32>,
        preroll_ms: Option<u32>,
        auto_return: Option<bool>,
    ) -> Result<Value, SpliceError> {
        let preroll = preroll_ms.unwrap_or(DEFAULT_PREROLL_MS);
        let now = self.now_rt();
        let at = now
            + if preroll == 0 {
                IMMEDIATE_MARGIN_NS
            } else {
                u64::from(preroll) * 1_000_000
            };
        let pts = running_time_to_pts(at);
        let mut cur = lock(&self.current);
        // volta automática que já passou: o break acabou
        if let Some(b) = cur.as_ref() {
            if b.auto_return
                && b.duration_ms
                    .is_some_and(|d| now >= b.out_rt + u64::from(d) * 1_000_000)
            {
                *cur = None;
            }
        }
        match direction {
            SpliceDirection::Out => {
                if cur.is_some() {
                    return Err(SpliceError {
                        code: "BREAK_ACTIVE",
                        message: "Já existe um break em andamento".into(),
                    });
                }
                let auto = duration_ms.is_some() && auto_return.unwrap_or(self.default_auto_return);
                let b = Break {
                    event_id,
                    out_rt: at,
                    pts,
                    duration_ms,
                    auto_return: auto,
                };
                self.start_break(&b, preroll == 0);
                let v = self.describe(&b);
                *cur = Some(b);
                sh.channel_event("scte35_out", v.clone());
                Ok(v)
            }
            SpliceDirection::In => {
                let Some(b) = cur.take() else {
                    return Err(SpliceError {
                        code: "NO_ACTIVE_BREAK",
                        message: "Não há break em andamento".into(),
                    });
                };
                self.end_break(&b, at, pts, preroll == 0);
                let v = json!({"event_id": b.event_id, "pts": pts,
                               "starts_in_ms": at.saturating_sub(now) / 1_000_000});
                sh.channel_event("scte35_in", v.clone());
                Ok(v)
            }
        }
    }

    /// Seção de saída, IDR no corte (e na volta automática) e marcas do HLS.
    fn start_break(&self, b: &Break, immediate: bool) {
        self.queue(SpliceCommand::Insert(SpliceInsert {
            event_id: b.event_id,
            cancel: false,
            out_of_network: true,
            immediate,
            pts_time: (!immediate).then_some(b.pts),
            duration: b.duration_ms.map(|d| BreakDuration {
                auto_return: b.auto_return,
                duration: u64::from(d) * 90,
            }),
            unique_program_id: self.program_id,
            avail_num: 0,
            avails_expected: 0,
        }));
        self.force_idr(b.out_rt);
        let mut cues = lock(&self.cues);
        cues.push(Cue {
            rt: b.out_rt,
            kind: CueKind::Out {
                duration_s: b.duration_ms.map(|d| f64::from(d) / 1000.0),
            },
        });
        if let (Some(d), true) = (b.duration_ms, b.auto_return) {
            let back = b.out_rt + u64::from(d) * 1_000_000;
            self.force_idr(back);
            cues.push(Cue {
                rt: back,
                kind: CueKind::In,
            });
        }
    }

    /// Volta pedida: seção de volta, IDR e a marca no HLS (a volta automática prevista sai).
    fn end_break(&self, b: &Break, at: u64, pts: u64, immediate: bool) {
        self.queue(SpliceCommand::Insert(SpliceInsert {
            event_id: b.event_id,
            cancel: false,
            out_of_network: false,
            immediate,
            pts_time: (!immediate).then_some(pts),
            duration: None,
            unique_program_id: self.program_id,
            avail_num: 0,
            avails_expected: 0,
        }));
        self.force_idr(at);
        let mut cues = lock(&self.cues);
        cues.retain(|c| !(c.kind == CueKind::In && c.rt > b.out_rt));
        cues.push(Cue {
            rt: at,
            kind: CueKind::In,
        });
    }

    /// Chamado a cada segundo: registra a volta automática quando ela acontece.
    pub fn tick(&self, sh: &Shared) {
        let now = self.now_rt();
        let mut cur = lock(&self.current);
        let ended = cur.as_ref().is_some_and(|b| {
            b.auto_return
                && b.duration_ms
                    .is_some_and(|d| now >= b.out_rt + u64::from(d) * 1_000_000)
        });
        if ended {
            if let Some(b) = cur.take() {
                sh.channel_event(
                    "scte35_in",
                    json!({"event_id": b.event_id, "auto_return": true}),
                );
            }
        }
        // marcas com mais de 1 h não aparecem em nenhuma playlist
        lock(&self.cues).retain(|c| now.saturating_sub(c.rt) < 3_600_000_000_000);
    }
}
