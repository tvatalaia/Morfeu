//! Regras do canal decoder sem E/S (marco M7): formatos de saída SDI, nome do
//! formato detectado, codecs aceitos e contagem de erros de continuidade do TS.

use morfeu_proto::config::Rational;

/// Formato de vídeo de uma saída SDI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdiFormat {
    /// Largura.
    pub width: u32,
    /// Altura.
    pub height: u32,
    /// Entrelaçado.
    pub interlaced: bool,
    /// Quadros por segundo (em entrelaçado, quadros, não campos: 1080i59.94 = 30000/1001).
    pub fps: Rational,
}

impl SdiFormat {
    /// Lê `1080i59.94`, `720p50` etc.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let pos = s.find(['i', 'p'])?;
        let height: u32 = s[..pos].parse().ok()?;
        let interlaced = &s[pos..=pos] == "i";
        let rate = &s[pos + 1..];
        let width = match height {
            1080 => 1920,
            720 => 1280,
            576 | 486 | 480 => 720,
            _ => return None,
        };
        let field_or_frame = match rate {
            "59.94" => Rational {
                num: 60000,
                den: 1001,
            },
            "29.97" => Rational {
                num: 30000,
                den: 1001,
            },
            "23.98" => Rational {
                num: 24000,
                den: 1001,
            },
            "50" => Rational { num: 50, den: 1 },
            "25" => Rational { num: 25, den: 1 },
            "60" => Rational { num: 60, den: 1 },
            "30" => Rational { num: 30, den: 1 },
            "24" => Rational { num: 24, den: 1 },
            _ => return None,
        };
        // no entrelaçado, o número do nome é a taxa de campos
        let fps = if interlaced {
            halve(field_or_frame)
        } else {
            field_or_frame
        };
        Some(Self {
            width,
            height,
            interlaced,
            fps,
        })
    }

    /// Taxa de campos (entrelaçado) ou de quadros (progressivo).
    #[must_use]
    pub fn field_rate(&self) -> Rational {
        if self.interlaced {
            Rational {
                num: self.fps.num * 2,
                den: self.fps.den,
            }
        } else {
            self.fps
        }
    }
}

fn halve(r: Rational) -> Rational {
    if r.num % 2 == 0 {
        Rational {
            num: r.num / 2,
            den: r.den,
        }
    } else {
        Rational {
            num: r.num,
            den: r.den * 2,
        }
    }
}

/// Nome do formato no padrão da tela (`1080i59.94`, `720p50`, `640x360p29.97`).
#[must_use]
pub fn describe(width: u32, height: u32, interlaced: bool, fps: Rational) -> String {
    let rate = if interlaced {
        Rational {
            num: fps.num * 2,
            den: fps.den,
        }
    } else {
        fps
    };
    let v = rate.as_f64();
    let r = if (v - v.round()).abs() < 0.005 {
        format!("{}", v.round())
    } else {
        format!("{v:.2}")
    };
    let size = match (width, height) {
        (1920, 1080) => "1080".to_string(),
        (1280, 720) => "720".to_string(),
        (720, 576) => "576".to_string(),
        (720, 480 | 486) => "480".to_string(),
        (w, h) => format!("{w}x{h}"),
    };
    format!("{size}{}{r}", if interlaced { 'i' } else { 'p' })
}

/// Codec de vídeo de entrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputVideo {
    /// H.264.
    H264,
    /// HEVC.
    Hevc,
    /// MPEG-2.
    Mpeg2,
}

