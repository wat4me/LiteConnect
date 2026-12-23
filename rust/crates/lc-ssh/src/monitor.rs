use crate::registry::SessionRegistry;
use lc_protocol::{LcResult, SessionId};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use tracing::debug;

const MONITOR_PROBE_COMMAND: &str = concat!(
    "printf '===UNAME===\\n'; uname -a 2>/dev/null; ",
    "printf '\\n===UPTIME===\\n'; uptime -p 2>/dev/null || cat /proc/uptime 2>/dev/null; ",
    "printf '\\n===STAT===\\n'; cat /proc/stat 2>/dev/null; ",
    "printf '\\n===LOAD===\\n'; cat /proc/loadavg 2>/dev/null; ",
    "printf '\\n===MEM===\\n'; cat /proc/meminfo 2>/dev/null; ",
    "printf '\\n===DISK===\\n'; df -kP 2>/dev/null; ",
    "printf '\\n===PS===\\n'; ps -eo pid,user,%cpu,%mem,comm --sort=-%cpu 2>/dev/null | head -n 11"
);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorCpu {
    pub usage: f64,
    pub cores: Vec<f64>,
    pub load_avg: [f64; 3],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorMemory {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub buff_cache: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorDisk {
    pub filesystem: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub mount_point: String,
    pub usage_percent: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorProcess {
    pub pid: u32,
    pub user: String,
    pub cpu: f64,
    pub mem: f64,
    pub command: String,
}

/// Mirrors `MonitorData` in `shared/types/monitor.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorData {
    pub hostname: String,
    pub kernel: String,
    pub arch: String,
    pub uptime: String,
    pub cpu: MonitorCpu,
    pub memory: MonitorMemory,
    pub disk: Vec<MonitorDisk>,
    pub processes: Vec<MonitorProcess>,
    pub timestamp: i64,
}

pub trait MonitorEventSink: Send + Sync + fmt::Debug + 'static {
    fn send(&self, data: MonitorData) -> bool;
}

#[derive(Debug, Default, Clone)]
struct CpuSample {
    total: (u64, u64),
    cores: Vec<(u64, u64)>,
}

/// Manages periodic SSH resource monitoring tasks keyed by `connection_id`.
#[derive(Debug, Clone)]
pub struct MonitorService {
    ssh: SessionRegistry,
    tasks: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl MonitorService {
    pub fn new(ssh: SessionRegistry) -> Self {
        Self {
            ssh,
            tasks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn start(
        &self,
        connection_id: String,
        session_id: SessionId,
        interval_ms: u64,
        sink: Arc<dyn MonitorEventSink>,
    ) {
        self.stop(&connection_id);
        let cancel = CancellationToken::new();
        if let Ok(mut guard) = self.tasks.lock() {
            guard.insert(connection_id.clone(), cancel.clone());
        }

        let ssh = self.ssh.clone();
        let tasks = Arc::clone(&self.tasks);
        let period = Duration::from_millis(interval_ms.clamp(1000, 60_000));

        tokio::spawn(async move {
            let mut prev_cpu: Option<CpuSample> = None;
            let mut ticker = tokio::time::interval(period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => {
                        match ssh.exec_command(session_id.clone(), MONITOR_PROBE_COMMAND, Duration::from_secs(5)).await {
                            Ok(out) => {
                                let raw = String::from_utf8_lossy(&out.stdout);
                                let data = parse_monitor_output(&raw, &mut prev_cpu);
                                if !sink.send(data) {
                                    break;
                                }
                            }
                            Err(err) => {
                                debug!(%connection_id, error = %err, "monitor sample failed");
                                if matches!(err, lc_protocol::LcError::SessionClosed(_)) {
                                    break;
                                }
                            }
                        }
                    }
                }
            }

            if let Ok(mut guard) = tasks.lock()
                && guard
                    .get(&connection_id)
                    .is_some_and(CancellationToken::is_cancelled)
            {
                guard.remove(&connection_id);
            }
        });
    }

    pub fn stop(&self, connection_id: &str) {
        if let Ok(mut guard) = self.tasks.lock()
            && let Some(token) = guard.remove(connection_id)
        {
            token.cancel();
        }
    }

    pub fn shutdown_all(&self) {
        if let Ok(mut guard) = self.tasks.lock() {
            for (_, token) in guard.drain() {
                token.cancel();
            }
        }
    }
}

/// Measures round-trip SSH command latency in milliseconds on an active session.
pub async fn measure_ssh_latency(ssh: &SessionRegistry, session_id: &SessionId) -> LcResult<u64> {
    let started = Instant::now();
    let _ = ssh
        .exec_command(session_id.clone(), "true", Duration::from_secs(5))
        .await?;
    Ok(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
}

fn parse_monitor_output(raw: &str, prev_cpu: &mut Option<CpuSample>) -> MonitorData {
    let sections = split_sections(raw);
    let (hostname, kernel, arch) = parse_uname(sections.get("UNAME").map_or("", String::as_str));
    let uptime = parse_uptime(sections.get("UPTIME").map_or("", String::as_str));
    let cpu = parse_cpu(
        sections.get("STAT").map_or("", String::as_str),
        sections.get("LOAD").map_or("", String::as_str),
        prev_cpu,
    );
    let memory = parse_meminfo(sections.get("MEM").map_or("", String::as_str));
    let disk = parse_df(sections.get("DISK").map_or("", String::as_str));
    let processes = parse_ps(sections.get("PS").map_or("", String::as_str));
    let timestamp = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0);

    MonitorData {
        hostname,
        kernel,
        arch,
        uptime,
        cpu,
        memory,
        disk,
        processes,
        timestamp,
    }
}

fn split_sections(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut current_key: Option<String> = None;
    let mut buf = String::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("===")
            && let Some(key) = rest.strip_suffix("===")
        {
            if let Some(prev_key) = current_key.take() {
                map.insert(prev_key, std::mem::take(&mut buf));
            }
            current_key = Some(key.to_owned());
            continue;
        }
        if current_key.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    if let Some(prev_key) = current_key {
        map.insert(prev_key, buf);
    }
    map
}

fn parse_uname(text: &str) -> (String, String, String) {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let hostname = parts.get(1).copied().unwrap_or_default().to_owned();
    let kernel = parts.get(2).copied().unwrap_or_default().to_owned();
    let arch = parts.last().copied().unwrap_or_default().to_owned();
    (hostname, kernel, arch)
}

fn parse_uptime(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("up ") {
        return rest.to_owned();
    }
    if let Some(first) = trimmed.split_whitespace().next()
        && let Ok(secs_f) = first.parse::<f64>()
        && secs_f.is_finite()
        && secs_f >= 0.0
    {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let total = secs_f as u64;
        let days = total / 86_400;
        let hours = (total % 86_400) / 3600;
        let mins = (total % 3600) / 60;
        return format!("{days}d {hours}h {mins}m");
    }
    if trimmed.is_empty() {
        "--".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn parse_cpu(stat_text: &str, load_text: &str, prev_cpu: &mut Option<CpuSample>) -> MonitorCpu {
    let mut cur_total: Option<(u64, u64)> = None;
    let mut cur_cores: Vec<(u64, u64)> = Vec::new();

    for line in stat_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("cpu ") {
            cur_total = parse_cpu_ticks(rest);
        } else if trimmed.starts_with("cpu")
            && trimmed.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
            && let Some((_, rest)) = trimmed.split_once(' ')
            && let Some(ticks) = parse_cpu_ticks(rest)
        {
            cur_cores.push(ticks);
        }
    }

    let mut usage = 0.0;
    let mut cores = Vec::new();
    if let Some(total_now) = cur_total {
        if let Some(prev) = prev_cpu.as_ref() {
            usage = cpu_delta_percent(prev.total, total_now);
            if prev.cores.len() == cur_cores.len() {
                cores = prev
                    .cores
                    .iter()
                    .zip(&cur_cores)
                    .map(|(a, b)| cpu_delta_percent(*a, *b))
                    .collect();
            }
        }
        *prev_cpu = Some(CpuSample {
            total: total_now,
            cores: cur_cores,
        });
    }

    let load_nums: Vec<f64> = load_text
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    let load_avg = [
        load_nums.first().copied().unwrap_or(0.0),
        load_nums.get(1).copied().unwrap_or(0.0),
        load_nums.get(2).copied().unwrap_or(0.0),
    ];

    MonitorCpu {
        usage,
        cores,
        load_avg,
    }
}

fn parse_cpu_ticks(rest: &str) -> Option<(u64, u64)> {
    let nums: Vec<u64> = rest
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
    let total: u64 = nums.iter().copied().sum();
    Some((idle, total))
}

#[allow(clippy::cast_precision_loss)]
fn cpu_delta_percent(prev: (u64, u64), cur: (u64, u64)) -> f64 {
    let d_idle = cur.0.saturating_sub(prev.0);
    let d_total = cur.1.saturating_sub(prev.1);
    if d_total == 0 {
        return 0.0;
    }
    let busy = d_total.saturating_sub(d_idle);
    ((busy as f64 / d_total as f64) * 1000.0).round() / 10.0
}

fn parse_meminfo(text: &str) -> MonitorMemory {
    let mut kv: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((key, rest)) = line.split_once(':')
            && let Some(val_str) = rest.split_whitespace().next()
            && let Ok(kb) = val_str.parse::<u64>()
        {
            kv.insert(key.trim(), kb.saturating_mul(1024));
        }
    }
    let total = kv.get("MemTotal").copied().unwrap_or(0);
    let free = kv.get("MemFree").copied().unwrap_or(0);
    let buffers = kv.get("Buffers").copied().unwrap_or(0);
    let cached = kv
        .get("Cached")
        .copied()
        .unwrap_or(0)
        .saturating_add(kv.get("SReclaimable").copied().unwrap_or(0));
    let buff_cache = buffers.saturating_add(cached);
    let available = kv
        .get("MemAvailable")
        .copied()
        .unwrap_or_else(|| free.saturating_add(buff_cache));
    let used = total.saturating_sub(available);
    let swap_total = kv.get("SwapTotal").copied().unwrap_or(0);
    let swap_free = kv.get("SwapFree").copied().unwrap_or(0);
    let swap_used = swap_total.saturating_sub(swap_free);

    MonitorMemory {
        total,
        used,
        free,
        buff_cache,
        available,
        swap_total,
        swap_used,
    }
}

fn parse_df(text: &str) -> Vec<MonitorDisk> {
    let mut disks = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let fs = cols[0];
        if matches!(fs, "tmpfs" | "devtmpfs" | "overlay" | "udev") {
            continue;
        }
        let total = cols[1].parse::<u64>().unwrap_or(0).saturating_mul(1024);
        let used = cols[2].parse::<u64>().unwrap_or(0).saturating_mul(1024);
        let available = cols[3].parse::<u64>().unwrap_or(0).saturating_mul(1024);
        let usage_percent = cols[4].trim_end_matches('%').parse::<f64>().unwrap_or(0.0);
        let mount_point = cols[5..].join(" ");
        disks.push(MonitorDisk {
            filesystem: fs.to_owned(),
            total,
            used,
            available,
            mount_point,
            usage_percent,
        });
    }
    disks
}

fn parse_ps(text: &str) -> Vec<MonitorProcess> {
    let mut procs = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let Ok(pid) = cols[0].parse::<u32>() else {
            continue;
        };
        procs.push(MonitorProcess {
            pid,
            user: cols[1].to_owned(),
            cpu: cols[2].parse::<f64>().unwrap_or(0.0),
            mem: cols[3].parse::<f64>().unwrap_or(0.0),
            command: cols[4..].join(" "),
        });
    }
    procs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_monitor_sections_accurately() {
        let sample = "\
===UNAME===
Linux prod-01 6.8.0 #1 SMP x86_64 GNU/Linux
===UPTIME===
up 3 days, 4 hours
===STAT===
cpu  100 0 50 850 0 0 0 0 0 0
cpu0 50 0 25 425 0 0 0 0 0 0
===LOAD===
0.42 0.35 0.28 1/120 999
===MEM===
MemTotal:        8000000 kB
MemFree:         2000000 kB
MemAvailable:    5000000 kB
Buffers:          500000 kB
Cached:          2500000 kB
SwapTotal:       2000000 kB
SwapFree:        1500000 kB
===DISK===
Filesystem 1024-blocks Used Available Capacity Mounted on
/dev/sda1 100000 40000 60000 40% /
tmpfs 1000 0 1000 0% /run
===PS===
PID USER %CPU %MEM COMMAND
1234 root 12.5 1.2 nginx
";
        let mut prev = None;
        let first = parse_monitor_output(sample, &mut prev);
        assert_eq!(first.hostname, "prod-01");
        assert_eq!(first.kernel, "6.8.0");
        assert_eq!(first.uptime, "3 days, 4 hours");
        assert_eq!(first.memory.total, 8_000_000 * 1024);
        assert_eq!(first.memory.used, 3_000_000 * 1024);
        assert_eq!(first.disk.len(), 1);
        assert_eq!(first.disk[0].mount_point, "/");
        assert_eq!(first.processes.len(), 1);
        assert_eq!(first.processes[0].command, "nginx");
    }
}
