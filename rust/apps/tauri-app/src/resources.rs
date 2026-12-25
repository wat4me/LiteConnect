use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppProcessMemory {
    pub pid: u32,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utility_kind: Option<&'static str>,
    pub cpu_percent: f32,
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppFeatureMemory {
    pub id: &'static str,
    pub count: usize,
    pub estimated_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowsState {
    pub main: bool,
    pub database: bool,
    pub detached: usize,
}

/// Mirrors `AppResourceStats` in `shared/appResourceStats.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppResourceStats {
    pub collected_at: u64,
    pub processes: Vec<AppProcessMemory>,
    pub total_working_set_bytes: u64,
    pub features: Vec<AppFeatureMemory>,
    pub ssh_session_count: usize,
    pub sftp_channel_count: usize,
    pub db_session_count: usize,
    pub windows: AppWindowsState,
}

/// Persistent `sysinfo::System` sampler so CPU% deltas and peak working-set tracking stay accurate.
#[derive(Debug)]
pub struct ResourceSampler {
    sys: Mutex<System>,
    peaks: Mutex<HashMap<u32, u64>>,
}

impl Default for ResourceSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceSampler {
    pub fn new() -> Self {
        Self {
            sys: Mutex::new(System::new()),
            peaks: Mutex::new(HashMap::new()),
        }
    }

    pub fn sample(
        &self,
        ssh_session_count: usize,
        sftp_channel_count: usize,
        db_session_count: usize,
    ) -> AppResourceStats {
        let mut processes = self.collect_process_tree();
        processes.sort_by(|a, b| {
            let a_main = a.kind == "main";
            let b_main = b.kind == "main";
            b_main
                .cmp(&a_main)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        });

        let total_working_set_bytes: u64 = processes
            .iter()
            .map(|p| p.working_set_bytes)
            .fold(0_u64, u64::saturating_add);

        let collected_at = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);

        AppResourceStats {
            collected_at,
            total_working_set_bytes,
            features: vec![
                AppFeatureMemory {
                    id: "electron",
                    count: processes.len(),
                    estimated_bytes: Some(total_working_set_bytes),
                },
                AppFeatureMemory {
                    id: "ssh",
                    count: ssh_session_count,
                    estimated_bytes: None,
                },
                AppFeatureMemory {
                    id: "sftp",
                    count: sftp_channel_count,
                    estimated_bytes: None,
                },
                AppFeatureMemory {
                    id: "database",
                    count: db_session_count,
                    estimated_bytes: None,
                },
                AppFeatureMemory {
                    id: "ai",
                    count: 0,
                    estimated_bytes: None,
                },
            ],
            processes,
            ssh_session_count,
            sftp_channel_count,
            db_session_count,
            windows: AppWindowsState {
                main: true,
                database: false,
                detached: 0,
            },
        }
    }

    fn collect_process_tree(&self) -> Vec<AppProcessMemory> {
        let root_pid = Pid::from_u32(std::process::id());
        let mut processes = Vec::new();
        let Ok(mut sys) = self.sys.lock() else {
            return processes;
        };

        let refresh = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_cmd(UpdateKind::OnlyIfNotSet);
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh);

        let mut children_by_parent: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for (&pid, proc_info) in sys.processes() {
            if let Some(ppid) = proc_info.parent() {
                children_by_parent.entry(ppid).or_default().push(pid);
            }
        }

        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(root_pid);

        let mut peaks_guard = self.peaks.lock().ok();
        while let Some(pid) = queue.pop_front() {
            if !visited.insert(pid) {
                continue;
            }
            if let Some(children) = children_by_parent.get(&pid) {
                for &child in children {
                    queue.push_back(child);
                }
            }
            let Some(proc_info) = sys.process(pid) else {
                continue;
            };

            let pid_u32 = pid.as_u32();
            let mem_bytes = proc_info.memory();
            let peak_bytes = if let Some(peaks) = peaks_guard.as_deref_mut() {
                let entry = peaks.entry(pid_u32).or_insert(mem_bytes);
                if mem_bytes > *entry {
                    *entry = mem_bytes;
                }
                *entry
            } else {
                mem_bytes
            };

            let cmd_line = proc_info
                .cmd()
                .iter()
                .map(|part| part.to_string_lossy().to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            let (kind, role, utility_kind) = classify_process(pid == root_pid, &cmd_line);
            processes.push(AppProcessMemory {
                pid: pid_u32,
                kind,
                role,
                utility_kind,
                cpu_percent: (proc_info.cpu_usage() * 10.0).round() / 10.0,
                working_set_bytes: mem_bytes,
                peak_working_set_bytes: peak_bytes,
            });
        }

        processes
    }
}

fn classify_process(
    is_root: bool,
    cmd_lower: &str,
) -> (&'static str, Option<&'static str>, Option<&'static str>) {
    if is_root {
        return ("main", None, None);
    }
    if cmd_lower.contains("--type=renderer") {
        return ("renderer", Some("main"), None);
    }
    if cmd_lower.contains("--type=gpu-process") {
        return ("gpu", None, None);
    }
    if cmd_lower.contains("--type=utility") {
        let sub = if cmd_lower.contains("network") {
            "network"
        } else if cmd_lower.contains("audio") {
            "audio"
        } else {
            "other"
        };
        return ("utility", None, Some(sub));
    }
    ("other", None, None)
}
