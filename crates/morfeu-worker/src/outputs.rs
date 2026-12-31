//! Saídas do canal como blocos independentes (marco M8, US-2.3).
//!
//! Cada saída é um `gst::Bin` próprio, ligado aos pontos de derivação do canal
//! (`tee` do TS, do vídeo cru e do áudio cru). Assim, uma saída entra e sai com o canal
//! no ar sem mexer nas outras: entra com `sync_state_with_parent` e sai com uma sonda
//! `IDLE` no pad do `tee`, que desliga o bloco entre dois pacotes.
//!
//! Toda saída começa por uma fila com vazamento: um destino lento ou travado descarta
//! os próprios pacotes e nunca segura o canal (T8.2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use morfeu_core::hls::{gop_frames, master_playlist, rendition_dir};
use morfeu_proto::config::Rational;
use morfeu_proto::io::{HlsSettings, Output, OutputKind, TsProgram};
use morfeu_proto::worker::WorkerConfig;

use crate::pipeline::{i32_of, BuildError};
use crate::shared::{lock, Shared};
use crate::srt::{spawn_sender, Link};

/// Pontos de derivação do canal.
#[derive(Debug, Clone)]
pub struct Taps {
    /// Pipeline do canal.
    pub pipeline: gst::Pipeline,
    /// TS multiplexado (encoder).
    pub ts: Option<gst::Element>,
    /// TS do programa 1seg (PIP), quando o canal tem.
    pub ts_oneseg: Option<gst::Element>,
    /// Vídeo cru depois da troca para congelado/slate.
    pub video: gst::Element,
    /// Áudio cru (primeira faixa), quando houver.
    pub audio: Option<gst::Element>,
    /// Quadros por segundo do vídeo cru.
    pub fps: Rational,
    /// Áudio do HLS em kbit/s.
    pub audio_kbps: u32,
}

#[derive(Debug)]
struct Branch {
    bin: gst::Bin,
    links: Vec<(gst::Element, gst::Pad)>,
    srt: Option<SrtHandle>,
    hls: Option<(PathBuf, usize)>,
}

/// Saídas do canal.
#[derive(Debug)]
pub struct Outputs {
    taps: Taps,
    cfg: WorkerConfig,
    list: Vec<Output>,
    branches: BTreeMap<String, Branch>,
}

/// Erro de comando sobre saídas (vira `Reply::Error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputError {
    /// Código estável.
    pub code: &'static str,
    /// Mensagem em português.
    pub message: String,
}

impl OutputError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

fn mk(factory: &str, name: &str) -> Result<gst::Element, BuildError> {
    gst::ElementFactory::make(factory)
        .name(name)
        .build()
        .map_err(|_| BuildError::Missing(factory.to_string()))
}

fn leaky(name: &str, buffers: u32) -> Result<gst::Element, BuildError> {
    let q = mk("queue", name)?;
    q.set_property_from_str("leaky", "downstream");
    q.set_property("max-size-buffers", buffers);
    q.set_property("max-size-bytes", 0u32);
    q.set_property("max-size-time", 0u64);
    Ok(q)
}

fn ghost(bin: &gst::Bin, name: &str, target: &gst::Element) -> Result<gst::Pad, BuildError> {
    let pad = target
        .static_pad("sink")
        .ok_or_else(|| BuildError::Gst("elemento sem sink".into()))?;
    let g = gst::GhostPad::builder_with_target(&pad)
        .map_err(|e| BuildError::Gst(e.to_string()))?
        .name(name)
        .build();
    bin.add_pad(&g)?;
    Ok(g.upcast())
}

/// Id seguro para nome de elemento e de pasta (só letras, números, `-` e `_`).
#[must_use]
pub fn safe(id: &str) -> String {
    id.replace(
        |c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "_",
    )
}

/// Id da saída (as saídas sem id recebem `o<posição>`).
#[must_use]
pub fn output_id(o: &Output, i: usize) -> String {
    o.id.clone().unwrap_or_else(|| format!("o{i}"))
}

impl Outputs {
    /// Registro vazio.
    #[must_use]
    pub fn new(taps: Taps, cfg: &WorkerConfig) -> Self {
        Self {
            taps,
            cfg: cfg.clone(),
            list: Vec::new(),
            branches: BTreeMap::new(),
        }
    }

    /// Ids e estado ligado/desligado, na ordem da configuração.
    #[must_use]
    pub fn ids(&self) -> Vec<(String, bool)> {
        self.list
            .iter()
            .enumerate()
            .map(|(i, o)| (output_id(o, i), o.enabled))
            .collect()
    }

    /// Ids das saídas HLS ligadas.
    #[must_use]
    pub fn hls_ids(&self) -> Vec<String> {
        self.branches
            .iter()
            .filter(|(_, b)| b.hls.is_some())
            .map(|(id, _)| safe(id))
            .collect()
    }

    /// Raiz HLS do canal.
    #[must_use]
    pub fn hls_root(&self) -> PathBuf {
        self.cfg.hls_root()
    }

    /// Diretório HLS de uma saída.
    #[must_use]
    pub fn hls_dir(&self, id: &str) -> PathBuf {
        self.cfg.hls_root().join(safe(id))
    }

