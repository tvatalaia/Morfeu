//! Saúde do servidor e métricas por minuto (M12, US-9.3).
//!
//! A cada segundo: lê CPU, memória, disco, rede, temperaturas e (a cada 5 s) as GPUs;
//! alimenta os alarmes de limite; acumula as amostras do sistema e dos canais e grava a
//! média, o mínimo e o máximo de cada minuto em `metric_minute`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use morfeu_core::health::{
    cpu_percent, parse_cpu, parse_loadavg, parse_meminfo, parse_millidegrees, parse_net_dev,
    parse_nvidia_smi, CpuTimes, Gpu, NVIDIA_SMI_QUERY,
};
use morfeu_proto::ipc::Metrics;
use morfeu_proto::state::ChannelState;
use serde::Serialize;
use sqlx::SqlitePool;

use crate::alarms::Alarms;
use crate::clock::{iso, Clock};
use crate::manager::Manager;

/// Leitura instantânea do servidor (`GET /system/health`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    /// Quando.
    pub at: String,
    /// Uso de CPU (%).
    pub cpu_pct: Option<f64>,
    /// Núcleos.
    pub cpu_cores: usize,
    /// Carga de 1 minuto.
    pub load_1m: Option<f64>,
    /// Memória usada (%).
    pub mem_pct: Option<f64>,
    /// Memória total (bytes).
    pub mem_total_bytes: Option<u64>,
    /// Disco de dados usado (%).
    pub disk_pct: Option<f64>,
    /// Maior temperatura de CPU e placa (°C).
    pub temp_c: Option<f64>,
    /// GPUs (vazio sem `nvidia-smi`).
    pub gpus: Vec<Gpu>,
    /// Tráfego por interface (Mbit/s recebidos e enviados).
    pub net: BTreeMap<String, NetRate>,
}

/// Tráfego de uma interface.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct NetRate {
    /// Recebidos (Mbit/s).
    pub rx_mbps: f64,
    /// Enviados (Mbit/s).
    pub tx_mbps: f64,
}

#[derive(Debug, Default)]
struct Agg {
    sum: f64,
    n: u32,
    min: f64,
    max: f64,
}

impl Agg {
    fn add(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        if self.n == 0 {
            self.min = v;
            self.max = v;
        } else {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
        }
        self.sum += v;
        self.n += 1;
    }
}

/// Bytes recebidos e enviados por interface.
type NetCounters = BTreeMap<String, (u64, u64)>;

#[derive(Debug, Default)]
struct State {
    cpu: Option<CpuTimes>,
    net: Option<(Instant, NetCounters)>,
    gpus: Vec<Gpu>,
    gpu_at: Option<Instant>,
    minute: String,
    acc: BTreeMap<(String, String), Agg>,
}

/// Coletor.
#[derive(Debug)]
pub struct Health {
    db: SqlitePool,
    clock: Arc<dyn Clock>,
    manager: Arc<Manager>,
    alarms: Arc<Alarms>,
    data_dir: PathBuf,
    latest: StdMutex<Snapshot>,
    state: StdMutex<State>,
}

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn read(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

/// Maior temperatura entre os sensores `hwmon` e as zonas térmicas.
fn max_temperature() -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut consider = |p: PathBuf| {
        if let Some(c) = read(&p).as_deref().and_then(parse_millidegrees) {
            best = Some(best.map_or(c, |b: f64| b.max(c)));
        }
    };
    if let Ok(dirs) = std::fs::read_dir("/sys/class/hwmon") {
        for d in dirs.filter_map(Result::ok) {
            if let Ok(files) = std::fs::read_dir(d.path()) {
                for f in files.filter_map(Result::ok) {
                    let n = f.file_name().to_string_lossy().into_owned();
                    if n.starts_with("temp") && n.ends_with("_input") {
                        consider(f.path());
                    }
                }
            }
        }
    }
    if let Ok(zones) = std::fs::read_dir("/sys/class/thermal") {
        for z in zones.filter_map(Result::ok) {
            if z.file_name().to_string_lossy().starts_with("thermal_zone") {
                consider(z.path().join("temp"));
            }
        }
    }
    best
}

fn disk_used_pct(path: &Path) -> Option<f64> {
    let s = nix::sys::statvfs::statvfs(path).ok()?;
    if s.blocks() == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, clippy::unnecessary_cast)]
    let (total, avail) = (s.blocks() as f64, s.blocks_available() as f64);
    Some((1.0 - avail / total) * 100.0)
}

