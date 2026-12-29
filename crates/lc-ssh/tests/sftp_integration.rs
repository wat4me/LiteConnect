use lc_protocol::{LcError, SshConnectRequest, TerminalEvent, TransferEvent, TransferOptions};
use lc_ssh::SftpEditorSaveResult;
use lc_ssh::{
    InMemoryHostKeyStore, SessionRegistry, SftpClient, TerminalEventSink, TransferEventSink,
    TransferTracker,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use russh::server::{self, Msg, Server as _, Session};
use russh::{Channel, ChannelId, Pty};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, Status, StatusCode,
    Version,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
struct NoopTerminalSink;

impl TerminalEventSink for NoopTerminalSink {
    fn send(&self, _event: TerminalEvent) -> bool {
        true
    }
}

#[derive(Debug, Default)]
struct CollectingTransferSink {
    events: Mutex<Vec<TransferEvent>>,
}

impl CollectingTransferSink {
    fn snapshot(&self) -> Vec<TransferEvent> {
        self.events
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

impl TransferEventSink for CollectingTransferSink {
    fn send(&self, event: TransferEvent) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push(event);
        }
    }
}

#[derive(Default)]
struct InMemoryFs {
    files: HashMap<String, Vec<u8>>,
    next_handle: u64,
    open_files: HashMap<SftpHandle, String>,
    open_dirs: HashMap<SftpHandle, bool>,
}

/// In-memory SFTP v3 server handler supporting `opendir`, `readdir`, `stat`, `open`, `read`,
/// `write`, and `close`. Optionally caps each `read` response to exercise short-read handling.
#[derive(Clone)]
struct MockSftpHandler {
    fs: Arc<Mutex<InMemoryFs>>,
    max_read_reply: Option<usize>,
    read_delay: Duration,
    /// Advertise and implement `posix-rename@openssh.com`.
    posix_rename: bool,
}

fn ok_status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: "en-US".to_owned(),
    }
}

/// Reads one SFTP `string` (u32 length + bytes) from `data` at `pos`.
fn read_sftp_string(data: &[u8], pos: &mut usize) -> Option<String> {
    let len_bytes: [u8; 4] = data.get(*pos..*pos + 4)?.try_into().ok()?;
    let len = usize::try_from(u32::from_be_bytes(len_bytes)).ok()?;
    let s = data.get(*pos + 4..*pos + 4 + len)?;
    *pos += 4 + len;
    String::from_utf8(s.to_vec()).ok()
}

impl MockSftpHandler {
    fn new(fs: Arc<Mutex<InMemoryFs>>) -> Self {
        Self {
            fs,
            max_read_reply: None,
            read_delay: Duration::ZERO,
            posix_rename: false,
        }
    }
}

