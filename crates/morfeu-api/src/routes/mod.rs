//! Rotas HTTP.
//!
//! Os erros possíveis de cada rota estão documentados no `API_SPEC.md` (§3 e §5),
//! não repetidos aqui em cada função.
#![allow(clippy::missing_errors_doc)]

pub mod alarms;
pub mod audit;
pub mod auth;
pub mod channels;
pub mod config;
pub mod diagnostics;
pub mod metrics;
pub mod muxes;
pub mod notifications;
pub mod ops;
pub mod outputs;
pub mod presets;
pub mod remuxes;
pub mod secrets;
pub mod setup;
pub mod slates;
pub mod splices;
pub mod system;
pub mod tokens;
pub mod users;
pub mod ws;