/// GPUs pelo `nvidia-smi` (vazio quando não há placa ou driver).
async fn query_gpus() -> Vec<Gpu> {
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new("nvidia-smi")
            .arg(format!("--query-gpu={NVIDIA_SMI_QUERY}"))
            .arg("--format=csv,noheader,nounits")
            .kill_on_drop(true)
            .output(),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.status.success() => parse_nvidia_smi(&String::from_utf8_lossy(&o.stdout)),
        _ => Vec::new(),
    }
}

/// Métricas de um canal guardadas por minuto.
#[must_use]
pub fn channel_samples(m: &Metrics, state: ChannelState) -> Vec<(&'static str, f64)> {
    let mut v = vec![(
        "on_air",
        if matches!(state, ChannelState::OnAir) {
            1.0
        } else {
            0.0
        },
    )];
    v.push(("input_present", if m.input_present { 1.0 } else { 0.0 }));
    if let Some(b) = m.input_bitrate_kbps {
        v.push(("input_bitrate_kbps", b));
    }
    v.push(("fps", m.fps));
    #[allow(clippy::cast_precision_loss)]
    v.push(("cc_errors", m.cc_errors as f64));
    #[allow(clippy::cast_precision_loss)]
    v.push(("dropped_frames", m.dropped_frames as f64));
    if let Some(s) = &m.input_srt {
        v.push(("input_srt_rtt_ms", s.rtt_ms));
        v.push(("input_srt_loss_pct", s.loss_pct));
    }
    let out: f64 = m.outputs.values().map(|o| o.bitrate_kbps).sum();
    v.push(("out_bitrate_kbps", out));
    let srt_loss = m
        .outputs
        .values()
        .filter_map(|o| o.srt.as_ref().map(|s| s.loss_pct))
        .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
    if let Some(l) = srt_loss {
        v.push(("out_srt_loss_pct", l));
    }
    v
}

