//! Configuração entregue pela API ao worker de um canal (ARCHITECTURE §3.1).
//!
//! A API grava este JSON em `/run/morfeu/channels/<id>/config.json` (memória,
//! permissão 0600). Os segredos vão **à parte**, em [`WorkerConfig::secrets`],
//! porque [`crate::secret::SecretField`] sempre se serializa mascarado.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::io::ChannelSpec;

/// Versão do esquema deste arquivo.
pub const WORKER_CONFIG_VERSION: u32 = 1;

/// Configuração de um worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    /// Versão do esquema.
    pub v: u32,
    /// Id do canal.
    pub channel_id: String,
    /// Fontes de teste no lugar da DeckLink e codificação só em CPU.
    #[serde(default)]
    pub emulation: bool,
    /// Canal.
    pub spec: ChannelSpec,
    /// Segredos em claro, por campo estável (ex.: `input.srt.passphrase`,
    /// `output:<id da saída>.srt.passphrase`).
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    /// Imagem do slate (PNG ou JPEG); `None` = barras de cor (ou preto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slate_image: Option<PathBuf>,
    /// Diretório do canal em `/run` (socket de controle, miniatura).
    pub run_dir: PathBuf,
    /// Diretório HLS do canal (`/var/lib/morfeu/hls/<canal>`); padrão: `<run_dir>/hls`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hls_dir: Option<PathBuf>,
    /// Identificador permanente de cada porta SDI usada (`decklink:<n>:<p>` →
    /// `persistent-id` do GStreamer). Com ele o worker abre a placa certa mesmo se a ordem
    /// das placas mudar; sem ele, usa o número da placa.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sdi_persistent: BTreeMap<String, i64>,
    /// Motor da legenda automática (quando `captions.auto` está ligado e instalado).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_captions: Option<AutoCaptionsEngine>,
}

/// Como o worker roda o reconhecimento de fala (Calíope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoCaptionsEngine {
    /// Programa (o Python do ambiente do Calíope, ou um motor de teste).
    pub program: PathBuf,
    /// Argumentos (script, modelo, aparelho, vocabulário…).
    #[serde(default)]
    pub args: Vec<String>,
    /// Modelo, para mostrar no painel.
    pub model: String,
    /// Variáveis de ambiente do motor.
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

impl WorkerConfig {
    /// Caminho do socket de controle.
    #[must_use]
    pub fn socket_path(&self) -> PathBuf {
        self.run_dir.join("ctl.sock")
    }

    /// Caminho da miniatura.
    #[must_use]
    pub fn thumbnail_path(&self) -> PathBuf {
        self.run_dir.join("thumb.jpg")
    }

    /// Raiz HLS do canal (uma pasta por saída HLS).
    #[must_use]
    pub fn hls_root(&self) -> PathBuf {
        self.hls_dir
            .clone()
            .unwrap_or_else(|| self.run_dir.join("hls"))
    }

    /// Caminho padrão do arquivo de configuração dentro de `run_dir`.
    #[must_use]
    pub fn file_in(run_dir: &Path) -> PathBuf {
        run_dir.join("config.json")
    }
}