/// Classifica o tipo de mídia anunciado pelo demux. `Err` traz o nome legível do
/// codec recusado (vai na mensagem do `CODEC_NAO_SUPORTADO`).
///
/// # Errors
/// Codec de vídeo que o decoder não decodifica.
pub fn classify_video(media: &str, mpegversion: Option<i32>) -> Result<InputVideo, String> {
    match (media, mpegversion) {
        ("video/x-h264", _) => Ok(InputVideo::H264),
        ("video/x-h265", _) => Ok(InputVideo::Hevc),
        ("video/mpeg", Some(2)) => Ok(InputVideo::Mpeg2),
        ("video/mpeg", Some(4)) => Err("MPEG-4 Part 2".into()),
        ("video/mpeg", _) => Err("MPEG-1".into()),
        ("image/x-jpc", _) => Err("JPEG 2000".into()),
        ("video/x-dirac", _) => Err("Dirac".into()),
        ("video/x-vp9", _) => Err("VP9".into()),
        ("video/x-av1", _) => Err("AV1".into()),
        (other, _) => Err(other.trim_start_matches("video/").to_string()),
    }
}

/// Conta erros de continuidade (`continuity_counter`) por PID, como no TR 101 290
/// (prioridade 1.4): ignora pacotes só de adaptação, aceita um duplicado e respeita
/// o indicador de descontinuidade.
#[derive(Debug, Clone)]
pub struct CcCounter {
    last: Box<[Option<(u8, bool)>; 8192]>, // (cc, já houve duplicado)
    /// Erros acumulados.
    pub errors: u64,
    rest: Vec<u8>,
}

impl Default for CcCounter {
    fn default() -> Self {
        Self {
            last: Box::new([None; 8192]),
            errors: 0,
            rest: Vec::new(),
        }
    }
}

impl CcCounter {
    /// Nova conexão: os contadores de cada PID recomeçam (não é erro), o total fica.
    pub fn new_stream(&mut self) {
        self.last.fill(None);
        self.rest.clear();
    }

    /// Processa bytes de TS (podem chegar quebrados no meio de um pacote).
    pub fn feed(&mut self, data: &[u8]) {
        let mut buf = std::mem::take(&mut self.rest);
        buf.extend_from_slice(data);
        let mut i = 0;
        while i + 188 <= buf.len() {
            if buf[i] != 0x47 {
                // fora de sincronia: procura o próximo 0x47
                i += 1;
                continue;
            }
            self.packet(&buf[i..i + 188]);
            i += 188;
        }
        self.rest = buf[i..].to_vec();
    }

