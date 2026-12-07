//! Regras do HLS sem E/S (marco M8): GOP alinhado ao segmento, playlist master,
//! segmentos citados nas playlists e política de disco.

use std::fmt::Write as _;

use morfeu_proto::config::Rational;
use morfeu_proto::io::Rendition;

/// Disco acima disso: alarme `DISCO_HLS_CHEIO` (aviso).
pub const DISK_WARN_PCT: f64 = 90.0;
/// Disco acima disso: limpeza dos arquivos que nenhuma playlist cita (T8.6).
pub const DISK_PURGE_PCT: f64 = 98.0;

/// Quadros por GOP para que cada segmento comece num IDR: um GOP por segmento.
#[must_use]
pub fn gop_frames(segment_s: u32, fps: Rational) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (f64::from(segment_s) * fps.as_f64()).round() as u32;
    n.max(1)
}

/// Subdiretório de um perfil.
#[must_use]
pub fn rendition_dir(i: usize) -> String {
    format!("r{i}")
}

/// Subpasta das legendas WebVTT.
pub const SUBS_DIR: &str = "subs";

/// Playlist master (RFC 8216 §4.3.4.2). `BANDWIDTH` é o pico: vídeo + áudio + 10%
/// de sobrecarga do TS. Com `subtitles`, declara o grupo de legendas WebVTT (T10.2).
#[must_use]
pub fn master_playlist(
    renditions: &[Rendition],
    audio_kbps: Option<u32>,
    subtitles: bool,
) -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    if subtitles {
        let _ = writeln!(
            s,
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Português\",LANGUAGE=\"por\",DEFAULT=YES,AUTOSELECT=YES,URI=\"{SUBS_DIR}/index.m3u8\""
        );
    }
    let subs = if subtitles { ",SUBTITLES=\"subs\"" } else { "" };
    // do maior para o menor: alguns players começam pelo primeiro
    let mut idx: Vec<usize> = (0..renditions.len()).collect();
    idx.sort_by_key(|&i| std::cmp::Reverse(renditions[i].bitrate_kbps));
    for i in idx {
        let r = &renditions[i];
        let total = u64::from(r.bitrate_kbps + audio_kbps.unwrap_or(0)) * 1100;
        let codecs = if audio_kbps.is_some() {
            "avc1.4d4028,mp4a.40.2"
        } else {
            "avc1.4d4028"
        };
        let _ = writeln!(
            s,
            "#EXT-X-STREAM-INF:BANDWIDTH={total},RESOLUTION={}x{},CODECS=\"{codecs}\"{subs}\n{}/index.m3u8",
            r.width,
            r.height,
            rendition_dir(i)
        );
    }
    s
}

/// Deixa de legenda (tempos de execução em ns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// Início.
    pub start: u64,
    /// Fim.
    pub end: u64,
    /// Texto (linhas separadas por `\n`).
    pub text: String,
}

fn vtt_time(ns: u64) -> String {
    let ms = ns / 1_000_000;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Segmento WebVTT de `[start, end)` (RFC 8216 §3.5): `X-TIMESTAMP-MAP` liga o tempo
/// local 0 ao PTS do início do segmento de vídeo, e as deixas vêm relativas a ele.
#[must_use]
pub fn vtt_segment(cues: &[Cue], start: u64, end: u64, start_pts: u64) -> String {
    let mut s = format!("WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:{start_pts},LOCAL:00:00:00.000\n");
    for c in cues
        .iter()
        .filter(|c| c.start < end && c.end > start && !c.text.is_empty())
    {
        let a = c.start.max(start) - start;
        let b = c.end.min(end) - start;
        if b <= a {
            continue;
        }
        let _ = write!(s, "\n{} --> {}\n{}\n", vtt_time(a), vtt_time(b), c.text);
    }
    s
}

/// Playlist de mídia das legendas: os mesmos cortes dos segmentos de vídeo.
#[must_use]
pub fn subs_playlist(segments: &[(u64, f64)], target_s: u32, ended: bool) -> String {
    let first = segments.first().map_or(0, |s| s.0);
    let mut s = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{target_s}\n#EXT-X-MEDIA-SEQUENCE:{first}\n"
    );
    for (n, d) in segments {
        let _ = write!(s, "#EXTINF:{d:.3},\nseg{n:05}.vtt\n");
    }
    if ended {
        s.push_str("#EXT-X-ENDLIST\n");
    }
    s
}

/// Arquivos citados numa playlist de mídia.
#[must_use]
pub fn referenced_segments(playlist: &str) -> Vec<String> {
    playlist
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.rsplit('/').next().unwrap_or(l).to_string())
        .collect()
}

