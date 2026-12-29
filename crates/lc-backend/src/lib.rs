#![allow(missing_debug_implementations)]

mod ai_mcp;
mod docker_db;
mod ssh_sftp;
mod store;
pub use store::knowledge_storage_key;

#[derive(Debug, Clone)]
pub struct AiThreadSummary {
    pub scope_id: String,
    pub id: String,
    pub title: String,
    pub host_label: String,
    pub connection_ids: Vec<String>,
    pub updated_at: i64,
    pub message_count: usize,
    pub pinned: bool,
    pub archived: bool,
}

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use lc_ai::{AiProtocol, AiStreamEvent, AiStreamTracker, HttpAiClient};
use lc_db::{
    DatabaseManager, DbColumnInfo, DbIndexInfo, DbQueryReply, DbSessionInfo, DbTableBrowseResult,
    DbTableInfo,
};
use lc_docker::{
    DockerAvailability, DockerContainerInspectResult, DockerContainerSummary, DockerExecEvent,
    DockerExecSink, DockerLogEvent, DockerLogSink, DockerService,
};
use lc_mcp::{McpJobDetail, McpJobStore, McpJobSummary, McpServerHandle, McpServerStatus};
use lc_protocol::{
    LcError, LcResult, SessionId, SessionSnapshot, SftpEntry, SshConnectRequest, TerminalEvent,
    TransferEvent,
};
use lc_ssh::{
    HostKeyStore, MonitorData, MonitorEventSink, MonitorService, SessionRegistry,
    SftpEditorSaveResult, SftpEditorSnapshot, TerminalEventSink, TransferEventSink,
    TransferTracker,
};
use lc_store::{AppDatabase, DB_FILE_NAME, SecretProtector};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::runtime::Runtime;

