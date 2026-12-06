//! Estados do canal (`USER_FLOWS.md` §5). As transições ficam em `morfeu-core::state`.

use serde::{Deserialize, Serialize};

/// Estado ao vivo de um canal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelState {
    /// Parado.
    Stopped,
    /// Montando o pipeline.
    Starting,
    /// No ar com entrada.
    OnAir,
    /// No ar sem entrada (slate).
    NoInput,
    /// No ar com alarme maior.
    Degraded,
    /// Processo morreu; aguardando o watchdog.
    Restarting,
    /// Encerrando as saídas.
    Stopping,
    /// Falhou; exige ação do operador.
    Failed,
}

impl ChannelState {
    /// O canal está transmitindo (com ou sem entrada).
    #[must_use]
    pub fn is_running(self) -> bool {
        matches!(self, Self::OnAir | Self::NoInput | Self::Degraded)
    }
}