impl Health {
    /// Cria e põe o coletor para rodar (1 leitura por segundo).
    #[must_use]
    pub fn start(
        db: SqlitePool,
        clock: Arc<dyn Clock>,
        manager: Arc<Manager>,
        alarms: Arc<Alarms>,
        data_dir: PathBuf,
    ) -> Arc<Self> {
        let me = Arc::new(Self {
            db,
            clock,
            manager,
            alarms,
            data_dir,
            latest: StdMutex::default(),
            state: StdMutex::default(),
        });
        let bg = Arc::clone(&me);
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(Duration::from_secs(1));
            loop {
                iv.tick().await;
                bg.sample().await;
            }
        });
        me
    }

    /// Última leitura.
    #[must_use]
    pub fn latest(&self) -> Snapshot {
        lock(&self.latest).clone()
    }

    /// Lê tudo uma vez (o laço chama a cada segundo; os testes chamam direto).
    pub async fn sample(&self) {
        let need_gpu = lock(&self.state)
            .gpu_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
        let gpus = if need_gpu {
            Some(query_gpus().await)
        } else {
            None
        };
        let snap = self.read_system(gpus);
        self.feed_alarms(&snap);
        let channels = self.manager.running().await;
        let now = self.clock.now();
        let minute = iso(now
            .replace_second(0)
            .unwrap_or(now)
            .replace_millisecond(0)
            .unwrap_or(now));
        let finished = {
            let mut st = lock(&self.state);
            let finished = if st.minute.is_empty() || st.minute == minute {
                None
            } else {
                Some((st.minute.clone(), std::mem::take(&mut st.acc)))
            };
            st.minute.clone_from(&minute);
            let mut add = |scope: &str, metric: &str, v: f64| {
                st.acc
                    .entry((scope.to_string(), metric.to_string()))
                    .or_default()
                    .add(v);
            };
            for (k, v) in system_samples(&snap) {
                add("system", k, v);
            }
            for (id, live) in &channels {
                if let Some(m) = &live.metrics {
                    for (k, v) in channel_samples(m, live.state) {
                        add(id, k, v);
                    }
                }
            }
            finished
        };
        *lock(&self.latest) = snap;
        if let Some((minute, acc)) = finished {
            if let Err(e) = self.flush(&minute, acc).await {
                tracing::warn!("métricas do minuto não gravadas: {e}");
            }
        }
    }

    async fn flush(
        &self,
        minute: &str,
        acc: BTreeMap<(String, String), Agg>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.db.begin().await?;
        for ((scope, metric), a) in acc {
            if a.n == 0 {
                continue;
            }
            sqlx::query(
                "INSERT OR REPLACE INTO metric_minute (scope, metric, minute, avg, min, max) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(scope)
            .bind(metric)
            .bind(minute)
            .bind(a.sum / f64::from(a.n))
            .bind(a.min)
            .bind(a.max)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    fn read_system(&self, gpus: Option<Vec<Gpu>>) -> Snapshot {
        let mut st = lock(&self.state);
        let cpu_now = read("/proc/stat").as_deref().and_then(parse_cpu);
        let cpu_pct = match (st.cpu, cpu_now) {
            (Some(a), Some(b)) => cpu_percent(a, b),
            _ => None,
        };
        st.cpu = cpu_now.or(st.cpu);
        let mem = read("/proc/meminfo").as_deref().and_then(parse_meminfo);
        let net_now = read("/proc/net/dev").map(|t| parse_net_dev(&t));
        let mut net = BTreeMap::new();
        if let (Some((t0, before)), Some(after)) = (&st.net, &net_now) {
            let secs = t0.elapsed().as_secs_f64().max(0.001);
            for (iface, (rx, tx)) in after {
                if let Some((rx0, tx0)) = before.get(iface) {
                    #[allow(clippy::cast_precision_loss)]
                    net.insert(
                        iface.clone(),
                        NetRate {
                            rx_mbps: rx.saturating_sub(*rx0) as f64 * 8.0 / secs / 1e6,
                            tx_mbps: tx.saturating_sub(*tx0) as f64 * 8.0 / secs / 1e6,
                        },
                    );
                }
            }
        }
        if let Some(n) = net_now {
            st.net = Some((Instant::now(), n));
        }
        if let Some(g) = gpus {
            st.gpus = g;
            st.gpu_at = Some(Instant::now());
        }
        let gpu_temp = st
            .gpus
            .iter()
            .filter_map(|g| g.temp_c)
            .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
        let temp = match (max_temperature(), gpu_temp) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        Snapshot {
            at: iso(self.clock.now()),
            cpu_pct,
            cpu_cores: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
            load_1m: read("/proc/loadavg").as_deref().and_then(parse_loadavg),
            mem_pct: mem.map(|m| m.used_percent()),
            mem_total_bytes: mem.map(|m| m.total),
            disk_pct: disk_used_pct(&self.data_dir),
            temp_c: temp,
            gpus: st.gpus.clone(),
            net,
        }
    }

    fn feed_alarms(&self, s: &Snapshot) {
        if let Some(v) = s.cpu_pct {
            self.alarms
                .observe_system("CPU_ALTA", v, &format!("CPU em {v:.0}%"));
        }
        if let Some(v) = s.mem_pct {
            self.alarms
                .observe_system("MEMORIA_ALTA", v, &format!("Memória em {v:.0}%"));
        }
        if let Some(v) = s.disk_pct {
            self.alarms.observe_system(
                "DISCO_CHEIO",
                v,
                &format!("Disco de dados em {v:.0}% ({})", self.data_dir.display()),
            );
        }
        if let Some(v) = s.temp_c {
            self.alarms
                .observe_system("TEMPERATURA_ALTA", v, &format!("Temperatura em {v:.0} °C"));
        }
        if let Some(v) = s.gpus.iter().map(|g| g.encoder_pct).reduce(f64::max) {
            self.alarms
                .observe_system("GPU_CODIFICADOR_ALTO", v, &format!("NVENC em {v:.0}%"));
        }
    }
}

/// Métricas do sistema guardadas por minuto.
#[must_use]
pub fn system_samples(s: &Snapshot) -> Vec<(&'static str, f64)> {
    let mut v = Vec::new();
    let mut push = |k: &'static str, x: Option<f64>| {
        if let Some(x) = x {
            v.push((k, x));
        }
    };
    push("cpu_pct", s.cpu_pct);
    push("load_1m", s.load_1m);
    push("mem_pct", s.mem_pct);
    push("disk_pct", s.disk_pct);
    push("temp_c", s.temp_c);
    push(
        "gpu_util_pct",
        s.gpus.iter().map(|g| g.util_pct).reduce(f64::max),
    );
    push(
        "gpu_enc_pct",
        s.gpus.iter().map(|g| g.encoder_pct).reduce(f64::max),
    );
    push(
        "gpu_mem_pct",
        s.gpus
            .iter()
            .filter(|g| g.mem_total_mib > 0.0)
            .map(|g| 100.0 * g.mem_used_mib / g.mem_total_mib)
            .reduce(f64::max),
    );
    let rx: f64 = s.net.values().map(|n| n.rx_mbps).sum();
    let tx: f64 = s.net.values().map(|n| n.tx_mbps).sum();
    if !s.net.is_empty() {
        v.push(("net_rx_mbps", rx));
        v.push(("net_tx_mbps", tx));
    }
    v
}
