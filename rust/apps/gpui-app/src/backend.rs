use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_ai::{
    AiEventSink, AiMessage, AiProtocol, AiRole, AiStreamEvent, AiStreamRequest, AiStreamTracker,
    HttpAiClient,
};
use lc_db::{
    DatabaseManager, DbBrowseOptions, DbColumnInfo, DbConnectionConfig, DbQueryOptions,
    DbQueryReply, DbSessionInfo, DbTableBrowseResult, DbTableInfo,
};
use lc_docker::{
    DockerAvailability, DockerContainerAction, DockerContainerSummary, DockerExecEvent,
    DockerExecShell, DockerExecSink, DockerLogEvent, DockerLogSink, DockerService,
};
use lc_mcp::{McpServerHandle, McpServerStatus};
use lc_protocol::{
    Connection, Group, KnownHostEntry, LcError, LcResult, SessionId, SessionSnapshot, SftpEntry,
    SshConnectRequest, TerminalEvent, TerminalSize, TransferEvent, TransferOptions,
};
use lc_ssh::{
    HostKeyStore, MonitorData, MonitorEventSink, MonitorService, SessionRegistry,
    SftpEditorSaveResult, SftpEditorSnapshot, TerminalEventSink, TransferEventSink,
    TransferTracker, diagnose_connection,
};
use lc_store::{AppDatabase, DB_FILE_NAME, ElectronCompatibleProtector, SecretProtector};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::runtime::Runtime;