#[derive(Debug, Clone)]
pub struct AppPreferences {
    pub theme: String,
    pub terminal_font_size: f32,
    pub terminal_font_family: String,
    pub ui_font_family: String,
    pub ui_scale: f32,
    pub line_spacing: u16,
    pub compact_connections: bool,
    pub keepalive_secs: u32,
    pub download_dir: String,
    pub workspace_layout: lc_protocol::workspace_layout::WorkspaceDockLayout,
    pub titlebar_resources_visible: bool,
    pub titlebar_shortcuts_visible: bool,
    pub db_page_size: u32,
    pub db_max_rows: u32,
    pub db_timeout_secs: u32,
    pub db_confirm_dangerous_sql: bool,
    pub sftp_conflict_strategy: String,
    pub sftp_concurrency: u8,
    pub auto_reconnect: bool,
    pub monitor_enabled: bool,
    pub x11_auto_start: bool,
    pub x11_executable_path: String,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            terminal_font_size: 13.5,
            terminal_font_family: lc_protocol::appearance::MONO_FONT.to_owned(),
            ui_font_family: lc_protocol::appearance::UI_FONT.to_owned(),
            ui_scale: 1.0,
            line_spacing: 160,
            compact_connections: false,
            keepalive_secs: 30,
            download_dir: String::new(),
            workspace_layout: lc_protocol::workspace_layout::WorkspaceDockLayout::default(),
            titlebar_resources_visible: true,
            titlebar_shortcuts_visible: true,
            db_page_size: 100,
            db_max_rows: 1000,
            db_timeout_secs: 30,
            db_confirm_dangerous_sql: true,
            sftp_conflict_strategy: "ask".to_owned(),
            sftp_concurrency: 3,
            auto_reconnect: true,
            monitor_enabled: true,
            x11_auto_start: true,
            x11_executable_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiToolPermission {
    #[default]
    AutoExec,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiKnowledgeMode {
    #[default]
    Off,
    Read,
    ReadWrite,
}

impl AiKnowledgeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Read => "readonly",
            Self::ReadWrite => "readwrite",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Read => "只读",
            Self::ReadWrite => "读写",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "readonly" | "read" => Self::Read,
            "readwrite" | "read-write" => Self::ReadWrite,
            _ => Self::Off,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Read,
            Self::Read => Self::ReadWrite,
            Self::ReadWrite => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiKnowledgeHistoryEntry {
    pub revision: u64,
    pub content: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiKnowledgeDoc {
    pub id: String,
    pub title: String,
    pub content: String,
    pub revision: u64,
    pub updated_at: i64,
    pub always_include: bool,
    pub history: Vec<AiKnowledgeHistoryEntry>,
}

#[derive(Debug, Clone)]
pub struct AiProviderGroup {
    pub id: String,
    pub name: String,
    pub models: Vec<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone)]
pub struct AiTargetHost {
    pub connection_id: String,
    pub name: String,
    pub username: String,
    pub host: String,
    pub port: u16,
    pub note: Option<String>,
    pub knowledge_mode: AiKnowledgeMode,
    pub knowledge_scope: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiToolRunStatus {
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone)]
pub struct AiToolRunItem {
    pub id: String,
    pub name: String,
    pub args: String,
    pub host_label: String,
    pub output: String,
    pub status: AiToolRunStatus,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiChatSegment {
    Reasoning(String),
    Content(String),
    Tool(String),
}

#[derive(Debug, Clone)]
pub struct LoadedAiMessage {
    pub role: lc_ai::AiRole,
    pub content: String,
    pub reasoning: String,
    pub tool_runs: Vec<AiToolRunItem>,
    pub segments: Vec<AiChatSegment>,
    pub usage: Option<lc_ai::AiUsage>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpLoadSource {
    Initial,
    Manual,
    Follow,
}

#[derive(Debug, Clone)]
pub enum PaneRequest {
    Split(SessionId),
    Reconnect(SessionId),
}

#[derive(Debug)]
pub enum UiEvent {
    SshConnected {
        pane: Option<PaneRequest>,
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
    SftpTreeChildren {
        session_id: SessionId,
        dir: String,
        entries: Vec<SftpEntry>,
    },
    SftpPathChainLoaded {
        session_id: SessionId,
        target_dir: String,
        listings: Vec<(String, Vec<SftpEntry>)>,
        source: SftpLoadSource,
    },
    TransferStarted {
        id: String,
        is_upload: bool,
        file_name: String,
        local_path: String,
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
    /// A single-file download hit an existing local file while the conflict
    /// strategy is `ask`; the UI must let the user choose before retrying with
    /// an explicit strategy.
    SftpDownloadConflict {
        session_id: SessionId,
        remote_path: String,
        download_dir: PathBuf,
        file_name: String,
    },
    TransferUpdate {
        event: TransferEvent,
    },
    DockerLoaded {
        session_id: SessionId,
        availability: DockerAvailability,
        containers: Vec<DockerContainerSummary>,
    },
    DockerInspected {
        session_id: SessionId,
        container_id: String,
        result: Result<DockerContainerInspectResult, String>,
    },
    DockerLogStarted {
        session_id: SessionId,
        container_id: String,
        stream_id: String,
    },
    DockerLogEvent {
        session_id: SessionId,
        event: DockerLogEvent,
    },
    DockerExecStarted {
        session_id: SessionId,
        container_id: String,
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
    DbConnectFailed {
        connection_id: String,
        message: String,
    },
    DbDatabasesLoaded {
        connection_id: String,
        databases: Vec<String>,
    },
    DbTablesLoaded {
        connection_id: String,
        database: String,
        tables: Vec<DbTableInfo>,
    },
    DbBrowseLoaded {
        tab_id: String,
        result: DbTableBrowseResult,
    },
    DbBrowseFailed {
        tab_id: String,
        error: String,
    },
    DbStructureLoaded {
        tab_id: String,
        columns: Vec<DbColumnInfo>,
        indexes: Vec<DbIndexInfo>,
        ddl: String,
    },
    DbQueryFinished {
        tab_id: String,
        query_id: Option<String>,
        sql: String,
        database: Option<String>,
        reply: DbQueryReply,
    },
    DbTxChanged {
        tab_id: String,
        in_transaction: bool,
        error: Option<String>,
    },
    DbRowMutated {
        tab_id: String,
        summary: String,
        error: Option<String>,
        reload: bool,
    },
    DbObjectMutated {
        connection_id: String,
        reload_databases: bool,
        reload_tables_db: Option<String>,
        message: String,
        is_error: bool,
    },
    DbScriptStatus {
        job_id: String,
        state: String,
        text: String,
    },
    DbExportFinished {
        message: String,
        is_error: bool,
    },
    DbTestResult {
        ok: bool,
        message: String,
    },
    McpStatusUpdated(McpServerStatus),
    AiHostStatus {
        connection_id: String,
        connected: bool,
        error: Option<String>,
    },
    AiToolRunUpdate {
        request_id: String,
        run: AiToolRunItem,
    },
    AiJobsUpdated(Vec<McpJobSummary>),
    AiBackgroundJobSettled(McpJobDetail),
    AiKnowledgeChanged,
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
    pub pane: Option<PaneRequest>,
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
    pub db_script_cancels:
        Arc<Mutex<std::collections::HashMap<String, tokio_util::sync::CancellationToken>>>,
    pub monitor: MonitorService,
    pub transfers: TransferTracker,
    pub ai_client: HttpAiClient,
    pub ai_streams: AiStreamTracker,
    pub ai_ssh_sessions: Arc<Mutex<std::collections::HashMap<String, SessionId>>>,
    pub mcp_jobs: McpJobStore,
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

        let secrets = store::build_secret_protector();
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
        let mcp_jobs = McpJobStore::new();
        {
            let tx_changed = ui_tx.clone();
            mcp_jobs.on_changed(move |jobs| {
                let _ = tx_changed.try_send(UiEvent::AiJobsUpdated(jobs));
            });
            let tx_settled = ui_tx.clone();
            mcp_jobs.on_settled(move |detail| {
                let _ = tx_settled.try_send(UiEvent::AiBackgroundJobSettled(detail));
            });
        }

        Ok((
            Arc::new(Self {
                rt,
                db,
                secrets,
                host_keys,
                ssh,
                docker,
                db_manager,
                db_script_cancels: Arc::new(Mutex::new(std::collections::HashMap::new())),
                monitor,
                transfers,
                ai_client,
                ai_streams,
                ai_ssh_sessions: Arc::new(Mutex::new(std::collections::HashMap::new())),
                mcp_jobs,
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

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.db_script_cancels.lock() {
            for (_, token) in guard.drain() {
                token.cancel();
            }
        }
        self.transfers.cancel_all();
        self.ai_streams.abort_all();
        self.mcp_jobs.shutdown_all();
        if let Ok(mut guard) = self.mcp_server.lock()
            && let Some(h) = guard.take()
        {
            h.stop();
        }
        self.monitor.shutdown_all();
        self.docker.shutdown_all();
        lc_ssh::stop_managed_x11();
        let db_mgr = self.db_manager.clone();
        let ssh = self.ssh.clone();
        let _ = self.rt.block_on(async move {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(4), async {
                db_mgr.shutdown_all().await;
                let _ = ssh.shutdown_all().await;
            })
            .await;
        });
    }
}
