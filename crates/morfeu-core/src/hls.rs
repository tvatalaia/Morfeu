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

/// Playlist master (RFC 8216 §4.3.4.2). `BANDWIDTH` é o pico: vídeo + áudio + 10%
/// de sobrecarga do TS.
#[must_use]
pub fn master_playlist(renditions: &[Rendition], audio_kbps: Option<u32>) -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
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
            "#EXT-X-STREAM-INF:BANDWIDTH={total},RESOLUTION={}x{},CODECS=\"{codecs}\"\n{}/index.m3u8",
            r.width,
            r.height,
            rendition_dir(i)
        );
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
        let m = master_playlist(&r, Some(128));
        assert!(m.starts_with("#EXTM3U\n"));
        let first = m.find("RESOLUTION=1920x1080").unwrap();
        let second = m.find("RESOLUTION=640x360").unwrap();
        assert!(first < second);
        assert!(m.contains("BANDWIDTH=5640800,RESOLUTION=1920x1080,CODECS=\"avc1.4d4028,mp4a.40.2\"\nr1/index.m3u8\n"));
        assert!(m.contains("BANDWIDTH=1020800,RESOLUTION=640x360"));
        assert!(!master_playlist(&r, None).contains("mp4a"));
    }

    #[test]
    fn segmentos_citados() {
        let p = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4.0,\nseg00007.ts\n#EXTINF:4.0,\n/hls/a/r0/seg00008.ts\n#EXT-X-ENDLIST";
        assert_eq!(referenced_segments(p), ["seg00007.ts", "seg00008.ts"]);
    }

    #[test]
    fn politica_de_disco() {
        assert_eq!(disk_action(50.0), DiskAction::Ok);
        assert_eq!(disk_action(90.0), DiskAction::Warn);
        assert_eq!(disk_action(97.9), DiskAction::Warn);
        assert_eq!(disk_action(98.0), DiskAction::Purge);
    }
}