/// Marca de break para a playlist, num tempo de execução (ns).
#[derive(Debug, Clone, PartialEq)]
pub struct CueMark {
    /// Tempo de execução do corte.
    pub rt: u64,
    /// Linha a inserir antes do segmento (`#EXT-X-CUE-OUT:DURATION=30` ou `#EXT-X-CUE-IN`).
    pub tag: String,
}

impl CueMark {
    /// Início de break.
    #[must_use]
    pub fn out(rt: u64, duration_s: Option<f64>) -> Self {
        let tag = match duration_s {
            Some(d) => format!("#EXT-X-CUE-OUT:DURATION={}", trim_float(d)),
            None => "#EXT-X-CUE-OUT".to_string(),
        };
        Self { rt, tag }
    }

    /// Volta ao programa.
    #[must_use]
    pub fn back(rt: u64) -> Self {
        Self {
            rt,
            tag: "#EXT-X-CUE-IN".to_string(),
        }
    }
}

fn trim_float(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Tolerância entre o corte e o início do segmento (o segmento começa no IDR do corte).
pub const CUE_TOLERANCE_NS: u64 = 50_000_000;

/// Insere as marcas de break na playlist (T9.5): cada marca vai antes do primeiro
/// segmento que começa no corte ou depois dele. `start_of` dá o tempo de execução do
/// início de cada segmento pelo nome do arquivo.
#[must_use]
pub fn apply_cues(raw: &str, start_of: impl Fn(&str) -> Option<u64>, cues: &[CueMark]) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    // (índice da linha #EXTINF, início e fim do segmento)
    let mut segs: Vec<(usize, u64, u64)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(dur) = l.strip_prefix("#EXTINF:") else {
            continue;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let dur_ns = (dur
            .trim_end_matches(',')
            .split(',')
            .next()
            .unwrap_or("0")
            .parse::<f64>()
            .unwrap_or(0.0)
            * 1e9) as u64;
        if let Some(uri) = lines[i + 1..]
            .iter()
            .find(|x| !x.is_empty() && !x.starts_with('#'))
        {
            let name = uri.rsplit('/').next().unwrap_or(uri);
            if let Some(rt) = start_of(name) {
                segs.push((i, rt, rt + dur_ns));
            }
        }
    }
    let mut before: std::collections::BTreeMap<usize, Vec<&str>> =
        std::collections::BTreeMap::new();
    for c in cues {
        // o segmento que contém o corte (normalmente começa nele, no IDR forçado)
        let hit = segs
            .iter()
            .filter(|(_, start, end)| {
                *start <= c.rt + CUE_TOLERANCE_NS
                    && c.rt + CUE_TOLERANCE_NS < *end + CUE_TOLERANCE_NS
            })
            .max_by_key(|(_, start, _)| *start);
        if let Some((i, _, _)) = hit {
            before.entry(*i).or_default().push(&c.tag);
        }
    }
    let mut out = String::with_capacity(raw.len() + 64);
    for (i, l) in lines.iter().enumerate() {
        if let Some(tags) = before.get(&i) {
            for t in tags {
                out.push_str(t);
                out.push('\n');
            }
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// O que fazer com o disco do HLS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskAction {
    /// Normal.
    Ok,
    /// Avisar.
    Warn,
    /// Avisar e apagar o que nenhuma playlist cita.
    Purge,
}

/// Decide pela ocupação do disco, em %.
#[must_use]
pub fn disk_action(used_pct: f64) -> DiskAction {
    if used_pct >= DISK_PURGE_PCT {
        DiskAction::Purge
    } else if used_pct >= DISK_WARN_PCT {
        DiskAction::Warn
    } else {
        DiskAction::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gop_de_um_segmento() {
        assert_eq!(
            gop_frames(
                4,
                Rational {
                    num: 30000,
                    den: 1001
                }
            ),
            120
        );
        assert_eq!(gop_frames(2, Rational { num: 25, den: 1 }), 50);
        assert_eq!(
            gop_frames(
                6,
                Rational {
                    num: 60000,
                    den: 1001
                }
            ),
            360
        );
        assert_eq!(gop_frames(0, Rational::NTSC), 1);
    }

    #[test]
    fn master_com_perfis_do_maior_para_o_menor() {
        let r = [
            Rendition {
                width: 640,
                height: 360,
                bitrate_kbps: 800,
            },
            Rendition {
                width: 1920,
                height: 1080,
                bitrate_kbps: 5000,
            },
        ];
        let m = master_playlist(&r, Some(128), false);
        assert!(m.starts_with("#EXTM3U\n"));
        let first = m.find("RESOLUTION=1920x1080").unwrap();
        let second = m.find("RESOLUTION=640x360").unwrap();
        assert!(first < second);
        assert!(m.contains("BANDWIDTH=5640800,RESOLUTION=1920x1080,CODECS=\"avc1.4d4028,mp4a.40.2\"\nr1/index.m3u8\n"));
        assert!(m.contains("BANDWIDTH=1020800,RESOLUTION=640x360"));
        assert!(!master_playlist(&r, None, false).contains("mp4a"));
        let m = master_playlist(&r, None, true);
        assert!(m.contains("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\""));
        assert!(m.contains("CODECS=\"avc1.4d4028\",SUBTITLES=\"subs\"\nr1/index.m3u8"));
    }

    #[test]
    fn segmentos_citados() {
        let p = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg00007.ts\n#EXTINF:4.0,\n/hls/a/r0/seg00008.ts\n#EXT-X-ENDLIST";
        assert_eq!(referenced_segments(p), ["seg00007.ts", "seg00008.ts"]);
    }

    #[test]
    fn marcas_de_break_no_segmento_do_corte() {
        let raw = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2.000,\nseg00001.ts\n#EXTINF:1.200,\nseg00002.ts\n#EXTINF:2.000,\nseg00003.ts\n#EXTINF:2.000,\nseg00004.ts\n";
        let s = 1_000_000_000u64;
        let start = |n: &str| match n {
            "seg00001.ts" => Some(10 * s),
            "seg00002.ts" => Some(12 * s),
            "seg00003.ts" => Some(13 * s + s / 5), // corte de break: segmento curto antes
            "seg00004.ts" => Some(15 * s + s / 5),
            _ => None,
        };
        let cues = [
            CueMark::out(13 * s + s / 5 - 10_000_000, Some(30.0)),
            CueMark::back(15 * s + s / 5),
            CueMark::back(99 * s), // ainda no futuro: nada
        ];
        let p = apply_cues(raw, start, &cues);
        assert!(
            p.contains("seg00002.ts\n#EXT-X-CUE-OUT:DURATION=30\n#EXTINF:2.000,\nseg00003.ts"),
            "{p}"
        );
        assert!(
            p.contains("seg00003.ts\n#EXT-X-CUE-IN\n#EXTINF:2.000,\nseg00004.ts"),
            "{p}"
        );
        assert_eq!(p.matches("CUE").count(), 2);
        // sem marcas, a playlist sai igual
        assert_eq!(apply_cues(raw, start, &[]), raw);
        assert_eq!(
            CueMark::out(0, Some(29.97)).tag,
            "#EXT-X-CUE-OUT:DURATION=29.97"
        );
        assert_eq!(CueMark::out(0, None).tag, "#EXT-X-CUE-OUT");
    }

    #[test]
    fn webvtt_do_segmento_e_playlist_de_legendas() {
        let s = 1_000_000_000u64;
        let cues = [
            Cue {
                start: 9 * s,
                end: 11 * s,
                text: "MORFEU OK".into(),
            },
            Cue {
                start: 11 * s,
                end: 15 * s,
                text: "MORFEU OK\nSEGUNDA".into(),
            },
            Cue {
                start: 30 * s,
                end: 31 * s,
                text: "fora".into(),
            },
        ];
        let v = vtt_segment(&cues, 10 * s, 12 * s, 324_900_000);
        assert_eq!(
            v,
            "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:324900000,LOCAL:00:00:00.000\n\n\
             00:00:00.000 --> 00:00:01.000\nMORFEU OK\n\n\
             00:00:01.000 --> 00:00:02.000\nMORFEU OK\nSEGUNDA\n"
        );
        assert_eq!(vtt_time(3_725_042_000_000), "01:02:05.042");
        let p = subs_playlist(&[(7, 2.002), (8, 1.5)], 2, true);
        assert!(p.contains("#EXT-X-MEDIA-SEQUENCE:7\n#EXTINF:2.002,\nseg00007.vtt\n#EXTINF:1.500,\nseg00008.vtt\n#EXT-X-ENDLIST"));
    }

    #[test]
    fn politica_de_disco() {
        assert_eq!(disk_action(50.0), DiskAction::Ok);
        assert_eq!(disk_action(90.0), DiskAction::Warn);
        assert_eq!(disk_action(97.9), DiskAction::Warn);
        assert_eq!(disk_action(98.0), DiskAction::Purge);
    }
}