    fn packet(&mut self, p: &[u8]) {
        let pid = usize::from(u16::from(p[1] & 0x1f) << 8 | u16::from(p[2]));
        if pid == 0x1fff {
            return;
        }
        let afc = (p[3] >> 4) & 0x3;
        let cc = p[3] & 0x0f;
        let discontinuity = afc & 0x2 != 0 && p[4] > 0 && p[5] & 0x80 != 0;
        let has_payload = afc & 0x1 != 0;
        let slot = &mut self.last[pid];
        if !has_payload {
            return;
        }
        match *slot {
            Some(_) if discontinuity => *slot = Some((cc, false)),
            Some((prev, dup)) if cc == prev => {
                if dup {
                    self.errors += 1;
                }
                *slot = Some((cc, true));
            }
            Some((prev, _)) => {
                if cc != (prev + 1) & 0x0f {
                    self.errors += 1;
                }
                *slot = Some((cc, false));
            }
            None => *slot = Some((cc, false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatos_sdi() {
        let f = SdiFormat::parse("1080i59.94").unwrap();
        assert_eq!((f.width, f.height, f.interlaced), (1920, 1080, true));
        assert_eq!(
            f.fps,
            Rational {
                num: 30000,
                den: 1001
            }
        );
        assert_eq!(
            f.field_rate(),
            Rational {
                num: 60000,
                den: 1001
            }
        );
        let f = SdiFormat::parse("1080i50").unwrap();
        assert_eq!(f.fps, Rational { num: 25, den: 1 });
        let f = SdiFormat::parse("720p59.94").unwrap();
        assert_eq!((f.width, f.interlaced), (1280, false));
        assert_eq!(
            f.fps,
            Rational {
                num: 60000,
                den: 1001
            }
        );
        assert_eq!(
            SdiFormat::parse("1080p25").unwrap().fps,
            Rational { num: 25, den: 1 }
        );
        for bad in ["", "1080", "1080x50", "999p50", "720p12"] {
            assert!(SdiFormat::parse(bad).is_none(), "{bad}");
        }
        // todos os formatos aceitos pela validação são reconhecidos
        for s in crate::validation::SDI_FORMATS {
            assert!(SdiFormat::parse(s).is_some(), "{s}");
        }
    }

    #[test]
    fn nome_do_formato_detectado() {
        let ntsc = Rational {
            num: 30000,
            den: 1001,
        };
        assert_eq!(describe(1920, 1080, true, ntsc), "1080i59.94");
        assert_eq!(
            describe(1920, 1080, true, Rational { num: 25, den: 1 }),
            "1080i50"
        );
        assert_eq!(
            describe(1280, 720, false, Rational { num: 50, den: 1 }),
            "720p50"
        );
        assert_eq!(describe(640, 360, false, ntsc), "640x360p29.97");
    }

    #[test]
    fn codecs_aceitos_e_recusados() {
        assert_eq!(classify_video("video/x-h264", None), Ok(InputVideo::H264));
        assert_eq!(classify_video("video/x-h265", None), Ok(InputVideo::Hevc));
        assert_eq!(classify_video("video/mpeg", Some(2)), Ok(InputVideo::Mpeg2));
        assert_eq!(classify_video("image/x-jpc", None), Err("JPEG 2000".into()));
        assert_eq!(classify_video("video/x-vp9", None), Err("VP9".into()));
        assert_eq!(classify_video("video/mpeg", Some(1)), Err("MPEG-1".into()));
    }

    fn pkt(pid: u16, cc: u8, afc: u8, disc: bool) -> [u8; 188] {
        let mut p = [0xffu8; 188];
        p[0] = 0x47;
        p[1] = u8::try_from(pid >> 8).unwrap() & 0x1f;
        p[2] = u8::try_from(pid & 0xff).unwrap();
        p[3] = (afc << 4) | (cc & 0x0f);
        if afc & 2 != 0 {
            p[4] = 1;
            p[5] = if disc { 0x80 } else { 0 };
        }
        p
    }

    fn ts(pkts: &[[u8; 188]]) -> Vec<u8> {
        pkts.iter().flatten().copied().collect()
    }

    #[test]
    fn continuidade_sem_erro_com_duplicado_e_so_adaptacao() {
        let mut c = CcCounter::default();
        let mut v = vec![];
        for i in 0..40u8 {
            v.push(pkt(257, i, 1, false));
        }
        v.push(pkt(257, 7, 1, false)); // um duplicado é permitido
        v.push(pkt(257, 5, 2, false)); // só adaptação: não conta
        v.push(pkt(257, 8, 3, false));
        v.push(pkt(0x1fff, 3, 1, false)); // nulo: ignora
        let data = ts(&v);
        // em pedaços quebrados no meio do pacote
        for chunk in data.chunks(100) {
            c.feed(chunk);
        }
        assert_eq!(c.errors, 0);
    }

    #[test]
    fn continuidade_conta_pacotes_perdidos_e_respeita_descontinuidade() {
        let mut c = CcCounter::default();
        let v = [
            pkt(257, 0, 1, false),
            pkt(257, 1, 1, false),
            pkt(257, 3, 1, false), // perdeu o 2
            pkt(257, 4, 1, false),
            pkt(258, 9, 1, false),  // PID novo: sem erro
            pkt(258, 12, 1, false), // perdeu 10 e 11 (1 erro)
            pkt(257, 9, 3, true),   // descontinuidade sinalizada: aceita
            pkt(257, 10, 1, false),
            pkt(257, 10, 1, false), // duplicado 1: ok
            pkt(257, 10, 1, false), // duplicado 2: erro
        ];
        c.feed(&ts(&v));
        assert_eq!(c.errors, 3);
        // reconexão: o fluxo recomeça de outro ponto sem contar erro, e o total fica
        c.new_stream();
        c.feed(&ts(&[pkt(257, 0, 1, false), pkt(258, 5, 1, false)]));
        assert_eq!(c.errors, 3);
    }
}
