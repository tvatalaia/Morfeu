//! Regras de negócio puras (sem E/S) do Morfeu.
//!
//! Validação de configuração, detecção de conflitos e estimativa de capacidade
//! entram nos marcos M2 e M5 (ver `EXECUTION_PLAN.md`). Este crate não faz
//! E/S, para que todas as regras sejam testáveis em testes unitários rápidos.

/// Versão do pacote, exposta para a API e os workers.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Versão do protocolo IPC suportada por este build.
pub const IPC_PROTOCOL_VERSION: u16 = morfeu_proto::IPC_PROTOCOL_VERSION;

#[cfg(test)]
mod tests {
    #[test]
    fn versao_do_pacote_nao_vazia() {
        assert!(!super::VERSION.is_empty());
    }
}
