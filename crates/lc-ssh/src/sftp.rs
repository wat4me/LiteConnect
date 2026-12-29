use lc_protocol::{LcError, LcResult, SftpEntry, TransferEvent, TransferOptions, TransferSummary};
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpHandle, StatusCode};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufWriter};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(80);
const MAX_EDITOR_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TREE_COLLECT_DEPTH: usize = 32;
const MAX_TREE_COLLECT_ENTRIES: usize = 10_000;

/// One flattened entry produced by [`SftpClient::collect_tree_entries`], ordered
/// parent-directory-first so consumers (e.g. OLE virtual drag-out) can recreate
/// nested folder hierarchies in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpTreeItem {
    /// Relative path using `/` separators (e.g. `"logs"` or `"logs/2026/app.log"`).
    pub relative_path: String,
    /// Full remote path on the SFTP server.
    pub remote_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpFileStat {
    pub mode: String,
    pub size: u64,
    pub uid: u32,
    pub gid: u32,
    pub atime: u64,
    pub mtime: u64,
    pub owner: String,
    pub group: String,
    pub is_directory: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpEditorSnapshot {
    pub content: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum SftpEditorSaveResult {
    Saved {
        revision: String,
        #[serde(rename = "backupPath", skip_serializing_if = "Option::is_none")]
        backup_path: Option<String>,
    },
    Conflict {
        revision: String,
    },
}

/// Adapter-supplied sink for streaming SFTP transfer progress events.
pub trait TransferEventSink: Send + Sync + fmt::Debug + 'static {
    fn send(&self, event: TransferEvent);
}

/// No-op event sink useful for benchmarks and callers that don't observe progress.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopTransferSink;

impl TransferEventSink for NoopTransferSink {
    fn send(&self, _event: TransferEvent) {}
}

/// Tracks active transfer cancellation tokens so UI/API callers can cancel by `transfer_id`.
#[derive(Debug, Default, Clone)]
pub struct TransferTracker {
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl TransferTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, transfer_id: impl Into<String>) -> (CancellationToken, TransferGuard) {
        let id = transfer_id.into();
        let token = CancellationToken::new();
        if let Ok(mut guard) = self.active.lock() {
            guard.insert(id.clone(), token.clone());
        }
        (
            token,
            TransferGuard {
                id,
                active: Arc::clone(&self.active),
            },
        )
    }

    pub fn cancel(&self, transfer_id: &str) -> bool {
        if let Ok(guard) = self.active.lock()
            && let Some(token) = guard.get(transfer_id)
        {
            token.cancel();
            return true;
        }
        false
    }

    pub fn cancel_all(&self) {
        if let Ok(guard) = self.active.lock() {
            for token in guard.values() {
                token.cancel();
            }
        }
    }
}

/// RAII guard that removes a transfer from [`TransferTracker`] when dropped.
#[derive(Debug)]
pub struct TransferGuard {
    id: String,
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active.lock() {
            guard.remove(&self.id);
        }
    }
}

/// High-throughput SFTP client backed by `russh-sftp`'s multiplexed [`RawSftpSession`].
pub struct SftpClient {
    raw: Arc<RawSftpSession>,
}

impl fmt::Debug for SftpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SftpClient").finish_non_exhaustive()
    }
}