    /// Monta as saídas da configuração (antes de pôr no ar). Uma saída que falha
    /// fica em erro; as outras sobem normalmente.
    pub fn build_all(&mut self, sh: &Arc<Shared>) {
        let outs = self.cfg.spec.outputs.clone();
        for (i, mut o) in outs.into_iter().enumerate() {
            o.id = Some(output_id(&o, i));
            let _ = self.add(&o, sh);
        }
    }

    /// Segredos de uma saída que chegou a quente (a configuração da partida não os tinha).
    pub fn merge_secrets(&mut self, secrets: &std::collections::BTreeMap<String, String>) {
        for (k, v) in secrets {
            self.cfg.secrets.insert(k.clone(), v.clone());
        }
    }

    /// Adiciona uma saída (com o canal no ar ou não).
    ///
    /// # Errors
    /// Id repetido ou falha de montagem.
    pub fn add(&mut self, o: &Output, sh: &Arc<Shared>) -> Result<(), OutputError> {
        let id =
            o.id.clone()
                .ok_or_else(|| OutputError::new("BAD_MESSAGE", "saída sem id"))?;
        if self
            .list
            .iter()
            .enumerate()
            .any(|(i, x)| output_id(x, i) == id)
        {
            return Err(OutputError::new(
                "OUTPUT_EXISTS",
                format!("A saída {id} já existe"),
            ));
        }
        self.list.push(o.clone());
        if o.enabled {
            self.attach(&id, o, sh)?;
        }
        Ok(())
    }

    /// Remove uma saída.
    ///
    /// # Errors
    /// Saída inexistente.
    pub fn remove(&mut self, id: &str, sh: &Shared) -> Result<(), OutputError> {
        let pos = self.position(id)?;
        self.detach(id, sh);
        self.list.remove(pos);
        lock(&sh.output_errors).remove(id);
        Ok(())
    }

    /// Troca a configuração de uma saída (desmonta e monta de novo só ela).
    ///
    /// # Errors
    /// Saída inexistente ou falha de montagem.
    pub fn update(&mut self, o: &Output, sh: &Arc<Shared>) -> Result<(), OutputError> {
        let id =
            o.id.clone()
                .ok_or_else(|| OutputError::new("BAD_MESSAGE", "saída sem id"))?;
        let pos = self.position(&id)?;
        self.detach(&id, sh);
        self.list[pos] = o.clone();
        if o.enabled {
            self.attach(&id, o, sh)?;
        }
        Ok(())
    }