// The trait requires async fns; the in-memory mock never awaits.
#[allow(clippy::unused_async_trait_impl)]
impl russh_sftp::server::Handler for MockSftpHandler {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        let mut extensions = HashMap::new();
        if self.posix_rename {
            extensions.insert("posix-rename@openssh.com".to_owned(), "1".to_owned());
        }
        Ok(Version {
            version,
            extensions,
        })
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        fs.files.remove(&filename).ok_or(StatusCode::NoSuchFile)?;
        Ok(ok_status(id))
    }

    /// SFTP v3 semantics: refuses to overwrite an existing target.
    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> Result<Status, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        if fs.files.contains_key(&newpath) {
            return Err(StatusCode::Failure);
        }
        let data = fs.files.remove(&oldpath).ok_or(StatusCode::NoSuchFile)?;
        fs.files.insert(newpath, data);
        Ok(ok_status(id))
    }

    async fn setstat(
        &mut self,
        id: u32,
        _path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        Ok(ok_status(id))
    }

    async fn extended(
        &mut self,
        id: u32,
        request: String,
        data: Vec<u8>,
    ) -> Result<russh_sftp::protocol::Packet, Self::Error> {
        if !self.posix_rename || request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let mut pos = 0;
        let old = read_sftp_string(&data, &mut pos).ok_or(StatusCode::BadMessage)?;
        let new = read_sftp_string(&data, &mut pos).ok_or(StatusCode::BadMessage)?;
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        let content = fs.files.remove(&old).ok_or(StatusCode::NoSuchFile)?;
        fs.files.insert(new, content);
        Ok(russh_sftp::protocol::Packet::Status(ok_status(id)))
    }

    async fn opendir(&mut self, id: u32, _path: String) -> Result<Handle, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        fs.next_handle += 1;
        let handle = SftpHandle::from(format!("dir-{}", fs.next_handle));
        fs.open_dirs.insert(handle.clone(), false);
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        let exhausted = fs.open_dirs.get_mut(&handle).ok_or(StatusCode::Failure)?;
        if *exhausted {
            return Err(StatusCode::Eof);
        }
        *exhausted = true;

        let mut entries = vec![
            File::new(
                "subdir",
                FileAttributes {
                    permissions: Some(0o040_755),
                    size: Some(4096),
                    mtime: Some(1_700_000_000),
                    ..FileAttributes::empty()
                },
            ),
            File::dummy("."),
            File::dummy(".."),
        ];

        for (path, data) in &fs.files {
            let name = path.rsplit('/').next().unwrap_or(path);
            entries.push(File::new(
                name,
                FileAttributes {
                    permissions: Some(0o100_644),
                    size: Some(u64::try_from(data.len()).unwrap_or(0)),
                    mtime: Some(1_700_000_123),
                    ..FileAttributes::empty()
                },
            ));
        }

        Ok(Name { id, files: entries })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        let data = fs.files.get(&path).ok_or(StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes {
                size: Some(u64::try_from(data.len()).unwrap_or(0)),
                permissions: Some(0o100_644),
                ..FileAttributes::empty()
            },
        })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        if pflags.contains(OpenFlags::CREATE) || pflags.contains(OpenFlags::TRUNCATE) {
            fs.files.insert(filename.clone(), Vec::new());
        } else if !fs.files.contains_key(&filename) {
            return Err(StatusCode::NoSuchFile);
        }
        fs.next_handle += 1;
        let handle = SftpHandle::from(format!("file-{}", fs.next_handle));
        fs.open_files.insert(handle.clone(), filename);
        Ok(Handle { id, handle })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        if !self.read_delay.is_zero() {
            tokio::time::sleep(self.read_delay).await;
        }
        let fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        let path = fs.open_files.get(&handle).ok_or(StatusCode::Failure)?;
        let data = fs.files.get(path).ok_or(StatusCode::NoSuchFile)?;
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        if start >= data.len() {
            return Err(StatusCode::Eof);
        }
        let mut take = usize::try_from(len).unwrap_or(0);
        if let Some(cap) = self.max_read_reply {
            take = take.min(cap);
        }
        let end = start.saturating_add(take).min(data.len());
        Ok(Data {
            id,
            data: data[start..end].to_vec(),
        })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        let path = fs
            .open_files
            .get(&handle)
            .cloned()
            .ok_or(StatusCode::Failure)?;
        let buf = fs.files.entry(path).or_default();
        let start = usize::try_from(offset).unwrap_or(0);
        let end = start.saturating_add(data.len());
        if buf.len() < end {
            buf.resize(end, 0);
        }
        buf[start..end].copy_from_slice(&data);
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: "en-US".to_owned(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        let mut fs = self.fs.lock().map_err(|_| StatusCode::Failure)?;
        fs.open_files.remove(&handle);
        fs.open_dirs.remove(&handle);
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: String::new(),
            language_tag: "en-US".to_owned(),
        })
    }
}

#[derive(Clone)]
struct MockSshSftpServer {
    fs: Arc<Mutex<InMemoryFs>>,
    channels: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
    posix_rename: bool,
}