#[derive(Debug, Clone)]
pub struct AppPreferences {
    pub theme: String,
    pub terminal_font_size: f32,
    pub keepalive_secs: u32,
    pub download_dir: String,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            terminal_font_size: 13.5,
            keepalive_secs: 30,
            download_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiProviderProfile {
    pub protocol: AiProtocol,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for AiProviderProfile {
    fn default() -> Self {
        Self {
            protocol: AiProtocol::OpenAiChat,
            base_url: "https://api.openai.com/v1".to_owned(),
            api_key: String::new(),
            model: "gpt-4o-mini".to_owned(),
        }
    }
}

#[derive(Debug)]
pub enum UiEvent {
    SshConnected {
        title: String,
        snapshot: SessionSnapshot,
    },
    SshHostKeyRequired {
        pending: PendingHostKey,
    },
    SshConnectFailed {
        message: String,
    },
    TerminalBytes {
        session_id: SessionId,
        bytes: Vec<u8>,
    },
    TerminalClosed {
        session_id: SessionId,
        reason: String,
    },
    SftpEntries {
        session_id: SessionId,
        dir: String,
        entries: Vec<SftpEntry>,
    },
    SftpFileLoaded {
        session_id: SessionId,
        path: String,
        snapshot: SftpEditorSnapshot,
    },
    SftpFileSaved {
        path: String,
        result: SftpEditorSaveResult,
    },
    SftpError {
        message: String,
    },
    TransferUpdate {
        event: TransferEvent,
    },
    DockerLoaded {
        session_id: SessionId,
        availability: DockerAvailability,
        containers: Vec<DockerContainerSummary>,
    },
    DockerLogStarted {
        session_id: SessionId,
        container_name: String,
        stream_id: String,
    },
    DockerLogEvent {
        session_id: SessionId,
        event: DockerLogEvent,
    },
    DockerExecStarted {
        session_id: SessionId,
        container_name: String,
        terminal_id: String,
    },
    DockerExecEvent {
        session_id: SessionId,
        event: DockerExecEvent,
    },
    MonitorSample {
        connection_id: String,
        data: MonitorData,
    },
    AiStream(AiStreamEvent),
    AiModelsDiscovered(Vec<String>),
    DbConnected {
        session: DbSessionInfo,
        databases: Vec<String>,
    },
    DbTablesLoaded {
        database: String,
        tables: Vec<DbTableInfo>,
    },
    DbBrowseLoaded {
        database: String,
        table: String,
        result: DbTableBrowseResult,
    },
    DbStructureLoaded {
        database: String,
        table: String,
        columns: Vec<DbColumnInfo>,
        ddl: String,
    },
    DbQueryFinished {
        reply: DbQueryReply,
    },
    McpStatusUpdated(McpServerStatus),
    ConnectionTested {
        connection_id: String,
        ok: bool,
        latency_ms: u64,
    },
    BatchCommandResult {
        host_title: String,
        exit_code: Option<u32>,
        output: String,
        ok: bool,
    },
    StatusNotice(String),
}

#[derive(Debug, Clone)]
pub struct PendingHostKey {
    pub connection_id: Option<String>,
    pub adhoc_request: Option<SshConnectRequest>,
    pub title: String,
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub existing_fingerprint: Option<String>,
}

#[derive(Debug)]
struct SqliteHostKeyStore {
    db: Arc<Mutex<AppDatabase>>,
}

impl HostKeyStore for SqliteHostKeyStore {
    fn lookup_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        db.get_known_host_fingerprint(host, port)
    }
}

#[derive(Debug)]
struct GpuiTerminalSink {
    tx: async_channel::Sender<UiEvent>,
}

impl TerminalEventSink for GpuiTerminalSink {
    fn send(&self, event: TerminalEvent) -> bool {
        let mapped = match event {
            TerminalEvent::Data {
                session_id,
                data_b64,
            } => {
                let Ok(bytes) = BASE64.decode(data_b64) else {
                    return true;
                };
                UiEvent::TerminalBytes { session_id, bytes }
            }
            TerminalEvent::Closed { session_id, reason } => UiEvent::TerminalClosed {
                session_id,
                reason: reason.unwrap_or_else(|| "连接已关闭".to_owned()),
            },
            TerminalEvent::ExitStatus { .. } | TerminalEvent::StateChanged { .. } => return true,
        };
        self.tx.try_send(mapped).is_ok()
    }
}

#[derive(Debug)]
struct GpuiTransferSink {
    tx: async_channel::Sender<UiEvent>,
}

impl TransferEventSink for GpuiTransferSink {
    fn send(&self, event: TransferEvent) {
        let _ = self.tx.try_send(UiEvent::TransferUpdate { event });
    }
}

#[derive(Debug)]
struct GpuiMonitorSink {
    connection_id: String,
    tx: async_channel::Sender<UiEvent>,
}

impl MonitorEventSink for GpuiMonitorSink {
    fn send(&self, data: MonitorData) -> bool {
        self.tx
            .try_send(UiEvent::MonitorSample {
                connection_id: self.connection_id.clone(),
                data,
            })
            .is_ok()
    }
}

#[derive(Debug)]
struct GpuiAiSink {
    tx: async_channel::Sender<UiEvent>,
}

impl AiEventSink for GpuiAiSink {
    fn send(&self, event: AiStreamEvent) {
        let _ = self.tx.try_send(UiEvent::AiStream(event));
    }
}

#[derive(Debug)]
struct GpuiDockerLogSink {
    session_id: SessionId,
    tx: async_channel::Sender<UiEvent>,
}

impl DockerLogSink for GpuiDockerLogSink {
    fn send(&self, event: DockerLogEvent) -> bool {
        self.tx
            .try_send(UiEvent::DockerLogEvent {
                session_id: self.session_id.clone(),
                event,
            })
            .is_ok()
    }
}

#[derive(Debug)]
struct GpuiDockerExecSink {
    session_id: SessionId,
    tx: async_channel::Sender<UiEvent>,
}

impl DockerExecSink for GpuiDockerExecSink {
    fn send(&self, event: DockerExecEvent) -> bool {
        self.tx
            .try_send(UiEvent::DockerExecEvent {
                session_id: self.session_id.clone(),
                event,
            })
            .is_ok()
    }
}

pub struct GpuiBackend {
    pub rt: Runtime,
    pub db: Arc<Mutex<AppDatabase>>,
    pub secrets: Arc<dyn SecretProtector>,
    pub host_keys: Arc<dyn HostKeyStore>,
    pub ssh: SessionRegistry,
    pub docker: DockerService,
    pub db_manager: DatabaseManager,
    pub monitor: MonitorService,
    pub transfers: TransferTracker,
    pub ai_client: HttpAiClient,
    pub ai_streams: AiStreamTracker,
    pub mcp_server: Arc<Mutex<Option<McpServerHandle>>>,
    pub ui_tx: async_channel::Sender<UiEvent>,
    sys: Mutex<System>,
}

impl GpuiBackend {
    pub fn new() -> Result<(Arc<Self>, async_channel::Receiver<UiEvent>), Box<dyn std::error::Error>>
    {
        let rt = Runtime::new()?;
        let data_dir = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("com.liteconnect.rust-exp");
        let db_path = data_dir.join(DB_FILE_NAME);
        let db = Arc::new(Mutex::new(AppDatabase::open(&db_path)?));

        let secrets = build_secret_protector();
        let host_keys: Arc<dyn HostKeyStore> = Arc::new(SqliteHostKeyStore {
            db: Arc::clone(&db),
        });
        let ssh = rt.block_on(async { SessionRegistry::spawn() });
        let docker = DockerService::new(ssh.clone());
        let db_manager = DatabaseManager::new(ssh.clone());
        let monitor = MonitorService::new(ssh.clone());
        let transfers = TransferTracker::new();
        let ai_client = HttpAiClient::new()?;
        let ai_streams = AiStreamTracker::new();
        let (ui_tx, ui_rx) = async_channel::unbounded();

        Ok((
            Arc::new(Self {
                rt,
                db,
                secrets,
                host_keys,
                ssh,
                docker,
                db_manager,
                monitor,
                transfers,
                ai_client,
                ai_streams,
                mcp_server: Arc::new(Mutex::new(None)),
                ui_tx,
                sys: Mutex::new(System::new()),
            }),
            ui_rx,
        ))
    }

    pub fn sample_self_memory_bytes(&self) -> u64 {
        let Ok(mut sys) = self.sys.lock() else {
            return 0;
        };
        let pid = Pid::from_u32(std::process::id());
        let refresh = ProcessRefreshKind::nothing().with_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh);
        sys.process(pid).map_or(0, sysinfo::Process::memory)
    }

    // --- SSH Connections & Groups ---