    /// Liga ou desliga sem remover.
    ///
    /// # Errors
    /// Saída inexistente ou falha de montagem ao religar.
    pub fn set_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        sh: &Arc<Shared>,
    ) -> Result<(), OutputError> {
        let pos = self.position(id)?;
        if self.list[pos].enabled == enabled {
            return Ok(());
        }
        self.list[pos].enabled = enabled;
        if enabled {
            let o = self.list[pos].clone();
            self.attach(id, &o, sh)
        } else {
            self.detach(id, sh);
            lock(&sh.output_errors).remove(id);
            Ok(())
        }
    }

    /// Encerramento: publica as playlists finais (com `ENDLIST`, gravado pelo hlssink2 no
    /// EOS), inclusive a das legendas.
    pub fn finalize_hls(&self, sh: &Shared) {
        for b in self.branches.values() {
            if let Some((dir, n)) = &b.hls {
                for i in 0..*n {
                    publish_playlist(sh, &dir.join(rendition_dir(i)));
                }
                let subs = dir.join(morfeu_core::hls::SUBS_DIR);
                if subs.exists() {
                    end_subs(&subs);
                }
            }
        }
    }

    /// Encerramento do canal: para as threads das saídas SRT.
    pub fn stop_all(&mut self) {
        for b in self.branches.values_mut() {
            if let Some((_, stop, _)) = &b.srt {
                stop.store(true, Ordering::SeqCst);
            }
        }
        for (_, b) in std::mem::take(&mut self.branches) {
            if let Some((_, _, h)) = b.srt {
                let _ = h.join();
            }
        }
    }

    fn position(&self, id: &str) -> Result<usize, OutputError> {
        self.list
            .iter()
            .enumerate()
            .position(|(i, x)| output_id(x, i) == id)
            .ok_or_else(|| OutputError::new("OUTPUT_NOT_FOUND", format!("A saída {id} não existe")))
    }

    /// Erro em tempo de execução vindo de dentro do ramo de uma saída (ex.: o `hlssink2`
    /// sem conseguir gravar): desmonta só aquela saída, marca o erro e abre
    /// `SAIDA_FALHOU`. O canal e as outras saídas continuam no ar (US-2.3). Devolve
    /// `false` se o elemento não é de nenhuma saída (aí o erro é do canal).
    pub fn fail_from(&mut self, element: &gst::Object, reason: &str, sh: &Arc<Shared>) -> bool {
        let mut cur = Some(element.clone());
        let mut bin_name = None;
        while let Some(o) = cur {
            if o.name().starts_with("out_") {
                bin_name = Some(o.name().to_string());
            }
            cur = o.parent();
        }
        let Some(bin_name) = bin_name else {
            return false;
        };
        let Some(id) = self
            .branches
            .keys()
            .find(|id| format!("out_{}", safe(id)) == bin_name)
            .cloned()
        else {
            return false;
        };
        self.detach(&id, sh);
        lock(&sh.output_errors).insert(id.clone(), reason.to_string());
        sh.alarm(
            "SAIDA_FALHOU",
            Some(&id),
            morfeu_core::srt::AlarmChange::Raised(0.0),
            &format!("A saída parou com erro e o canal seguiu no ar: {reason}"),
        );
        true
    }

    /// Tenta de novo as saídas ligadas que pararam com erro (a cada 30 s).
    pub fn retry_failed(&mut self, sh: &Arc<Shared>) {
        let failed: Vec<Output> = self
            .list
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                let id = output_id(o, *i);
                o.enabled
                    && !self.branches.contains_key(&id)
                    && lock(&sh.output_errors).contains_key(&id)
            })
            .map(|(_, o)| o.clone())
            .collect();
        for o in failed {
            let id = o.id.clone().unwrap_or_default();
            let _ = self.attach(&id, &o, sh);
        }
    }

    fn attach(&mut self, id: &str, o: &Output, sh: &Arc<Shared>) -> Result<(), OutputError> {
        lock(&sh.output_errors).remove(id);
        match self.build_branch(id, o, sh) {
            Ok(b) => {
                self.branches.insert(id.to_string(), b);
                sh.alarm(
                    "SAIDA_FALHOU",
                    Some(id),
                    morfeu_core::srt::AlarmChange::Cleared,
                    "",
                );
                Ok(())
            }
            Err(e) => {
                lock(&sh.output_errors).insert(id.to_string(), e.to_string());
                Err(OutputError::new("OUTPUT_FAILED", e.to_string()))
            }
        }
    }

    fn build_branch(&self, id: &str, o: &Output, sh: &Arc<Shared>) -> Result<Branch, BuildError> {
        let bin = gst::Bin::with_name(&format!("out_{}", safe(id)));
        let mut wants: Vec<(gst::Element, gst::Pad)> = Vec::new();
        let mut srt = None;
        let mut hls = None;
        match &o.kind {
            OutputKind::Udp { udp, biss } | OutputKind::Rtp { udp, biss } => {
                let rtp = matches!(o.kind, OutputKind::Rtp { .. });
                let pad = udp_bin(&bin, id, udp, rtp, sh)?;
                if let Some(b) = biss {
                    self.attach_scrambler(&pad, id, b)?;
                }
                wants.push((self.ts_tap(o.program)?, pad));
            }
            OutputKind::Srt { srt: s, biss } => {
                let tee = self.ts_tap(o.program)?;
                let pass = self
                    .cfg
                    .secrets
                    .get(&format!("output:{id}.srt.passphrase"))
                    .cloned();
                if s.passphrase.is_set() && pass.is_none() {
                    return Err(BuildError::Unsupported(
                        "passphrase SRT não chegou ao worker".into(),
                    ));
                }
                let (pad, handle) = srt_bin(&bin, id, s, pass, sh)?;
                if let Some(b) = biss {
                    self.attach_scrambler(&pad, id, b)?;
                }
                wants.push((tee, pad));
                srt = Some(handle);
            }
            OutputKind::Hls { hls: h } => {
                let dir = self.hls_dir(id);
                let (v, a) = self.hls_bin(&bin, id, h, &dir, sh)?;
                wants.push((self.taps.video.clone(), v));
                if let (Some(atee), Some(apad)) = (&self.taps.audio, a) {
                    wants.push((atee.clone(), apad));
                }
                hls = Some((dir, h.renditions.len()));
            }
            OutputKind::Sdi { sdi } => {
                let (v, a) = self.sdi_bin(&bin, id, &sdi.sdi_port_id)?;
                wants.push((self.taps.video.clone(), v));
                if let Some(atee) = &self.taps.audio {
                    wants.push((atee.clone(), a));
                }
            }
        }

        // entra: adiciona, acompanha o estado do canal e só então liga aos tees
        self.taps.pipeline.add(&bin)?;
        if let Err(e) = bin.sync_state_with_parent() {
            let _ = self.taps.pipeline.remove(&bin);
            return Err(e.into());
        }
        let mut links = Vec::new();
        for (tee, sink) in wants {
            let tp = tee
                .request_pad_simple("src_%u")
                .ok_or_else(|| BuildError::Gst("pad do tee".into()))?;
            tp.link(&sink)?;
            links.push((tee, tp));
        }
        Ok(Branch {
            bin,
            links,
            srt,
            hls,
        })
    }

    /// BISS na saída (T11.2): cifra os PIDs elementares logo na entrada do bloco. O
    /// pacote é copiado antes (o `tee` compartilha o mesmo buffer com as outras saídas).
    fn attach_scrambler(
        &self,
        ghost_pad: &gst::Pad,
        id: &str,
        b: &morfeu_proto::io::BissSettings,
    ) -> Result<(), BuildError> {
        let key = self.cfg.secrets.get(&format!("output:{id}.biss.key"));
        let bid = self.cfg.secrets.get(&format!("output:{id}.biss.id"));
        let mode_e = b.mode == morfeu_proto::io::BissMode::BissE;
        let cw = key
            .ok_or_else(|| "chave BISS não chegou ao worker".to_string())
            .and_then(|k| morfeu_core::biss::control_word(mode_e, k, bid.map(String::as_str)))
            .map_err(BuildError::Unsupported)?;
        let pids: Vec<u16> = if b.pids.is_empty() {
            let c = &self.cfg.spec.config;
            std::iter::once(c.ts.video_pid)
                .chain(c.audio.iter().map(|a| a.pid))
                .collect()
        } else {
            b.pids.clone()
        };
        let key = Arc::new(
            crate::csa::CsaKey::new(&cw)
                .ok_or_else(|| BuildError::Gst("libdvbcsa sem memória".into()))?,
        );
        let target = ghost_pad
            .downcast_ref::<gst::GhostPad>()
            .and_then(gst::prelude::GhostPadExt::target)
            .ok_or_else(|| BuildError::Gst("bloco sem entrada".into()))?;
        let q = target
            .parent_element()
            .and_then(|e| e.static_pad("src"))
            .ok_or_else(|| BuildError::Gst("fila sem saída".into()))?;
        q.add_probe(
            gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
            move |_, info| {
                let run = |buf: &mut gst::Buffer| {
                    let b = buf.make_mut();
                    if let Ok(mut m) = b.map_writable() {
                        morfeu_core::biss::scramble(&mut m, &pids, &mut |d| key.encrypt(d));
                    }
                };
                match &mut info.data {
                    Some(gst::PadProbeData::Buffer(buf)) => run(buf),
                    Some(gst::PadProbeData::BufferList(list)) => {
                        list.make_mut().foreach_mut(|mut b, _| {
                            run(&mut b);
                            std::ops::ControlFlow::Continue(Some(b))
                        });
                    }
                    _ => {}
                }
                gst::PadProbeReturn::Ok
            },
        );
        Ok(())
    }

    fn ts_tap(&self, program: TsProgram) -> Result<gst::Element, BuildError> {
        if program == TsProgram::Oneseg {
            return self.taps.ts_oneseg.clone().ok_or_else(|| {
                BuildError::Unsupported("o canal não tem programa 1seg ligado".into())
            });
        }
        self.taps.ts.clone().ok_or_else(|| {
            BuildError::Unsupported(
                "saídas de TS no decoder entram no marco M14 (transcoder)".into(),
            )
        })
    }

    fn detach(&mut self, id: &str, sh: &Shared) {
        let Some(b) = self.branches.remove(id) else {
            return;
        };
        for (tee, tp) in &b.links {
            // desliga entre dois pacotes; se o tee estiver parado, a sonda roda na hora
            let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
            tp.add_probe(gst::PadProbeType::IDLE, move |pad, _| {
                if let Some(peer) = pad.peer() {
                    let _ = pad.unlink(&peer);
                }
                let _ = tx.try_send(());
                gst::PadProbeReturn::Remove
            });
            let _ = rx.recv_timeout(Duration::from_secs(1));
            tee.release_request_pad(tp);
        }
        let _ = b.bin.set_state(gst::State::Null);
        let _ = self.taps.pipeline.remove(&b.bin);
        if let Some(s) = lock(&sh.scte).as_ref() {
            lock(&s.encoders).retain(|e| !e.has_as_ancestor(&b.bin));
            lock(&s.splitters).retain(|e| !e.has_as_ancestor(&b.bin));
        }
        if let Some((link, stop, h)) = b.srt {
            stop.store(true, Ordering::SeqCst);
            let _ = h.join();
            lock(&sh.srt_links).retain(|l| !Arc::ptr_eq(l, &link));
        }
        if let Some((dir, n)) = b.hls {
            for i in 0..n {
                publish_playlist(sh, &dir.join(rendition_dir(i)));
            }
            end_playlists(&dir, n);
        }
        lock(&sh.output_bytes).remove(id);
    }

    /// HLS: escada de perfis com IDR no mesmo quadro em todos (T8.4) e `hlssink2`
    /// por perfil, mais a playlist master.
    fn hls_bin(
        &self,
        bin: &gst::Bin,
        id: &str,
        h: &HlsSettings,
        dir: &Path,
        sh: &Arc<Shared>,
    ) -> Result<(gst::Pad, Option<gst::Pad>), BuildError> {
        let n = safe(id);
        std::fs::create_dir_all(dir).map_err(|e| BuildError::Gst(format!("diretório HLS: {e}")))?;
        let gop = gop_frames(h.segment_s, self.taps.fps);
        let vq = leaky(&format!("hls_vq_{n}"), 8)?;
        let deint = mk("deinterlace", &format!("hls_deint_{n}"))?;
        let vtee = mk("tee", &format!("hls_vtee_{n}"))?;
        bin.add_many([&vq, &deint, &vtee])?;
        gst::Element::link_many([&vq, &deint, &vtee])?;
        let vpad = ghost(bin, "video", &vq)?;
        // WebVTT (T10.2): decodifica o CC1 dos quadros que entram no HLS
        let subs = self.hls_subs(h, dir, &vq);

        let atee = if self.taps.audio.is_some() {
            Some(hls_audio(bin, &n, self.taps.audio_kbps)?)
        } else {
            None
        };

        for (i, r) in h.renditions.iter().enumerate() {
            let rdir = dir.join(rendition_dir(i));
            std::fs::create_dir_all(&rdir)
                .map_err(|e| BuildError::Gst(format!("diretório HLS: {e}")))?;
            let q = mk("queue", &format!("hls_q{i}_{n}"))?;
            let scale = mk("videoscale", &format!("hls_scale{i}_{n}"))?;
            let caps = mk("capsfilter", &format!("hls_caps{i}_{n}"))?;
            caps.set_property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("width", i32_of(r.width))
                    .field("height", i32_of(r.height))
                    .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                    .build(),
            );
            let enc = hls_encoder(
                &format!("hls_enc{i}_{n}"),
                r.bitrate_kbps,
                gop,
                self.cfg.emulation,
            )?;
            let parse = mk("h264parse", &format!("hls_parse{i}_{n}"))?;
            let sink = mk("hlssink2", &format!("hls_sink{i}_{n}"))?;
            sink.set_property(
                "location",
                rdir.join("seg%05d.ts").to_string_lossy().to_string(),
            );
            // o hlssink2 grava a playlist crua; o worker publica o `index.m3u8` com as
            // marcas de break (T9.5) a cada segmento fechado
            sink.set_property(
                "playlist-location",
                rdir.join(RAW_PLAYLIST).to_string_lossy().to_string(),
            );
            sink.set_property("target-duration", h.segment_s);
            sink.set_property("playlist-length", h.playlist_size);
            // retenção (T8.6): só os segmentos da playlist e uma pequena folga em disco
            sink.set_property("max-files", h.playlist_size + 3);
            // GOP fixo e alinhado: o corte cai no mesmo IDR em todos os perfis
            sink.set_property("send-keyframe-requests", false);
            let els = [&q, &scale, &caps, &enc, &parse];
            bin.add_many(els)?;
            bin.add(&sink)?;
            gst::Element::link_many(els)?;
            vtee.link(&q)?;
            let vsink = sink
                .request_pad_simple("video")
                .ok_or_else(|| BuildError::Gst("hlssink2 sem pad de vídeo".into()))?;
            parse
                .static_pad("src")
                .ok_or_else(|| BuildError::Gst("parser sem src".into()))?
                .link(&vsink)?;
            count_bytes_src(&parse, id, sh);
            let split = splitmux_of(&sink);
            if let Some(s) = lock(&sh.scte).as_ref() {
                lock(&s.encoders).push(enc.clone());
                if let Some(split) = &split {
                    lock(&s.splitters).push(split.clone());
                }
            }
            if let Some(split) = &split {
                // as legendas seguem os cortes do primeiro perfil (todos cortam juntos)
                watch_fragments(split, &rdir, sh, if i == 0 { subs.clone() } else { None });
            }
            if let Some((t, _)) = &atee {
                let aq = mk("queue", &format!("hls_aq{i}_{n}"))?;
                bin.add(&aq)?;
                t.link(&aq)?;
                let asink = sink
                    .request_pad_simple("audio")
                    .ok_or_else(|| BuildError::Gst("hlssink2 sem pad de áudio".into()))?;
                aq.static_pad("src")
                    .ok_or_else(|| BuildError::Gst("fila sem src".into()))?
                    .link(&asink)?;
            }
        }
        let master = master_playlist(
            &h.renditions,
            self.taps.audio.is_some().then_some(self.taps.audio_kbps),
            subs.is_some(),
        );
        write_atomic(&dir.join("master.m3u8"), master.as_bytes())
            .map_err(|e| BuildError::Gst(format!("playlist master: {e}")))?;
        Ok((vpad, atee.map(|(_, p)| p)))
    }

    /// SDI: DeckLink em produção; na emulação, um consumidor no ritmo do relógio.
    /// Legendas WebVTT da saída HLS, quando pedidas.
    fn hls_subs(&self, h: &HlsSettings, dir: &Path, vq: &gst::Element) -> Option<Arc<Subs>> {
        if !(h.webvtt || self.cfg.spec.config.captions.webvtt) {
            return None;
        }
        let s = Arc::new(Subs::new(
            dir.join(morfeu_core::hls::SUBS_DIR),
            h.segment_s,
            h.playlist_size,
        ));
        s.watch_frames(vq);
        Some(s)
    }

    fn sdi_bin(
        &self,
        bin: &gst::Bin,
        id: &str,
        port: &str,
    ) -> Result<(gst::Pad, gst::Pad), BuildError> {
        let n = safe(id);
        let vq = mk("queue", &format!("q_sdi_{n}"))?;
        let aq = mk("queue", &format!("q_sdia_{n}"))?;
        let (vsink, asink) = if self.cfg.emulation {
            let v = mk("fakesink", &format!("sdi_{n}"))?;
            let a = mk("fakesink", &format!("sdia_{n}"))?;
            for s in [&v, &a] {
                s.set_property("sync", true);
                s.set_property("async", false);
            }
            (v, a)
        } else {
            // ⚠️ caminho de produção: validado só no servidor (T7.6)
            let v = mk("decklinkvideosink", &format!("sdi_{n}"))?;
            crate::pipeline::select_decklink(&v, &self.cfg, port)?;
            v.set_property_from_str("mode", "auto");
            if self.cfg.spec.config.captions.passthrough_608_708 {
                // CEA-708 na VANC, linha 9 (SMPTE RP 2016 para HD); validado só no servidor (T10.5)
                v.set_property("cc-line", 9i32);
            }
            let a = mk("decklinkaudiosink", &format!("sdia_{n}"))?;
            crate::pipeline::select_decklink(&a, &self.cfg, port)?;
            (v, a)
        };
        bin.add_many([&vq, &vsink, &aq, &asink])?;
        vq.link(&vsink)?;
        aq.link(&asink)?;
        Ok((ghost(bin, "video", &vq)?, ghost(bin, "audio", &aq)?))
    }
}

