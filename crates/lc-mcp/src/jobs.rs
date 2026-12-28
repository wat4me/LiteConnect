use lc_protocol::{LcError, SessionId};
use lc_ssh::{ExecOptions, SessionRegistry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_STORED_JOBS: usize = 64;
const FINISHED_JOB_TTL_MS: i64 = 60 * 60 * 1000;
const JOB_MAX_OUTPUT_BYTES: usize = 256 * 1024;
const JOB_MIN_TIMEOUT_MS: u64 = 1_000;
const JOB_MAX_TIMEOUT_MS: u64 = 7_200_000;
const JOB_DEFAULT_TIMEOUT_MS: u64 = 1_800_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpJobStatus {
    Running,
    Scheduled,
    Completed,
    Failed,
    Timeout,
    Cancelled,
}

impl McpJobStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Scheduled)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpJobSummary {
    pub job_id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_name: Option<String>,
    pub command: String,
    pub status: McpJobStatus,
    pub started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_scope_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpJobDetail {
    #[serde(flatten)]
    pub summary: McpJobSummary,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone)]
pub struct StartJobRequest {
    pub session_id: SessionId,
    pub connection_id: Option<String>,
    pub connection_name: Option<String>,
    pub command: String,
    pub stdin: Option<Vec<u8>>,
    pub timeout_ms: Option<u64>,
    pub note: Option<String>,
    pub ai_scope_id: Option<String>,
}

pub type SessionResolver =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<SessionId, String>> + Send>> + Send + Sync>;

type ChangeListener = Arc<dyn Fn(Vec<McpJobSummary>) + Send + Sync>;
type SettledListener = Arc<dyn Fn(McpJobDetail) + Send + Sync>;

struct JobRecord {
    summary: McpJobSummary,
    stdout: String,
    stderr: String,
    cancel: CancellationToken,
}

#[derive(Default)]
struct JobStoreInner {
    jobs: HashMap<String, JobRecord>,
    change_listeners: Vec<ChangeListener>,
    settled_listeners: Vec<SettledListener>,
    disposed: bool,
}

/// Shared background & scheduled SSH job manager used by both AI chat and MCP HTTP server.
#[derive(Clone, Default)]
pub struct McpJobStore {
    inner: Arc<Mutex<JobStoreInner>>,
}

impl fmt::Debug for McpJobStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.inner.lock().map_or(0, |g| g.jobs.len());
        f.debug_struct("McpJobStore")
            .field("jobs_count", &count)
            .finish()
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

fn clamp_job_timeout(timeout_ms: Option<u64>) -> Duration {
    Duration::from_millis(
        timeout_ms
            .unwrap_or(JOB_DEFAULT_TIMEOUT_MS)
            .clamp(JOB_MIN_TIMEOUT_MS, JOB_MAX_TIMEOUT_MS),
    )
}