    pub fn list_connections(&self) -> Vec<Connection> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_connections_redacted().ok())
            .unwrap_or_default()
    }

    pub fn list_groups(&self) -> Vec<Group> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_groups().ok())
            .unwrap_or_default()
    }

    pub fn save_group(&self, group: &Group) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_group(group)
    }

    pub fn delete_group(&self, id: &str) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_group(id).map(|_| ())
    }

    pub fn exec_batch_command(&self, targets: Vec<(SessionId, String)>, command: &str) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        for (sid, host_title) in targets {
            let ssh = ssh.clone();
            let tx = tx.clone();
            let cmd = command.to_owned();
            self.rt.spawn(async move {
                match ssh
                    .exec_command(sid, &cmd, std::time::Duration::from_secs(30))
                    .await
                {
                    Ok(res) => {
                        let out = String::from_utf8_lossy(&res.stdout).into_owned();
                        let err = String::from_utf8_lossy(&res.stderr).into_owned();
                        let combined = if err.trim().is_empty() {
                            out
                        } else if out.trim().is_empty() {
                            err
                        } else {
                            format!("{}\n{}", out.trim_end(), err.trim_end())
                        };
                        let _ = tx.try_send(UiEvent::BatchCommandResult {
                            host_title,
                            exit_code: res.exit_code,
                            output: combined,
                            ok: res.exit_code.unwrap_or(0) == 0,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::BatchCommandResult {
                            host_title,
                            exit_code: None,
                            output: err.to_string(),
                            ok: false,
                        });
                    }
                }
            });
        }
    }

    pub fn save_connection(&self, conn: &Connection) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_connection_sealed(conn, self.secrets.as_ref())
    }

    pub fn toggle_pin(&self, conn: &Connection) -> LcResult<()> {
        let mut next = conn.clone();
        next.pinned = Some(!conn.pinned.unwrap_or(false));
        next.profile.password.clear();
        self.save_connection(&next)
    }

    pub fn delete_connection(&self, id: &str) -> LcResult<bool> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_connection(id)
    }

    pub fn trust_host_key(&self, host: &str, port: u16, fingerprint: &str) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let _ = db.trust_known_host(host, port, fingerprint)?;
        Ok(())
    }

    pub fn test_connection_params(&self, mut req: SshConnectRequest, label: String) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if let Some(cid) = req.connection_id.as_deref()
                && req.password.as_deref().is_none_or(str::is_empty)
                && req.private_key.as_deref().is_none_or(str::is_empty)
                && let Some(conn) = db.lock().ok().and_then(|d| {
                    d.get_connection_unsealed(cid, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            {
                if !conn.profile.password.is_empty() {
                    req.password = Some(conn.profile.password);
                }
                if req.private_key.is_none() {
                    req.private_key = conn.profile.private_key;
                }
            }
            let res = diagnose_connection(&req, host_keys).await;
            let msg = if res.ok {
                format!(
                    "连接测试成功 · {label} ({} ms / TCP {} ms)",
                    res.total_latency.unwrap_or(0),
                    res.tcp_latency.unwrap_or(0)
                )
            } else {
                format!(
                    "连接测试失败 ({})：{}",
                    res.stage.unwrap_or_else(|| "ssh".to_owned()),
                    res.error.unwrap_or_else(|| "未知错误".to_owned())
                )
            };
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
        });
    }

    pub fn test_saved_connection(&self, connection_id: String) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let conn = {
                let guard = db.lock().ok();
                guard.and_then(|d| {
                    d.get_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(conn) = conn else {
                let _ = tx.try_send(UiEvent::StatusNotice(
                    "连接测试失败：未找到连接配置或密钥解密失败".to_owned(),
                ));
                return;
            };
            let req = SshConnectRequest {
                connection_id: Some(conn.profile.id.clone()),
                host: conn.profile.host,
                port: conn.profile.port,
                username: conn.profile.username,
                password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
                private_key: conn.profile.private_key,
                passphrase: None,
                cols: 80,
                rows: 24,
                keepalive_interval_secs: Some(0),
                connect_timeout_secs: Some(10),
            };
            let res = diagnose_connection(&req, host_keys).await;
            let latency_ms = res.total_latency.unwrap_or(0);
            let err_text = res.error.unwrap_or_else(|| "未知错误".to_owned());
            let msg = if res.ok {
                format!(
                    "连接测试成功 · {} ({latency_ms} ms / TCP {} ms)",
                    conn.profile.name,
                    res.tcp_latency.unwrap_or(0)
                )
            } else {
                format!(
                    "连接测试失败 ({})：{err_text}",
                    res.stage.unwrap_or_else(|| "ssh".to_owned()),
                )
            };
            let _ = tx.try_send(UiEvent::ConnectionTested {
                connection_id,
                ok: res.ok,
                latency_ms,
            });
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
        });
    }

    pub fn connect_saved(&self, connection_id: String, cols: u32, rows: u32) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let ssh = self.ssh.clone();
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();

        self.rt.spawn(async move {
            let conn = {
                let guard = db.lock().ok();
                guard.and_then(|d| {
                    d.get_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(conn) = conn else {
                let _ = tx.try_send(UiEvent::SshConnectFailed {
                    message: "无法加载连接配置或解密凭据失败".to_owned(),
                });
                return;
            };
            let title = conn.profile.name.clone();
            let req = SshConnectRequest {
                connection_id: Some(conn.profile.id.clone()),
                host: conn.profile.host,
                port: conn.profile.port,
                username: conn.profile.username,
                password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
                private_key: conn.profile.private_key,
                passphrase: None,
                cols,
                rows,
                keepalive_interval_secs: conn.profile.keepalive_interval.map(u64::from),
                connect_timeout_secs: Some(15),
            };
            run_connect(ssh, host_keys, tx, req, title, Some(connection_id), None).await;
        });
    }

    pub fn connect_adhoc(&self, req: SshConnectRequest, title: String) {
        let ssh = self.ssh.clone();
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let retry_req = req.clone();
            run_connect(ssh, host_keys, tx, req, title, None, Some(retry_req)).await;
        });
    }

    pub fn write_ssh(&self, session_id: SessionId, bytes: Bytes) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.write_input(session_id, bytes).await;
        });
    }

    pub fn resize_ssh(&self, session_id: SessionId, cols: u32, rows: u32) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.resize(session_id, TerminalSize { cols, rows }).await;
        });
    }

    pub fn close_ssh(&self, session_id: SessionId) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.close(session_id).await;
        });
    }

    // --- SFTP ---

    pub fn load_sftp_dir(&self, session_id: SessionId, path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    let resolved = if path.trim().is_empty() {
                        sftp.realpath(".").await.unwrap_or_else(|_| "/".to_owned())
                    } else {
                        path
                    };
                    match sftp.list_dir(&resolved).await {
                        Ok(entries) => {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: resolved,
                                entries,
                            });
                        }
                        Err(err) => {
                            let _ = tx.try_send(UiEvent::SftpError {
                                message: err.to_string(),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_mkdir(&self, session_id: SessionId, parent_dir: String, folder_name: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let target = format!(
                "{}/{}",
                parent_dir.trim_end_matches('/'),
                folder_name.trim()
            );
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.mkdir(&target).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已新建目录 {target}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_rename(
        &self,
        session_id: SessionId,
        parent_dir: String,
        old_path: String,
        new_name: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let trimmed = new_name.trim();
            if trimmed.is_empty() {
                return;
            }
            let new_path = format!("{}/{}", parent_dir.trim_end_matches('/'), trimmed);
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.rename(&old_path, &new_path).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已重命名为 {trimmed}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_chmod(
        &self,
        session_id: SessionId,
        parent_dir: String,
        path: String,
        mode_octal: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let Ok(mode) = u32::from_str_radix(mode_octal.trim(), 8) else {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: format!("权限格式无效：{mode_octal}（示例：755 或 644）"),
                });
                return;
            };
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.chmod(&path, mode).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!(
                            "已修改权限为 {:04o}",
                            mode & 0o7777
                        )));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn upload_sftp_file(&self, session_id: SessionId, remote_dir: String, local_path: PathBuf) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let file_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload.bin")
            .to_owned();
        let remote_path = format!("{}/{}", remote_dir.trim_end_matches('/'), file_name);
        let transfer_id = format!("ul-{}", uuid::Uuid::new_v4());

        self.rt.spawn(async move {
            let (cancel, _guard) = transfers.register(transfer_id.clone());
            let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx.clone() });
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    match sftp
                        .pipelined_upload(
                            &transfer_id,
                            &local_path,
                            &remote_path,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await
                    {
                        Ok(_) => {
                            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                                "已上传 {file_name} 到 {remote_dir}"
                            )));
                            if let Ok(entries) = sftp.list_dir(&remote_dir).await {
                                let _ = tx.try_send(UiEvent::SftpEntries {
                                    session_id,
                                    dir: remote_dir,
                                    entries,
                                });
                            }
                        }
                        Err(err) => {
                            let _ = tx.try_send(UiEvent::SftpError {
                                message: err.to_string(),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    // --- Preferences, Known Hosts & Snippets persistence ---

    pub fn load_preferences(&self) -> AppPreferences {
        let mut prefs = AppPreferences::default();
        let Some(v) = self.db.lock().ok().and_then(|db| {
            db.get_singleton::<Value>(lc_store::Singletons::SETTINGS)
                .ok()
                .flatten()
        }) else {
            return prefs;
        };
        if let Some(theme) = v.get("theme").and_then(Value::as_str) {
            theme.clone_into(&mut prefs.theme);
        }
        if let Some(fs) = v.get("terminalFontSize").and_then(Value::as_f64) {
            #[allow(clippy::cast_possible_truncation)]
            let clamped = (fs as f32).clamp(10.0, 24.0);
            prefs.terminal_font_size = clamped;
        }
        if let Some(ka) = v.get("keepaliveInterval").and_then(Value::as_u64) {
            prefs.keepalive_secs = u32::try_from(ka).unwrap_or(30);
        }
        if let Some(dl) = v.get("downloadPath").and_then(Value::as_str) {
            dl.clone_into(&mut prefs.download_dir);
        }
        prefs
    }

    pub fn save_preferences(&self, prefs: &AppPreferences) {
        if let Ok(db) = self.db.lock() {
            let mut settings = db
                .get_singleton::<Value>(lc_store::Singletons::SETTINGS)
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({}));
            if let Some(obj) = settings.as_object_mut() {
                obj.insert("theme".to_owned(), Value::String(prefs.theme.clone()));
                obj.insert(
                    "terminalFontSize".to_owned(),
                    json!(f64::from(prefs.terminal_font_size)),
                );
                obj.insert("keepaliveInterval".to_owned(), json!(prefs.keepalive_secs));
                obj.insert(
                    "downloadPath".to_owned(),
                    Value::String(prefs.download_dir.clone()),
                );
            }
            let _ = db.set_singleton(lc_store::Singletons::SETTINGS, &settings);
        }
    }

    pub fn list_known_hosts(&self) -> Vec<KnownHostEntry> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_known_hosts().ok())
            .unwrap_or_default()
    }

    pub fn remove_known_host(&self, host: &str, port: u16) -> Result<(), String> {
        let db = self.db.lock().map_err(|e| e.to_string())?;
        db.remove_known_host(host, port)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn load_snippets(&self) -> Vec<(String, String, String)> {
        let stored = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_singleton::<Value>("command-snippets").ok().flatten());
        let Some(arr) = stored.and_then(|v| v.as_array().cloned()) else {
            return vec![
                (
                    "preset-1".to_owned(),
                    "查看磁盘空间".to_owned(),
                    "df -h".to_owned(),
                ),
                (
                    "preset-2".to_owned(),
                    "查看内存使用".to_owned(),
                    "free -h".to_owned(),
                ),
                (
                    "preset-3".to_owned(),
                    "查看监听端口".to_owned(),
                    "ss -tulpn".to_owned(),
                ),
            ];
        };
        arr.into_iter()
            .filter_map(|v| {
                let id = v.get("id").and_then(Value::as_str)?.to_owned();
                let name = v.get("name").and_then(Value::as_str)?.to_owned();
                let command = v.get("command").and_then(Value::as_str)?.to_owned();
                Some((id, name, command))
            })
            .collect()
    }

    pub fn save_snippets(&self, items: &[(String, String, String)]) {
        let arr: Vec<Value> = items
            .iter()
            .map(|(id, name, command)| json!({ "id": id, "name": name, "command": command }))
            .collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.set_singleton("command-snippets", &Value::Array(arr));
        }
    }

    pub fn sftp_delete(
        &self,
        session_id: SessionId,
        parent_dir: String,
        path: String,
        is_dir: bool,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.delete_path(&path, is_dir).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已删除 {path}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_open_editor(&self, session_id: SessionId, remote_path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.editor_snapshot(&remote_path).await {
                    Ok(snapshot) => {
                        let _ = tx.try_send(UiEvent::SftpFileLoaded {
                            session_id,
                            path: remote_path,
                            snapshot,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_save_editor(
        &self,
        session_id: SessionId,
        remote_path: String,
        content: String,
        revision: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id).await {
                Ok(sftp) => match sftp.editor_save(&remote_path, &content, &revision).await {
                    Ok(result) => {
                        let _ = tx.try_send(UiEvent::SftpFileSaved {
                            path: remote_path,
                            result,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn download_sftp_file(&self, session_id: SessionId, remote_path: String) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let prefs = self.load_preferences();
        let download_dir = if prefs.download_dir.trim().is_empty() {
            dirs::download_dir().unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(prefs.download_dir.trim())
        };
        let file_name = remote_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin")
            .to_owned();
        let dest = download_dir.join(&file_name);
        let transfer_id = format!("dl-{}", uuid::Uuid::new_v4());

        self.rt.spawn(async move {
            let (cancel, _guard) = transfers.register(transfer_id.clone());
            let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx.clone() });
            match ssh.open_sftp(session_id).await {
                Ok(sftp) => {
                    let _ = sftp
                        .pipelined_download(
                            &transfer_id,
                            &remote_path,
                            &dest,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await;
                    let _ = tx.try_send(UiEvent::StatusNotice(format!(
                        "文件已保存到 {}",
                        dest.display()
                    )));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    // --- Docker (List, Actions, Live Logs, Interactive Exec Terminal) ---

    pub fn load_docker(&self, session_id: SessionId) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let availability = docker.probe(&session_id).await;
            let containers = if matches!(availability, DockerAvailability::Available { .. }) {
                docker
                    .list_containers(&session_id)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let _ = tx.try_send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
        });
    }

    pub fn docker_action(
        &self,
        session_id: SessionId,
        container_id: String,
        action: DockerContainerAction,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let _ = docker
                .container_action(&session_id, &container_id, action)
                .await;
            let availability = docker.probe(&session_id).await;
            let containers = docker
                .list_containers(&session_id)
                .await
                .unwrap_or_default();
            let _ = tx.try_send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                "容器操作已完成：{}",
                action.as_str()
            )));
        });
    }

    pub fn start_docker_logs(
        &self,
        session_id: SessionId,
        container_id: String,
        container_name: String,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let sink: Arc<dyn DockerLogSink> = Arc::new(GpuiDockerLogSink {
                session_id: session_id.clone(),
                tx: tx.clone(),
            });
            let res = docker
                .start_container_logs(
                    &session_id,
                    &container_id,
                    200,
                    true,
                    uuid::Uuid::new_v4().to_string(),
                    sink,
                )
                .await;
            if let Some(stream_id) = res.stream_id {
                let _ = tx.try_send(UiEvent::DockerLogStarted {
                    session_id,
                    container_name,
                    stream_id,
                });
            } else {
                let _ = tx.try_send(UiEvent::StatusNotice("无法打开容器日志流".to_owned()));
            }
        });
    }

    pub fn stop_docker_logs(&self, stream_id: &str) {
        self.docker.stop_container_logs(stream_id);
    }

    pub fn start_docker_exec(
        &self,
        session_id: SessionId,
        container_id: String,
        container_name: String,
        shell: DockerExecShell,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let sink: Arc<dyn DockerExecSink> = Arc::new(GpuiDockerExecSink {
                session_id: session_id.clone(),
                tx: tx.clone(),
            });
            let res = docker
                .start_container_exec(
                    &session_id,
                    &container_id,
                    shell,
                    uuid::Uuid::new_v4().to_string(),
                    TerminalSize {
                        cols: 110,
                        rows: 30,
                    },
                    sink,
                )
                .await;
            if let Some(terminal_id) = res.terminal_id {
                let _ = tx.try_send(UiEvent::DockerExecStarted {
                    session_id,
                    container_name,
                    terminal_id,
                });
            } else {
                let _ = tx.try_send(UiEvent::StatusNotice("无法进入容器终端".to_owned()));
            }
        });
    }

    pub fn write_docker_exec(&self, terminal_id: String, bytes: Bytes) {
        let docker = self.docker.clone();
        self.rt.spawn(async move {
            let _ = docker.write_container_exec(&terminal_id, bytes).await;
        });
    }

    pub fn resize_docker_exec(&self, terminal_id: String, cols: u32, rows: u32) {
        let docker = self.docker.clone();
        self.rt.spawn(async move {
            let _ = docker
                .resize_container_exec(&terminal_id, TerminalSize { cols, rows })
                .await;
        });
    }

    pub fn stop_docker_exec(&self, terminal_id: &str) {
        self.docker.stop_container_exec(terminal_id);
    }

    // --- Monitor ---

    pub fn start_monitor(&self, connection_id: String, session_id: SessionId) {
        let sink: Arc<dyn MonitorEventSink> = Arc::new(GpuiMonitorSink {
            connection_id: connection_id.clone(),
            tx: self.ui_tx.clone(),
        });
        let monitor = self.monitor.clone();
        self.rt.spawn(async move {
            monitor.start(connection_id, session_id, 3000, sink);
        });
    }

    pub fn stop_monitor(&self, connection_id: &str) {
        self.monitor.stop(connection_id);
    }

    // --- AI ---

    pub fn load_ai_profile(&self) -> AiProviderProfile {
        let stored = self.db.lock().ok().and_then(|db| {
            db.get_ai_settings_unsealed(self.secrets.as_ref())
                .ok()
                .flatten()
        });
        let Some(val) = stored else {
            return AiProviderProfile::default();
        };
        let active_id = val.get("activeProviderId").and_then(Value::as_str);
        let active_model = val
            .get("activeModel")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let provider = val
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == active_id)
                    .or_else(|| arr.first())
            });
        let Some(p) = provider else {
            return AiProviderProfile::default();
        };
        let protocol = match p.get("protocol").and_then(Value::as_str) {
            Some("openai-responses") => AiProtocol::OpenAiResponses,
            Some("anthropic") => AiProtocol::Anthropic,
            _ => AiProtocol::OpenAiChat,
        };
        let model = if active_model.is_empty() {
            p.get("models")
                .and_then(Value::as_array)
                .and_then(|m| m.first())
                .and_then(|m| m.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("gpt-4o-mini")
                .to_owned()
        } else {
            active_model.to_owned()
        };
        AiProviderProfile {
            protocol,
            base_url: p
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .to_owned(),
            api_key: p
                .get("apiKey")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            model,
        }
    }

    pub fn save_ai_profile(&self, profile: &AiProviderProfile) -> LcResult<()> {
        let proto_str = match profile.protocol {
            AiProtocol::OpenAiChat => "openai",
            AiProtocol::OpenAiResponses => "openai-responses",
            AiProtocol::Anthropic => "anthropic",
        };
        let payload = json!({
            "activeProviderId": "default",
            "activeModel": profile.model.trim(),
            "systemPrompt": "You are LiteConnect SSH assistant. Be concise and helpful.",
            "providers": [{
                "id": "default",
                "name": "默认接口",
                "protocol": proto_str,
                "baseUrl": profile.base_url.trim(),
                "apiKey": profile.api_key.trim(),
                "models": [{ "id": profile.model.trim() }]
            }]
        });
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_ai_settings_sealed(&payload, self.secrets.as_ref())
    }

    pub fn load_ai_history(&self, scope_id: &str) -> Vec<(AiRole, String, String)> {
        let stored = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.get_ai_session_store(scope_id).ok().flatten());
        let Some(arr) = stored.and_then(|v| v.as_array().cloned()) else {
            return Vec::new();
        };
        arr.into_iter()
            .filter_map(|item| {
                let role = match item.get("role").and_then(Value::as_str)? {
                    "user" => AiRole::User,
                    "assistant" => AiRole::Assistant,
                    _ => return None,
                };
                let content = item
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let reasoning = item
                    .get("reasoning")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                Some((role, content, reasoning))
            })
            .collect()
    }

    pub fn save_ai_history(&self, scope_id: &str, items: &[(AiRole, String, String)]) {
        let arr: Vec<Value> = items
            .iter()
            .map(|(role, content, reasoning)| {
                let r = if *role == AiRole::User {
                    "user"
                } else {
                    "assistant"
                };
                json!({ "role": r, "content": content, "reasoning": reasoning })
            })
            .collect();
        if let Ok(db) = self.db.lock() {
            let _ = db.save_ai_session_store(scope_id, &Value::Array(arr));
        }
    }

    pub fn discover_ai_models(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .list_models(&profile.base_url, &profile.api_key, profile.protocol)
                .await
            {
                Ok(models) => {
                    let count = models.len();
                    let ids: Vec<String> = models.into_iter().take(24).map(|m| m.id).collect();
                    let _ = tx.try_send(UiEvent::AiModelsDiscovered(ids));
                    let _ =
                        tx.try_send(UiEvent::StatusNotice(format!("已拉取 {count} 个可用模型")));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("拉取模型失败: {err}")));
                }
            }
        });
    }

    pub fn test_ai_profile(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .test_provider(
                    &profile.base_url,
                    &profile.api_key,
                    profile.protocol,
                    (!profile.model.trim().is_empty()).then_some(profile.model.as_str()),
                )
                .await
            {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::StatusNotice("AI 接口连通性测试通过".to_owned()));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("AI 接口测试失败: {err}")));
                }
            }
        });
    }

    pub fn send_ai_stream(
        &self,
        request_id: String,
        profile: AiProviderProfile,
        messages: Vec<AiMessage>,
    ) {
        let client = self.ai_client.clone();
        let tracker = self.ai_streams.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let (cancel, _guard) = tracker.register(request_id.clone());
            let sink: Arc<dyn AiEventSink> = Arc::new(GpuiAiSink { tx: tx.clone() });
            let req = AiStreamRequest {
                request_id: request_id.clone(),
                protocol: profile.protocol,
                base_url: profile.base_url,
                api_key: profile.api_key,
                model: profile.model,
                messages,
                system_prompt: Some(
                    "You are LiteConnect SSH & DevOps assistant. Reply concisely in Markdown."
                        .to_owned(),
                ),
                max_output_tokens: Some(4096),
                reasoning_effort: None,
            };
            if let Err(err) = client.stream_chat(&req, cancel, sink).await {
                let _ = tx.try_send(UiEvent::AiStream(AiStreamEvent::Error {
                    request_id,
                    message: err.to_string(),
                }));
            }
        });
    }

    pub fn abort_ai_stream(&self, request_id: &str) {
        let _ = self.ai_streams.abort(request_id);
    }

    // --- Database ---

    pub fn list_db_connections(&self) -> Vec<DbConnectionConfig> {
        let list = self
            .db
            .lock()
            .ok()
            .and_then(|db| db.list_db_connections_redacted().ok())
            .unwrap_or_default();
        list.into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    pub fn save_db_connection(&self, cfg: &DbConnectionConfig) -> LcResult<()> {
        let val = serde_json::to_value(cfg)
            .map_err(|err| LcError::InvalidInput(format!("数据库配置无效: {err}")))?;
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let _ = db.save_db_connection_sealed(&val, self.secrets.as_ref())?;
        Ok(())
    }

    pub fn delete_db_connection(&self, id: &str) -> LcResult<bool> {
        let mgr = self.db_manager.clone();
        let id_owned = id.to_owned();
        self.rt.spawn(async move {
            mgr.disconnect_by_connection_id(&id_owned).await;
        });
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_db_connection(id)
    }

    pub fn test_db_connection(&self, cfg: DbConnectionConfig) {
        let ssh = self.ssh.clone();
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let ssh_sid = if let Some(cid) = cfg
                .ssh_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let snaps = ssh.list_snapshots().await.unwrap_or_default();
                let Some(found) = snaps.into_iter().find(|s| s.connection_id == cid) else {
                    let _ = tx.try_send(UiEvent::StatusNotice(
                        "请先连接所选 SSH 主机，再测试隧道数据库连接".to_owned(),
                    ));
                    return;
                };
                Some(found.session_id)
            } else {
                None
            };
            let res = db_mgr.test_connection(&cfg, ssh_sid).await;
            let msg = if res.ok {
                format!(
                    "数据库连接测试成功 · {} ({} ms)",
                    res.server_version.unwrap_or_default(),
                    res.latency_ms.unwrap_or(0)
                )
            } else {
                format!(
                    "数据库连接测试失败：{}",
                    res.error.unwrap_or_else(|| "未知错误".to_owned())
                )
            };
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
        });
    }

    pub fn connect_db(&self, connection_id: String) {
        let db_store = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let ssh = self.ssh.clone();
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();

        self.rt.spawn(async move {
            let raw = {
                let guard = db_store.lock().ok();
                guard.and_then(|d| {
                    d.get_db_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(val) = raw else {
                let _ = tx.try_send(UiEvent::StatusNotice("未找到该数据库连接".to_owned()));
                return;
            };
            let Ok(cfg) = serde_json::from_value::<DbConnectionConfig>(val) else {
                let _ = tx.try_send(UiEvent::StatusNotice("数据库连接配置格式错误".to_owned()));
                return;
            };

            let ssh_sid = if let Some(cid) = cfg
                .ssh_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let snaps = ssh.list_snapshots().await.unwrap_or_default();
                if let Some(s) = snaps.into_iter().find(|s| s.connection_id == cid) {
                    Some(s.session_id)
                } else {
                    let _ = tx.try_send(UiEvent::StatusNotice(
                        "请先连接绑定的 SSH 主机，再通过隧道连接数据库".to_owned(),
                    ));
                    return;
                }
            } else {
                None
            };

            match db_mgr.connect(cfg, ssh_sid).await {
                Ok(session) => {
                    let databases = db_mgr
                        .list_databases(&session.session_id)
                        .await
                        .unwrap_or_default();
                    let _ = tx.try_send(UiEvent::DbConnected { session, databases });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("数据库连接失败: {err}")));
                }
            }
        });
    }

    pub fn load_db_tables(&self, session_id: String, database: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.list_table_infos(&session_id, Some(&database)).await {
                Ok(tables) => {
                    let _ = tx.try_send(UiEvent::DbTablesLoaded { database, tables });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("读取表列表失败: {err}")));
                }
            }
        });
    }

    pub fn browse_db_table(&self, session_id: String, database: String, table: String, page: u64) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .browse_table(
                    &session_id,
                    &database,
                    &table,
                    page,
                    50,
                    &DbBrowseOptions::default(),
                )
                .await
            {
                Ok(result) => {
                    let _ = tx.try_send(UiEvent::DbBrowseLoaded {
                        database,
                        table,
                        result,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("读取表数据失败: {err}")));
                }
            }
        });
    }

    pub fn load_db_table_structure(&self, session_id: String, database: String, table: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let columns = db_mgr
                .get_table_columns(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let ddl = db_mgr
                .get_create_table(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let _ = tx.try_send(UiEvent::DbStructureLoaded {
                database,
                table,
                columns,
                ddl,
            });
        });
    }

    pub fn run_db_query(&self, session_id: String, sql: String, database: Option<String>) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let reply = db_mgr
                .query(
                    &session_id,
                    &sql,
                    &DbQueryOptions {
                        max_rows: Some(500),
                        timeout_ms: Some(30_000),
                        query_id: None,
                        database,
                    },
                )
                .await;
            let _ = tx.try_send(UiEvent::DbQueryFinished { reply });
        });
    }

    // --- MCP ---

    pub fn toggle_mcp(&self, enable: bool, port: u16) {
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if !enable {
                if let Ok(mut guard) = holder.lock()
                    && let Some(h) = guard.take()
                {
                    h.stop();
                }
                let _ = tx.try_send(UiEvent::McpStatusUpdated(McpServerStatus {
                    running: false,
                    url: String::new(),
                    port,
                    token: String::new(),
                }));
                return;
            }
            match lc_mcp::start_mcp_server(port, None, ssh).await {
                Ok(handle) => {
                    let status = handle.status();
                    if let Ok(mut guard) = holder.lock() {
                        *guard = Some(handle);
                    }
                    let _ = tx.try_send(UiEvent::McpStatusUpdated(status));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("启动 MCP 服务失败: {err}")));
                }
            }
        });
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.mcp_server.lock()
            && let Some(h) = guard.take()
        {
            h.stop();
        }
        self.monitor.shutdown_all();
        self.docker.shutdown_all();
        let db_mgr = self.db_manager.clone();
        let ssh = self.ssh.clone();
        let _ = self.rt.block_on(async move {
            db_mgr.shutdown_all().await;
            ssh.shutdown_all().await
        });
    }
}