/// UDP ou RTP: fila com vazamento → (RTP) → `udpsink`.
fn udp_bin(
    bin: &gst::Bin,
    id: &str,
    udp: &morfeu_proto::io::UdpSettings,
    rtp: bool,
    sh: &Arc<Shared>,
) -> Result<gst::Pad, BuildError> {
    let q = leaky(&format!("q_{}", safe(id)), 256)?;
    let sink = mk("udpsink", &format!("udp_{}", safe(id)))?;
    sink.set_property("host", udp.address.as_str());
    sink.set_property("port", i32::from(udp.port));
    sink.set_property("ttl-mc", i32::from(udp.ttl));
    sink.set_property("ttl", i32::from(udp.ttl));
    if let Some(iface) = &udp.interface {
        sink.set_property("multicast-iface", iface.as_str());
    }
    sink.set_property("sync", true);
    sink.set_property("async", false);
    let mut els = vec![q.clone()];
    if rtp {
        els.push(mk("rtpmp2tpay", &format!("pay_{}", safe(id)))?);
    }
    els.push(sink.clone());
    bin.add_many(&els)?;
    gst::Element::link_many(&els)?;
    count_bytes(&sink, id, sh);
    ghost(bin, "ts", &q)
}

type SrtHandle = (Arc<Link>, Arc<AtomicBool>, JoinHandle<()>);

