//! Perfis e permissões (`SECURITY_AND_COMPLIANCE.md` §3).

use serde::{Deserialize, Serialize};

/// Perfil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Administrador.
    Admin,
    /// Engenharia.
    Engineering,
    /// Operador.
    Operator,
    /// Somente leitura.
    Viewer,
    /// Integração (só tokens; permissões explícitas).
    Integration,
}

impl Role {
    /// Nome no banco.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Engineering => "engineering",
            Self::Operator => "operator",
            Self::Viewer => "viewer",
            Self::Integration => "integration",
        }
    }

    /// Lê do banco.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "admin" => Self::Admin,
            "engineering" => Self::Engineering,
            "operator" => Self::Operator,
            "viewer" => Self::Viewer,
            "integration" => Self::Integration,
            _ => return None,
        })
    }
}

/// Permissão.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    /// Ver canais, preview e estado.
    #[serde(rename = "channel.read")]
    ChannelRead,
    /// Iniciar e parar canais comuns.
    #[serde(rename = "channel.start_stop")]
    ChannelStartStop,
    /// Parar canais protegidos.
    #[serde(rename = "channel.stop_protected")]
    ChannelStopProtected,
    /// Inserir breaks.
    #[serde(rename = "channel.splice")]
    ChannelSplice,
    /// Criar, editar e excluir canais.
    #[serde(rename = "channel.write")]
    ChannelWrite,
    /// Revelar chaves.
    #[serde(rename = "secret.reveal")]
    SecretReveal,
    /// Presets, slates e MPTS.
    #[serde(rename = "preset.write")]
    PresetWrite,
    /// Reconhecer alarmes.
    #[serde(rename = "alarm.ack")]
    AlarmAck,
    /// Configurar alarmes.
    #[serde(rename = "alarm.configure")]
    AlarmConfigure,
    /// Destinos de notificação.
    #[serde(rename = "notification.configure")]
    NotificationConfigure,
    /// Usuários.
    #[serde(rename = "user.manage")]
    UserManage,
    /// Tokens de API.
    #[serde(rename = "token.manage")]
    TokenManage,
    /// Rede e ajustes do sistema.
    #[serde(rename = "system.configure")]
    SystemConfigure,
    /// Auditoria.
    #[serde(rename = "audit.read")]
    AuditRead,
}

use Permission as P;

/// Todas as permissões.
pub const ALL: &[Permission] = &[
    P::ChannelRead,
    P::ChannelStartStop,
    P::ChannelStopProtected,
    P::ChannelSplice,
    P::ChannelWrite,
    P::SecretReveal,
    P::PresetWrite,
    P::AlarmAck,
    P::AlarmConfigure,
    P::NotificationConfigure,
    P::UserManage,
    P::TokenManage,
    P::SystemConfigure,
    P::AuditRead,
];

/// Permissões que um token de integração pode receber.
pub const INTEGRATION_ALLOWED: &[Permission] =
    &[P::ChannelRead, P::ChannelStartStop, P::ChannelSplice];

/// Permissões de um perfil (matriz do `SECURITY_AND_COMPLIANCE.md` §3).
#[must_use]
pub fn permissions_of(role: Role) -> Vec<Permission> {
    match role {
        Role::Admin => ALL.to_vec(),
        Role::Engineering => vec![
            P::ChannelRead,
            P::ChannelStartStop,
            P::ChannelStopProtected,
            P::ChannelSplice,
            P::ChannelWrite,
            P::SecretReveal,
            P::PresetWrite,
            P::AlarmAck,
            P::AlarmConfigure,
        ],
        Role::Operator => vec![
            P::ChannelRead,
            P::ChannelStartStop,
            P::ChannelSplice,
            P::AlarmAck,
        ],
        Role::Viewer => vec![P::ChannelRead],
        Role::Integration => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matriz_bate_com_o_documento_de_seguranca() {
        let has = |r, p| permissions_of(r).contains(&p);
        // linhas da tabela do SECURITY_AND_COMPLIANCE.md §3
        let rows: &[(Permission, [bool; 4])] = &[
            (P::ChannelRead, [true, true, true, true]),
            (P::ChannelStartStop, [true, true, true, false]),
            (P::ChannelStopProtected, [true, true, false, false]),
            (P::ChannelSplice, [true, true, true, false]),
            (P::ChannelWrite, [true, true, false, false]),
            (P::SecretReveal, [true, true, false, false]),
            (P::PresetWrite, [true, true, false, false]),
            (P::AlarmAck, [true, true, true, false]),
            (P::AlarmConfigure, [true, true, false, false]),
            (P::NotificationConfigure, [true, false, false, false]),
            (P::UserManage, [true, false, false, false]),
            (P::TokenManage, [true, false, false, false]),
            (P::SystemConfigure, [true, false, false, false]),
            (P::AuditRead, [true, false, false, false]),
        ];
        let roles = [Role::Admin, Role::Engineering, Role::Operator, Role::Viewer];
        for (p, expected) in rows {
            for (r, e) in roles.iter().zip(expected) {
                assert_eq!(has(*r, *p), *e, "{r:?} × {p:?}");
            }
        }
        assert_eq!(rows.len(), ALL.len());
        assert!(permissions_of(Role::Integration).is_empty());
    }

    #[test]
    fn permissao_serializa_com_ponto() {
        assert_eq!(
            serde_json::to_string(&P::ChannelStartStop).unwrap(),
            "\"channel.start_stop\""
        );
        assert_eq!(Role::parse("operator"), Some(Role::Operator));
        assert_eq!(Role::parse("root"), None);
    }
}
