//! Máquina de estados do canal e política do watchdog (T2.9, US-10.2, US-10.3).
//!
//! As transições seguem o diagrama do `USER_FLOWS.md` §5. Qualquer outra
//! combinação de estado e evento é recusada com [`InvalidTransition`].

use std::collections::VecDeque;

use morfeu_proto::state::ChannelState;

/// Evento que pode mudar o estado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelEvent {
    /// Pedido de início (operador, API ou `autostart`).
    Start,
    /// Pipeline montado; `input_present` diz se há sinal.
    PipelineUp {
        /// Há sinal de entrada.
        input_present: bool,
    },
    /// O pipeline não subiu no tempo limite (10 s).
    StartTimeout,
    /// Entrada perdida.
    InputLost,
    /// Entrada voltou.
    InputRestored,
    /// Alarme maior aberto (ex.: perda SRT alta).
    Degraded,
    /// Alarme maior fechado.
    Normalized,
    /// O processo do worker morreu ou travou.
    ProcessDied,
    /// O watchdog decidiu tentar de novo.
    WatchdogRetry,
    /// O watchdog desistiu (5 falhas em 10 min).
    WatchdogGiveUp,
    /// Pedido de parada.
    Stop,
    /// As saídas foram encerradas.
    Stopped,
}

/// Resultado de aplicar um evento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// O estado mudou.
    Changed(ChannelState),
    /// Pedido já atendido (ex.: iniciar um canal no ar); a API devolve 200 com o estado atual.
    Unchanged(ChannelState),
}

impl Transition {
    /// Estado resultante.
    #[must_use]
    pub fn state(self) -> ChannelState {
        match self {
            Self::Changed(s) | Self::Unchanged(s) => s,
        }
    }
}

/// Combinação de estado e evento sem transição definida.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("transição inválida: evento {event:?} no estado {from:?}")]
pub struct InvalidTransition {
    /// Estado atual.
    pub from: ChannelState,
    /// Evento recebido.
    pub event: ChannelEvent,
}

/// Aplica um evento ao estado.
///
/// # Errors
/// [`InvalidTransition`] quando o evento não faz sentido no estado atual.
// A tabela fica agrupada pelos fluxos do USER_FLOWS.md (início, no ar, falha, parada),
// não pelo resultado: é assim que ela é conferida contra o diagrama.
#[allow(clippy::match_same_arms)]
pub fn apply(from: ChannelState, event: ChannelEvent) -> Result<Transition, InvalidTransition> {
    use ChannelEvent as E;
    use ChannelState as S;
    use Transition::{Changed, Unchanged};

    let t = match (from, event) {
        // início
        (S::Stopped | S::Failed, E::Start) => Changed(S::Starting),
        (S::Starting | S::OnAir | S::NoInput | S::Degraded | S::Restarting, E::Start) => {
            Unchanged(from)
        }
        (
            S::Starting,
            E::PipelineUp {
                input_present: true,
            },
        ) => Changed(S::OnAir),
        (
            S::Starting,
            E::PipelineUp {
                input_present: false,
            },
        ) => Changed(S::NoInput),
        (S::Starting, E::StartTimeout) => Changed(S::Failed),

        // no ar
        (S::OnAir | S::Degraded, E::InputLost) => Changed(S::NoInput),
        (S::NoInput, E::InputLost) => Unchanged(from),
        (S::NoInput, E::InputRestored) => Changed(S::OnAir),
        (S::OnAir | S::Degraded, E::InputRestored) => Unchanged(from),
        (S::OnAir, E::Degraded) => Changed(S::Degraded),
        (S::Degraded | S::NoInput, E::Degraded) => Unchanged(from),
        (S::Degraded, E::Normalized) => Changed(S::OnAir),
        (S::OnAir | S::NoInput, E::Normalized) => Unchanged(from),

        // falha do processo e watchdog
        (S::Starting | S::OnAir | S::NoInput | S::Degraded, E::ProcessDied) => {
            Changed(S::Restarting)
        }
        (S::Restarting, E::WatchdogRetry) => Changed(S::Starting),
        (S::Restarting, E::WatchdogGiveUp) => Changed(S::Failed),

        // parada
        (S::Starting | S::OnAir | S::NoInput | S::Degraded, E::Stop) => Changed(S::Stopping),
        (S::Restarting | S::Failed, E::Stop) => Changed(S::Stopped),
        (S::Stopped | S::Stopping, E::Stop) => Unchanged(from),
        (S::Stopping, E::Stopped | E::ProcessDied) => Changed(S::Stopped),

        _ => return Err(InvalidTransition { from, event }),
    };
    Ok(t)
}

