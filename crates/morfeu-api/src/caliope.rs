//! Legenda automática (Calíope): onde está o motor, qual modelo usar e o vocabulário da
//! emissora. O reconhecimento roda dentro do canal (`morfeu-worker`, ver `autocap.rs`);
//! aqui só se monta como chamá-lo.

use std::path::{Path, PathBuf};

use morfeu_proto::worker::AutoCaptionsEngine;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::state::AppState;

/// Vocabulário da emissora.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vocabulary {
    /// Nomes que o reconhecimento deve conhecer (apresentadores, bairros, programas).
    #[serde(default)]
    pub terms: Vec<String>,
    /// Correções no texto pronto: `[errado, certo]`.
    #[serde(default)]
    pub fixes: Vec<(String, String)>,
}

/// Programa que roda o motor: o `caliope-run` que o `morfeuctl legenda instalar` cria
/// (acerta as bibliotecas da GPU e o modo sem internet) ou, sem ele, o Python do ambiente.
#[must_use]
pub fn python(cfg: &Config) -> PathBuf {
    let run = cfg.caliope_dir.join("bin").join("caliope-run");
    if run.exists() {
        run
    } else {
        cfg.caliope_dir.join("bin").join("python")
    }
}

/// Pasta dos modelos baixados.
#[must_use]
pub fn models_dir(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("caliope").join("modelos")
}

/// Arquivo do vocabulário que o motor relê quando muda.
#[must_use]
pub fn vocab_file(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("caliope").join("vocabulario.json")
}

/// Há GPU NVIDIA com driver carregado?
#[must_use]
pub fn has_nvidia() -> bool {
    Path::new("/proc/driver/nvidia/version").exists()
}

/// Modelo e aparelho: `auto` escolhe pelo hardware.
#[must_use]
pub fn model_and_device(cfg: &Config) -> (String, &'static str) {
    let gpu = has_nvidia() && !cfg.emulation;
    let device = if gpu { "cuda" } else { "cpu" };
    let model = if cfg.caliope_model == "auto" {
        if gpu { "large-v3-turbo" } else { "medium" }.to_string()
    } else {
        cfg.caliope_model.clone()
    };
    (model, device)
}

/// O motor está instalado (ambiente e script existem)?
#[must_use]
pub fn installed(cfg: &Config) -> bool {
    python(cfg).exists() && cfg.caliope_script.exists()
}

/// Como o canal chama o motor; `None` quando não está instalado.
#[must_use]
pub fn engine(cfg: &Config) -> Option<AutoCaptionsEngine> {
    if !installed(cfg) {
        return None;
    }
    let (model, device) = model_and_device(cfg);
    Some(AutoCaptionsEngine {
        program: python(cfg),
        args: vec![
            cfg.caliope_script.display().to_string(),
            "--model".into(),
            model.clone(),
            "--device".into(),
            device.into(),
            "--threads".into(),
            cfg.caliope_threads.to_string(),
            "--models-dir".into(),
            models_dir(cfg).display().to_string(),
            "--vocab".into(),
            vocab_file(cfg).display().to_string(),
        ],
        model,
        // o modelo é baixado na instalação; no ar, nada de internet
        env: vec![
            ("HF_HUB_OFFLINE".into(), "1".into()),
            (
                "HF_HOME".into(),
                cfg.data_dir
                    .join("caliope")
                    .join("hf")
                    .display()
                    .to_string(),
            ),
        ],
    })
}

/// Vocabulário gravado.
///
/// # Errors
/// Banco.
pub async fn load(st: &AppState) -> Result<Vocabulary, sqlx::Error> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT terms, fixes FROM caliope_vocab WHERE id = 1")
            .fetch_optional(&st.db)
            .await?;
    Ok(row.map_or_else(Vocabulary::default, |(t, f)| Vocabulary {
        terms: serde_json::from_str(&t).unwrap_or_default(),
        fixes: serde_json::from_str(&f).unwrap_or_default(),
    }))
}

/// Grava o arquivo que o motor lê (na partida e a cada mudança).
///
/// # Errors
/// Disco.
pub fn write_file(cfg: &Config, v: &Vocabulary) -> std::io::Result<()> {
    let path = vocab_file(cfg);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v).unwrap_or_default())?;
    std::fs::rename(tmp, path)
}

/// Limpa o vocabulário vindo do painel: sem vazios e repetidos, até 200 termos e 200
/// correções.
#[must_use]
pub fn normalize(v: Vocabulary) -> Vocabulary {
    let mut terms: Vec<String> = Vec::new();
    for t in v.terms {
        let t = t.trim().to_string();
        if !t.is_empty()
            && t.chars().count() <= 60
            && !terms.iter().any(|x| x.eq_ignore_ascii_case(&t))
        {
            terms.push(t);
        }
    }
    terms.truncate(200);
    let mut fixes: Vec<(String, String)> = Vec::new();
    for (w, r) in v.fixes {
        let (w, r) = (w.trim().to_string(), r.trim().to_string());
        if !w.is_empty() && w.chars().count() <= 80 && r.chars().count() <= 80 {
            fixes.push((w, r));
        }
    }
    fixes.truncate(200);
    Vocabulary { terms, fixes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulario_limpo() {
        let v = normalize(Vocabulary {
            terms: vec![
                " Aracaju ".into(),
                "aracaju".into(),
                String::new(),
                "Atalaia".into(),
            ],
            fixes: vec![
                ("ara caju".into(), "Aracaju".into()),
                (" ".into(), "x".into()),
            ],
        });
        assert_eq!(v.terms, vec!["Aracaju", "Atalaia"]);
        assert_eq!(
            v.fixes,
            vec![("ara caju".to_string(), "Aracaju".to_string())]
        );
    }

    #[test]
    fn modelo_automatico_e_motor_ausente() {
        let mut c = Config::for_tests();
        c.caliope_dir = "/nao/existe".into();
        assert!(engine(&c).is_none());
        // emulação nunca usa a GPU
        assert_eq!(model_and_device(&c), ("medium".to_string(), "cpu"));
        c.caliope_model = "small".into();
        assert_eq!(model_and_device(&c).0, "small");
    }
}
