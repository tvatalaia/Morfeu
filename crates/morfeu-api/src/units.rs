//! Canais como unidades do systemd (`morfeu-worker@<id>.service`, ADR-004, T5.14).
//!
//! A API liga e desliga a unidade pelo `systemctl` (a regra do polkit libera só essas
//! unidades para o usuário `morfeu`). O processo do canal não é filho da API: se a API
//! reiniciar ou for atualizada, o canal segue no ar e ela se reconecta ao socket.
//! Quem reinicia um canal que caiu é o próprio systemd (`Restart=on-failure`, 5 falhas
//! em 10 min, códigos 2 e 5 não repetem); a API só acompanha e mostra.

use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::process::Command;

/// Prefixo das unidades dos canais.
pub const UNIT_PREFIX: &str = "morfeu-worker@";

/// Acesso ao systemd.
#[derive(Debug, Clone)]
pub struct Units {
    /// `systemctl`.
    pub systemctl: PathBuf,
    /// `journalctl` (últimas linhas do log quando o canal cai).
    pub journalctl: PathBuf,
}

/// Estado de uma unidade, como o `systemctl show` mostra.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitInfo {
    /// `ActiveState` (active, activating, deactivating, inactive, failed).
    pub active: String,
    /// `SubState` (running, auto-restart, dead, failed…).
    pub sub: String,
    /// Processo principal (0 se não há).
    pub main_pid: u32,
    /// Como o último processo terminou: 1 saiu, 2 morto por sinal, 3 core.
    pub exec_code: i32,
    /// Código de saída ou número do sinal.
    pub exec_status: i32,
    /// `Result` (success, exit-code, signal, start-limit-hit…).
    pub result: String,
    /// `LoadState` (loaded, not-found).
    pub load: String,
}

impl UnitInfo {
    /// Processo do canal rodando.
    #[must_use]
    pub fn running(&self) -> bool {
        self.active == "active" && self.main_pid > 0
    }

    /// O systemd está (re)iniciando o canal.
    #[must_use]
    pub fn restarting(&self) -> bool {
        self.sub == "auto-restart" || self.active == "activating" || self.active == "reloading"
    }

    /// Como terminou o último processo, no formato do `wait`.
    #[must_use]
    pub fn exit_status(&self) -> Option<ExitStatus> {
        match self.exec_code {
            1 => Some(ExitStatus::from_raw((self.exec_status & 0xff) << 8)),
            2 | 3 => Some(ExitStatus::from_raw(self.exec_status & 0x7f)),
            _ => None,
        }
    }

    /// Lê a saída de `systemctl show --property=…`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut i = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "ActiveState" => i.active = v.into(),
                "SubState" => i.sub = v.into(),
                "MainPID" => i.main_pid = v.parse().unwrap_or(0),
                "ExecMainCode" => i.exec_code = v.parse().unwrap_or(0),
                "ExecMainStatus" => i.exec_status = v.parse().unwrap_or(0),
                "Result" => i.result = v.into(),
                "LoadState" => i.load = v.into(),
                _ => {}
            }
        }
        i
    }
}

/// Nome da unidade de um canal.
#[must_use]
pub fn unit_name(channel_id: &str) -> String {
    format!("{UNIT_PREFIX}{channel_id}.service")
}

/// Id que pode virar nome de instância sem escape (os ids são UUID).
#[must_use]
pub fn valid_instance(channel_id: &str) -> bool {
    !channel_id.is_empty()
        && channel_id.len() <= 64
        && channel_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// O processo ainda existe (mesmo usuário: `kill(pid, 0)`).
#[must_use]
pub fn alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    match nix::sys::signal::kill(nix::unistd::Pid::from_raw(raw), None) {
        Ok(()) | Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
    }
}