/// Decisão do watchdog após uma falha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogDecision {
    /// Reiniciar o canal.
    Restart,
    /// Desistir e ir para `failed` com alarme crítico.
    GiveUp,
}

/// Política de reinício: até `max_failures - 1` reinícios dentro da janela (US-10.3).
#[derive(Debug, Clone)]
pub struct RestartPolicy {
    max_failures: usize,
    window_ms: u64,
    failures: VecDeque<u64>,
}

impl Default for RestartPolicy {
    /// 5 falhas em 10 minutos, igual ao `StartLimitBurst` do systemd (ADR-004).
    fn default() -> Self {
        Self::new(5, 10 * 60 * 1000)
    }
}

impl RestartPolicy {
    /// Política com limite e janela próprios.
    #[must_use]
    pub fn new(max_failures: usize, window_ms: u64) -> Self {
        Self {
            max_failures: max_failures.max(1),
            window_ms,
            failures: VecDeque::new(),
        }
    }

    /// Registra uma falha no instante `now_ms` (relógio monotônico) e decide.
    pub fn on_failure(&mut self, now_ms: u64) -> WatchdogDecision {
        while self
            .failures
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) >= self.window_ms)
        {
            self.failures.pop_front();
        }
        self.failures.push_back(now_ms);
        if self.failures.len() >= self.max_failures {
            WatchdogDecision::GiveUp
        } else {
            WatchdogDecision::Restart
        }
    }

    /// Zera o histórico (início manual pelo operador).
    pub fn reset(&mut self) {
        self.failures.clear();
    }

    /// Falhas dentro da janela.
    #[must_use]
    pub fn recent_failures(&self) -> usize {
        self.failures.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelEvent as E;
    use ChannelState as S;

    const ALL_STATES: [S; 8] = [
        S::Stopped,
        S::Starting,
        S::OnAir,
        S::NoInput,
        S::Degraded,
        S::Restarting,
        S::Stopping,
        S::Failed,
    ];

    fn go(from: S, e: E) -> S {
        apply(from, e).unwrap().state()
    }

    #[test]
    fn ciclo_feliz_inicio_no_ar_e_parada() {
        let mut s = S::Stopped;
        for (e, expected) in [
            (E::Start, S::Starting),
            (
                E::PipelineUp {
                    input_present: true,
                },
                S::OnAir,
            ),
            (E::Stop, S::Stopping),
            (E::Stopped, S::Stopped),
        ] {
            s = go(s, e);
            assert_eq!(s, expected);
        }
    }

    #[test]
    fn inicio_sem_entrada_vai_para_sem_entrada_e_volta_com_o_sinal() {
        let s = go(
            S::Starting,
            E::PipelineUp {
                input_present: false,
            },
        );
        assert_eq!(s, S::NoInput);
        assert_eq!(go(s, E::InputRestored), S::OnAir);
        assert_eq!(go(S::OnAir, E::InputLost), S::NoInput);
    }

    #[test]
    fn degradado_e_normalizado() {
        assert_eq!(go(S::OnAir, E::Degraded), S::Degraded);
        assert_eq!(go(S::Degraded, E::Normalized), S::OnAir);
        assert_eq!(go(S::Degraded, E::InputLost), S::NoInput);
    }

    #[test]
    fn pipeline_que_nao_sobe_vai_para_falha() {
        assert_eq!(go(S::Starting, E::StartTimeout), S::Failed);
        assert_eq!(go(S::Failed, E::Start), S::Starting);
        assert_eq!(go(S::Failed, E::Stop), S::Stopped);
    }

    #[test]
    fn morte_do_processo_em_qualquer_estado_no_ar_vai_para_reinicio() {
        for s in [S::Starting, S::OnAir, S::NoInput, S::Degraded] {
            assert_eq!(go(s, E::ProcessDied), S::Restarting, "{s:?}");
        }
        assert_eq!(go(S::Restarting, E::WatchdogRetry), S::Starting);
        assert_eq!(go(S::Restarting, E::WatchdogGiveUp), S::Failed);
        assert_eq!(go(S::Restarting, E::Stop), S::Stopped);
    }

    #[test]
    fn processo_que_morre_durante_a_parada_conta_como_parado() {
        assert_eq!(go(S::Stopping, E::ProcessDied), S::Stopped);
    }

    #[test]
    fn iniciar_no_ar_e_parar_parado_sao_idempotentes() {
        for s in [
            S::Starting,
            S::OnAir,
            S::NoInput,
            S::Degraded,
            S::Restarting,
        ] {
            assert_eq!(apply(s, E::Start).unwrap(), Transition::Unchanged(s));
        }
        for s in [S::Stopped, S::Stopping] {
            assert_eq!(apply(s, E::Stop).unwrap(), Transition::Unchanged(s));
        }
    }

    #[test]
    fn transicoes_sem_sentido_sao_recusadas() {
        for (s, e) in [
            (
                S::Stopped,
                E::PipelineUp {
                    input_present: true,
                },
            ),
            (S::Stopped, E::InputLost),
            (S::OnAir, E::WatchdogRetry),
            (S::Failed, E::InputRestored),
            (S::Stopping, E::Start),
            (S::Stopped, E::ProcessDied),
        ] {
            let err = apply(s, e).unwrap_err();
            assert_eq!(err, InvalidTransition { from: s, event: e });
        }
    }

    #[test]
    fn todo_estado_tem_um_caminho_para_parado() {
        for s in ALL_STATES {
            let mut cur = s;
            for e in [E::Stop, E::Stopped] {
                if let Ok(t) = apply(cur, e) {
                    cur = t.state();
                }
            }
            assert_eq!(cur, S::Stopped, "a partir de {s:?}");
        }
    }

    #[test]
    fn watchdog_desiste_na_quinta_falha_em_10_minutos() {
        let mut p = RestartPolicy::default();
        let min = 60_000;

        let d: Vec<_> = (0..5).map(|i| p.on_failure(i * min)).collect();

        assert_eq!(&d[..4], &[WatchdogDecision::Restart; 4]);
        assert_eq!(d[4], WatchdogDecision::GiveUp);
    }

    #[test]
    fn falhas_antigas_saem_da_janela() {
        let mut p = RestartPolicy::default();
        let min = 60_000;
        for i in 0..4 {
            assert_eq!(p.on_failure(i * min), WatchdogDecision::Restart);
        }

        // 10,5 minutos depois da primeira: só ela saiu da janela
        assert_eq!(p.on_failure(10 * min + 30_000), WatchdogDecision::Restart);
        assert_eq!(p.recent_failures(), 4);
    }

    #[test]
    fn reinicio_manual_zera_o_historico() {
        let mut p = RestartPolicy::new(2, 1000);
        assert_eq!(p.on_failure(0), WatchdogDecision::Restart);
        p.reset();
        assert_eq!(p.on_failure(1), WatchdogDecision::Restart);
        assert_eq!(p.on_failure(2), WatchdogDecision::GiveUp);
    }

    #[test]
    fn estado_serializa_como_na_api() {
        let json = serde_json::to_string(&S::NoInput).unwrap();
        assert_eq!(json, "\"no_input\"");
        assert!(S::Degraded.is_running());
        assert!(!S::Restarting.is_running());
    }
}