impl server::Server for MockSshSftpServer {
    type Handler = Self;

    fn new_client(&mut self, _peer_addr: Option<std::net::SocketAddr>) -> Self {
        Self {
            fs: Arc::clone(&self.fs),
            channels: Arc::new(Mutex::new(HashMap::new())),
            posix_rename: self.posix_rename,
        }
    }
}

impl server::Handler for MockSshSftpServer {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user == "sftpuser" && password == "sftppass" {
            Ok(server::Auth::Accept)
        } else {
            Ok(server::Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut guard) = self.channels.lock() {
            guard.insert(channel.id(), channel);
        }
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp"
            && let Some(channel) = self
                .channels
                .lock()
                .ok()
                .and_then(|mut guard| guard.remove(&channel_id))
        {
            session.channel_success(channel_id)?;
            let mut handler = MockSftpHandler::new(Arc::clone(&self.fs));
            handler.posix_rename = self.posix_rename;
            // Force short reads (13 KiB per reply) to verify chunk assembly under pipelining.
            handler.max_read_reply = Some(13 * 1024);
            russh_sftp::server::run(channel.into_stream(), handler).await;
            return Ok(());
        }
        session.channel_failure(channel_id)?;
        Ok(())
    }
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

#[tokio::test]
async fn sftp_multiplexed_over_ssh_supports_list_pipelined_upload_and_download()
-> Result<(), Box<dyn std::error::Error>> {
    let fs = Arc::new(Mutex::new(InMemoryFs::default()));
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let server_fp = host_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();

    let config = Arc::new(server::Config {
        inactivity_timeout: Some(Duration::from_secs(30)),
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        keys: vec![host_key],
        ..server::Config::default()
    });

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let mut srv = MockSshSftpServer {
        fs: Arc::clone(&fs),
        channels: Arc::new(Mutex::new(HashMap::new())),
        posix_rename: false,
    };
    let server_task = tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });

    let registry = SessionRegistry::spawn();
    let host_keys = Arc::new(InMemoryHostKeyStore::new());
    host_keys.trust("127.0.0.1", port, &server_fp);

    let snapshot = registry
        .open_ssh_session(
            SshConnectRequest {
                connection_id: Some("sftp-test".to_owned()),
                host: "127.0.0.1".to_owned(),
                port,
                username: "sftpuser".to_owned(),
                password: Some("sftppass".to_owned()),
                private_key: None,
                passphrase: None,
                cols: 80,
                rows: 24,
                keepalive_interval_secs: Some(0),
                connect_timeout_secs: Some(5),
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                x11_executable: None,
                x11_auto_start: None,
            },
            host_keys,
            Arc::new(NoopTerminalSink),
        )
        .await?;

    // Open SFTP lazily multiplexed on the same SSH session.
    let sftp = registry.open_sftp(snapshot.session_id.clone()).await?;
    let snapshots = registry.list_snapshots().await?;
    assert_eq!(snapshots.len(), 1);
    assert!(snapshots[0].has_sftp);

    // 1 MiB deterministic binary payload.
    let payload: Vec<u8> = (0_usize..1_048_576)
        .map(|i| u8::try_from((i.wrapping_mul(31).wrapping_add(17)) & 0xFF).unwrap_or(0))
        .collect();
    let expected_hash = sha256_bytes(&payload);

    let temp_dir = tempfile::tempdir()?;
    let src_file = temp_dir.path().join("upload.bin");
    let dst_file = temp_dir.path().join("download.bin");
    tokio::fs::write(&src_file, &payload).await?;

    let options = TransferOptions {
        chunk_size: 32 * 1024,
        max_in_flight: 16,
    };

    // 1. Pipelined upload.
    let upload_sink = Arc::new(CollectingTransferSink::default());
    let upload_summary = sftp
        .pipelined_upload(
            "up-1",
            &src_file,
            "/data/blob.bin",
            options,
            CancellationToken::new(),
            Arc::clone(&upload_sink) as Arc<dyn TransferEventSink>,
        )
        .await?;
    assert_eq!(upload_summary.total_bytes, 1_048_576);
    assert!(upload_sink.snapshot().iter().any(
        |ev| matches!(ev, TransferEvent::Completed { transfer_id, .. } if transfer_id == "up-1")
    ));

    // 2. Directory listing sees directory first and uploaded file.
    let entries = sftp.list_dir("/data").await?;
    assert_eq!(entries.len(), 2);
    assert!(entries[0].is_dir);
    assert_eq!(entries[0].name, "subdir");
    assert_eq!(entries[1].name, "blob.bin");
    assert_eq!(entries[1].size, 1_048_576);

    // 3. Pipelined download with forced short reads (13 KiB server replies).
    let download_sink = Arc::new(CollectingTransferSink::default());
    let download_summary = sftp
        .pipelined_download(
            "down-1",
            "/data/blob.bin",
            &dst_file,
            options,
            CancellationToken::new(),
            Arc::clone(&download_sink) as Arc<dyn TransferEventSink>,
        )
        .await?;
    assert_eq!(download_summary.total_bytes, 1_048_576);

    let downloaded = tokio::fs::read(&dst_file).await?;
    assert_eq!(downloaded.len(), payload.len());
    assert_eq!(sha256_bytes(&downloaded), expected_hash);

    let _ = registry.shutdown_all().await?;
    server_task.abort();
    Ok(())
}

