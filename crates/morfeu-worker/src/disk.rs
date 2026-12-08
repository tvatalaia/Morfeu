//! Disco do HLS (T8.6): ocupação, alarme e limpeza do que nenhuma playlist cita.

use std::collections::HashSet;
use std::path::Path;

use morfeu_core::hls::referenced_segments;

/// Ocupação do sistema de arquivos que contém `path`, em %.
#[must_use]
pub fn used_pct(path: &Path) -> Option<f64> {
    let s = nix::sys::statvfs::statvfs(path).ok()?;
    if s.blocks() == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, clippy::unnecessary_cast)]
    let (total, avail) = (s.blocks() as f64, s.blocks_available() as f64);
    Some((1.0 - avail / total) * 100.0)
}

/// Apaga, sob `root` (`<hls>/<canal>`), os segmentos que nenhuma playlist cita, os
/// temporários e as pastas de saídas que não estão mais no ar. Devolve quantos
/// arquivos saíram.
#[must_use]
pub fn purge_stale(root: &Path, active: &[String]) -> usize {
    let mut removed = 0;
    let Ok(outs) = std::fs::read_dir(root) else {
        return 0;
    };
    for out in outs.filter_map(Result::ok) {
        let path = out.path();
        if !path.is_dir() {
            continue;
        }
        let name = out.file_name().to_string_lossy().to_string();
        if !active.contains(&name) {
            removed += count_files(&path);
            let _ = std::fs::remove_dir_all(&path);
            continue;
        }
        let Ok(rends) = std::fs::read_dir(&path) else {
            continue;
        };
        for r in rends
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
        {
            let keep: HashSet<String> = std::fs::read_to_string(r.join("index.m3u8"))
                .map(|p| referenced_segments(&p).into_iter().collect())
                .unwrap_or_default();
            // sem playlist ainda: não mexe nos segmentos dessa pasta
            if keep.is_empty() {
                continue;
            }
            let oldest_cited = keep.iter().filter_map(|n| seq_of(n)).min();
            let Ok(files) = std::fs::read_dir(&r) else {
                continue;
            };
            for f in files.filter_map(Result::ok) {
                let n = f.file_name().to_string_lossy().to_string();
                let ext = f
                    .path()
                    .extension()
                    .map(std::ffi::OsStr::to_ascii_lowercase);
                let stale = match ext.as_ref().and_then(|e| e.to_str()) {
                    Some("ts") => !keep.contains(&n) && !still_tracked(&n, oldest_cited),
                    Some("tmp") => true,
                    _ => false,
                };
                if stale && std::fs::remove_file(f.path()).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// Segmentos que o `hlssink2` ainda vai apagar sozinho: ele guarda `max-files`
/// (= tamanho da playlist + 3) e apaga o mais velho a cada segmento novo. Se a limpeza
/// apagar antes, o `hlssink2` falha ao não achar o arquivo (achado do teste de longa
/// duração).
const HLSSINK_EXTRA_FILES: u64 = 3;

fn still_tracked(name: &str, oldest_cited: Option<u64>) -> bool {
    match (seq_of(name), oldest_cited) {
        (Some(s), Some(o)) => s + HLSSINK_EXTRA_FILES >= o,
        _ => false,
    }
}

/// Número do segmento em `seg00042.ts`.
fn seq_of(name: &str) -> Option<u64> {
    name.strip_suffix(".ts")?
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .ok()
}

fn count_files(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |it| {
        it.filter_map(Result::ok)
            .map(|e| {
                let p = e.path();
                if p.is_dir() {
                    count_files(&p)
                } else {
                    1
                }
            })
            .sum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocupacao_do_disco_e_um_percentual() {
        let p = used_pct(&std::env::temp_dir()).unwrap();
        assert!((0.0..=100.0).contains(&p), "{p}");
        assert!(used_pct(Path::new("/nao/existe")).is_none());
    }

    #[test]
    fn limpeza_mantem_so_o_que_a_playlist_cita() {
        let root = std::env::temp_dir().join(format!("morfeu-purga-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let r0 = root.join("hls1/r0");
        std::fs::create_dir_all(&r0).unwrap();
        std::fs::create_dir_all(root.join("velha/r0")).unwrap();
        std::fs::write(
            r0.join("index.m3u8"),
            "#EXTM3U\n#EXTINF:2,\nseg00010.ts\n#EXTINF:2,\nseg00011.ts\n",
        )
        .unwrap();
        for n in [
            "seg00003.ts",
            "seg00006.ts",
            "seg00008.ts",
            "seg00009.ts",
            "seg00010.ts",
            "seg00011.ts",
            "x.tmp",
        ] {
            std::fs::write(r0.join(n), b"x").unwrap();
        }
        std::fs::write(root.join("velha/r0/seg00001.ts"), b"x").unwrap();
        std::fs::write(root.join("velha/master.m3u8"), b"x").unwrap();

        let n = purge_stale(&root, &["hls1".to_string()]);
        assert_eq!(
            n, 5,
            "2 segmentos órfãos + 1 temporário + 2 da saída removida"
        );
        let mut left: Vec<_> = std::fs::read_dir(&r0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        // 8 e 9 saíram da playlist mas o hlssink2 ainda vai apagá-los: ficam
        assert_eq!(
            left,
            [
                "index.m3u8",
                "seg00008.ts",
                "seg00009.ts",
                "seg00010.ts",
                "seg00011.ts"
            ]
        );
        assert!(!root.join("velha").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
