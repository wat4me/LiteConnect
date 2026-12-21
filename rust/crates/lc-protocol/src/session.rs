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
        session_id: SessionId,
        /// Raw terminal output bytes (base64 or UTF-8 chunk depending on transport).
        chunk: Vec<u8>,
    },
    StateChanged {
        session_id: SessionId,
        state: SessionState,
        generation: u64,
    },
    Closed {
        session_id: SessionId,
        reason: Option<String>,
    },
}
