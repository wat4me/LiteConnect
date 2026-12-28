use crate::http::{docker_api_request, parse_container_inspect, parse_container_summaries};
use crate::types::{
    DOCKER_STOP_TIMEOUT_SECS, DockerAvailability, DockerContainerAction,
    DockerContainerActionIpcResponse, DockerContainerActionResult, DockerContainerInspectResult,
    DockerContainerSummary, DockerExecEvent, DockerExecShell, DockerLogEntry, DockerLogEvent,
    DockerLogStreamKind, DockerLogStreamState, DockerStartExecResult, DockerStartLogsResult,
    validate_container_id,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_protocol::{LcError, LcResult, SessionId, TerminalSize};
use lc_ssh::{SessionRegistry, SshChannel, SshChannelMsg, SshClientMsg};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use uuid::Uuid;

pub trait DockerLogSink: Send + Sync + fmt::Debug + 'static {
    fn send(&self, event: DockerLogEvent) -> bool;
}

pub trait DockerExecSink: Send + Sync + fmt::Debug + 'static {
    fn send(&self, event: DockerExecEvent) -> bool;
}

#[derive(Debug)]
enum ExecInput {
    Write(Bytes),
    Resize(TerminalSize),
    Close,
}

#[derive(Debug, Clone)]
struct ExecHandle {
    tx: mpsc::Sender<ExecInput>,
    cancel: CancellationToken,
}

/// Pure-Rust Docker-over-SSH service managing container lifecycle, log streams, and exec PTYs.
#[derive(Debug, Clone)]
pub struct DockerService {
    ssh: SessionRegistry,
    log_streams: Arc<Mutex<HashMap<String, CancellationToken>>>,
    exec_terminals: Arc<Mutex<HashMap<String, ExecHandle>>>,
}