/// Mata o processo (`SIGKILL`); o systemd o reinicia.
pub fn kill(pid: u32) {
    if let Ok(raw) = i32::try_from(pid) {
        if raw > 0 {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(raw),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

impl Units {
    async fn run(&self, bin: &PathBuf, args: &[&str]) -> std::io::Result<String> {
        let out = tokio::time::timeout(
            Duration::from_secs(20),
            Command::new(bin)
                .args(args)
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| std::io::Error::other(format!("{} não respondeu em 20 s", bin.display())))??;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(std::io::Error::other(if err.is_empty() {
                format!(
                    "{} {} falhou ({})",
                    bin.display(),
                    args.join(" "),
                    out.status
                )
            } else {
                err
            }))
        }
    }

    async fn ctl(&self, args: &[&str]) -> std::io::Result<String> {
        let mut all = vec!["--no-ask-password"];
        all.extend_from_slice(args);
        self.run(&self.systemctl, &all).await
    }

    /// Estado da unidade do canal.
    ///
    /// # Errors
    /// `systemctl` ausente ou sem resposta.
    pub async fn show(&self, channel_id: &str) -> std::io::Result<UnitInfo> {
        let out = self
            .ctl(&[
                "show",
                "--property=LoadState,ActiveState,SubState,MainPID,ExecMainCode,ExecMainStatus,Result",
                &unit_name(channel_id),
            ])
            .await?;
        Ok(UnitInfo::parse(&out))
    }

    /// Liga a unidade (limpa antes uma falha anterior, senão o systemd recusa).
    ///
    /// # Errors
    /// O systemd recusou (sem permissão no polkit, unidade não instalada…).
    pub async fn start(&self, channel_id: &str) -> std::io::Result<()> {
        let unit = unit_name(channel_id);
        let _ = self.ctl(&["reset-failed", &unit]).await;
        self.ctl(&["start", &unit]).await.map(|_| ())
    }

    /// Desliga a unidade (espera terminar).
    ///
    /// # Errors
    /// O systemd recusou.
    pub async fn stop(&self, channel_id: &str) -> std::io::Result<()> {
        self.ctl(&["stop", &unit_name(channel_id)])
            .await
            .map(|_| ())
    }

    /// Últimas linhas do log da unidade (para explicar uma queda). Vazio se não der.
    pub async fn last_lines(&self, channel_id: &str, n: usize) -> Vec<String> {
        let n = n.to_string();
        self.run(
            &self.journalctl,
            &[
                "-u",
                &unit_name(channel_id),
                "-n",
                &n,
                "-o",
                "cat",
                "--no-pager",
                "-q",
            ],
        )
        .await
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|l| !l.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_o_show_e_o_motivo_da_saida() {
        let i = UnitInfo::parse(
            "LoadState=loaded\nActiveState=activating\nSubState=auto-restart\nMainPID=0\nExecMainCode=1\nExecMainStatus=4\nResult=exit-code\n",
        );
        assert!(i.restarting());
        assert!(!i.running());
        assert_eq!(i.exit_status().and_then(|s| s.code()), Some(4));
        let k = UnitInfo::parse(
            "ActiveState=failed\nSubState=failed\nExecMainCode=2\nExecMainStatus=9\n",
        );
        assert!(!k.restarting());
        assert_eq!(k.exit_status().and_then(|s| s.signal()), Some(9));
        let r =
            UnitInfo::parse("ActiveState=active\nSubState=running\nMainPID=4321\nExecMainCode=0\n");
        assert!(r.running());
        assert!(r.exit_status().is_none());
    }

    #[test]
    fn so_aceita_ids_sem_escape() {
        assert!(valid_instance("0194f6a2-7c1e-7b3a-9d10-aa00bb11cc22"));
        assert!(!valid_instance("a/b"));
        assert!(!valid_instance("a b"));
        assert!(!valid_instance(""));
        assert_eq!(unit_name("x1"), "morfeu-worker@x1.service");
    }

    #[test]
    fn processo_proprio_vivo_e_inexistente_morto() {
        assert!(alive(std::process::id()));
        assert!(!alive(0));
        assert!(!alive(u32::MAX));
    }
}
