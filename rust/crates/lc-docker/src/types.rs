use lc_protocol::{LcError, LcResult};
use serde::{Deserialize, Serialize};

pub const DOCKER_STOP_TIMEOUT_SECS: u32 = 10;

/// Strict container ID/name validator matching `electron/docker/containers.ts` (prevents shell injection).
pub fn validate_container_id(id: &str) -> LcResult<&str> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(LcError::InvalidInput(
            "invalid docker container id".to_owned(),
        ));
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(LcError::InvalidInput(
            "invalid docker container id".to_owned(),
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.' | b'-'))
    {
        return Err(LcError::InvalidInput(
            "invalid docker container id".to_owned(),
        ));
    }
    Ok(trimmed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum DockerAvailability {
    Available {
        #[serde(rename = "engineVersion")]
        engine_version: String,
        #[serde(rename = "apiVersion")]
        api_version: String,
    },
    NotInstalled,
    DaemonUnavailable {
        message: String,
    },
    PermissionDenied {
        message: String,
    },
    TransportUnsupported {
        message: String,
    },
    SshDisconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockerContainerAction {
    Start,
    Stop,
    Restart,
}

impl DockerContainerAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerActionResult {
    pub action: DockerContainerAction,
    pub container_id: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DockerContainerActionIpcResponse {
    Ok {
        ok: bool,
        result: DockerContainerActionResult,
    },
    Err {
        ok: bool,
        code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerPort {
    pub ip: String,
    pub private_port: u16,
    pub public_port: Option<u16>,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerMount {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub source: String,
    pub destination: String,
    pub mode: String,
    pub rw: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerSummary {
    pub id: String,
    pub names: Vec<String>,
    pub display_name: String,
    pub image: String,
    pub image_id: String,
    pub command: String,
    pub created: i64,
    pub state: String,
    pub status: String,
    pub ports: Vec<DockerContainerPort>,
    pub mounts: Vec<DockerContainerMount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerState {
    pub status: String,
    pub running: bool,
    pub paused: bool,
    pub restarting: bool,
    pub started_at: String,
    pub finished_at: String,
    pub exit_code: Option<i64>,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerOverview {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub image: String,
    pub image_id: String,
    pub created: String,
    pub path: String,
    pub args: Vec<String>,
    pub state: DockerContainerState,
    pub ports: Vec<DockerContainerPort>,
    pub mounts: Vec<DockerContainerMount>,
    pub networks: Vec<String>,
    pub restart_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainerInspectResult {
    pub overview: DockerContainerOverview,
    pub inspect_json: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockerLogStreamKind {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerLogEntry {
    pub sequence: u64,
    pub stream: DockerLogStreamKind,
    pub timestamp: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockerLogStreamState {
    Connecting,
    Streaming,
    Ended,
    Disconnected,
    Error,
}

/// Unified channel event emitted by `docker_start_container_logs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DockerLogEvent {
    Data {
        #[serde(rename = "streamId")]
        stream_id: String,
        #[serde(rename = "requestId")]
        request_id: String,
        entries: Vec<DockerLogEntry>,
        #[serde(rename = "droppedFromMain")]
        dropped_from_main: u64,
    },
    State {
        #[serde(rename = "streamId")]
        stream_id: String,
        #[serde(rename = "requestId")]
        request_id: String,
        state: DockerLogStreamState,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerStartLogsResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockerExecShell {
    Bash,
    Sh,
}

impl DockerExecShell {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Sh => "sh",
        }
    }
}

/// Unified channel event emitted by `docker_start_container_exec`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DockerExecEvent {
    Data {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "terminalId")]
        terminal_id: String,
        sequence: u64,
        #[serde(rename = "dataB64")]
        data_b64: String,
    },
    State {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "terminalId")]
        terminal_id: Option<String>,
        state: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(rename = "exitCode", skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerStartExecResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}