async fn run_connect(
    ssh: SessionRegistry,
    host_keys: Arc<dyn HostKeyStore>,
    tx: async_channel::Sender<UiEvent>,
    req: SshConnectRequest,
    title: String,
    connection_id: Option<String>,
    adhoc_retry: Option<SshConnectRequest>,
) {
    let sink: Arc<dyn TerminalEventSink> = Arc::new(GpuiTerminalSink { tx: tx.clone() });
    match ssh.open_ssh_session(req, host_keys, sink).await {
        Ok(snapshot) => {
            let _ = tx.try_send(UiEvent::SshConnected { title, snapshot });
        }
        Err(LcError::HostKeyUnknown {
            host,
            port,
            fingerprint,
        }) => {
            let _ = tx.try_send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    connection_id,
                    adhoc_request: adhoc_retry,
                    title,
                    host,
                    port,
                    fingerprint,
                    existing_fingerprint: None,
                },
            });
        }
        Err(LcError::HostKeyMismatch {
            host,
            port,
            expected_fingerprint,
            actual_fingerprint,
        }) => {
            let _ = tx.try_send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    connection_id,
                    adhoc_request: adhoc_retry,
                    title,
                    host,
                    port,
                    fingerprint: actual_fingerprint,
                    existing_fingerprint: Some(expected_fingerprint),
                },
            });
        }
        Err(err) => {
            let _ = tx.try_send(UiEvent::SshConnectFailed {
                message: err.to_string(),
            });
        }
    }
}

fn build_secret_protector() -> Arc<dyn SecretProtector> {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let electron_local_state = PathBuf::from(appdata)
            .join("lite-connect")
            .join("Local State");
        if electron_local_state.exists() {
            return Arc::new(ElectronCompatibleProtector::with_electron_local_state(
                electron_local_state,
            ));
        }
    }
    Arc::new(ElectronCompatibleProtector::new())
}