#[tokio::test]
async fn pipelined_download_cancels_cleanly_and_removes_partial_file()
-> Result<(), Box<dyn std::error::Error>> {
    let fs = Arc::new(Mutex::new(InMemoryFs::default()));
    {
        let mut guard = fs.lock().map_err(|_| "lock poisoned")?;
        guard
            .files
            .insert("/slow.bin".to_owned(), vec![0xAB_u8; 512 * 1024]);
    }

    let (client_stream, server_stream) = tokio::io::duplex(256 * 1024);
    let mut handler = MockSftpHandler::new(Arc::clone(&fs));
    handler.read_delay = Duration::from_millis(15);
    russh_sftp::server::run(server_stream, handler).await;

    let sftp = SftpClient::from_stream(client_stream).await?;
    let tracker = TransferTracker::new();
    let (cancel, _guard) = tracker.register("cancel-me");

    let tracker_clone = tracker.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let _ = tracker_clone.cancel("cancel-me");
    });

    let temp_dir = tempfile::tempdir()?;
    let dst_file = temp_dir.path().join("partial.bin");
    let sink = Arc::new(CollectingTransferSink::default());

    let err = sftp
        .pipelined_download(
            "cancel-me",
            "/slow.bin",
            &dst_file,
            TransferOptions {
                chunk_size: 32 * 1024,
                max_in_flight: 4,
            },
            cancel,
            Arc::clone(&sink) as Arc<dyn TransferEventSink>,
        )
        .await
        .err();

    assert!(matches!(err, Some(LcError::TransferCancelled(id)) if id == "cancel-me"));
    assert!(!dst_file.exists());
    assert!(sink.snapshot().iter().any(
        |ev| matches!(ev, TransferEvent::Cancelled { transfer_id } if transfer_id == "cancel-me")
    ));
    Ok(())
}

/// Starts the mock SSH/SFTP server, connects, and returns the registry and session.
async fn connect_mock(
    fs: Arc<Mutex<InMemoryFs>>,
    posix_rename: bool,
) -> Result<
    (
        SessionRegistry,
        lc_protocol::SessionId,
        tokio::task::JoinHandle<()>,
    ),
    Box<dyn std::error::Error>,
