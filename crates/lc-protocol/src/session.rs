use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// Strongly-typed SSH session identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    pub fn from_raw(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSize {
    pub cols: u32,
    pub rows: u32,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            cols: 120,
            rows: 36,
        }
    }
}

/// Request payload to establish a live SSH PTY session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectRequest {
    #[serde(default)]
    pub connection_id: Option<String>,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub private_key: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(default = "default_cols")]
    pub cols: u32,
    #[serde(default = "default_rows")]
    pub rows: u32,
    #[serde(default)]
    pub keepalive_interval_secs: Option<u64>,
    #[serde(default)]
    pub connect_timeout_secs: Option<u64>,
    #[serde(default)]
    pub x11_forwarding: Option<bool>,
    #[serde(default)]
    pub x11_mode: Option<crate::connection::X11Mode>,
    #[serde(default)]
    pub x11_host: Option<String>,
    #[serde(default)]
    pub x11_display: Option<u16>,
    #[serde(default)]
    pub x11_executable: Option<String>,
    #[serde(default)]
    pub x11_auto_start: Option<bool>,
}

impl fmt::Debug for SshConnectRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshConnectRequest")
            .field("connection_id", &self.connection_id)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "has_password",
                &self.password.as_ref().is_some_and(|s| !s.is_empty()),
            )
            .field(
                "has_private_key",
                &self.private_key.as_ref().is_some_and(|s| !s.is_empty()),
            )
            .field(
                "has_passphrase",
                &self.passphrase.as_ref().is_some_and(|s| !s.is_empty()),
            )
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .field("keepalive_interval_secs", &self.keepalive_interval_secs)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("x11_forwarding", &self.x11_forwarding)
            .field("x11_mode", &self.x11_mode)
            .field("x11_host", &self.x11_host)
            .field("x11_display", &self.x11_display)
            .field("x11_executable", &self.x11_executable)
            .field("x11_auto_start", &self.x11_auto_start)
            .finish()
    }
}

const fn default_ssh_port() -> u16 {
    22
}

const fn default_cols() -> u32 {
    120
}

const fn default_rows() -> u32 {
    36
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    Connecting,
    Connected,
    Reconnecting,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub session_id: SessionId,
    pub connection_id: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub state: SessionState,
    pub has_sftp: bool,
    pub generation: u64,
}

/// Streaming events pushed from Rust core to a UI adapter (e.g. Tauri `ipc::Channel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TerminalEvent {
    Data {
        #[serde(rename = "sessionId")]
        session_id: SessionId,
        /// Base64-encoded raw PTY bytes to preserve arbitrary binary / split UTF-8 sequences.
        #[serde(rename = "dataB64")]
        data_b64: String,
    },
    StateChanged {
        #[serde(rename = "sessionId")]
        session_id: SessionId,
        state: SessionState,
        generation: u64,
    },
    ExitStatus {
        #[serde(rename = "sessionId")]
        session_id: SessionId,
        code: u32,
    },
    Closed {
        #[serde(rename = "sessionId")]
        session_id: SessionId,
        reason: Option<String>,
    },
}