impl SftpClient {
    /// Initializes an SFTP v3 session over any async bidirectional stream
    /// (such as `russh::Channel::into_stream()` or `tokio::io::DuplexStream` in tests).
    pub async fn from_stream<S>(stream: S) -> LcResult<Self>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let raw = RawSftpSession::new(stream);
        raw.set_timeout(30);
        raw.init()
            .await
            .map_err(|err| LcError::Ssh(format!("SFTP init failed: {err}")))?;
        Ok(Self { raw: Arc::new(raw) })
    }

    pub async fn realpath(&self, path: &str) -> LcResult<String> {
        let name = self
            .raw
            .realpath(path)
            .await
            .map_err(|err| map_sftp_err("realpath", err))?;
        name.files
            .into_iter()
            .next()
            .map(|file| file.filename)
            .ok_or_else(|| LcError::Ssh("SFTP realpath returned empty response".to_owned()))
    }

    pub async fn stat_size(&self, remote_path: &str) -> LcResult<u64> {
        let attrs = self
            .raw
            .stat(remote_path)
            .await
            .map_err(|err| map_sftp_err("stat", err))?;
        Ok(attrs.attrs.size.unwrap_or(0))
    }

    /// Lists entries inside `remote_dir`, excluding `.` and `..`, sorted directories-first.
    pub async fn list_dir(&self, remote_dir: &str) -> LcResult<Vec<SftpEntry>> {
        let handle = self
            .raw
            .opendir(remote_dir)
            .await
            .map_err(|err| map_sftp_err("opendir", err))?
            .handle;

        let normalized_dir = remote_dir.trim_end_matches('/');
        let mut entries = Vec::new();
        let list_result = loop {
            match self.raw.readdir(handle.clone()).await {
                Ok(name_pkt) => {
                    for file in name_pkt.files {
                        if file.filename == "."
                            || file.filename == ".."
                            || file.filename.is_empty()
                            || file.filename.contains(['/', '\\', '\0'])
                        {
                            continue;
                        }
                        let full_path = if normalized_dir.is_empty() {
                            format!("/{}", file.filename)
                        } else {
                            format!("{normalized_dir}/{}", file.filename)
                        };
                        entries.push(SftpEntry {
                            name: file.filename,
                            path: full_path,
                            is_dir: file.attrs.is_dir(),
                            is_symlink: file.attrs.is_symlink(),
                            size: file.attrs.size.unwrap_or(0),
                            modified_ms: file.attrs.mtime.map(|sec| u64::from(sec) * 1000),
                            permissions: file.attrs.permissions,
                        });
                    }
                }
                Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => {
                    break Ok(());
                }
                Err(err) => break Err(map_sftp_err("readdir", err)),
            }
        };

        let _ = self.raw.close(handle).await;
        list_result?;

        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        Ok(entries)
    }

    /// Downloads `remote_path` to `local_path` using a bounded sliding-window pipeline.
    ///
    /// Up to `options.max_in_flight` `SSH_FXP_READ` requests stay in flight concurrently
    /// (controlled by a [`Semaphore`]) while completed chunks are written strictly in offset
    /// order to a buffered local file.
    pub async fn pipelined_download(
        &self,
        transfer_id: &str,
        remote_path: &str,
        local_path: impl AsRef<Path>,
        options: TransferOptions,
        cancel: CancellationToken,
        sink: Arc<dyn TransferEventSink>,
    ) -> LcResult<TransferSummary> {
        let local_path = local_path.as_ref();
        let chunk_size = options.chunk_size.clamp(4 * 1024, 64 * 1024);
        let max_in_flight = options.max_in_flight.clamp(1, 128);
        let started = Instant::now();

        let total_bytes = self.stat_size(remote_path).await?;
        let remote_handle = self
            .raw
            .open(remote_path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|err| map_sftp_err("open(read)", err))?
            .handle;

        let part_path = {
            let mut p = local_path.as_os_str().to_owned();
            p.push(".part");
            std::path::PathBuf::from(p)
        };
        let result = self
            .run_download_loop(
                transfer_id,
                &remote_handle,
                &part_path,
                total_bytes,
                chunk_size,
                max_in_flight,
                &cancel,
                sink.as_ref(),
                started,
            )
            .await;

        let _ = self.raw.close(remote_handle).await;

        match result {
            Ok(summary) => {
                if let Err(err) = tokio::fs::rename(&part_path, local_path).await {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    let lc_err = LcError::Storage(format!(
                        "failed to finalize downloaded file `{}`: {err}",
                        local_path.display()
                    ));
                    sink.send(TransferEvent::Failed {
                        transfer_id: transfer_id.to_owned(),
                        message: lc_err.to_string(),
                    });
                    return Err(lc_err);
                }
                sink.send(TransferEvent::Completed {
                    transfer_id: summary.transfer_id.clone(),
                    total_bytes: summary.total_bytes,
                    elapsed_ms: summary.elapsed_ms,
                });
                info!(
                    transfer_id,
                    total_bytes = summary.total_bytes,
                    elapsed_ms = summary.elapsed_ms,
                    max_in_flight,
                    "SFTP pipelined download completed"
                );
                Ok(summary)
            }
            Err(LcError::TransferCancelled(id)) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                sink.send(TransferEvent::Cancelled {
                    transfer_id: id.clone(),
                });
                Err(LcError::TransferCancelled(id))
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                sink.send(TransferEvent::Failed {
                    transfer_id: transfer_id.to_owned(),
                    message: err.to_string(),
                });
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_download_loop(
        &self,
        transfer_id: &str,
        remote_handle: &SftpHandle,
        local_path: &Path,
        total_bytes: u64,
        chunk_size: u32,
        max_in_flight: usize,
        cancel: &CancellationToken,
        sink: &dyn TransferEventSink,
        started: Instant,
    ) -> LcResult<TransferSummary> {
        let local_file = tokio::fs::File::create(local_path).await.map_err(|err| {
            LcError::Storage(format!(
                "failed to create local file `{}`: {err}",
                local_path.display()
            ))
        })?;
        let mut writer = BufWriter::with_capacity(256 * 1024, local_file);

        let semaphore = Arc::new(Semaphore::new(max_in_flight));
        let mut in_flight: VecDeque<JoinHandle<LcResult<Vec<u8>>>> =
            VecDeque::with_capacity(max_in_flight);
        let mut next_offset: u64 = 0;
        let mut transferred: u64 = 0;
        let mut last_progress_at = Instant::now();

        loop {
            if cancel.is_cancelled() {
                abort_all(&mut in_flight);
                return Err(LcError::TransferCancelled(transfer_id.to_owned()));
            }

            // Fill the sliding window up to `max_in_flight`.
            while in_flight.len() < max_in_flight && next_offset < total_bytes {
                let permit = tokio::select! {
                    () = cancel.cancelled() => {
                        abort_all(&mut in_flight);
                        return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                    }
                    acquired = Arc::clone(&semaphore).acquire_owned() => {
                        acquired.map_err(|_| LcError::Internal("download semaphore closed".to_owned()))?
                    }
                };

                let remaining = total_bytes.saturating_sub(next_offset);
                let len = u32::try_from(remaining.min(u64::from(chunk_size))).unwrap_or(chunk_size);
                let offset = next_offset;
                next_offset = next_offset.saturating_add(u64::from(len));

                let raw = Arc::clone(&self.raw);
                let handle = remote_handle.clone();
                let task = tokio::spawn(async move {
                    let _permit = permit;
                    read_full_chunk(&raw, &handle, offset, len).await
                });
                in_flight.push_back(task);
            }

            let Some(mut head_task) = in_flight.pop_front() else {
                break;
            };

            let chunk = tokio::select! {
                () = cancel.cancelled() => {
                    head_task.abort();
                    abort_all(&mut in_flight);
                    return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                }
                joined = &mut head_task => {
                    match joined {
                        Ok(Ok(data)) => data,
                        Ok(Err(err)) => {
                            abort_all(&mut in_flight);
                            return Err(err);
                        }
                        Err(err) => {
                            abort_all(&mut in_flight);
                            return Err(LcError::Internal(format!("download worker panicked: {err}")));
                        }
                    }
                }
            };

            if chunk.is_empty() {
                abort_all(&mut in_flight);
                break;
            }

            if let Err(err) = writer.write_all(&chunk).await {
                abort_all(&mut in_flight);
                return Err(LcError::Storage(format!(
                    "failed writing `{}`: {err}",
                    local_path.display()
                )));
            }
            transferred = transferred.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));

            if last_progress_at.elapsed() >= PROGRESS_THROTTLE || transferred >= total_bytes {
                last_progress_at = Instant::now();
                sink.send(TransferEvent::Progress {
                    transfer_id: transfer_id.to_owned(),
                    transferred_bytes: transferred,
                    total_bytes,
                    bytes_per_sec: compute_rate(transferred, started.elapsed()),
                });
            }
        }

        writer
            .flush()
            .await
            .map_err(|err| LcError::Storage(format!("failed to flush local file: {err}")))?;

        Ok(TransferSummary {
            transfer_id: transfer_id.to_owned(),
            total_bytes: transferred,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// Streams `remote_path` in offset order into `chunk_tx` using a bounded sliding-window
    /// pipeline, reporting progress via `sink`.
    ///
    /// Dropping the consumer half of `chunk_tx` (for example when Windows Explorer cancels a
    /// virtual drag-out transfer) immediately aborts in-flight SFTP reads, closes the remote
    /// handle, and emits [`TransferEvent::Cancelled`]. Any read or cancellation error is pushed
    /// onto `chunk_tx` before returning so the consumer never mistakes a truncated stream for EOF.
    pub async fn pipelined_download_stream(
        &self,
        transfer_id: &str,
        remote_path: &str,
        options: TransferOptions,
        cancel: CancellationToken,
        sink: Arc<dyn TransferEventSink>,
        chunk_tx: tokio::sync::mpsc::Sender<Result<Vec<u8>, String>>,
    ) -> LcResult<TransferSummary> {
        let chunk_size = options.chunk_size.clamp(4 * 1024, 64 * 1024);
        let max_in_flight = options.max_in_flight.clamp(1, 128);
        let started = Instant::now();

        let total_bytes = match self.stat_size(remote_path).await {
            Ok(size) => size,
            Err(err) => {
                let msg = err.to_string();
                let _ = chunk_tx.try_send(Err(msg.clone()));
                sink.send(TransferEvent::Failed {
                    transfer_id: transfer_id.to_owned(),
                    message: msg,
                });
                return Err(err);
            }
        };

        let remote_handle = match self
            .raw
            .open(remote_path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|err| map_sftp_err("open(read)", err))
        {
            Ok(pkt) => pkt.handle,
            Err(err) => {
                let msg = err.to_string();
                let _ = chunk_tx.try_send(Err(msg.clone()));
                sink.send(TransferEvent::Failed {
                    transfer_id: transfer_id.to_owned(),
                    message: msg,
                });
                return Err(err);
            }
        };

        let result = self
            .run_stream_download_loop(
                transfer_id,
                &remote_handle,
                total_bytes,
                chunk_size,
                max_in_flight,
                &cancel,
                sink.as_ref(),
                &chunk_tx,
                started,
            )
            .await;

        let _ = self.raw.close(remote_handle).await;

        match result {
            Ok(summary) => {
                sink.send(TransferEvent::Completed {
                    transfer_id: summary.transfer_id.clone(),
                    total_bytes: summary.total_bytes,
                    elapsed_ms: summary.elapsed_ms,
                });
                info!(
                    transfer_id,
                    total_bytes = summary.total_bytes,
                    elapsed_ms = summary.elapsed_ms,
                    max_in_flight,
                    "SFTP pipelined stream download completed"
                );
                Ok(summary)
            }
            Err(LcError::TransferCancelled(id)) => {
                let _ = chunk_tx.try_send(Err("transfer cancelled".to_owned()));
                sink.send(TransferEvent::Cancelled {
                    transfer_id: id.clone(),
                });
                Err(LcError::TransferCancelled(id))
            }
            Err(err) => {
                let msg = err.to_string();
                let _ = chunk_tx.try_send(Err(msg.clone()));
                sink.send(TransferEvent::Failed {
                    transfer_id: transfer_id.to_owned(),
                    message: msg,
                });
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_stream_download_loop(
        &self,
        transfer_id: &str,
        remote_handle: &SftpHandle,
        total_bytes: u64,
        chunk_size: u32,
        max_in_flight: usize,
        cancel: &CancellationToken,
        sink: &dyn TransferEventSink,
        chunk_tx: &tokio::sync::mpsc::Sender<Result<Vec<u8>, String>>,
        started: Instant,
    ) -> LcResult<TransferSummary> {
        let semaphore = Arc::new(Semaphore::new(max_in_flight));
        let mut in_flight: VecDeque<JoinHandle<LcResult<Vec<u8>>>> =
            VecDeque::with_capacity(max_in_flight);
        let mut next_offset: u64 = 0;
        let mut transferred: u64 = 0;
        let mut last_progress_at = Instant::now();

        loop {
            if cancel.is_cancelled() || chunk_tx.is_closed() {
                abort_all(&mut in_flight);
                return Err(LcError::TransferCancelled(transfer_id.to_owned()));
            }

            while in_flight.len() < max_in_flight && next_offset < total_bytes {
                let permit = tokio::select! {
                    () = cancel.cancelled() => {
                        abort_all(&mut in_flight);
                        return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                    }
                    () = chunk_tx.closed() => {
                        abort_all(&mut in_flight);
                        return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                    }
                    acquired = Arc::clone(&semaphore).acquire_owned() => {
                        acquired.map_err(|_| LcError::Internal("stream download semaphore closed".to_owned()))?
                    }
                };

                let remaining = total_bytes.saturating_sub(next_offset);
                let len = u32::try_from(remaining.min(u64::from(chunk_size))).unwrap_or(chunk_size);
                let offset = next_offset;
                next_offset = next_offset.saturating_add(u64::from(len));

                let raw = Arc::clone(&self.raw);
                let handle = remote_handle.clone();
                let task = tokio::spawn(async move {
                    let _permit = permit;
                    read_full_chunk(&raw, &handle, offset, len).await
                });
                in_flight.push_back(task);
            }

            let Some(mut head_task) = in_flight.pop_front() else {
                break;
            };

            let chunk = tokio::select! {
                () = cancel.cancelled() => {
                    head_task.abort();
                    abort_all(&mut in_flight);
                    return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                }
                () = chunk_tx.closed() => {
                    head_task.abort();
                    abort_all(&mut in_flight);
                    return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                }
                joined = &mut head_task => {
                    match joined {
                        Ok(Ok(data)) => data,
                        Ok(Err(err)) => {
                            abort_all(&mut in_flight);
                            return Err(err);
                        }
                        Err(err) => {
                            abort_all(&mut in_flight);
                            return Err(LcError::Internal(format!("stream download worker panicked: {err}")));
                        }
                    }
                }
            };

            if chunk.is_empty() {
                abort_all(&mut in_flight);
                break;
            }

            let chunk_len = u64::try_from(chunk.len()).unwrap_or(0);
            let sent = tokio::select! {
                () = cancel.cancelled() => {
                    abort_all(&mut in_flight);
                    return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                }
                res = chunk_tx.send(Ok(chunk)) => res.is_ok(),
            };
            if !sent {
                abort_all(&mut in_flight);
                return Err(LcError::TransferCancelled(transfer_id.to_owned()));
            }

            transferred = transferred.saturating_add(chunk_len);

            if last_progress_at.elapsed() >= PROGRESS_THROTTLE || transferred >= total_bytes {
                last_progress_at = Instant::now();
                sink.send(TransferEvent::Progress {
                    transfer_id: transfer_id.to_owned(),
                    transferred_bytes: transferred,
                    total_bytes,
                    bytes_per_sec: compute_rate(transferred, started.elapsed()),
                });
            }
        }

        Ok(TransferSummary {
            transfer_id: transfer_id.to_owned(),
            total_bytes: transferred,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// Recursively collects a parent-first flattened list of remote files and directories
    /// starting from `roots`, bounded by depth and total entry count to protect against cycles
    /// or huge directory trees. Symlink directories are not traversed to prevent loops.
    pub async fn collect_tree_entries(&self, roots: &[SftpEntry]) -> LcResult<Vec<SftpTreeItem>> {
        let mut out = Vec::new();
        let mut stack: Vec<(String, String, usize)> = Vec::new();

        for root in roots {
            if out.len() >= MAX_TREE_COLLECT_ENTRIES {
                break;
            }
            let rel = root.name.trim_matches(['/', '\\']).to_owned();
            if rel.is_empty() {
                continue;
            }
            out.push(SftpTreeItem {
                relative_path: rel.clone(),
                remote_path: root.path.clone(),
                is_dir: root.is_dir,
                size: if root.is_dir { 0 } else { root.size },
                modified_ms: root.modified_ms,
            });
            if root.is_dir && !root.is_symlink {
                stack.push((root.path.clone(), rel, 0));
            }

            while let Some((remote_dir, rel_prefix, depth)) = stack.pop() {
                if depth >= MAX_TREE_COLLECT_DEPTH || out.len() >= MAX_TREE_COLLECT_ENTRIES {
                    continue;
                }
                let children = self.list_dir(&remote_dir).await?;
                let mut subdirs = Vec::new();
                for child in children {
                    if out.len() >= MAX_TREE_COLLECT_ENTRIES {
                        break;
                    }
                    let child_rel = format!("{rel_prefix}/{}", child.name);
                    out.push(SftpTreeItem {
                        relative_path: child_rel.clone(),
                        remote_path: child.path.clone(),
                        is_dir: child.is_dir,
                        size: if child.is_dir { 0 } else { child.size },
                        modified_ms: child.modified_ms,
                    });
                    if child.is_dir && !child.is_symlink {
                        subdirs.push((child.path, child_rel, depth + 1));
                    }
                }
                // Push in reverse so DFS preserves sorted directory order.
                for sub in subdirs.into_iter().rev() {
                    stack.push(sub);
                }
            }
        }

        Ok(out)
    }

    /// Uploads `local_path` to `remote_path` using concurrent offset-addressed SFTP writes.
    pub async fn pipelined_upload(
        &self,
        transfer_id: &str,
        local_path: impl AsRef<Path>,
        remote_path: &str,
        options: TransferOptions,
        cancel: CancellationToken,
        sink: Arc<dyn TransferEventSink>,
    ) -> LcResult<TransferSummary> {
        let local_path = local_path.as_ref();
        let chunk_size =
            usize::try_from(options.chunk_size.clamp(4 * 1024, 64 * 1024)).unwrap_or(32 * 1024);
        let max_in_flight = options.max_in_flight.clamp(1, 128);
        let started = Instant::now();

        let metadata = tokio::fs::metadata(local_path).await.map_err(|err| {
            LcError::Storage(format!(
                "failed to stat local file `{}`: {err}",
                local_path.display()
            ))
        })?;
        let total_bytes = metadata.len();

        let remote_handle = self
            .raw
            .open(
                remote_path,
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
                FileAttributes::empty(),
            )
            .await
            .map_err(|err| map_sftp_err("open(write)", err))?
            .handle;

        let result = self
            .run_upload_loop(
                transfer_id,
                local_path,
                &remote_handle,
                total_bytes,
                chunk_size,
                max_in_flight,
                &cancel,
                sink.as_ref(),
                started,
            )
            .await;

        let _ = self.raw.close(remote_handle).await;

        match result {
            Ok(summary) => {
                sink.send(TransferEvent::Completed {
                    transfer_id: summary.transfer_id.clone(),
                    total_bytes: summary.total_bytes,
                    elapsed_ms: summary.elapsed_ms,
                });
                info!(
                    transfer_id,
                    total_bytes = summary.total_bytes,
                    elapsed_ms = summary.elapsed_ms,
                    max_in_flight,
                    "SFTP pipelined upload completed"
                );
                Ok(summary)
            }
            Err(LcError::TransferCancelled(id)) => {
                sink.send(TransferEvent::Cancelled {
                    transfer_id: id.clone(),
                });
                Err(LcError::TransferCancelled(id))
            }
            Err(err) => {
                sink.send(TransferEvent::Failed {
                    transfer_id: transfer_id.to_owned(),
                    message: err.to_string(),
                });
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_upload_loop(
        &self,
        transfer_id: &str,
        local_path: &Path,
        remote_handle: &SftpHandle,
        total_bytes: u64,
        chunk_size: usize,
        max_in_flight: usize,
        cancel: &CancellationToken,
        sink: &dyn TransferEventSink,
        started: Instant,
    ) -> LcResult<TransferSummary> {
        let mut reader = tokio::fs::File::open(local_path).await.map_err(|err| {
            LcError::Storage(format!(
                "failed to open local file `{}`: {err}",
                local_path.display()
            ))
        })?;

        let semaphore = Arc::new(Semaphore::new(max_in_flight));
        let mut tasks: JoinSet<LcResult<u64>> = JoinSet::new();
        let mut offset: u64 = 0;
        let mut confirmed_bytes: u64 = 0;
        let mut last_progress_at = Instant::now();

        loop {
            if cancel.is_cancelled() {
                tasks.abort_all();
                return Err(LcError::TransferCancelled(transfer_id.to_owned()));
            }

            // Reap any completed writes without blocking before issuing more.
            while let Some(joined) = tasks.try_join_next() {
                let acked = joined
                    .map_err(|err| LcError::Internal(format!("upload worker panicked: {err}")))??;
                confirmed_bytes = confirmed_bytes.saturating_add(acked);
                if last_progress_at.elapsed() >= PROGRESS_THROTTLE {
                    last_progress_at = Instant::now();
                    sink.send(TransferEvent::Progress {
                        transfer_id: transfer_id.to_owned(),
                        transferred_bytes: confirmed_bytes,
                        total_bytes,
                        bytes_per_sec: compute_rate(confirmed_bytes, started.elapsed()),
                    });
                }
            }

            let permit = tokio::select! {
                () = cancel.cancelled() => {
                    tasks.abort_all();
                    return Err(LcError::TransferCancelled(transfer_id.to_owned()));
                }
                acquired = Arc::clone(&semaphore).acquire_owned() => {
                    acquired.map_err(|_| LcError::Internal("upload semaphore closed".to_owned()))?
                }
            };

            let mut buf = vec![0_u8; chunk_size];
            let read_n = reader.read(&mut buf).await.map_err(|err| {
                LcError::Storage(format!("failed reading `{}`: {err}", local_path.display()))
            })?;
            if read_n == 0 {
                drop(permit);
                break;
            }
            buf.truncate(read_n);
            let write_offset = offset;
            let write_len = u64::try_from(read_n).unwrap_or(0);
            offset = offset.saturating_add(write_len);

            let raw = Arc::clone(&self.raw);
            let handle = remote_handle.clone();
            tasks.spawn(async move {
                let _permit = permit;
                raw.write(handle, write_offset, buf)
                    .await
                    .map_err(|err| map_sftp_err("write", err))?;
                Ok(write_len)
            });
        }

        // Drain remaining in-flight writes.
        while let Some(res) = tokio::select! {
            () = cancel.cancelled() => {
                tasks.abort_all();
                return Err(LcError::TransferCancelled(transfer_id.to_owned()));
            }
            next = tasks.join_next() => next,
        } {
            let acked =
                res.map_err(|err| LcError::Internal(format!("upload worker panicked: {err}")))??;
            confirmed_bytes = confirmed_bytes.saturating_add(acked);
            if last_progress_at.elapsed() >= PROGRESS_THROTTLE || confirmed_bytes >= total_bytes {
                last_progress_at = Instant::now();
                sink.send(TransferEvent::Progress {
                    transfer_id: transfer_id.to_owned(),
                    transferred_bytes: confirmed_bytes,
                    total_bytes,
                    bytes_per_sec: compute_rate(confirmed_bytes, started.elapsed()),
                });
            }
        }

        debug!(
            transfer_id,
            confirmed_bytes, "all SFTP write chunks acknowledged"
        );
        Ok(TransferSummary {
            transfer_id: transfer_id.to_owned(),
            total_bytes: confirmed_bytes,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    pub async fn exists(&self, remote_path: &str, directory_only: bool) -> LcResult<bool> {
        match self.raw.stat(remote_path).await {
            Ok(attrs) => Ok(!directory_only || attrs.attrs.is_dir()),
            Err(SftpError::Status(status))
                if matches!(
                    status.status_code,
                    StatusCode::NoSuchFile | StatusCode::PermissionDenied
                ) =>
            {
                Ok(false)
            }
            Err(err) => Err(map_sftp_err("stat", err)),
        }
    }

    pub async fn stat_meta(&self, remote_path: &str) -> LcResult<SftpFileStat> {
        let attrs = self
            .raw
            .stat(remote_path)
            .await
            .map_err(|err| map_sftp_err("stat", err))?
            .attrs;
        let perms = attrs.permissions.unwrap_or(0);
        let uid = attrs.uid.unwrap_or(0);
        let gid = attrs.gid.unwrap_or(0);
        Ok(SftpFileStat {
            mode: format!("{:04o}", perms & 0o7777),
            size: attrs.size.unwrap_or(0),
            uid,
            gid,
            atime: u64::from(attrs.atime.unwrap_or(0)) * 1000,
            mtime: u64::from(attrs.mtime.unwrap_or(0)) * 1000,
            owner: uid.to_string(),
            group: gid.to_string(),
            is_directory: attrs.is_dir(),
        })
    }

    pub async fn mkdir(&self, remote_path: &str) -> LcResult<()> {
        self.raw
            .mkdir(remote_path, FileAttributes::empty())
            .await
            .map_err(|err| map_sftp_err("mkdir", err))?;
        Ok(())
    }

    pub async fn rename(&self, old_path: &str, new_path: &str) -> LcResult<()> {
        self.raw
            .rename(old_path, new_path)
            .await
            .map_err(|err| map_sftp_err("rename", err))?;
        Ok(())
    }

    pub async fn delete_path(&self, remote_path: &str, is_directory: bool) -> LcResult<()> {
        if !is_directory {
            self.raw
                .remove(remote_path)
                .await
                .map_err(|err| map_sftp_err("remove", err))?;
            return Ok(());
        }
        // Check lstat so deleting a symlink to a directory unlinks the symlink
        // rather than recursively deleting the target directory's contents.
        if let Ok(meta) = self.raw.lstat(remote_path).await
            && meta.attrs.is_symlink()
        {
            self.raw
                .remove(remote_path)
                .await
                .map_err(|err| map_sftp_err("remove", err))?;
            return Ok(());
        }
        self.remove_dir_recursive(remote_path).await
    }

    async fn remove_dir_recursive(&self, root_dir: &str) -> LcResult<()> {
        // Iterative post-order traversal avoids async recursion boxing.
        let mut stack = vec![(root_dir.to_owned(), false)];
        while let Some((dir_path, expanded)) = stack.pop() {
            if expanded {
                self.raw
                    .rmdir(&dir_path)
                    .await
                    .map_err(|err| map_sftp_err("rmdir", err))?;
                continue;
            }
            stack.push((dir_path.clone(), true));
            let entries = self.list_dir(&dir_path).await?;
            for entry in entries {
                if entry.is_dir && !entry.is_symlink {
                    stack.push((entry.path, false));
                } else {
                    self.raw
                        .remove(&entry.path)
                        .await
                        .map_err(|err| map_sftp_err("remove", err))?;
                }
            }
        }
        Ok(())
    }

    pub async fn chmod(&self, remote_path: &str, mode: u32) -> LcResult<()> {
        let attrs = FileAttributes {
            permissions: Some(mode),
            ..FileAttributes::empty()
        };
        self.raw
            .setstat(remote_path, attrs)
            .await
            .map_err(|err| map_sftp_err("setstat", err))?;
        Ok(())
    }

    pub async fn read_file_bytes(&self, remote_path: &str, max_bytes: u64) -> LcResult<Vec<u8>> {
        let size = self.stat_size(remote_path).await?;
        if size > max_bytes {
            return Err(LcError::InvalidInput(format!(
                "file exceeds maximum editable size ({size} > {max_bytes} bytes)"
            )));
        }
        let handle = self
            .raw
            .open(remote_path, OpenFlags::READ, FileAttributes::empty())
            .await
            .map_err(|err| map_sftp_err("open(read)", err))?
            .handle;

        let mut out = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        let mut offset: u64 = 0;
        let read_res = loop {
            match read_full_chunk(&self.raw, &handle, offset, 32 * 1024).await {
                Ok(chunk) if chunk.is_empty() => break Ok(()),
                Ok(chunk) => {
                    offset = offset.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
                    out.extend_from_slice(&chunk);
                    if offset > max_bytes {
                        break Err(LcError::InvalidInput(
                            "file grew beyond editable size limit".to_owned(),
                        ));
                    }
                }
                Err(err) => break Err(err),
            }
        };
        let _ = self.raw.close(handle).await;
        read_res?;
        Ok(out)
    }

    pub async fn write_file_bytes(&self, remote_path: &str, data: &[u8]) -> LcResult<()> {
        let handle = self
            .raw
            .open(
                remote_path,
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
                FileAttributes::empty(),
            )
            .await
            .map_err(|err| map_sftp_err("open(write)", err))?
            .handle;

        let mut offset: u64 = 0;
        let mut write_res = Ok(());
        for chunk in data.chunks(32 * 1024) {
            if let Err(err) = self
                .raw
                .write(handle.clone(), offset, chunk.to_vec())
                .await
                .map_err(|e| map_sftp_err("write", e))
            {
                write_res = Err(err);
                break;
            }
            offset = offset.saturating_add(u64::try_from(chunk.len()).unwrap_or(0));
        }
        let _ = self.raw.close(handle).await;
        write_res
    }

    pub async fn read_text_file(&self, remote_path: &str) -> LcResult<String> {
        let bytes = self
            .read_file_bytes(remote_path, MAX_EDITOR_FILE_BYTES)
            .await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub async fn write_text_file(&self, remote_path: &str, content: &str) -> LcResult<()> {
        self.write_file_bytes(remote_path, content.as_bytes()).await
    }

    pub async fn editor_snapshot(&self, remote_path: &str) -> LcResult<SftpEditorSnapshot> {
        let bytes = self
            .read_file_bytes(remote_path, MAX_EDITOR_FILE_BYTES)
            .await?;
        let revision = sha256_hex(&bytes);
        Ok(SftpEditorSnapshot {
            content: String::from_utf8_lossy(&bytes).into_owned(),
            revision,
        })
    }

    pub async fn editor_save(
        &self,
        remote_path: &str,
        content: &str,
        expected_revision: &str,
    ) -> LcResult<SftpEditorSaveResult> {
        if !expected_revision.is_empty() {
            match self
                .read_file_bytes(remote_path, MAX_EDITOR_FILE_BYTES)
                .await
            {
                Ok(current_bytes) => {
                    let current_rev = sha256_hex(&current_bytes);
                    if current_rev != expected_revision {
                        return Ok(SftpEditorSaveResult::Conflict {
                            revision: current_rev,
                        });
                    }
                }
                Err(LcError::Ssh(msg))
                    if msg.to_ascii_lowercase().contains("no such file")
                        || msg.to_ascii_lowercase().contains("not found") => {}
                Err(err) => return Err(err),
            }
        }
        let bytes = content.as_bytes();
        // A symlink would be replaced by a regular file on rename; keep writing through it.
        let is_symlink = self
            .raw
            .lstat(remote_path)
            .await
            .is_ok_and(|m| m.attrs.is_symlink());
        if is_symlink {
            self.write_file_bytes(remote_path, bytes).await?;
        } else if let Some(conflict) = self
            .replace_file_atomically(remote_path, bytes, expected_revision)
            .await?
        {
            return Ok(conflict);
        }
        Ok(SftpEditorSaveResult::Saved {
            revision: sha256_hex(bytes),
            backup_path: None,
        })
    }

    /// Writes `data` to a temporary file next to `remote_path` and swaps it in, so an
    /// interrupted save never leaves a truncated file. Returns a conflict when the
    /// remote file changed after the editor loaded it (checked again just before the swap).
    async fn replace_file_atomically(
        &self,
        remote_path: &str,
        data: &[u8],
        expected_revision: &str,
    ) -> LcResult<Option<SftpEditorSaveResult>> {
        let (dir, name) = remote_path
            .rsplit_once('/')
            .map_or(("", remote_path), |(d, n)| (d, n));
        let token = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let tmp_path = format!("{dir}/.{name}.lc-save-{token}.tmp");
        let original_mode = self
            .raw
            .stat(remote_path)
            .await
            .ok()
            .and_then(|m| m.attrs.permissions);

        if let Err(err) = self.write_file_bytes(&tmp_path, data).await {
            let _ = self.raw.remove(&tmp_path).await;
            return Err(err);
        }
        if let Some(mode) = original_mode {
            // Best effort: some servers refuse setstat; the content is still saved.
            let _ = self.chmod(&tmp_path, mode & 0o7777).await;
        }

        if !expected_revision.is_empty()
            && let Ok(current) = self
                .read_file_bytes(remote_path, MAX_EDITOR_FILE_BYTES)
                .await
        {
            let current_rev = sha256_hex(&current);
            if current_rev != expected_revision {
                let _ = self.raw.remove(&tmp_path).await;
                return Ok(Some(SftpEditorSaveResult::Conflict {
                    revision: current_rev,
                }));
            }
        }

        let swap = self.swap_into_place(&tmp_path, remote_path).await;
        if swap.is_err() {
            let _ = self.raw.remove(&tmp_path).await;
        }
        swap.map(|()| None)
    }

    async fn swap_into_place(&self, tmp_path: &str, target: &str) -> LcResult<()> {
        match self.raw.posix_rename(tmp_path, target).await {
            Ok(_) => return Ok(()),
            Err(SftpError::Status(status)) if status.status_code == StatusCode::OpUnsupported => {}
            Err(err) => return Err(map_sftp_err("posix-rename", err)),
        }
        // SFTP v3 `rename` refuses to overwrite, so move the original aside first.
        let target_exists = self.raw.stat(target).await.is_ok();
        if !target_exists {
            return self.rename(tmp_path, target).await;
        }
        let aside = format!("{tmp_path}.old");
        self.rename(target, &aside).await?;
        if let Err(err) = self.rename(tmp_path, target).await {
            // Put the original back; the save failed but nothing is lost.
            let _ = self.rename(&aside, target).await;
            return Err(err);
        }
        let _ = self.raw.remove(&aside).await;
        Ok(())
    }

    pub fn close(&self) -> LcResult<()> {
        self.raw
            .close_session()
            .map_err(|err| map_sftp_err("close_session", err))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Reads up to `expected_len` bytes starting at `offset`, handling SFTP short reads cleanly.
async fn read_full_chunk(
    raw: &RawSftpSession,
    handle: &SftpHandle,
    offset: u64,
    expected_len: u32,
) -> LcResult<Vec<u8>> {
    let target = usize::try_from(expected_len).unwrap_or(32 * 1024);
    let mut out = Vec::with_capacity(target);
    let mut cursor = offset;

    while out.len() < target {
        let remaining = u32::try_from(target - out.len()).unwrap_or(u32::MAX);
        match raw.read(handle.clone(), cursor, remaining).await {
            Ok(pkt) => {
                if pkt.data.is_empty() {
                    break;
                }
                let n = pkt.data.len();
                out.extend_from_slice(&pkt.data);
                cursor = cursor.saturating_add(u64::try_from(n).unwrap_or(0));
            }
            Err(SftpError::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(err) => return Err(map_sftp_err("read", err)),
        }
    }

    Ok(out)
}

fn abort_all<T>(queue: &mut VecDeque<JoinHandle<T>>) {
    while let Some(task) = queue.pop_front() {
        task.abort();
    }
}

fn compute_rate(bytes: u64, elapsed: Duration) -> u64 {
    let millis = elapsed.as_millis();
    if millis == 0 {
        return bytes;
    }
    let bytes_per_sec = u128::from(bytes).saturating_mul(1000) / millis;
    u64::try_from(bytes_per_sec).unwrap_or(u64::MAX)
}

#[allow(clippy::needless_pass_by_value)]
fn map_sftp_err(op: &str, err: SftpError) -> LcError {
    LcError::Ssh(format!("SFTP {op} failed: {err}"))
}
