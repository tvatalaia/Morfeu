//! Leitura da saúde do servidor (US-9.3): interpretação de `/proc`, `/sys` e
//! `nvidia-smi`. Só o texto; quem lê os arquivos é a API.

use std::collections::BTreeMap;

/// Contadores da primeira linha de `/proc/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTimes {
    /// Soma de todos os campos.
    pub total: u64,
    /// Ocioso + espera de E/S.
    pub idle: u64,
}

/// Lê a linha `cpu` agregada de `/proc/stat`.
#[must_use]
pub fn parse_cpu(stat: &str) -> Option<CpuTimes> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest já entra em user)
    let total = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some(CpuTimes { total, idle })
}

/// Uso de CPU (%) entre duas leituras.
#[must_use]
pub fn cpu_percent(before: CpuTimes, after: CpuTimes) -> Option<f64> {
    let total = after.total.checked_sub(before.total)?;
    let idle = after.idle.checked_sub(before.idle)?;
    if total == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    Some(100.0 * (total.saturating_sub(idle)) as f64 / total as f64)
}

/// Memória: total e disponível, em bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    /// Total.
    pub total: u64,
    /// Disponível (`MemAvailable`).
    pub available: u64,
}

impl Memory {
    /// Uso (%).
    #[must_use]
    pub fn used_percent(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let p = 100.0 * self.total.saturating_sub(self.available) as f64 / self.total as f64;
        p
    }
}

/// Lê `/proc/meminfo`.
#[must_use]
pub fn parse_meminfo(text: &str) -> Option<Memory> {
    let field = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name) && l[name.len()..].starts_with(':'))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|kib| kib * 1024)
    };
    Some(Memory {
        total: field("MemTotal")?,
        available: field("MemAvailable")?,
    })
}

/// Bytes recebidos e enviados por interface (`/proc/net/dev`), sem a `lo`.
#[must_use]
pub fn parse_net_dev(text: &str) -> BTreeMap<String, (u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let name = name.trim();
            if name == "lo" {
                return None;
            }
            let v: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            Some((name.to_string(), (*v.first()?, *v.get(8)?)))
        })
        .collect()
}

/// Temperatura em °C de um arquivo `temp*_input` ou `thermal_zone*/temp` (milésimos).
#[must_use]
pub fn parse_millidegrees(text: &str) -> Option<f64> {
    let v: f64 = text.trim().parse().ok()?;
    let c = v / 1000.0;
    // leituras absurdas (sensor desligado) ficam de fora
    (-40.0..=150.0).contains(&c).then_some(c)
}

/// Uma GPU segundo o `nvidia-smi`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Gpu {
    /// Índice.
    pub index: u32,
    /// Modelo.
    pub name: String,
    /// Uso geral (%).
    pub util_pct: f64,
    /// Uso do codificador NVENC (%).
    pub encoder_pct: f64,
    /// Memória usada (MiB).
    pub mem_used_mib: f64,
    /// Memória total (MiB).
    pub mem_total_mib: f64,
    /// Temperatura (°C).
    pub temp_c: Option<f64>,
    /// Versão do driver.
    pub driver: Option<String>,
    /// O codificador NVENC respondeu (uso numérico, não `[N/A]`).
    pub nvenc: bool,
}

/// Campos pedidos ao `nvidia-smi` (nessa ordem).
pub const NVIDIA_SMI_QUERY: &str =
    "index,name,utilization.gpu,utilization.encoder,memory.used,memory.total,temperature.gpu,driver_version";

/// Lê a saída de `nvidia-smi --query-gpu=<NVIDIA_SMI_QUERY> --format=csv,noheader,nounits`.
#[must_use]
pub fn parse_nvidia_smi(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            if f.len() < 7 {
                return None;
            }
            let num = |s: &str| s.parse::<f64>().ok();
            Some(Gpu {
                index: f[0].parse().ok()?,
                name: f[1].to_string(),
                util_pct: num(f[2]).unwrap_or(0.0),
                encoder_pct: num(f[3]).unwrap_or(0.0),
                mem_used_mib: num(f[4]).unwrap_or(0.0),
                mem_total_mib: num(f[5]).unwrap_or(0.0),
                temp_c: num(f[6]),
                driver: f
                    .get(7)
                    .filter(|s| !s.is_empty() && !s.starts_with('['))
                    .map(|s| (*s).to_string()),
                nvenc: num(f[3]).is_some(),
            })
        })
        .collect()
}

/// Carga média de 1 minuto (`/proc/loadavg`).
#[must_use]
pub fn parse_loadavg(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_entre_duas_leituras() {
        let a = parse_cpu("cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        let b = parse_cpu("cpu  250 0 150 800 100 0 0 0 0 0\n").unwrap();
        assert_eq!(
            a,
            CpuTimes {
                total: 1000,
                idle: 800
            }
        );
        // 300 tiques novos, 100 ociosos: 2/3 ocupados
        assert!((cpu_percent(a, b).unwrap() - 200.0 / 3.0).abs() < 1e-9);
        assert_eq!(cpu_percent(b, a), None);
        assert_eq!(parse_cpu("intr 1 2"), None);
    }

    #[test]
    fn memoria() {
        let m = parse_meminfo(
            "MemTotal:       16000000 kB\nMemFree:  1000 kB\nMemAvailable:    4000000 kB\n",
        )
        .unwrap();
        assert_eq!(m.total, 16_000_000 * 1024);
        assert!((m.used_percent() - 75.0).abs() < 1e-9);
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn rede_sem_loopback() {
        let t = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes\n    lo: 10 1 0 0 0 0 0 0 10 1 0 0 0 0 0 0\n  eno1: 5000 40 0 0 0 0 0 0 7000 50 0 0 0 0 0 0\n";
        let n = parse_net_dev(t);
        assert_eq!(n.len(), 1);
        assert_eq!(n["eno1"], (5000, 7000));
    }

    #[test]
    fn temperatura_e_carga() {
        assert_eq!(parse_millidegrees("54000\n"), Some(54.0));
        assert_eq!(parse_millidegrees("-273000"), None);
        assert_eq!(parse_millidegrees("x"), None);
        assert_eq!(parse_loadavg("1.25 0.80 0.50 2/300 1234\n"), Some(1.25));
    }

    #[test]
    fn nvidia_smi() {
        let g = parse_nvidia_smi(
            "0, NVIDIA RTX A4000, 35, 62, 2100, 16376, 58, 550.54.15\n1, NVIDIA T400, [N/A], [N/A], 10, 2048, [N/A]\n",
        );
        assert_eq!(g[0].driver.as_deref(), Some("550.54.15"));
        assert!(g[0].nvenc);
        assert!(!g[1].nvenc, "sem uso do codificador = sem NVENC");
        assert_eq!(g[1].driver, None);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "NVIDIA RTX A4000");
        assert!((g[0].encoder_pct - 62.0).abs() < 1e-9);
        assert!(g[1].util_pct.abs() < f64::EPSILON);
        assert_eq!(g[1].temp_c, None);
    }
}