impl DockerService {
    pub fn new(ssh: SessionRegistry) -> Self {
        Self {
            ssh,
            log_streams: Arc::new(Mutex::new(HashMap::new())),
            exec_terminals: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn probe(&self, session_id: &SessionId) -> DockerAvailability {
        match docker_api_request(&self.ssh, session_id, "GET", "/version").await {
            Ok(resp) if resp.status == 200 => {
                let parsed: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
                let engine_version = parsed
                    .get("Version")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let api_version = parsed
                    .get("ApiVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("1.41")
                    .to_owned();
                DockerAvailability::Available {
                    engine_version,
                    api_version,
                }
            }
            Ok(resp) => DockerAvailability::DaemonUnavailable {
                message: format!("Docker API /version returned HTTP {}", resp.status),
            },
            Err(LcError::SessionClosed(_)) => DockerAvailability::SshDisconnected,
            Err(err) => {
                let msg = err.to_string();
                let lower = msg.to_ascii_lowercase();
                if lower.contains("permission denied") {
                    DockerAvailability::PermissionDenied { message: msg }
                } else if lower.contains("no such file") || lower.contains("not found") {
                    DockerAvailability::NotInstalled
                } else {
                    DockerAvailability::DaemonUnavailable { message: msg }
                }
            }
        }
    }

    pub async fn list_containers(
        &self,
        session_id: &SessionId,
    ) -> LcResult<Vec<DockerContainerSummary>> {
        let resp =
            docker_api_request(&self.ssh, session_id, "GET", "/containers/json?all=true").await?;
        if resp.status != 200 {
            return Err(LcError::Ssh(format!(
                "docker list containers returned HTTP {}",
                resp.status
            )));
        }
        parse_container_summaries(&resp.body)
    }

    pub async fn inspect_container(
        &self,
        session_id: &SessionId,
        container_id: &str,
    ) -> LcResult<DockerContainerInspectResult> {
        let id = validate_container_id(container_id)?;
        let path = format!("/containers/{id}/json");
        let resp = docker_api_request(&self.ssh, session_id, "GET", &path).await?;
        if resp.status == 404 {
            return Err(LcError::NotFound(format!("container `{id}`")));
        }
        if resp.status != 200 {
            return Err(LcError::Ssh(format!(
                "docker inspect returned HTTP {}",
                resp.status
            )));
        }
        parse_container_inspect(&resp.body)
    }

    pub async fn container_action(
        &self,
        session_id: &SessionId,
        container_id: &str,
        action: DockerContainerAction,
    ) -> DockerContainerActionIpcResponse {
        let Ok(id) = validate_container_id(container_id) else {
            return DockerContainerActionIpcResponse::Err {
                ok: false,
                code: "request-failed".to_owned(),
            };
        };
        let path = match action {
            DockerContainerAction::Start => format!("/containers/{id}/start"),
            DockerContainerAction::Stop => {
                format!("/containers/{id}/stop?t={DOCKER_STOP_TIMEOUT_SECS}")
            }
            DockerContainerAction::Restart => {
                format!("/containers/{id}/restart?t={DOCKER_STOP_TIMEOUT_SECS}")
            }
        };

        match docker_api_request(&self.ssh, session_id, "POST", &path).await {
            Ok(resp) if resp.status == 204 || resp.status == 200 => {
                DockerContainerActionIpcResponse::Ok {
                    ok: true,
                    result: DockerContainerActionResult {
                        action,
                        container_id: id.to_owned(),
                        outcome: "completed".to_owned(),
                    },
                }
            }
            Ok(resp) if resp.status == 304 => DockerContainerActionIpcResponse::Ok {
                ok: true,
                result: DockerContainerActionResult {
                    action,
                    container_id: id.to_owned(),
                    outcome: "already-in-state".to_owned(),
                },
            },
            Ok(resp) if resp.status == 404 => DockerContainerActionIpcResponse::Err {
                ok: false,
                code: "container-not-found".to_owned(),
            },
            Ok(resp) if resp.status == 409 => DockerContainerActionIpcResponse::Err {
                ok: false,
                code: "action-conflict".to_owned(),
            },
            Err(LcError::SessionClosed(_)) => DockerContainerActionIpcResponse::Err {
                ok: false,
                code: "ssh-disconnected".to_owned(),
            },
            _ => DockerContainerActionIpcResponse::Err {
                ok: false,
                code: "request-failed".to_owned(),
            },
        }
    }

    pub async fn start_container_logs(
        &self,
        session_id: &SessionId,
        container_id: &str,
        tail: u32,
        follow: bool,
        request_id: String,
        sink: Arc<dyn DockerLogSink>,
    ) -> DockerStartLogsResult {
        let Ok(id) = validate_container_id(container_id) else {
            return DockerStartLogsResult {
                ok: false,
                stream_id: None,
                request_id,
                code: Some("request-failed".to_owned()),
            };
        };

        let tail_clamped = tail.clamp(10, 5000);
        let follow_flag = if follow { " -f" } else { "" };
        let cmd = format!("docker logs --tail {tail_clamped}{follow_flag} {id}");

        let channel = match self
            .ssh
            .open_exec_channel(session_id.clone(), cmd, None)
            .await
        {
            Ok(ch) => ch,
            Err(LcError::SessionClosed(_)) => {
                return DockerStartLogsResult {
                    ok: false,
                    stream_id: None,
                    request_id,
                    code: Some("ssh-disconnected".to_owned()),
                };
            }
            Err(err) => {
                warn!(error = %err, "failed to open docker logs stream");
                return DockerStartLogsResult {
                    ok: false,
                    stream_id: None,
                    request_id,
                    code: Some("request-failed".to_owned()),
                };
            }
        };

        let stream_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        if let Ok(mut map) = self.log_streams.lock() {
            map.insert(stream_id.clone(), cancel.clone());
        }

        let _ = sink.send(DockerLogEvent::State {
            stream_id: stream_id.clone(),
            request_id: request_id.clone(),
            state: DockerLogStreamState::Streaming,
            code: None,
        });

        let streams_ref = Arc::clone(&self.log_streams);
        let task_stream_id = stream_id.clone();
        let task_request_id = request_id.clone();
        tokio::spawn(async move {
            run_log_stream_actor(
                channel,
                task_stream_id,
                task_request_id,
                cancel,
                sink,
                streams_ref,
            )
            .await;
        });

        DockerStartLogsResult {
            ok: true,
            stream_id: Some(stream_id),
            request_id,
            code: None,
        }
    }

    pub fn stop_container_logs(&self, stream_id: &str) {
        if let Ok(mut map) = self.log_streams.lock()
            && let Some(token) = map.remove(stream_id)
        {
            token.cancel();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_container_exec(
        &self,
        session_id: &SessionId,
        container_id: &str,
        shell: DockerExecShell,
        request_id: String,
        size: TerminalSize,
        sink: Arc<dyn DockerExecSink>,
    ) -> DockerStartExecResult {
        let Ok(id) = validate_container_id(container_id) else {
            return DockerStartExecResult {
                ok: false,
                terminal_id: None,
                request_id,
                code: Some("request-failed".to_owned()),
            };
        };

        let cmd = format!("docker exec -it {id} {}", shell.as_str());
        let channel = match self
            .ssh
            .open_exec_channel(session_id.clone(), cmd, Some(size))
            .await
        {
            Ok(ch) => ch,
            Err(LcError::SessionClosed(_)) => {
                return DockerStartExecResult {
                    ok: false,
                    terminal_id: None,
                    request_id,
                    code: Some("ssh-disconnected".to_owned()),
                };
            }
            Err(err) => {
                warn!(error = %err, "failed to start docker exec PTY");
                return DockerStartExecResult {
                    ok: false,
                    terminal_id: None,
                    request_id,
                    code: Some("request-failed".to_owned()),
                };
            }
        };

        let terminal_id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        let (tx, rx) = mpsc::channel(256);

        if let Ok(mut map) = self.exec_terminals.lock() {
            map.insert(
                terminal_id.clone(),
                ExecHandle {
                    tx,
                    cancel: cancel.clone(),
                },
            );
        }

        let _ = sink.send(DockerExecEvent::State {
            request_id: request_id.clone(),
            terminal_id: Some(terminal_id.clone()),
            state: "attached".to_owned(),
            code: None,
            exit_code: None,
        });

        let execs_ref = Arc::clone(&self.exec_terminals);
        let task_term_id = terminal_id.clone();
        let task_req_id = request_id.clone();
        tokio::spawn(async move {
            run_exec_pty_actor(
                channel,
                rx,
                task_term_id,
                task_req_id,
                cancel,
                sink,
                execs_ref,
            )
            .await;
        });

        DockerStartExecResult {
            ok: true,
            terminal_id: Some(terminal_id),
            request_id,
            code: None,
        }
    }

    pub async fn write_container_exec(&self, terminal_id: &str, data: Bytes) -> bool {
        let tx = self
            .exec_terminals
            .lock()
            .ok()
            .and_then(|map| map.get(terminal_id).map(|h| h.tx.clone()));
        let Some(tx) = tx else {
            return false;
        };
        tx.send(ExecInput::Write(data)).await.is_ok()
    }

    pub async fn resize_container_exec(&self, terminal_id: &str, size: TerminalSize) -> bool {
        let tx = self
            .exec_terminals
            .lock()
            .ok()
            .and_then(|map| map.get(terminal_id).map(|h| h.tx.clone()));
        let Some(tx) = tx else {
            return false;
        };
        tx.send(ExecInput::Resize(size)).await.is_ok()
    }

    pub fn stop_container_exec(&self, terminal_id: &str) {
        if let Ok(mut map) = self.exec_terminals.lock()
            && let Some(handle) = map.remove(terminal_id)
        {
            handle.cancel.cancel();
            let _ = handle.tx.try_send(ExecInput::Close);
        }
    }

    pub fn shutdown_all(&self) {
        if let Ok(mut logs) = self.log_streams.lock() {
            for (_, token) in logs.drain() {
                token.cancel();
            }
        }
        if let Ok(mut execs) = self.exec_terminals.lock() {
            for (_, handle) in execs.drain() {
                handle.cancel.cancel();
            }
        }
    }
}

async fn run_log_stream_actor(
    mut channel: SshChannel<SshClientMsg>,
    stream_id: String,
    request_id: String,
    cancel: CancellationToken,
    sink: Arc<dyn DockerLogSink>,
    streams: Arc<Mutex<HashMap<String, CancellationToken>>>,
) {
    let mut seq: u64 = 1;
    let mut stdout_partial: Vec<u8> = Vec::new();
    let mut stderr_partial: Vec<u8> = Vec::new();

    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                debug!(%stream_id, "docker log stream cancelled");
                break;
            }
            maybe_msg = channel.wait() => {
                match maybe_msg {
                    Some(SshChannelMsg::Data { data }) => {
                        let entries = split_log_lines(&mut stdout_partial, &data, DockerLogStreamKind::Stdout, &mut seq);
                        if !entries.is_empty() && !sink.send(DockerLogEvent::Data {
                            stream_id: stream_id.clone(),
                            request_id: request_id.clone(),
                            entries,
                            dropped_from_main: 0,
                        }) {
                            break;
                        }
                    }
                    Some(SshChannelMsg::ExtendedData { data, ext: 1 }) => {
                        let entries = split_log_lines(&mut stderr_partial, &data, DockerLogStreamKind::Stderr, &mut seq);
                        if !entries.is_empty() && !sink.send(DockerLogEvent::Data {
                            stream_id: stream_id.clone(),
                            request_id: request_id.clone(),
                            entries,
                            dropped_from_main: 0,
                        }) {
                            break;
                        }
                    }
                    Some(SshChannelMsg::Eof | SshChannelMsg::Close) | None => break,
                    Some(_) => {}
                }
            }
        }
    }

    let mut trailing = Vec::new();
    if !stdout_partial.is_empty() {
        trailing.push(DockerLogEntry {
            sequence: seq,
            stream: DockerLogStreamKind::Stdout,
            timestamp: None,
            text: String::from_utf8_lossy(&stdout_partial).into_owned(),
        });
        seq = seq.saturating_add(1);
    }
    if !stderr_partial.is_empty() {
        trailing.push(DockerLogEntry {
            sequence: seq,
            stream: DockerLogStreamKind::Stderr,
            timestamp: None,
            text: String::from_utf8_lossy(&stderr_partial).into_owned(),
        });
    }
    if !trailing.is_empty() {
        let _ = sink.send(DockerLogEvent::Data {
            stream_id: stream_id.clone(),
            request_id: request_id.clone(),
            entries: trailing,
            dropped_from_main: 0,
        });
    }

    let _ = channel.close().await;
    if let Ok(mut map) = streams.lock() {
        map.remove(&stream_id);
    }
    let _ = sink.send(DockerLogEvent::State {
        stream_id,
        request_id,
        state: DockerLogStreamState::Ended,
        code: None,
    });
}

fn split_log_lines(
    partial: &mut Vec<u8>,
    chunk: &[u8],
    stream: DockerLogStreamKind,
    seq: &mut u64,
) -> Vec<DockerLogEntry> {
    partial.extend_from_slice(chunk);
    let mut entries = Vec::new();
    while let Some(idx) = partial.iter().position(|&b| b == b'\n') {
        let raw_line: Vec<u8> = partial.drain(..=idx).collect();
        let trimmed = raw_line.strip_suffix(b"\n").unwrap_or(&raw_line);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        let line = String::from_utf8_lossy(trimmed).into_owned();
        entries.push(DockerLogEntry {
            sequence: *seq,
            stream,
            timestamp: None,
            text: line,
        });
        *seq = seq.saturating_add(1);
    }
    entries
}

async fn run_exec_pty_actor(
    mut channel: SshChannel<SshClientMsg>,
    mut rx: mpsc::Receiver<ExecInput>,
    terminal_id: String,
    request_id: String,
    cancel: CancellationToken,
    sink: Arc<dyn DockerExecSink>,
    execs: Arc<Mutex<HashMap<String, ExecHandle>>>,
) {
    let mut seq: u64 = 1;
    let mut exit_code: Option<i64> = None;

    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            maybe_input = rx.recv() => {
                match maybe_input {
                    Some(ExecInput::Write(bytes)) => {
                        if channel.data(bytes.as_ref()).await.is_err() {
                            break;
                        }
                    }
                    Some(ExecInput::Resize(size)) => {
                        let _ = channel.window_change(size.cols.max(1), size.rows.max(1), 0, 0).await;
                    }
                    Some(ExecInput::Close) | None => break,
                }
            }
            maybe_msg = channel.wait() => {
                match maybe_msg {
                    Some(SshChannelMsg::Data { data }) => {
                        let ok = sink.send(DockerExecEvent::Data {
                            request_id: request_id.clone(),
                            terminal_id: terminal_id.clone(),
                            sequence: seq,
                            data_b64: BASE64.encode(&data),
                        });
                        seq = seq.saturating_add(1);
                        if !ok {
                            break;
                        }
                    }
                    Some(SshChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = Some(i64::from(exit_status));
                    }
                    Some(SshChannelMsg::Close) | None => break,
                    Some(_) => {}
                }
            }
        }
    }

    let _ = channel.eof().await;
    let _ = channel.close().await;
    if let Ok(mut map) = execs.lock() {
        map.remove(&terminal_id);
    }
    let _ = sink.send(DockerExecEvent::State {
        request_id,
        terminal_id: Some(terminal_id),
        state: "ended".to_owned(),
        code: None,
        exit_code,
    });
}
