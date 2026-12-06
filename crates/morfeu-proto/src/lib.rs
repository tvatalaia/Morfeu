//! Tipos compartilhados entre `morfeu-api` e `morfeu-worker`.
//!
//! Nesta fase (setup) o crate contém apenas o envelope do protocolo IPC.
//! Os tipos de configuração de canal entram no marco M2 (ver `EXECUTION_PLAN.md`).

use serde::{Deserialize, Serialize};

/// Versão do protocolo IPC entre API e worker (campo `v` de cada mensagem).
pub const IPC_PROTOCOL_VERSION: u16 = 1;

/// Envelope de toda mensagem trocada pelo socket Unix de controle de um canal.
///
/// Cada mensagem ocupa uma linha de JSON (`\n` como delimitador).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    /// Versão do protocolo; ver [`IPC_PROTOCOL_VERSION`].
    pub v: u16,
    /// Identificador de correlação para comandos e respostas; ausente em eventos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Conteúdo da mensagem.
    #[serde(flatten)]
    pub body: T,
}

impl<T> Envelope<T> {
    /// Cria um envelope na versão atual do protocolo.
    pub fn new(id: Option<String>, body: T) -> Self {
        Self {
            v: IPC_PROTOCOL_VERSION,
            id,
            body,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Msg {
        Ping,
    }

    #[test]
    fn envelope_roundtrip_mantem_versao_e_id() {
        let env = Envelope::new(Some("abc".into()), Msg::Ping);
        let line = serde_json::to_string(&env).unwrap();
        assert_eq!(line, r#"{"v":1,"id":"abc","type":"ping"}"#);
        let back: Envelope<Msg> = serde_json::from_str(&line).unwrap();
        assert_eq!(back, env);
    }

    #[test]
    fn envelope_sem_id_omite_o_campo() {
        let line = serde_json::to_string(&Envelope::new(None, Msg::Ping)).unwrap();
        assert!(!line.contains("\"id\""));
    }
}