/// SRT (A10): a conexão roda num pipeline próprio, alimentado por um `appsink` aqui.
fn srt_bin(
    bin: &gst::Bin,
    id: &str,
    s: &morfeu_proto::io::SrtSettings,
    pass: Option<String>,
    sh: &Arc<Shared>,
) -> Result<(gst::Pad, SrtHandle), BuildError> {
    let link = Link::new(Some(id.to_string()), s.mode, true);
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, thread) = spawn_sender(&link, s, pass, sh, Arc::clone(&stop));
    lock(&sh.srt_links).push(Arc::clone(&link));
    let q = leaky(&format!("q_{}", safe(id)), 256)?;
    let (sh_c, id_c) = (Arc::clone(sh), id.to_string());
    let sink = gst_app::AppSink::builder()
        .name(format!("srt_{}", safe(id)))
        .sync(false)
        .max_buffers(64)
        .drop(true)
        .callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |a| {
                    let sample = a.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buf) = sample.buffer_owned() {
                        let n = u64::try_from(buf.size()).unwrap_or(0);
                        if sender.push(buf) {
                            sh_c.add_output_bytes(&id_c, n);
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        )
        .build();
    sink.set_property("async", false);
    bin.add_many([&q, sink.upcast_ref()])?;
    q.link(&sink)?;
    Ok((ghost(bin, "ts", &q)?, (link, stop, thread)))
}