> {
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let server_fp = host_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let config = Arc::new(server::Config {
        inactivity_timeout: Some(Duration::from_secs(30)),
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        keys: vec![host_key],
        ..server::Config::default()
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let mut srv = MockSshSftpServer {
        fs,
        channels: Arc::new(Mutex::new(HashMap::new())),
        posix_rename,
    };
    let task = tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    let registry = SessionRegistry::spawn();
    let host_keys = Arc::new(InMemoryHostKeyStore::new());
    host_keys.trust("127.0.0.1", port, &server_fp);
    let snapshot = registry
        .open_ssh_session(
            SshConnectRequest {
                connection_id: Some("editor-test".to_owned()),
                host: "127.0.0.1".to_owned(),
                port,
                username: "sftpuser".to_owned(),
                password: Some("sftppass".to_owned()),
                private_key: None,
                passphrase: None,
                cols: 80,
                rows: 24,
                keepalive_interval_secs: Some(0),
                connect_timeout_secs: Some(5),
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                x11_executable: None,
                x11_auto_start: None,
            },
            host_keys,
            Arc::new(NoopTerminalSink),
        )
        .await?;
    Ok((registry, snapshot.session_id, task))
}

fn file_names(fs: &Arc<Mutex<InMemoryFs>>) -> Vec<String> {
    let mut names: Vec<String> = fs
        .lock()
        .map(|g| g.files.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn editor_save_replaces_file_atomically_with_and_without_posix_rename()
-> Result<(), Box<dyn std::error::Error>> {
    for posix_rename in [true, false] {
        let fs = Arc::new(Mutex::new(InMemoryFs::default()));
        if let Ok(mut g) = fs.lock() {
            g.files
                .insert("/etc/app.conf".to_owned(), b"old = 1\n".to_vec());
        }
        let (registry, session_id, task) = connect_mock(Arc::clone(&fs), posix_rename).await?;
        let sftp = registry.open_sftp(session_id).await?;

        let snapshot = sftp.editor_snapshot("/etc/app.conf").await?;
        let result = sftp
            .editor_save("/etc/app.conf", "new = 2\n", &snapshot.revision)
            .await?;
        assert!(
            matches!(result, SftpEditorSaveResult::Saved { .. }),
            "posix_rename={posix_rename}"
        );
        let content = fs
            .lock()
            .ok()
            .and_then(|g| g.files.get("/etc/app.conf").cloned());
        assert_eq!(content.as_deref(), Some(&b"new = 2\n"[..]));
        assert_eq!(
            file_names(&fs),
            vec!["/etc/app.conf"],
            "no temp or backup file left (posix_rename={posix_rename})"
        );

        let _ = registry.shutdown_all().await?;
        task.abort();
    }
    Ok(())
}

#[tokio::test]
async fn editor_save_reports_conflict_and_keeps_remote_change()
-> Result<(), Box<dyn std::error::Error>> {
    let fs = Arc::new(Mutex::new(InMemoryFs::default()));
    if let Ok(mut g) = fs.lock() {
        g.files.insert("/srv/notes.txt".to_owned(), b"v1".to_vec());
    }
    let (registry, session_id, task) = connect_mock(Arc::clone(&fs), true).await?;
    let sftp = registry.open_sftp(session_id).await?;

    let snapshot = sftp.editor_snapshot("/srv/notes.txt").await?;
    if let Ok(mut g) = fs.lock() {
        g.files
            .insert("/srv/notes.txt".to_owned(), b"changed elsewhere".to_vec());
    }
    let result = sftp
        .editor_save("/srv/notes.txt", "mine", &snapshot.revision)
        .await?;
    assert!(matches!(result, SftpEditorSaveResult::Conflict { .. }));
    let content = fs
        .lock()
        .ok()
        .and_then(|g| g.files.get("/srv/notes.txt").cloned());
    assert_eq!(content.as_deref(), Some(&b"changed elsewhere"[..]));
    assert_eq!(file_names(&fs), vec!["/srv/notes.txt"]);

    let _ = registry.shutdown_all().await?;
    task.abort();
    Ok(())
}
