//! Tipos compartilhados entre `morfeu-api` e `morfeu-worker`: configuração de canais,
//! entradas e saídas, segredos mascarados, estados e o protocolo IPC.
//!
//! Este crate não tem lógica de negócio (ela fica em `morfeu-core`).

pub mod config;
pub mod io;
pub mod ipc;
pub mod mpts;
pub mod remux;
pub mod secret;
pub mod state;
pub mod worker;

pub use ipc::{Envelope, IPC_PROTOCOL_VERSION};