impl McpJobStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_changed<F>(&self, listener: F)
    where
        F: Fn(Vec<McpJobSummary>) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.inner.lock() {
            guard.change_listeners.push(Arc::new(listener));
        }
    }

    pub fn on_settled<F>(&self, listener: F)
    where
        F: Fn(McpJobDetail) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.inner.lock() {
            guard.settled_listeners.push(Arc::new(listener));
        }
    }

    pub fn start_background_job(
        &self,
        ssh: SessionRegistry,
        req: StartJobRequest,
    ) -> Result<McpJobSummary, String> {
        let job_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let started_at = now_ms();
        let summary = McpJobSummary {
            job_id: job_id.clone(),
            session_id: req.session_id.to_string(),
            connection_id: req.connection_id,
            connection_name: req.connection_name,
            command: req.command.clone(),
            status: McpJobStatus::Running,
            started_at,
            finished_at: None,
            due_at: None,
            note: req.note,
            exit_code: None,
            signal: None,
            error: None,
            truncated: false,
            ai_scope_id: req.ai_scope_id,
        };

        self.insert_record(JobRecord {
            summary: summary.clone(),
            stdout: String::new(),
            stderr: String::new(),
            cancel: cancel.clone(),
        })?;
        self.notify_changed();

        let store = self.clone();
        let timeout = clamp_job_timeout(req.timeout_ms);
        let session_id = req.session_id;
        let command = req.command;
        let stdin = req.stdin;
        tokio::spawn(async move {
            run_job_exec(store, ssh, job_id, session_id, command, stdin, timeout, cancel).await;
        });

        Ok(summary)
    }

    pub fn schedule_job(
        &self,
        ssh: SessionRegistry,
        req: StartJobRequest,
        due_at_ms: i64,
        session_resolver: Option<SessionResolver>,
    ) -> Result<McpJobSummary, String> {
        let job_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let started_at = now_ms();
        let summary = McpJobSummary {
            job_id: job_id.clone(),
            session_id: req.session_id.to_string(),
            connection_id: req.connection_id,
            connection_name: req.connection_name,
            command: req.command.clone(),
            status: McpJobStatus::Scheduled,
            started_at,
            finished_at: None,
            due_at: Some(due_at_ms),
            note: req.note,
            exit_code: None,
            signal: None,
            error: None,
            truncated: false,
            ai_scope_id: req.ai_scope_id,
        };

        self.insert_record(JobRecord {
            summary: summary.clone(),
            stdout: String::new(),
            stderr: String::new(),
            cancel: cancel.clone(),
        })?;
        self.notify_changed();

        let store = self.clone();
        let timeout = clamp_job_timeout(req.timeout_ms);
        let fallback_sid = req.session_id;
        let command = req.command;
        let stdin = req.stdin;
        tokio::spawn(async move {
            let wait_ms = u64::try_from(due_at_ms.saturating_sub(now_ms())).unwrap_or(0);
            if wait_ms > 0 {
                tokio::select! {
                    () = cancel.cancelled() => {
                        store.finish_job(
                            &job_id,
                            McpJobStatus::Cancelled,
                            String::new(),
                            String::new(),
                            None,
                            None,
                            Some("cancelled".to_owned()),
                            false,
                        );
                        return;
                    }
                    () = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                }
            }
            if cancel.is_cancelled() {
                return;
            }
            let sid = if let Some(resolve) = session_resolver {
                match resolve().await {
                    Ok(id) => id,
                    Err(err) => {
                        store.finish_job(
                            &job_id,
                            McpJobStatus::Failed,
                            String::new(),
                            String::new(),
                            None,
                            None,
                            Some(format!("scheduled job could not connect: {err}")),
                            false,
                        );
                        return;
                    }
                }
            } else {
                fallback_sid
            };

            // Transition Scheduled -> Running.
            {
                if let Ok(mut guard) = store.inner.lock() {
                    if let Some(rec) = guard.jobs.get_mut(&job_id) {
                        if rec.summary.status != McpJobStatus::Scheduled {
                            return;
                        }
                        rec.summary.status = McpJobStatus::Running;
                        rec.summary.session_id = sid.to_string();
                        rec.summary.started_at = now_ms();
                    } else {
                        return;
                    }
                }
            }
            store.notify_changed();

            run_job_exec(store, ssh, job_id, sid, command, stdin, timeout, cancel).await;
        });

        Ok(summary)
    }

    pub fn list_summaries(&self) -> Vec<McpJobSummary> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        prune_locked(&mut guard);
        let mut items: Vec<McpJobSummary> = guard
            .jobs
            .values()
            .map(|r| r.summary.clone())
            .collect();
        items.sort_by(|a, b| {
            let rank = |s: McpJobStatus| match s {
                McpJobStatus::Running => 0,
                McpJobStatus::Scheduled => 1,
                _ => 2,
            };
            rank(a.status)
                .cmp(&rank(b.status))
                .then_with(|| b.started_at.cmp(&a.started_at))
        });
        items
    }

    pub fn get_detail(&self, job_id: &str) -> Option<McpJobDetail> {
        let Ok(guard) = self.inner.lock() else {
            return None;
        };
        guard.jobs.get(job_id).map(|rec| McpJobDetail {
            summary: rec.summary.clone(),
            stdout: rec.stdout.clone(),
            stderr: rec.stderr.clone(),
        })
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        let cancel_token = {
            let Ok(guard) = self.inner.lock() else {
                return false;
            };
            let Some(rec) = guard.jobs.get(job_id) else {
                return false;
            };
            if !rec.summary.status.is_active() {
                return true;
            }
            rec.cancel.clone()
        };
        cancel_token.cancel();
        self.finish_job(
            job_id,
            McpJobStatus::Cancelled,
            String::new(),
            String::new(),
            None,
            None,
            Some("cancelled".to_owned()),
            false,
        );
        true
    }

    pub fn cancel_for_session(&self, session_id: &str) {
        let ids: Vec<String> = {
            let Ok(guard) = self.inner.lock() else {
                return;
            };
            guard
                .jobs
                .values()
                .filter(|r| r.summary.session_id == session_id && r.summary.status == McpJobStatus::Running)
                .map(|r| r.summary.job_id.clone())
                .collect()
        };
        for id in ids {
            let _ = self.cancel(&id);
        }
    }

    pub fn shutdown_all(&self) {
        let tokens: Vec<CancellationToken> = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            guard.disposed = true;
            guard.change_listeners.clear();
            guard.settled_listeners.clear();
            guard
                .jobs
                .drain()
                .map(|(_, r)| r.cancel)
                .collect()
        };
        for tok in tokens {
            tok.cancel();
        }
    }

    fn insert_record(&self, rec: JobRecord) -> Result<(), String> {
        let Ok(mut guard) = self.inner.lock() else {
            return Err("job store lock poisoned".to_owned());
        };
        if guard.disposed {
            return Err("job store disposed".to_owned());
        }
        prune_locked(&mut guard);
        while guard.jobs.len() >= MAX_STORED_JOBS {
            let oldest_finished = guard
                .jobs
                .values()
                .filter(|r| !r.summary.status.is_active())
                .min_by_key(|r| r.summary.finished_at.unwrap_or(0))
                .map(|r| r.summary.job_id.clone());
            if let Some(id) = oldest_finished {
                guard.jobs.remove(&id);
            } else {
                break;
            }
        }
        guard.jobs.insert(rec.summary.job_id.clone(), rec);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_job(
        &self,
        job_id: &str,
        status: McpJobStatus,
        stdout: String,
        stderr: String,
        exit_code: Option<u32>,
        signal: Option<String>,
        error: Option<String>,
        truncated: bool,
    ) {
        let (detail, settled_listeners) = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            let Some(rec) = guard.jobs.get_mut(job_id) else {
                return;
            };
            if !rec.summary.status.is_active() {
                return;
            }
            rec.summary.status = status;
            rec.summary.finished_at = Some(now_ms());
            rec.summary.exit_code = exit_code;
            rec.summary.signal = signal;
            rec.summary.error = error;
            rec.summary.truncated = truncated;
            rec.stdout = stdout;
            rec.stderr = stderr;
            let detail = McpJobDetail {
                summary: rec.summary.clone(),
                stdout: rec.stdout.clone(),
                stderr: rec.stderr.clone(),
            };
            (detail, guard.settled_listeners.clone())
        };
        self.notify_changed();
        for listener in settled_listeners {
            listener(detail.clone());
        }
    }

    fn notify_changed(&self) {
        let (summaries, listeners) = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            if guard.disposed {
                return;
            }
            prune_locked(&mut guard);
            let mut items: Vec<McpJobSummary> = guard
                .jobs
                .values()
                .map(|r| r.summary.clone())
                .collect();
            items.sort_by(|a, b| {
                let rank = |s: McpJobStatus| match s {
                    McpJobStatus::Running => 0,
                    McpJobStatus::Scheduled => 1,
                    _ => 2,
                };
                rank(a.status)
                    .cmp(&rank(b.status))
                    .then_with(|| b.started_at.cmp(&a.started_at))
            });
            (items, guard.change_listeners.clone())
        };
        for listener in listeners {
            listener(summaries.clone());
        }
    }
}