/// Áudio do HLS: AAC uma vez só, repartido entre os perfis por um `tee`.
fn hls_audio(bin: &gst::Bin, n: &str, kbps: u32) -> Result<(gst::Element, gst::Pad), BuildError> {
    let aq = leaky(&format!("hls_aq_{n}"), 32)?;
    let conv = mk("audioconvert", &format!("hls_aconv_{n}"))?;
    let res = mk("audioresample", &format!("hls_ares_{n}"))?;
    let enc = mk("avenc_aac", &format!("hls_aenc_{n}"))?;
    enc.set_property("bitrate", i32_of(kbps * 1000));
    let parse = mk("aacparse", &format!("hls_aparse_{n}"))?;
    let t = mk("tee", &format!("hls_atee_{n}"))?;
    let els = [&aq, &conv, &res, &enc, &parse, &t];
    bin.add_many(els)?;
    gst::Element::link_many(els)?;
    let pad = ghost(bin, "audio", &aq)?;
    Ok((t, pad))
}

/// Codificador H.264 de um perfil HLS: NVENC no servidor, x264 na emulação.
fn hls_encoder(
    name: &str,
    kbps: u32,
    gop: u32,
    emulation: bool,
) -> Result<gst::Element, BuildError> {
    if !emulation && gst::ElementFactory::find("nvh264enc").is_some() {
        // ⚠️ caminho de produção: validado só no servidor (T4.9)
        let e = mk("nvh264enc", name)?;
        e.set_property("bitrate", kbps);
        e.set_property("gop-size", i32_of(gop));
        e.set_property("bframes", 0u32);
        e.set_property_from_str("rc-mode", "cbr");
        return Ok(e);
    }
    let e = mk("x264enc", name)?;
    e.set_property("bitrate", kbps);
    e.set_property("key-int-max", gop);
    e.set_property("bframes", 0u32);
    e.set_property_from_str(
        "speed-preset",
        if emulation { "ultrafast" } else { "veryfast" },
    );
    e.set_property_from_str("tune", "zerolatency");
    // sem IDR por troca de cena: só no GOP fixo, igual em todos os perfis
    e.set_property(
        "option-string",
        format!("scenecut=0:keyint-min={gop}:vbv-maxrate={kbps}:vbv-bufsize={kbps}"),
    );
    Ok(e)
}

