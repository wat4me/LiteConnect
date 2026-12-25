use serde::{Deserialize, Serialize};

/// Single entry returned by SFTP directory listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<u32>,
}

/// Tuning parameters for pipelined SFTP file transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOptions {
    /// Bytes per SFTP `SSH_FXP_READ` / `SSH_FXP_WRITE` request.
    /// OpenSSH `sftp-server` safely serves 32 KiB per read packet.
    pub chunk_size: u32,
    /// Maximum number of concurrent in-flight SFTP requests in the pipeline window.
    pub max_in_flight: usize,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            chunk_size: 32 * 1024,
            max_in_flight: 32,
        }
    }
}

/// Summary returned upon successful completion of an SFTP transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSummary {
    pub transfer_id: String,
    pub total_bytes: u64,
    pub elapsed_ms: u64,
}

/// Streaming progress/completion events emitted by pipelined SFTP transfers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TransferEvent {
    Progress {
        #[serde(rename = "transferId")]
        transfer_id: String,
        #[serde(rename = "transferredBytes")]
        transferred_bytes: u64,
        #[serde(rename = "totalBytes")]
        total_bytes: u64,
        #[serde(rename = "bytesPerSec")]
        bytes_per_sec: u64,
    },
    Completed {
        #[serde(rename = "transferId")]
        transfer_id: String,
        #[serde(rename = "totalBytes")]
        total_bytes: u64,
        #[serde(rename = "elapsedMs")]
        elapsed_ms: u64,
    },
    Cancelled {
        #[serde(rename = "transferId")]
        transfer_id: String,
    },
    Failed {
        #[serde(rename = "transferId")]
        transfer_id: String,
        message: String,
    },
}