fn prune_locked(guard: &mut JobStoreInner) {
    let now = now_ms();
    guard.jobs.retain(|_, rec| {
        rec.summary.status.is_active()
            || rec
                .summary
                .finished_at
                .is_none_or(|t| now.saturating_sub(t) <= FINISHED_JOB_TTL_MS)
    });
}

#[allow(clippy::too_many_arguments)]
async fn run_job_exec(
    store: McpJobStore,
    ssh: SessionRegistry,
    job_id: String,
    session_id: SessionId,
    command: String,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    cancel: CancellationToken,
) {
    let res = ssh
        .exec_command_with_options(
            session_id,
            command,
            ExecOptions {
                timeout,
                stdin,
                max_output_bytes: JOB_MAX_OUTPUT_BYTES,
                cancel: Some(cancel.clone()),
            },
        )
        .await;

    match res {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let status = if out.exit_code == Some(0) && out.signal.is_none() {
                McpJobStatus::Completed
            } else {
                McpJobStatus::Failed
            };
            store.finish_job(
                &job_id,
                status,
                stdout,
                stderr,
                out.exit_code,
                out.signal,
                None,
                out.truncated,
            );
        }
        Err(LcError::TransferCancelled(_)) => {
            store.finish_job(
                &job_id,
                McpJobStatus::Cancelled,
                String::new(),
                String::new(),
                None,
                None,
                Some("cancelled".to_owned()),
                false,
            );
        }
        Err(LcError::ConnectTimeout(msg)) => {
            store.finish_job(
                &job_id,
                McpJobStatus::Timeout,
                String::new(),
                String::new(),
                None,
                None,
                Some(msg),
                false,
            );
        }
        Err(err) => {
            store.finish_job(
                &job_id,
                McpJobStatus::Failed,
                String::new(),
                String::new(),
                None,
                None,
                Some(err.to_string()),
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_store_lifecycle_and_cancel() {
        let store = McpJobStore::new();
        let cancel = CancellationToken::new();
        let summary = McpJobSummary {
            job_id: "job-1".to_owned(),
            session_id: "sess-1".to_owned(),
            connection_id: Some("conn-1".to_owned()),
            connection_name: Some("prod".to_owned()),
            command: "sleep 60".to_owned(),
            status: McpJobStatus::Running,
            started_at: now_ms(),
            finished_at: None,
            due_at: None,
            note: None,
            exit_code: None,
            signal: None,
            error: None,
            truncated: false,
            ai_scope_id: Some("scope-1".to_owned()),
        };
        assert!(store
            .insert_record(JobRecord {
                summary,
                stdout: String::new(),
                stderr: String::new(),
                cancel: cancel.clone(),
            })
            .is_ok());
        assert_eq!(store.list_summaries().len(), 1);
        assert!(store.cancel("job-1"));
        assert!(cancel.is_cancelled());
        let detail = store.get_detail("job-1");
        assert!(detail.is_some());
        if let Some(d) = detail {
            assert_eq!(d.summary.status, McpJobStatus::Cancelled);
        }
    }
}