fn count_bytes(sink: &gst::Element, id: &str, sh: &Arc<Shared>) {
    if let Some(pad) = sink.static_pad("sink") {
        add_byte_probe(&pad, id, sh);
    }
}

fn count_bytes_src(el: &gst::Element, id: &str, sh: &Arc<Shared>) {
    if let Some(pad) = el.static_pad("src") {
        add_byte_probe(&pad, id, sh);
    }
}

fn add_byte_probe(pad: &gst::Pad, id: &str, sh: &Arc<Shared>) {
    let (sh, id) = (Arc::clone(sh), id.to_string());
    pad.add_probe(
        gst::PadProbeType::BUFFER | gst::PadProbeType::BUFFER_LIST,
        move |_, info| {
            let n = match &info.data {
                Some(gst::PadProbeData::Buffer(b)) => b.size(),
                Some(gst::PadProbeData::BufferList(l)) => l.calculate_size(),
                _ => 0,
            };
            sh.add_output_bytes(&id, u64::try_from(n).unwrap_or(0));
            gst::PadProbeReturn::Ok
        },
    );
}

/// Playlist crua gravada pelo hlssink2 (o nginx só serve `.m3u8` e `.ts`).
const RAW_PLAYLIST: &str = "index.m3u8.raw";

/// O `splitmuxsink` interno do hlssink2 (corte de segmento no ponto do break).
fn splitmux_of(hls: &gst::Element) -> Option<gst::Element> {
    let bin = hls.downcast_ref::<gst::Bin>()?;
    bin.iterate_elements()
        .into_iter()
        .flatten()
        .find(|e| e.factory().is_some_and(|f| f.name() == "splitmuxsink"))
}

/// A cada segmento aberto: guarda o tempo de execução do início dele e publica a
/// playlist (o hlssink2 já gravou a crua com o segmento anterior). As mensagens
/// `splitmuxsink-fragment-*` não chegam ao barramento: o hlssink2 as consome.
fn watch_fragments(split: &gst::Element, rdir: &Path, sh: &Arc<Shared>, subs: Option<Arc<Subs>>) {
    let (sh, rdir) = (Arc::clone(sh), rdir.to_path_buf());
    split.connect("format-location-full", false, move |args| {
        let id = args.get(1).and_then(|v| v.get::<u32>().ok());
        let sample = args.get(2).and_then(|v| v.get::<gst::Sample>().ok());
        if let (Some(id), Some(sample)) = (id, sample) {
            let rt = sample
                .buffer()
                .and_then(gst::BufferRef::pts)
                .and_then(|pts| {
                    sample
                        .segment()
                        .and_then(|s| s.downcast_ref::<gst::ClockTime>())
                        .and_then(|s| s.to_running_time(pts))
                });
            if let Some(rt) = rt {
                lock(&sh.hls_starts).insert(rdir.join(format!("seg{id:05}.ts")), rt.nseconds());
                if let Some(s) = &subs {
                    s.fragment_opened(id, rt.nseconds(), &rdir);
                }
            }
            publish_playlist(&sh, &rdir);
        }
        // nome do arquivo: fica com o hlssink2 (string nula = segue para `format-location`)
        Some(None::<String>.to_value())
    });
}

/// `index.m3u8` = playlist crua + marcas de break, gravada de forma atômica.
pub fn publish_playlist(sh: &Shared, dir: &Path) {
    let Ok(raw) = std::fs::read_to_string(dir.join(RAW_PLAYLIST)) else {
        return;
    };
    let cues: Vec<morfeu_core::hls::CueMark> = lock(&sh.scte)
        .as_ref()
        .map(|s| {
            lock(&s.cues)
                .iter()
                .map(|c| match &c.kind {
                    crate::scte::CueKind::Out { duration_s } => {
                        morfeu_core::hls::CueMark::out(c.rt, *duration_s)
                    }
                    crate::scte::CueKind::In => morfeu_core::hls::CueMark::back(c.rt),
                })
                .collect()
        })
        .unwrap_or_default();
    let starts = lock(&sh.hls_starts).clone();
    let text =
        morfeu_core::hls::apply_cues(&raw, |name| starts.get(&dir.join(name)).copied(), &cues);
    let _ = write_atomic(&dir.join("index.m3u8"), text.as_bytes());
    // segmentos que já saíram da playlist não precisam mais do registro (o que acabou
    // de abrir ainda não está nela e fica)
    let listed = morfeu_core::hls::referenced_segments(&raw);
    let oldest = listed
        .iter()
        .filter_map(|n| starts.get(&dir.join(n)).copied())
        .min();
    if let Some(oldest) = oldest {
        lock(&sh.hls_starts).retain(|p, rt| p.parent() != Some(dir) || *rt >= oldest);
    }
}

