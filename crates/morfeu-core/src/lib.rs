//! Regras de negócio puras (sem E/S) do Morfeu: validação de canais, conflitos
//! de rede e de portas SDI, estimativa de capacidade e máquina de estados.
//!
//! Nada aqui acessa disco, rede ou relógio do sistema, para que todas as regras
//! sejam testáveis com testes unitários rápidos.

pub mod abnt_cc;
pub mod alarm;
pub mod biss;
pub mod bts;
pub mod capacity;
pub mod cea608;
pub mod conflicts;
pub mod decoder;
pub mod health;
pub mod hitachi;
pub mod hls;
pub mod isdb_frame;
pub mod mpts;
pub mod prometheus;
pub mod scte104;
pub mod scte35;
pub mod srt;
pub mod state;
pub mod tsfix;
pub mod tsread;
pub mod validation;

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
