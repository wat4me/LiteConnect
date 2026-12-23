use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

/// Stable machine-readable error codes shared across Rust core and frontend adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidInput,
    NotFound,
    AlreadyExists,
    SchemaVersionTooNew,
    StorageFailure,
    EncryptionUnavailable,
    DecryptionFailed,
    SessionClosed,
    HostKeyUnknown,
    HostKeyMismatch,
    AuthFailed,
    ConnectTimeout,
    TransferCancelled,
    SshFailure,
    Internal,
}

/// Core domain error type used across all `lc-*` crates.
#[derive(Debug, Error)]
pub enum LcError {
    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("resource already exists: {0}")]
    AlreadyExists(String),

    #[error("database schema version {found} is newer than supported version {supported}")]
    SchemaVersionTooNew { found: i64, supported: i64 },

    #[error("storage error: {0}")]
    Storage(String),

    #[error("secret encryption is unavailable: {0}")]
    EncryptionUnavailable(String),

    #[error("failed to decrypt secret field `{field}`: {message}")]
    DecryptionFailed { field: String, message: String },

    #[error("session `{0}` is closed")]
    SessionClosed(String),

    #[error("unknown host key for {host}:{port} ({fingerprint})")]
    HostKeyUnknown {
        host: String,
        port: u16,
        fingerprint: String,
    },

    #[error(
        "host key mismatch for {host}:{port}: expected {expected_fingerprint}, got {actual_fingerprint}"
    )]
    HostKeyMismatch {
        host: String,
        port: u16,
        expected_fingerprint: String,
        actual_fingerprint: String,
    },

    #[error("ssh authentication failed: {0}")]
    AuthFailed(String),

    #[error("ssh connection timed out: {0}")]
    ConnectTimeout(String),

    #[error("transfer `{0}` was cancelled")]
    TransferCancelled(String),

    #[error("ssh error: {0}")]
    Ssh(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl LcError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidInput(_) => ErrorCode::InvalidInput,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::AlreadyExists(_) => ErrorCode::AlreadyExists,
            Self::SchemaVersionTooNew { .. } => ErrorCode::SchemaVersionTooNew,
            Self::Storage(_) => ErrorCode::StorageFailure,
            Self::EncryptionUnavailable(_) => ErrorCode::EncryptionUnavailable,
            Self::DecryptionFailed { .. } => ErrorCode::DecryptionFailed,
            Self::SessionClosed(_) => ErrorCode::SessionClosed,
            Self::HostKeyUnknown { .. } => ErrorCode::HostKeyUnknown,
            Self::HostKeyMismatch { .. } => ErrorCode::HostKeyMismatch,
            Self::AuthFailed(_) => ErrorCode::AuthFailed,
            Self::ConnectTimeout(_) => ErrorCode::ConnectTimeout,
            Self::TransferCancelled(_) => ErrorCode::TransferCancelled,
            Self::Ssh(_) => ErrorCode::SshFailure,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }

    pub fn details(&self) -> Option<Value> {
        match self {
            Self::HostKeyUnknown {
                host,
                port,
                fingerprint,
            } => Some(json!({
                "host": host,
                "port": port,
                "fingerprint": fingerprint,
                "unknown": true,
            })),
            Self::HostKeyMismatch {
                host,
                port,
                expected_fingerprint,
                actual_fingerprint,
            } => Some(json!({
                "host": host,
                "port": port,
                "fingerprint": actual_fingerprint,
                "existingFingerprint": expected_fingerprint,
                "unknown": false,
            })),
            Self::DecryptionFailed { field, .. } => Some(json!({ "field": field })),
            _ => None,
        }
    }

    pub fn to_wire(&self) -> WireError {
        WireError {
            code: self.code(),
            message: self.to_string(),
            details: self.details(),
        }
    }
}

/// Serializable error payload returned across IPC (Tauri Command / N-API).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl From<LcError> for WireError {
    fn from(value: LcError) -> Self {
        value.to_wire()
    }
}

pub type LcResult<T> = Result<T, LcError>;