/// Legendas WebVTT de uma saída HLS (T10.2).
#[derive(Debug)]
struct Subs {
    dir: PathBuf,
    target_s: u32,
    keep: usize,
    track: Mutex<crate::captions::VttTrack>,
    /// Segmento aberto: (número, início).
    open: Mutex<Option<(u32, u64)>>,
    /// Segmentos fechados: (número, duração em s).
    done: Mutex<Vec<(u64, f64)>>,
}

impl Subs {
    fn new(dir: PathBuf, target_s: u32, playlist_size: u32) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self {
            dir,
            target_s,
            keep: usize::try_from(playlist_size).unwrap_or(6),
            track: Mutex::default(),
            open: Mutex::new(None),
            done: Mutex::default(),
        }
    }

    /// Lê a legenda de cada quadro que entra no HLS.
    fn watch_frames(self: &Arc<Self>, q: &gst::Element) {
        let me = Arc::clone(self);
        if let Some(pad) = q.static_pad("sink") {
            pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
                let Some(buf) = info.buffer() else {
                    return gst::PadProbeReturn::Ok;
                };
                let cc = crate::captions::cc_data(buf);
                let rt = buf.pts().and_then(|pts| {
                    pad.sticky_event::<gst::event::Segment>(0)
                        .and_then(|e| e.segment().downcast_ref::<gst::ClockTime>().cloned())
                        .and_then(|s| s.to_running_time(pts))
                });
                if let (false, Some(rt)) = (cc.is_empty(), rt) {
                    lock(&me.track).frame(rt.nseconds(), &cc);
                }
                gst::PadProbeReturn::Ok
            });
        }
    }

    /// Novo segmento de vídeo: grava o `.vtt` do anterior e a playlist de legendas.
    fn fragment_opened(&self, id: u32, start: u64, rdir: &Path) {
        let prev = lock(&self.open).replace((id, start));
        if let Some((n, s)) = prev {
            self.write_segment(n, s, start, rdir);
        }
    }

    fn write_segment(&self, n: u32, start: u64, end: u64, rdir: &Path) {
        // MPEGTS do X-TIMESTAMP-MAP: o PTS real do primeiro quadro do segmento de vídeo
        let pts = first_video_pts(&rdir.join(format!("seg{n:05}.ts")))
            .unwrap_or_else(|| morfeu_core::scte35::running_time_to_pts(start));
        let cues = lock(&self.track).cues_until(start, end);
        let vtt = morfeu_core::hls::vtt_segment(&cues, start, end, pts);
        let _ = write_atomic(&self.dir.join(format!("seg{n:05}.vtt")), vtt.as_bytes());
        #[allow(clippy::cast_precision_loss)]
        let dur = end.saturating_sub(start) as f64 / 1e9;
        let mut done = lock(&self.done);
        done.push((u64::from(n), dur));
        while done.len() > self.keep {
            let (old, _) = done.remove(0);
            let _ = std::fs::remove_file(self.dir.join(format!("seg{old:05}.vtt")));
        }
        let p = morfeu_core::hls::subs_playlist(&done, self.target_s, false);
        let _ = write_atomic(&self.dir.join("index.m3u8"), p.as_bytes());
    }
}

/// Fim do HLS: a playlist de legendas ganha `ENDLIST`.
fn end_subs(dir: &Path) {
    let p = dir.join("index.m3u8");
    if let Ok(s) = std::fs::read_to_string(&p) {
        if !s.contains("#EXT-X-ENDLIST") {
            let _ = write_atomic(&p, format!("{s}#EXT-X-ENDLIST\n").as_bytes());
        }
    }
}

/// PTS do primeiro PES de vídeo de um segmento TS.
fn first_video_pts(path: &Path) -> Option<u64> {
    let data = std::fs::read(path).ok()?;
    for p in data
        .chunks_exact(188)
        .filter(|p| p[0] == 0x47 && p[1] & 0x40 != 0)
    {
        let afc = (p[3] >> 4) & 3;
        let start = if afc & 2 != 0 {
            5 + usize::from(p[4])
        } else {
            4
        };
        let pl = p.get(start..)?;
        if pl.len() >= 14
            && pl[..3] == [0, 0, 1]
            && (0xE0..=0xEF).contains(&pl[3])
            && pl[7] & 0x80 != 0
        {
            let b = &pl[9..14];
            return Some(
                (u64::from(b[0] >> 1) & 0x07) << 30
                    | u64::from(b[1]) << 22
                    | (u64::from(b[2]) >> 1) << 15
                    | u64::from(b[3]) << 7
                    | u64::from(b[4]) >> 1,
            );
        }
    }
    None
}

/// Grava e renomeia: quem lê nunca vê o arquivo pela metade.
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Saída removida: as playlists ganham `#EXT-X-ENDLIST` (o player para de esperar).
fn end_playlists(dir: &Path, renditions: usize) {
    for i in 0..renditions {
        let p = dir.join(rendition_dir(i)).join("index.m3u8");
        if let Ok(s) = std::fs::read_to_string(&p) {
            if !s.contains("#EXT-X-ENDLIST") {
                let sep = if s.ends_with('\n') { "" } else { "\n" };
                let _ = write_atomic(&p, format!("{s}{sep}#EXT-X-ENDLIST\n").as_bytes());
            }
        }
    }
}
