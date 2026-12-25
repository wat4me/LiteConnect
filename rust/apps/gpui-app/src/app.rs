use crate::backend::{AiProviderProfile, AppPreferences, GpuiBackend, PendingHostKey, UiEvent};
use crate::terminal::{GpuiTerminal, translate_gpui_key};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, file_code, file_folder,
    icon_muted, set_theme_by_id, success, text_primary, text_secondary, warning,
};
use crate::views_ai::AiChatBubble;
use crate::views_batch_mcp::{BatchExecOutput, McpClientTab};
use crate::views_db::DbWorkbenchState;
use crate::views_settings::SettingsTab;
use crate::views_snippets::SnippetEntry;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use gpui::{
    App, Context, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions, ScrollDelta,
    ScrollEvent, SharedString, Window, WindowControlArea, canvas, div, prelude::*, px, rgb, svg,
};
use lc_ai::{AiMessage, AiRole, AiStreamEvent};
use lc_db::{DbConnectionConfig, DbQueryReply};
use lc_docker::{
    DockerAvailability, DockerContainerAction, DockerContainerSummary, DockerExecEvent,
    DockerExecShell, DockerLogEvent,
};
use lc_mcp::McpServerStatus;
use lc_protocol::{
    Connection, Group, KnownHostEntry, SessionId, SftpEntry, SshConnectProfile, SshConnectRequest,
    TransferEvent,
};
use lc_ssh::{MonitorData, SftpEditorSaveResult};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppMode {
    Ssh,
    Database,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupFilter {
    All,
    Pinned,
    Group(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DockPanel {
    None,
    Ai,
    Sftp,
    Monitor,
    Batch,
    Snippets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveInputField {
    None,
    Search,
    JumpSearch,
    NewGroup,
    ModalName,
    ModalHost,
    ModalPort,
    ModalUsername,
    ModalPassword,
    ModalPrivateKey,
    ModalNote,
    SftpMkdir,
    SftpInlineAction,
    SftpEditor,
    SnippetName,
    SnippetCmd,
    BatchCommand,
    TermSearch,
    McpPort,
    AiPrompt,
    AiBaseUrl,
    AiModel,
    AiApiKey,
    DbSql,
    DbModalName,
    DbModalHost,
    DbModalPort,
    DbModalUser,
    DbModalPassword,
    DbModalDatabase,
}

#[derive(Debug, Clone)]
enum ConnTestBadge {
    Testing,
    Ok(u64),
    Fail,
}

const COLOR_TAG_SWATCHES: &[(&str, &str, u32)] = &[
    ("", "默认", 0x008b_949e),
    ("blue", "蓝", 0x0058_a6ff),
    ("green", "绿", 0x003f_b950),
    ("yellow", "黄", 0x00d2_9922),
    ("orange", "橙", 0x00db_6d28),
    ("red", "红", 0x00f8_5149),
    ("purple", "紫", 0x00bc_8cff),
];

fn color_tag_rgb(tag: Option<&str>) -> u32 {
    let key = tag.unwrap_or("");
    COLOR_TAG_SWATCHES
        .iter()
        .find(|(id, _, _)| *id == key)
        .map_or(0x008b_949e, |(_, _, c)| *c)
}

#[derive(Debug, Clone)]
enum SftpInlineOp {
    Rename { path: String, value: String },
    Chmod { path: String, value: String },
}

struct SftpEditorModal {
    session_id: SessionId,
    path: String,
    content: String,
    revision: String,
}

struct DockerLogPane {
    container_name: String,
    stream_id: String,
    lines: Vec<String>,
}

struct DockerExecPane {
    container_name: String,
    terminal_id: String,
    terminal: GpuiTerminal,
}

pub(crate) struct OpenSession {
    pub(crate) session_id: SessionId,
    connection_id: String,
    pub(crate) tab_number: usize,
    pub(crate) title: String,
    host_label: String,
    pub(crate) terminal: GpuiTerminal,
    disconnected: bool,
    sftp_dir: String,
    sftp_entries: Vec<SftpEntry>,
    docker_open: bool,
    docker_selected: bool,
    docker_avail: Option<DockerAvailability>,
    docker_containers: Vec<DockerContainerSummary>,
    docker_logs: Option<DockerLogPane>,
    docker_exec: Option<DockerExecPane>,
}

#[derive(Default)]
struct ConnectionModal {
    open: bool,
    editing_id: Option<String>,
    name: String,
    host: String,
    port: String,
    username: String,
    password: String,
    private_key: String,
    group_id: Option<String>,
    color_tag: String,
    note: String,
}

#[allow(clippy::struct_excessive_bools)]
pub struct LiteConnectGpuiApp {
    pub(crate) backend: Arc<GpuiBackend>,
    focus_handle: FocusHandle,
    pub(crate) app_mode: AppMode,
    pub(crate) home_active: bool,
    pub(crate) show_settings: bool,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) show_shortcuts: bool,
    pub(crate) show_resources_popup: bool,
    pub(crate) jump_open: bool,
    pub(crate) jump_query: String,
    pub(crate) prefs: AppPreferences,
    pub(crate) known_hosts: Vec<KnownHostEntry>,
    group_filter: GroupFilter,
    search_query: String,
    new_group_open: bool,
    new_group_name: String,
    pub(crate) active_field: ActiveInputField,
    pub(crate) connections: Vec<Connection>,
    groups: Vec<Group>,
    pub(crate) sessions: Vec<OpenSession>,
    active_session_idx: Option<usize>,
    split_secondary_idx: Option<usize>,
    split_focus_secondary: bool,
    dock_panel: DockPanel,
    monitors: HashMap<String, MonitorData>,
    // Snippets drawer state
    pub(crate) snippets: Vec<SnippetEntry>,
    pub(crate) snippet_add_open: bool,
    pub(crate) snippet_name_draft: String,
    pub(crate) snippet_cmd_draft: String,
    // Batch command & synchronized input state
    pub(crate) batch_selected_ids: Vec<SessionId>,
    pub(crate) batch_command: String,
    pub(crate) batch_results: Vec<BatchExecOutput>,
    pub(crate) sync_input_open: bool,
    pub(crate) sync_input_enabled: bool,
    pub(crate) sync_target_ids: Vec<SessionId>,
    // Terminal search bar state
    term_search_open: bool,
    term_search_query: String,
    term_search_hits: Vec<usize>,
    term_search_idx: usize,
    // Per-connection test results
    conn_test_badges: HashMap<String, ConnTestBadge>,
    // AI sidebar state
    pub(crate) ai_profile: AiProviderProfile,
    pub(crate) ai_show_config: bool,
    pub(crate) ai_discovered_models: Vec<String>,
    pub(crate) ai_messages: Vec<AiChatBubble>,
    pub(crate) ai_prompt: String,
    pub(crate) ai_active_request_id: Option<String>,
    // Database workbench state
    pub(crate) db_ui: DbWorkbenchState,
    // SFTP inline mkdir, rename/chmod, and remote text editor
    sftp_mkdir_open: bool,
    sftp_mkdir_name: String,
    sftp_inline_op: Option<SftpInlineOp>,
    sftp_editor: Option<SftpEditorModal>,
    pub(crate) mcp_status: McpServerStatus,
    pub(crate) mcp_port_draft: String,
    pub(crate) mcp_client_tab: McpClientTab,
    pending_host_key: Option<PendingHostKey>,
    conn_modal: ConnectionModal,
    pub(crate) status_line: String,
    transfer_line: Option<String>,
    pub(crate) self_mem_bytes: u64,
    last_term_px: (f32, f32),
}

impl Focusable for LiteConnectGpuiApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub fn new(
        backend: Arc<GpuiBackend>,
        ui_rx: async_channel::Receiver<UiEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let prefs = backend.load_preferences();
        set_theme_by_id(&prefs.theme);
        let known_hosts = backend.list_known_hosts();
        let connections = backend.list_connections();
        let groups = backend.list_groups();
        let snippets: Vec<SnippetEntry> = backend
            .load_snippets()
            .into_iter()
            .map(|(id, name, command)| SnippetEntry { id, name, command })
            .collect();
        let ai_profile = backend.load_ai_profile();
        let ai_messages: Vec<AiChatBubble> = backend
            .load_ai_history("global")
            .into_iter()
            .map(|(role, content, reasoning)| AiChatBubble {
                role,
                content,
                reasoning,
                usage: None,
                streaming: false,
            })
            .collect();
        let db_connections = backend.list_db_connections();
        let self_mem_bytes = backend.sample_self_memory_bytes();

        // Event-driven background receiver: zero polling, wakes GPUI immediately on every SSH/SFTP/Docker event.
        cx.spawn(async move |this, cx| {
            while let Ok(first) = ui_rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = ui_rx.try_recv() {
                    batch.push(more);
                    if batch.len() >= 64 {
                        break;
                    }
                }
                let ok = this.update(cx, |app, cx| {
                    for ev in batch {
                        app.handle_ui_event(ev);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Periodic OS WorkingSet sampler (every 2s).
        let mem_backend = Arc::clone(&backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let bytes = mem_backend.sample_self_memory_bytes();
                if this
                    .update(cx, |app, cx| {
                        app.self_mem_bytes = bytes;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Self {
            backend,
            focus_handle,
            app_mode: AppMode::Ssh,
            home_active: true,
            show_settings: false,
            settings_tab: SettingsTab::Appearance,
            show_shortcuts: false,
            show_resources_popup: false,
            jump_open: false,
            jump_query: String::new(),
            prefs,
            known_hosts,
            group_filter: GroupFilter::All,
            search_query: String::new(),
            new_group_open: false,
            new_group_name: String::new(),
            active_field: ActiveInputField::None,
            connections,
            groups,
            sessions: Vec::new(),
            active_session_idx: None,
            split_secondary_idx: None,
            split_focus_secondary: false,
            dock_panel: DockPanel::Sftp,
            monitors: HashMap::new(),
            snippets,
            snippet_add_open: false,
            snippet_name_draft: String::new(),
            snippet_cmd_draft: String::new(),
            batch_selected_ids: Vec::new(),
            batch_command: String::new(),
            batch_results: Vec::new(),
            sync_input_open: false,
            sync_input_enabled: false,
            sync_target_ids: Vec::new(),
            term_search_open: false,
            term_search_query: String::new(),
            term_search_hits: Vec::new(),
            term_search_idx: 0,
            conn_test_badges: HashMap::new(),
            ai_profile,
            ai_show_config: false,
            ai_discovered_models: Vec::new(),
            ai_messages,
            ai_prompt: String::new(),
            ai_active_request_id: None,
            db_ui: DbWorkbenchState::new(db_connections),
            sftp_mkdir_open: false,
            sftp_mkdir_name: String::new(),
            sftp_inline_op: None,
            sftp_editor: None,
            mcp_status: McpServerStatus {
                running: false,
                url: String::new(),
                port: 18_921,
                token: String::new(),
            },
            mcp_port_draft: "18921".to_owned(),
            mcp_client_tab: McpClientTab::ClaudeCode,
            pending_host_key: None,
            conn_modal: ConnectionModal {
                port: "22".to_owned(),
                username: "root".to_owned(),
                ..ConnectionModal::default()
            },
            status_line: "就绪".to_owned(),
            transfer_line: None,
            self_mem_bytes,
            last_term_px: (0.0, 0.0),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_ui_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::SshConnected { title, snapshot } => {
                let host_label =
                    format!("{}@{}:{}", snapshot.username, snapshot.host, snapshot.port);
                let mut term = GpuiTerminal::new(120, 36);
                term.set_font_size(self.prefs.terminal_font_size);
                let sid = snapshot.session_id.clone();
                let cid = snapshot.connection_id.clone();
                let next_tab_num = self
                    .sessions
                    .iter()
                    .filter(|s| s.connection_id == cid)
                    .map(|s| s.tab_number)
                    .max()
                    .unwrap_or(0)
                    + 1;
                self.sessions.push(OpenSession {
                    session_id: snapshot.session_id,
                    connection_id: snapshot.connection_id,
                    tab_number: next_tab_num,
                    title: title.clone(),
                    host_label,
                    terminal: term,
                    disconnected: false,
                    sftp_dir: String::new(),
                    sftp_entries: Vec::new(),
                    docker_open: false,
                    docker_selected: false,
                    docker_avail: None,
                    docker_containers: Vec::new(),
                    docker_logs: None,
                    docker_exec: None,
                });
                self.active_session_idx = Some(self.sessions.len() - 1);
                self.app_mode = AppMode::Ssh;
                self.home_active = false;
                self.active_field = ActiveInputField::None;
                self.status_line = format!("已连接 {title}");
                if self.dock_panel == DockPanel::Sftp {
                    self.backend.load_sftp_dir(sid, String::new());
                } else if self.dock_panel == DockPanel::Monitor {
                    self.backend.start_monitor(cid, sid);
                }
            }
            UiEvent::SshHostKeyRequired { pending } => {
                self.status_line = format!("等待确认主机指纹 {}:{}", pending.host, pending.port);
                self.pending_host_key = Some(pending);
            }
            UiEvent::SshConnectFailed { message } => {
                self.status_line = format!("连接失败: {message}");
            }
            UiEvent::TerminalBytes { session_id, bytes } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    sess.terminal.feed_bytes(&bytes);
                }
            }
            UiEvent::TerminalClosed { session_id, reason } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    sess.disconnected = true;
                    sess.terminal.feed_bytes(
                        format!("\r\n\x1b[33m[SSH disconnected: {reason}]\x1b[0m\r\n").as_bytes(),
                    );
                }
            }
            UiEvent::SftpEntries {
                session_id,
                dir,
                entries,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    sess.sftp_dir = dir;
                    sess.sftp_entries = entries;
                }
            }
            UiEvent::SftpFileLoaded {
                session_id,
                path,
                snapshot,
            } => {
                self.status_line = format!("已打开远程文件 {path}");
                self.sftp_editor = Some(SftpEditorModal {
                    session_id,
                    path,
                    content: snapshot.content,
                    revision: snapshot.revision,
                });
                self.active_field = ActiveInputField::SftpEditor;
            }
            UiEvent::SftpFileSaved { path, result } => match result {
                SftpEditorSaveResult::Saved { revision, .. } => {
                    if let Some(ed) = &mut self.sftp_editor {
                        ed.revision = revision;
                    }
                    self.status_line = format!("已安全保存远程文件 {path}");
                }
                SftpEditorSaveResult::Conflict { .. } => {
                    self.status_line = format!("保存冲突：{path} 已被远端修改，请重新打开");
                }
            },
            UiEvent::SftpError { message } => {
                self.status_line = format!("SFTP 错误: {message}");
            }
            UiEvent::TransferUpdate { event } => match event {
                TransferEvent::Progress {
                    transferred_bytes,
                    total_bytes,
                    bytes_per_sec,
                    ..
                } => {
                    self.transfer_line = Some(format!(
                        "正在传输: {} / {} ({}/s)",
                        fmt_bytes(transferred_bytes),
                        fmt_bytes(total_bytes),
                        fmt_bytes(bytes_per_sec)
                    ));
                }
                TransferEvent::Completed {
                    total_bytes,
                    elapsed_ms,
                    ..
                } => {
                    self.transfer_line = Some(format!(
                        "下载完成: {} ({elapsed_ms} ms)",
                        fmt_bytes(total_bytes)
                    ));
                }
                TransferEvent::Cancelled { .. } => {
                    self.transfer_line = Some("传输已取消".to_owned());
                }
                TransferEvent::Failed { message, .. } => {
                    self.transfer_line = Some(format!("传输失败: {message}"));
                }
            },
            UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    sess.docker_avail = Some(availability);
                    sess.docker_containers = containers;
                }
            }
            UiEvent::DockerLogStarted {
                session_id,
                container_name,
                stream_id,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    if let Some(prev) = sess.docker_logs.take() {
                        self.backend.stop_docker_logs(&prev.stream_id);
                    }
                    if let Some(prev_ex) = sess.docker_exec.take() {
                        self.backend.stop_docker_exec(&prev_ex.terminal_id);
                    }
                    sess.docker_logs = Some(DockerLogPane {
                        container_name,
                        stream_id,
                        lines: Vec::new(),
                    });
                }
            }
            UiEvent::DockerLogEvent { session_id, event } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                    && let Some(pane) = &mut sess.docker_logs
                    && let DockerLogEvent::Data { entries, .. } = event
                {
                    for e in entries {
                        pane.lines.push(e.text);
                    }
                    if pane.lines.len() > 800 {
                        let drop_n = pane.lines.len() - 800;
                        pane.lines.drain(..drop_n);
                    }
                }
            }
            UiEvent::DockerExecStarted {
                session_id,
                container_name,
                terminal_id,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    if let Some(prev) = sess.docker_logs.take() {
                        self.backend.stop_docker_logs(&prev.stream_id);
                    }
                    if let Some(prev_ex) = sess.docker_exec.take() {
                        self.backend.stop_docker_exec(&prev_ex.terminal_id);
                    }
                    sess.docker_exec = Some(DockerExecPane {
                        container_name,
                        terminal_id,
                        terminal: GpuiTerminal::new(110, 30),
                    });
                }
            }
            UiEvent::DockerExecEvent { session_id, event } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                    && let Some(pane) = &mut sess.docker_exec
                {
                    match event {
                        DockerExecEvent::Data { data_b64, .. } => {
                            if let Ok(bytes) = BASE64.decode(data_b64) {
                                pane.terminal.feed_bytes(&bytes);
                            }
                        }
                        DockerExecEvent::State { state, .. } if state == "ended" => {
                            pane.terminal
                                .feed_bytes("\r\n\x1b[33m[容器终端已退出]\x1b[0m\r\n".as_bytes());
                        }
                        DockerExecEvent::State { .. } => {}
                    }
                }
            }
            UiEvent::MonitorSample {
                connection_id,
                data,
            } => {
                self.monitors.insert(connection_id, data);
            }
            UiEvent::AiStream(ev) => match ev {
                AiStreamEvent::Delta { text, .. } => {
                    if let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.content.push_str(&text);
                    }
                }
                AiStreamEvent::Reasoning { text, .. } => {
                    if let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.reasoning.push_str(&text);
                    }
                }
                AiStreamEvent::Usage { usage, .. } => {
                    if let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.usage = Some(usage);
                    }
                }
                AiStreamEvent::Done { .. } => {
                    self.ai_active_request_id = None;
                    if let Some(last) = self.ai_messages.last_mut() {
                        last.streaming = false;
                    }
                    self.persist_ai_history();
                }
                AiStreamEvent::Error { message, .. } => {
                    self.ai_active_request_id = None;
                    if let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.streaming = false;
                        if last.content.is_empty() {
                            last.content = format!("请求失败：{message}");
                        }
                    }
                    self.persist_ai_history();
                    self.status_line = format!("AI 错误: {message}");
                }
            },
            UiEvent::AiModelsDiscovered(models) => {
                self.ai_discovered_models = models;
            }
            UiEvent::DbConnected { session, databases } => {
                let name = session.connection_name.clone();
                let first_db = session
                    .database
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or_else(|| databases.first().cloned());
                let sid = session.session_id.clone();
                self.db_ui.active_session = Some(session);
                self.db_ui.databases = databases;
                self.db_ui.selected_database.clone_from(&first_db);
                self.db_ui.tables.clear();
                self.status_line = format!("已连接数据库 {name}");
                if let Some(db_name) = first_db {
                    self.backend.load_db_tables(sid, db_name);
                }
            }
            UiEvent::DbTablesLoaded { database, tables } => {
                if self.db_ui.selected_database.as_deref() == Some(database.as_str()) {
                    self.db_ui.tables = tables;
                }
            }
            UiEvent::DbBrowseLoaded {
                database,
                table,
                result,
            } => {
                self.db_ui.selected_database = Some(database);
                self.db_ui.selected_table = Some(table.clone());
                self.db_ui.grid_error = None;
                self.db_ui.grid_columns = result.columns;
                self.db_ui.grid_rows = result.rows;
                self.db_ui.browse_page = result.page;
                self.db_ui.browse_has_next = result.has_next;
                self.db_ui.grid_meta = format!(
                    "表 {table} · 共 {} 行 · 第 {} 页 · {} ms",
                    result.total, result.page, result.duration_ms
                );
            }
            UiEvent::DbStructureLoaded {
                database,
                table,
                columns,
                ddl,
            } => {
                if self.db_ui.selected_database.as_deref() == Some(database.as_str())
                    && self.db_ui.selected_table.as_deref() == Some(table.as_str())
                {
                    self.db_ui.table_columns = columns;
                    self.db_ui.table_ddl = ddl;
                }
            }
            UiEvent::DbQueryFinished { reply } => match reply {
                DbQueryReply::Ok { result, .. } => self.db_ui.apply_query_result(result),
                DbQueryReply::Err { error, .. } => {
                    self.db_ui.grid_error = Some(format!("SQL 错误: {}", error.message));
                }
            },
            UiEvent::McpStatusUpdated(status) => {
                self.status_line = if status.running {
                    format!("MCP 服务已启动 · {}", status.url)
                } else {
                    "MCP 服务已停止".to_owned()
                };
                self.mcp_port_draft = status.port.to_string();
                self.mcp_status = status;
            }
            UiEvent::ConnectionTested {
                connection_id,
                ok,
                latency_ms,
            } => {
                self.conn_test_badges.insert(
                    connection_id,
                    if ok {
                        ConnTestBadge::Ok(latency_ms)
                    } else {
                        ConnTestBadge::Fail
                    },
                );
            }
            UiEvent::BatchCommandResult {
                host_title,
                exit_code,
                output,
                ok,
            } => {
                self.batch_results.push(BatchExecOutput {
                    host_title,
                    exit_code,
                    output,
                    ok,
                });
            }
            UiEvent::StatusNotice(msg) => {
                self.status_line = msg;
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        // Global shortcuts matching LiteConnect (`Ctrl+K`, `Ctrl+,`, `Ctrl+/`, `Esc`).
        if ks.modifiers.control && !ks.modifiers.shift && !ks.modifiers.alt {
            if ks.key.eq_ignore_ascii_case("k") {
                self.jump_open = !self.jump_open;
                self.jump_query.clear();
                self.show_shortcuts = false;
                self.show_resources_popup = false;
                self.active_field = if self.jump_open {
                    ActiveInputField::JumpSearch
                } else {
                    ActiveInputField::None
                };
                cx.notify();
                return;
            }
            if ks.key == "," {
                self.show_settings = !self.show_settings;
                self.show_resources_popup = false;
                if self.show_settings {
                    self.known_hosts = self.backend.list_known_hosts();
                }
                cx.notify();
                return;
            }
            if ks.key == "/" {
                self.show_shortcuts = !self.show_shortcuts;
                self.show_resources_popup = false;
                cx.notify();
                return;
            }
            if ks.key.eq_ignore_ascii_case("f")
                && self.app_mode == AppMode::Ssh
                && !self.home_active
                && !self.show_settings
                && self.active_session_idx.is_some()
            {
                self.term_search_open = !self.term_search_open;
                self.active_field = if self.term_search_open {
                    ActiveInputField::TermSearch
                } else {
                    ActiveInputField::None
                };
                cx.notify();
                return;
            }
        }
        if ks.key == "escape" {
            if self.term_search_open {
                self.term_search_open = false;
                self.active_field = ActiveInputField::None;
                cx.notify();
                return;
            }
            if self.jump_open {
                self.jump_open = false;
                self.jump_query.clear();
                self.active_field = ActiveInputField::None;
                cx.notify();
                return;
            }
            if self.show_shortcuts {
                self.show_shortcuts = false;
                cx.notify();
                return;
            }
            if self.show_resources_popup {
                self.show_resources_popup = false;
                cx.notify();
                return;
            }
            if self.show_settings && self.active_field == ActiveInputField::None {
                self.show_settings = false;
                cx.notify();
                return;
            }
        }

        // 1. If a text field (search or new-connection modal) is active, edit its text.
        if self.active_field != ActiveInputField::None && self.handle_field_key(event, cx) {
            cx.notify();
            return;
        }

        // 2. Otherwise, route keystrokes to the active SSH terminal or Docker container exec terminal.
        if self.app_mode == AppMode::Ssh
            && !self.show_settings
            && !self.jump_open
            && !self.show_shortcuts
            && !self.home_active
            && !self.conn_modal.open
            && !self.db_ui.modal.open
            && self.sftp_editor.is_none()
            && self.pending_host_key.is_none()
            && self.active_session_idx.is_some()
        {
            let ks = &event.keystroke;
            let pasted_bytes =
                if ks.modifiers.control && ks.modifiers.shift && ks.key.eq_ignore_ascii_case("v") {
                    cx.read_from_clipboard()
                        .and_then(|item| item.text())
                        .filter(|t| !t.is_empty())
                        .map(|t| Bytes::from(t.as_bytes().to_vec()))
                } else {
                    None
                };

            let maybe_bytes = pasted_bytes.or_else(|| translate_gpui_key(event));
            if let Some(bytes) = maybe_bytes {
                self.send_bytes_to_focused_terminal(bytes);
                cx.notify();
            }
        }
    }

    pub(crate) fn send_bytes_to_focused_terminal(&mut self, bytes: Bytes) {
        let Some(primary_idx) = self.active_session_idx else {
            return;
        };
        if self.sessions[primary_idx].docker_selected {
            if let Some(exec_pane) = &mut self.sessions[primary_idx].docker_exec {
                exec_pane.terminal.reset_scroll();
                let tid = exec_pane.terminal_id.clone();
                self.backend.write_docker_exec(tid, bytes);
            }
            return;
        }
        if self.sync_input_enabled && self.sync_target_ids.len() >= 2 {
            let targets = self.sync_target_ids.clone();
            for sess in &mut self.sessions {
                if !sess.disconnected && targets.contains(&sess.session_id) {
                    sess.terminal.reset_scroll();
                    self.backend
                        .write_ssh(sess.session_id.clone(), bytes.clone());
                }
            }
            return;
        }
        let target_idx = if self.split_focus_secondary
            && let Some(sec_idx) = self.split_secondary_idx
            && sec_idx < self.sessions.len()
        {
            sec_idx
        } else {
            primary_idx
        };
        let sid = self.sessions[target_idx].session_id.clone();
        self.sessions[target_idx].terminal.reset_scroll();
        self.backend.write_ssh(sid, bytes);
    }

    #[allow(clippy::too_many_lines)]
    fn handle_field_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let ks = &event.keystroke;
        if ks.key == "escape" {
            self.active_field = ActiveInputField::None;
            return true;
        }
        if ks.key == "tab" && self.conn_modal.open {
            self.active_field = match self.active_field {
                ActiveInputField::ModalName => ActiveInputField::ModalHost,
                ActiveInputField::ModalHost => ActiveInputField::ModalPort,
                ActiveInputField::ModalPort => ActiveInputField::ModalUsername,
                ActiveInputField::ModalUsername => ActiveInputField::ModalPassword,
                ActiveInputField::ModalPassword => ActiveInputField::ModalPrivateKey,
                _ => ActiveInputField::ModalName,
            };
            return true;
        }
        if ks.key == "tab" && self.db_ui.modal.open {
            self.active_field = match self.active_field {
                ActiveInputField::DbModalName => ActiveInputField::DbModalHost,
                ActiveInputField::DbModalHost => ActiveInputField::DbModalPort,
                ActiveInputField::DbModalPort => ActiveInputField::DbModalUser,
                ActiveInputField::DbModalUser => ActiveInputField::DbModalPassword,
                ActiveInputField::DbModalPassword => ActiveInputField::DbModalDatabase,
                _ => ActiveInputField::DbModalName,
            };
            return true;
        }
        if ks.key == "enter" {
            if self.conn_modal.open {
                self.commit_new_connection();
                return true;
            }
            if self.db_ui.modal.open {
                self.commit_db_connection_modal();
                return true;
            }
            if self.active_field == ActiveInputField::AiPrompt {
                self.submit_ai_prompt();
                return true;
            }
            if self.active_field == ActiveInputField::DbSql && ks.modifiers.control {
                self.execute_current_sql();
                return true;
            }
            if self.active_field == ActiveInputField::SftpMkdir {
                self.submit_sftp_mkdir();
                return true;
            }
            if self.active_field == ActiveInputField::SftpInlineAction {
                self.submit_sftp_inline_op();
                return true;
            }
            if matches!(
                self.active_field,
                ActiveInputField::SnippetName | ActiveInputField::SnippetCmd
            ) {
                self.submit_new_snippet();
                return true;
            }
            if self.active_field == ActiveInputField::NewGroup {
                self.submit_new_group();
                return true;
            }
            if self.active_field == ActiveInputField::BatchCommand {
                self.run_batch_command();
                return true;
            }
            if self.active_field == ActiveInputField::TermSearch {
                self.run_term_search();
                return true;
            }
            if self.active_field == ActiveInputField::SftpEditor
                && let Some(ed) = &mut self.sftp_editor
            {
                ed.content.push('\n');
                return true;
            }
        }

        // Ctrl+V paste into active input field.
        if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
            let keep_newlines = matches!(
                self.active_field,
                ActiveInputField::SftpEditor | ActiveInputField::ModalPrivateKey
            );
            if let Some(item) = cx.read_from_clipboard()
                && let Some(text) = item.text()
                && let Some(buf) = self.active_field_buf_mut()
            {
                if keep_newlines {
                    buf.push_str(&text);
                } else {
                    buf.push_str(text.trim_end_matches(['\r', '\n']));
                }
            }
            return true;
        }

        let Some(buf) = self.active_field_buf_mut() else {
            return false;
        };

        if ks.key == "backspace" {
            buf.pop();
            return true;
        }
        if ks.key == "space" {
            buf.push(' ');
            return true;
        }
        if !ks.modifiers.control
            && !ks.modifiers.platform
            && let Some(ch) = ks.key_char.as_deref()
            && !ch.is_empty()
        {
            buf.push_str(ch);
            return true;
        }
        false
    }

    fn active_field_buf_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            ActiveInputField::Search => Some(&mut self.search_query),
            ActiveInputField::JumpSearch => Some(&mut self.jump_query),
            ActiveInputField::NewGroup => Some(&mut self.new_group_name),
            ActiveInputField::ModalName => Some(&mut self.conn_modal.name),
            ActiveInputField::ModalHost => Some(&mut self.conn_modal.host),
            ActiveInputField::ModalPort => Some(&mut self.conn_modal.port),
            ActiveInputField::ModalUsername => Some(&mut self.conn_modal.username),
            ActiveInputField::ModalPassword => Some(&mut self.conn_modal.password),
            ActiveInputField::ModalPrivateKey => Some(&mut self.conn_modal.private_key),
            ActiveInputField::ModalNote => Some(&mut self.conn_modal.note),
            ActiveInputField::SftpMkdir => Some(&mut self.sftp_mkdir_name),
            ActiveInputField::SftpInlineAction => self.sftp_inline_op.as_mut().map(|op| match op {
                SftpInlineOp::Rename { value, .. } | SftpInlineOp::Chmod { value, .. } => value,
            }),
            ActiveInputField::SftpEditor => self.sftp_editor.as_mut().map(|e| &mut e.content),
            ActiveInputField::SnippetName => Some(&mut self.snippet_name_draft),
            ActiveInputField::SnippetCmd => Some(&mut self.snippet_cmd_draft),
            ActiveInputField::BatchCommand => Some(&mut self.batch_command),
            ActiveInputField::TermSearch => Some(&mut self.term_search_query),
            ActiveInputField::McpPort => Some(&mut self.mcp_port_draft),
            ActiveInputField::AiPrompt => Some(&mut self.ai_prompt),
            ActiveInputField::AiBaseUrl => Some(&mut self.ai_profile.base_url),
            ActiveInputField::AiModel => Some(&mut self.ai_profile.model),
            ActiveInputField::AiApiKey => Some(&mut self.ai_profile.api_key),
            ActiveInputField::DbSql => Some(&mut self.db_ui.sql_input),
            ActiveInputField::DbModalName => Some(&mut self.db_ui.modal.name),
            ActiveInputField::DbModalHost => Some(&mut self.db_ui.modal.host),
            ActiveInputField::DbModalPort => Some(&mut self.db_ui.modal.port),
            ActiveInputField::DbModalUser => Some(&mut self.db_ui.modal.username),
            ActiveInputField::DbModalPassword => Some(&mut self.db_ui.modal.password),
            ActiveInputField::DbModalDatabase => Some(&mut self.db_ui.modal.database),
            ActiveInputField::None => None,
        }
    }

    pub(crate) fn run_batch_command(&mut self) {
        let cmd = self.batch_command.trim().to_owned();
        if cmd.is_empty() {
            "请输入要批量执行的命令".clone_into(&mut self.status_line);
            return;
        }
        let targets: Vec<(SessionId, String)> = self
            .sessions
            .iter()
            .filter(|s| !s.disconnected && self.batch_selected_ids.contains(&s.session_id))
            .map(|s| {
                (
                    s.session_id.clone(),
                    format!("{} #{}", s.title, s.tab_number),
                )
            })
            .collect();
        if targets.is_empty() {
            "请至少勾选一个活跃会话".clone_into(&mut self.status_line);
            return;
        }
        let count = targets.len();
        self.batch_results.clear();
        self.backend.exec_batch_command(targets, &cmd);
        self.status_line = format!("正在向 {count} 个会话并发执行命令…");
    }

    fn run_term_search(&mut self) {
        let Some(idx) = self.active_session_idx else {
            return;
        };
        let q = self.term_search_query.clone();
        let hits = self.sessions[idx].terminal.find_scroll_offsets(&q);
        self.term_search_hits = hits;
        self.term_search_idx = 0;
        if let Some(&first_off) = self.term_search_hits.first() {
            self.sessions[idx].terminal.set_scroll_offset(first_off);
            self.status_line = format!("找到 {} 处匹配", self.term_search_hits.len());
        } else if !q.trim().is_empty() {
            "未找到匹配内容".clone_into(&mut self.status_line);
        }
    }

    fn step_term_search(&mut self, forward: bool) {
        if self.term_search_hits.is_empty() {
            self.run_term_search();
            return;
        }
        let n = self.term_search_hits.len();
        self.term_search_idx = if forward {
            (self.term_search_idx + 1) % n
        } else {
            (self.term_search_idx + n - 1) % n
        };
        if let Some(idx) = self.active_session_idx
            && let Some(&off) = self.term_search_hits.get(self.term_search_idx)
        {
            self.sessions[idx].terminal.set_scroll_offset(off);
        }
    }

    fn duplicate_connection(&mut self, conn: &Connection) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
        let mut copy = conn.clone();
        copy.profile.id = Uuid::new_v4().to_string();
        copy.profile.name = format!("{} (副本)", conn.profile.name);
        copy.created_at = now;
        copy.updated_at = now;
        copy.use_count = Some(0);
        copy.last_connected_at = None;
        if self.backend.save_connection(&copy).is_ok() {
            self.connections = self.backend.list_connections();
            self.status_line = format!("已复制连接 {}", copy.profile.name);
        }
    }

    pub(crate) fn apply_terminal_font_size(&mut self, size: f32) {
        self.prefs.terminal_font_size = size;
        for s in &mut self.sessions {
            s.terminal.set_font_size(size);
        }
        self.backend.save_preferences(&self.prefs);
        self.status_line = format!("终端字体大小已调整为 {size:.1} px");
    }

    pub(crate) fn persist_ai_history(&self) {
        let items: Vec<(AiRole, String, String)> = self
            .ai_messages
            .iter()
            .map(|m| (m.role, m.content.clone(), m.reasoning.clone()))
            .collect();
        self.backend.save_ai_history("global", &items);
    }

    fn submit_new_group(&mut self) {
        let name = self.new_group_name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let order = i64::try_from(self.groups.len()).unwrap_or(0);
        let group = Group {
            id: Uuid::new_v4().to_string(),
            name: name.clone(),
            order,
            is_default: false,
            parent_id: None,
        };
        if self.backend.save_group(&group).is_ok() {
            self.groups = self.backend.list_groups();
            self.status_line = format!("已新建分组 {name}");
        }
        self.new_group_name.clear();
        self.new_group_open = false;
        self.active_field = ActiveInputField::None;
    }

    pub(crate) fn submit_ai_prompt(&mut self) {
        let prompt = self.ai_prompt.trim().to_owned();
        if prompt.is_empty() || self.ai_active_request_id.is_some() {
            return;
        }
        if self.ai_profile.base_url.trim().is_empty() || self.ai_profile.model.trim().is_empty() {
            self.ai_show_config = true;
            "请先配置 AI 接口地址与模型".clone_into(&mut self.status_line);
            return;
        }
        self.ai_prompt.clear();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::User,
            content: prompt,
            reasoning: String::new(),
            usage: None,
            streaming: false,
        });
        let history: Vec<AiMessage> = self
            .ai_messages
            .iter()
            .map(|m| AiMessage {
                role: m.role,
                content: m.content.clone(),
            })
            .collect();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            usage: None,
            streaming: true,
        });
        let req_id = format!("ai-{}", Uuid::new_v4());
        self.ai_active_request_id = Some(req_id.clone());
        self.persist_ai_history();
        self.backend
            .send_ai_stream(req_id, self.ai_profile.clone(), history);
    }

    pub(crate) fn execute_current_sql(&mut self) {
        let Some(sess) = &self.db_ui.active_session else {
            "请先点击左侧数据库连接".clone_into(&mut self.status_line);
            return;
        };
        let sql = self.db_ui.sql_input.trim().to_owned();
        if sql.is_empty() {
            return;
        }
        self.db_ui.grid_error = None;
        "正在执行 SQL...".clone_into(&mut self.db_ui.grid_meta);
        self.backend.run_db_query(
            sess.session_id.clone(),
            sql,
            self.db_ui.selected_database.clone(),
        );
    }

    pub(crate) fn browse_db_page(&mut self, page: u64) {
        let (Some(sess), Some(db), Some(tbl)) = (
            &self.db_ui.active_session,
            &self.db_ui.selected_database,
            &self.db_ui.selected_table,
        ) else {
            return;
        };
        self.backend
            .browse_db_table(sess.session_id.clone(), db.clone(), tbl.clone(), page);
    }

    pub(crate) fn commit_db_connection_modal(&mut self) {
        let host = self.db_ui.modal.host.trim().to_owned();
        let user = self.db_ui.modal.username.trim().to_owned();
        if host.is_empty() || user.is_empty() {
            "请填写数据库主机和用户名".clone_into(&mut self.status_line);
            return;
        }
        let port = self.db_ui.modal.port.trim().parse::<u16>().ok();
        let name = if self.db_ui.modal.name.trim().is_empty() {
            format!("{user}@{host}")
        } else {
            self.db_ui.modal.name.trim().to_owned()
        };
        let now = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);
        let cfg = DbConnectionConfig {
            id: Uuid::new_v4().to_string(),
            name: name.clone(),
            engine: self.db_ui.modal.engine,
            host,
            port,
            username: user,
            password: self.db_ui.modal.password.clone(),
            database: (!self.db_ui.modal.database.trim().is_empty())
                .then(|| self.db_ui.modal.database.trim().to_owned()),
            default_query_database: None,
            ssl: Some(false),
            ssh_connection_id: self.db_ui.modal.ssh_connection_id.clone(),
            updated_at: Some(now),
        };
        match self.backend.save_db_connection(&cfg) {
            Ok(()) => {
                self.db_ui.connections = self.backend.list_db_connections();
                self.db_ui.modal.open = false;
                self.active_field = ActiveInputField::None;
                self.status_line = format!("已加密保存数据库连接 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存数据库连接失败: {err}");
            }
        }
    }

    pub(crate) fn persist_snippets(&self) {
        let items: Vec<(String, String, String)> = self
            .snippets
            .iter()
            .map(|s| (s.id.clone(), s.name.clone(), s.command.clone()))
            .collect();
        self.backend.save_snippets(&items);
    }

    pub(crate) fn submit_new_snippet(&mut self) {
        let cmd = self.snippet_cmd_draft.trim().to_owned();
        if cmd.is_empty() {
            "请输入命令内容".clone_into(&mut self.status_line);
            return;
        }
        let name = if self.snippet_name_draft.trim().is_empty() {
            cmd.clone()
        } else {
            self.snippet_name_draft.trim().to_owned()
        };
        self.snippets.push(SnippetEntry {
            id: Uuid::new_v4().to_string(),
            name,
            command: cmd,
        });
        self.persist_snippets();
        self.snippet_name_draft.clear();
        self.snippet_cmd_draft.clear();
        self.snippet_add_open = false;
        self.active_field = ActiveInputField::None;
        "已保存命令片段".clone_into(&mut self.status_line);
    }

    fn submit_sftp_inline_op(&mut self) {
        let Some(op) = self.sftp_inline_op.take() else {
            return;
        };
        if let Some(idx) = self.active_session_idx {
            let sid = self.sessions[idx].session_id.clone();
            let dir = self.sessions[idx].sftp_dir.clone();
            match op {
                SftpInlineOp::Rename { path, value } => {
                    self.backend.sftp_rename(sid, dir, path, value);
                }
                SftpInlineOp::Chmod { path, value } => {
                    self.backend.sftp_chmod(sid, dir, path, value);
                }
            }
        }
        self.active_field = ActiveInputField::None;
    }

    fn submit_sftp_mkdir(&mut self) {
        let name = self.sftp_mkdir_name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        if let Some(idx) = self.active_session_idx {
            let sid = self.sessions[idx].session_id.clone();
            let dir = self.sessions[idx].sftp_dir.clone();
            self.backend.sftp_mkdir(sid, dir, name);
        }
        self.sftp_mkdir_name.clear();
        self.sftp_mkdir_open = false;
        self.active_field = ActiveInputField::None;
    }

    fn close_session(&mut self, idx: usize) {
        if idx >= self.sessions.len() {
            return;
        }
        let removed = self.sessions.remove(idx);
        if let Some(logs) = removed.docker_logs {
            self.backend.stop_docker_logs(&logs.stream_id);
        }
        if let Some(exec) = removed.docker_exec {
            self.backend.stop_docker_exec(&exec.terminal_id);
        }
        self.backend.stop_monitor(&removed.connection_id);
        self.backend.close_ssh(removed.session_id.clone());
        self.batch_selected_ids
            .retain(|id| id != &removed.session_id);
        self.sync_target_ids.retain(|id| id != &removed.session_id);
        if self.sync_target_ids.len() < 2 {
            self.sync_input_enabled = false;
        }
        if self.split_secondary_idx == Some(idx) {
            self.split_secondary_idx = None;
            self.split_focus_secondary = false;
        } else if let Some(sec) = self.split_secondary_idx
            && sec > idx
        {
            self.split_secondary_idx = Some(sec - 1);
        }
        if self.sessions.is_empty() {
            self.active_session_idx = None;
            self.split_secondary_idx = None;
            self.home_active = true;
        } else {
            self.active_session_idx = Some(idx.min(self.sessions.len() - 1));
            if self.split_secondary_idx == self.active_session_idx {
                self.split_secondary_idx = None;
                self.split_focus_secondary = false;
            }
        }
    }

    fn commit_new_connection(&mut self) {
        let host = self.conn_modal.host.trim().to_owned();
        let username = self.conn_modal.username.trim().to_owned();
        if host.is_empty() || username.is_empty() {
            "请填写主机和用户名".clone_into(&mut self.status_line);
            return;
        }
        let port = self.conn_modal.port.trim().parse::<u16>().unwrap_or(22);
        let name = if self.conn_modal.name.trim().is_empty() {
            format!("{username}@{host}")
        } else {
            self.conn_modal.name.trim().to_owned()
        };
        let now = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);
        let id = self
            .conn_modal
            .editing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let pk = self.conn_modal.private_key.trim();
        let conn = Connection {
            profile: SshConnectProfile {
                id,
                name: name.clone(),
                host,
                port,
                username,
                password: self.conn_modal.password.clone(),
                keepalive_interval: Some(self.prefs.keepalive_secs),
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                private_key: (!pk.is_empty()).then(|| pk.to_owned()),
                jump_host: None,
                jump_port: None,
                jump_username: None,
                jump_password: None,
                jump_private_key: None,
                use_agent: None,
                local_forwards: None,
                remote_forwards: None,
                dynamic_forwards: None,
            },
            encrypted: Some(false),
            private_key_encrypted: None,
            jump_password_encrypted: None,
            jump_private_key_encrypted: None,
            group: self.conn_modal.group_id.clone(),
            order: Some(0),
            note: (!self.conn_modal.note.trim().is_empty())
                .then(|| self.conn_modal.note.trim().to_owned()),
            color_tag: (!self.conn_modal.color_tag.is_empty())
                .then(|| self.conn_modal.color_tag.clone()),
            pinned: Some(false),
            use_count: Some(0),
            last_connected_at: None,
            has_private_key: Some(!pk.is_empty()),
            has_jump_password: Some(false),
            has_jump_private_key: Some(false),
            created_at: now,
            updated_at: now,
            extra: BTreeMap::new(),
        };
        match self.backend.save_connection(&conn) {
            Ok(()) => {
                self.connections = self.backend.list_connections();
                self.conn_modal.open = false;
                self.active_field = ActiveInputField::None;
                self.status_line = format!("已保存连接 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存失败: {err}");
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let home_active = self.app_mode == AppMode::Ssh && self.home_active && !self.show_settings;

        let mut tabs_row = div().flex().items_end().h_full().gap(px(3.0));
        if self.show_settings {
            tabs_row = tabs_row.child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .px(px(6.0))
                    .text_size(px(12.5))
                    .text_color(text_secondary())
                    .child("设置"),
            );
        } else if self.app_mode == AppMode::Ssh {
            for (idx, sess) in self.sessions.iter().enumerate() {
                let is_active = !self.home_active && self.active_session_idx == Some(idx);
                let dot_color = if sess.disconnected {
                    danger()
                } else {
                    success()
                };
                let title = sess.title.clone();

                let mut tab = div()
                    .id(("host-tab", idx))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .px(px(11.0))
                    .rounded_t(px(7.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_session_idx = Some(idx);
                        this.home_active = false;
                        this.active_field = ActiveInputField::None;
                        cx.notify();
                    }));

                if is_active {
                    tab = tab
                        .bg(bg_primary())
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(border_color())
                        .text_color(text_primary());
                } else {
                    tab = tab
                        .text_color(text_secondary())
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()));
                }

                tab = tab
                    .child(div().size(px(6.5)).rounded_full().bg(dot_color))
                    .child(title)
                    .child(
                        div()
                            .id(("close-tab", idx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(18.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(bg_tertiary()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_session(idx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(11.0))
                                    .text_color(text_secondary()),
                            ),
                    );
                tabs_row = tabs_row.child(tab);
            }

            tabs_row = tabs_row.child(
                div()
                    .id("new-conn-titlebar-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb(px(3.0))
                    .size(px(26.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn_modal = ConnectionModal {
                            open: true,
                            port: "22".to_owned(),
                            username: "root".to_owned(),
                            ..ConnectionModal::default()
                        };
                        this.active_field = ActiveInputField::ModalName;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(px(14.0))
                            .text_color(icon_muted()),
                    ),
            );
        } else {
            let label = match self.app_mode {
                AppMode::Database => "数据库",
                AppMode::Mcp => "MCP 服务",
                AppMode::Ssh => "",
            };
            tabs_row = tabs_row.child(
                div()
                    .mb(px(8.0))
                    .text_size(px(12.5))
                    .text_color(text_secondary())
                    .child(label),
            );
        }

        div()
            .flex()
            .items_center()
            .h(px(36.0))
            .w_full()
            .bg(bg_secondary())
            // Home zone aligned with the 48px left module rail.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(48.0))
                    .h_full()
                    .child(
                        div()
                            .id("titlebar-home-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(home_active, |d| {
                                d.bg(bg_active_pill())
                                    .border_1()
                                    .border_color(border_color())
                            })
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_settings = false;
                                this.show_resources_popup = false;
                                this.app_mode = AppMode::Ssh;
                                this.home_active = true;
                                cx.notify();
                            }))
                            .child(svg().path("icons/home.svg").size(px(15.0)).text_color(
                                if home_active {
                                    text_primary()
                                } else {
                                    icon_muted()
                                },
                            )),
                    ),
            )
            .child(tabs_row)
            // Draggable empty titlebar spacer (native Windows Aero Snap / double-click maximize).
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            // Original AppTitlebar.vue right icon group: Shortcuts (?), Resources (activity), Settings (gear).
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .mr(px(8.0))
                    .child(
                        div()
                            .id("titlebar-shortcuts-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(self.show_shortcuts, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_resources_popup = false;
                                this.show_shortcuts = !this.show_shortcuts;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/help-circle.svg")
                                    .size(px(14.0))
                                    .text_color(if self.show_shortcuts {
                                        text_primary()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("titlebar-resources-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(self.show_resources_popup, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_shortcuts = false;
                                this.show_resources_popup = !this.show_resources_popup;
                                if this.show_resources_popup {
                                    this.self_mem_bytes = this.backend.sample_self_memory_bytes();
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/activity.svg")
                                    .size(px(14.0))
                                    .text_color(if self.show_resources_popup {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("titlebar-settings-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(self.show_settings, |d| {
                                d.bg(bg_active_pill())
                                    .border_1()
                                    .border_color(border_color())
                            })
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_resources_popup = false;
                                this.show_shortcuts = false;
                                this.show_settings = !this.show_settings;
                                if this.show_settings {
                                    this.known_hosts = this.backend.list_known_hosts();
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/settings.svg")
                                    .size(px(14.0))
                                    .text_color(if self.show_settings {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    ),
            )
            // Native frameless Windows control buttons (Min / Max / Close).
            .child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .child(
                        div()
                            .id("win-min")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Min)
                            .hover(|s| s.bg(bg_hover()))
                            .child(
                                svg()
                                    .path("icons/win-min.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .id("win-max")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Max)
                            .hover(|s| s.bg(bg_hover()))
                            .child(
                                svg()
                                    .path("icons/win-max.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(44.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Close)
                            .hover(|s| s.bg(rgb(0x00c4_2b1c)))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
    }

    fn render_module_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rail = div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(48.0))
            .h_full()
            .pt(px(4.0))
            .gap(px(5.0))
            .bg(bg_secondary());

        for (idx, (mode, label, icon_path)) in [
            (AppMode::Ssh, "SSH", "icons/terminal.svg"),
            (AppMode::Database, "DB", "icons/database.svg"),
            (AppMode::Mcp, "MCP", "icons/plug.svg"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.app_mode == mode && !self.show_settings;
            let mut btn = div()
                .id(("mod-rail", idx))
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .w(px(38.0))
                .h(px(44.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_settings = false;
                    this.show_resources_popup = false;
                    if mode == AppMode::Ssh && this.app_mode == AppMode::Ssh {
                        this.home_active = true;
                    }
                    this.app_mode = mode;
                    this.active_field = ActiveInputField::None;
                    cx.notify();
                }));

            if active {
                btn = btn
                    .bg(bg_active_pill())
                    .border_1()
                    .border_color(rgb(0x005c_544c))
                    .child(
                        // Signature 3px left accent indicator bar.
                        div()
                            .absolute()
                            .left(px(-5.0))
                            .top(px(8.0))
                            .bottom(px(8.0))
                            .w(px(3.0))
                            .rounded(px(2.0))
                            .bg(accent()),
                    );
            } else {
                btn = btn.hover(|s| s.bg(bg_hover()));
            }

            let fg = if active { text_primary() } else { icon_muted() };
            btn = btn
                .child(svg().path(icon_path).size(px(16.0)).text_color(fg))
                .child(div().text_size(px(10.0)).text_color(fg).child(label));
            rail = rail.child(btn);
        }
        rail
    }

    #[allow(clippy::too_many_lines)]
    fn render_connections_home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.connections.len();
        let pinned = self
            .connections
            .iter()
            .filter(|c| c.pinned.unwrap_or(false))
            .count();

        // Left 210px Group Panel (`ConnectionsView.vue`).
        let mut group_col = div()
            .flex()
            .flex_col()
            .w(px(210.0))
            .h_full()
            .p(px(12.0))
            .gap(px(4.0))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .pb(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_secondary())
                            .child("连接分组"),
                    )
                    .child(
                        div()
                            .id("new-group-toggle")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_group_open = !this.new_group_open;
                                this.active_field = if this.new_group_open {
                                    ActiveInputField::NewGroup
                                } else {
                                    ActiveInputField::None
                                };
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/plus.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            .when(self.new_group_open, |d| {
                let focused = self.active_field == ActiveInputField::NewGroup;
                let txt = if self.new_group_name.is_empty() {
                    if focused {
                        "|".to_owned()
                    } else {
                        "分组名称，回车确认…".to_owned()
                    }
                } else if focused {
                    format!("{}|", self.new_group_name)
                } else {
                    self.new_group_name.clone()
                };
                d.child(
                    div()
                        .id("new-group-input")
                        .mb(px(4.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(if focused { accent() } else { border_subtle() })
                        .cursor_text()
                        .text_size(px(11.5))
                        .text_color(if self.new_group_name.is_empty() && !focused {
                            text_secondary()
                        } else {
                            text_primary()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_field = ActiveInputField::NewGroup;
                            cx.notify();
                        }))
                        .child(txt),
                )
            })
            .child(self.render_group_row("全部连接", total, GroupFilter::All, cx))
            .child(self.render_group_row("已置顶", pinned, GroupFilter::Pinned, cx));

        if !self.groups.is_empty() {
            group_col = group_col.child(div().my(px(6.0)).h(px(1.0)).w_full().bg(border_subtle()));
            for (idx, g) in self.groups.iter().enumerate() {
                let count = self
                    .connections
                    .iter()
                    .filter(|c| c.group.as_deref() == Some(g.id.as_str()))
                    .count();
                let gid_del = g.id.clone();
                let is_default_grp = g.is_default;
                group_col = group_col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .child(self.render_group_row(
                                    &g.name,
                                    count,
                                    GroupFilter::Group(idx),
                                    cx,
                                )),
                        )
                        .when(!is_default_grp, |d| {
                            d.child(
                                div()
                                    .id(("grp-del", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0x0046_2929)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.backend.delete_group(&gid_del).is_ok() {
                                            this.groups = this.backend.list_groups();
                                            this.group_filter = GroupFilter::All;
                                            "已删除分组".clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(px(10.0))
                                            .text_color(text_secondary()),
                                    ),
                            )
                        }),
                );
            }
        }

        // Right connection list area.
        let q = self.search_query.trim().to_ascii_lowercase();
        let filtered: Vec<Connection> = self
            .connections
            .iter()
            .filter(|c| match self.group_filter {
                GroupFilter::All => true,
                GroupFilter::Pinned => c.pinned.unwrap_or(false),
                GroupFilter::Group(i) => self
                    .groups
                    .get(i)
                    .is_some_and(|g| c.group.as_deref() == Some(g.id.as_str())),
            })
            .filter(|c| {
                q.is_empty()
                    || c.profile.name.to_ascii_lowercase().contains(&q)
                    || c.profile.host.to_ascii_lowercase().contains(&q)
                    || c.profile.username.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect();

        let search_focused = self.active_field == ActiveInputField::Search;
        let search_display = if self.search_query.is_empty() {
            if search_focused {
                "|".to_owned()
            } else {
                "搜索名称、主机、用户名...".to_owned()
            }
        } else if search_focused {
            format!("{}|", self.search_query)
        } else {
            self.search_query.clone()
        };

        let active_group_heading = match self.group_filter {
            GroupFilter::All => "全部连接".to_owned(),
            GroupFilter::Pinned => "已置顶".to_owned(),
            GroupFilter::Group(i) => self
                .groups
                .get(i)
                .map_or_else(|| "分组".to_owned(), |g| g.name.clone()),
        };
        let filtered_ids_for_batch: Vec<String> =
            filtered.iter().map(|c| c.profile.id.clone()).collect();
        let shown_count = filtered.len();
        let summary_txt = if shown_count == total {
            format!("共 {total} 个连接")
        } else {
            format!("显示 {shown_count} / {total} 个")
        };

        let toolbar = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pb(px(12.0))
            .mb(px(10.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .text_color(text_primary())
                                    .child(active_group_heading),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child(summary_txt),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .id("batch-test-conns-btn")
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .h(px(30.0))
                                    .px(px(10.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        for cid in &filtered_ids_for_batch {
                                            this.conn_test_badges
                                                .insert(cid.clone(), ConnTestBadge::Testing);
                                            this.backend.test_saved_connection(cid.clone());
                                        }
                                        this.status_line = format!(
                                            "正在批量测试 {} 台主机的连通性…",
                                            filtered_ids_for_batch.len()
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/connection-test.svg")
                                            .size(px(13.0))
                                            .text_color(icon_muted()),
                                    )
                                    .child("批量测试"),
                            )
                            .child(
                                div()
                                    .id("refresh-conns-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(30.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.connections = this.backend.list_connections();
                                        this.groups = this.backend.list_groups();
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/refresh.svg")
                                            .size(px(14.0))
                                            .text_color(icon_muted()),
                                    ),
                            )
                            .child(
                                div()
                                    .id("add-conn-primary-btn")
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .h(px(30.0))
                                    .px(px(12.0))
                                    .rounded(px(7.0))
                                    .bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.conn_modal = ConnectionModal {
                                            open: true,
                                            port: "22".to_owned(),
                                            username: "root".to_owned(),
                                            ..ConnectionModal::default()
                                        };
                                        this.active_field = ActiveInputField::ModalName;
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/plus.svg")
                                            .size(px(13.0))
                                            .text_color(accent_text()),
                                    )
                                    .child("新建连接"),
                            ),
                    ),
            )
            .child(
                div()
                    .id("conn-search-box")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .max_w(px(360.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(if search_focused {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .cursor_text()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::Search;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/search.svg")
                            .size(px(14.0))
                            .text_color(text_secondary()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(if self.search_query.is_empty() && !search_focused {
                                text_secondary()
                            } else {
                                text_primary()
                            })
                            .child(search_display),
                    ),
            );

        let mut list_col = div()
            .id("conn-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(7.0))
            .overflow_y_scroll();

        if filtered.is_empty() {
            list_col = list_col.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .pt(px(90.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(17.0))
                            .text_color(text_primary())
                            .child("当前分组暂无 SSH 连接"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_secondary())
                            .child("点击右上角「新建连接」添加服务器配置，密码与私钥将在本地加密保存。"),
                    ),
            );
        } else {
            for (idx, conn) in filtered.into_iter().enumerate() {
                let is_live = self
                    .sessions
                    .iter()
                    .any(|s| s.connection_id == conn.profile.id && !s.disconnected);
                let conn_id_connect = conn.profile.id.clone();
                let conn_id_test = conn.profile.id.clone();
                let conn_id_del = conn.profile.id.clone();
                let conn_for_copy = conn.clone();
                let conn_for_edit = conn.clone();
                let conn_for_pin = conn.clone();
                let pinned_flag = conn.pinned.unwrap_or(false);
                let tag_dot = if is_live {
                    success()
                } else {
                    rgb(color_tag_rgb(conn.color_tag.as_deref()))
                };
                let group_badge = conn.group.as_deref().and_then(|gid| {
                    self.groups
                        .iter()
                        .find(|g| g.id == gid)
                        .map(|g| g.name.clone())
                });
                let note_line = conn.note.clone().filter(|n| !n.trim().is_empty());
                let test_badge = self.conn_test_badges.get(&conn.profile.id).cloned();

                let row = div()
                    .id(("conn-card", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().size(px(8.0)).rounded_full().bg(tag_dot))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(13.5))
                                                    .text_color(text_primary())
                                                    .child(conn.profile.name.clone()),
                                            )
                                            .when_some(group_badge, |d, gname| {
                                                d.child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(bg_tertiary())
                                                        .text_size(px(10.0))
                                                        .text_color(text_secondary())
                                                        .child(gname),
                                                )
                                            })
                                            .when(pinned_flag, |d| {
                                                d.child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(bg_tertiary())
                                                        .text_size(px(10.0))
                                                        .text_color(accent())
                                                        .child("置顶"),
                                                )
                                            })
                                            .when(is_live, |d| {
                                                d.child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(success())
                                                        .child("已连接"),
                                                )
                                            })
                                            .when_some(test_badge, |d, badge| match badge {
                                                ConnTestBadge::Testing => d.child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(warning())
                                                        .child("测试中…"),
                                                ),
                                                ConnTestBadge::Ok(ms) => d.child(
                                                    div()
                                                        .font_family("Cascadia Mono")
                                                        .text_size(px(10.5))
                                                        .text_color(success())
                                                        .child(format!("{ms} ms")),
                                                ),
                                                ConnTestBadge::Fail => d.child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(danger())
                                                        .child("连接失败"),
                                                ),
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .font_family("Cascadia Mono")
                                                    .text_size(px(11.5))
                                                    .text_color(text_secondary())
                                                    .child(format!(
                                                        "{}@{}:{}",
                                                        conn.profile.username,
                                                        conn.profile.host,
                                                        conn.profile.port
                                                    )),
                                            )
                                            .when_some(note_line, |d, note| {
                                                d.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(text_secondary())
                                                        .child(format!("· {note}")),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .id(("btn-connect", idx))
                                    .px(px(11.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                                        this.backend.connect_saved(
                                            conn_id_connect.clone(),
                                            120,
                                            36,
                                        );
                                        cx.notify();
                                    }))
                                    .child("连接"),
                            )
                            .child(
                                div()
                                    .id(("btn-test", idx))
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conn_test_badges
                                            .insert(conn_id_test.clone(), ConnTestBadge::Testing);
                                        "正在测试 SSH 连通性…".clone_into(&mut this.status_line);
                                        this.backend.test_saved_connection(conn_id_test.clone());
                                        cx.notify();
                                    }))
                                    .child("测试"),
                            )
                            .child(
                                div()
                                    .id(("btn-dup", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.duplicate_connection(&conn_for_copy);
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/copy.svg")
                                            .size(px(13.0))
                                            .text_color(icon_muted()),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("btn-edit", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(26.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conn_modal = ConnectionModal {
                                            open: true,
                                            editing_id: Some(conn_for_edit.profile.id.clone()),
                                            name: conn_for_edit.profile.name.clone(),
                                            host: conn_for_edit.profile.host.clone(),
                                            port: conn_for_edit.profile.port.to_string(),
                                            username: conn_for_edit.profile.username.clone(),
                                            password: String::new(),
                                            private_key: String::new(),
                                            group_id: conn_for_edit.group.clone(),
                                            color_tag: conn_for_edit
                                                .color_tag
                                                .clone()
                                                .unwrap_or_default(),
                                            note: conn_for_edit.note.clone().unwrap_or_default(),
                                        };
                                        this.active_field = ActiveInputField::ModalName;
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/edit.svg")
                                            .size(px(13.0))
                                            .text_color(icon_muted()),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("btn-pin", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(26.0))
                                    .rounded(px(6.0))
                                    .bg(if pinned_flag {
                                        bg_active_pill()
                                    } else {
                                        bg_tertiary()
                                    })
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.backend.toggle_pin(&conn_for_pin).is_ok() {
                                            this.connections = this.backend.list_connections();
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path(if pinned_flag {
                                                "icons/pin-fill.svg"
                                            } else {
                                                "icons/pin.svg"
                                            })
                                            .size(px(13.0))
                                            .text_color(if pinned_flag {
                                                accent()
                                            } else {
                                                icon_muted()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("btn-del", idx))
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(rgb(0x0033_2222))
                                    .border_1()
                                    .border_color(rgb(0x005c_3535))
                                    .hover(|s| s.bg(rgb(0x0046_2929)))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(danger())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.backend.delete_connection(&conn_id_del).is_ok() {
                                            this.connections = this.backend.list_connections();
                                            "已删除连接".clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }))
                                    .child("删除"),
                            ),
                    );
                list_col = list_col.child(row);
            }
        }

        div().flex().size_full().child(group_col).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .h_full()
                .px(px(20.0))
                .py(px(16.0))
                .child(toolbar)
                .child(list_col),
        )
    }

    fn render_group_row(
        &self,
        label: &str,
        count: usize,
        filter: GroupFilter,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.group_filter == filter;
        let label_owned = label.to_owned();
        div()
            .id(SharedString::from(format!("grp-{label}")))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(bg_active_pill()).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(6.0))
                        .bottom(px(6.0))
                        .w(px(3.0))
                        .rounded(px(2.0))
                        .bg(accent()),
                )
            })
            .hover(|s| s.bg(bg_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.group_filter = filter;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .child(label_owned),
            )
            .child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(count.to_string()),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_ssh_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(idx) = self.active_session_idx else {
            return div().size_full();
        };
        let sess = &self.sessions[idx];
        let session_id = sess.session_id.clone();
        let connection_id = sess.connection_id.clone();
        let docker_active = sess.docker_selected;
        let ai_on = self.dock_panel == DockPanel::Ai && !docker_active;
        let sftp_on = self.dock_panel == DockPanel::Sftp && !docker_active;
        let mon_on = self.dock_panel == DockPanel::Monitor && !docker_active;
        let batch_on = self.dock_panel == DockPanel::Batch && !docker_active;
        let sync_on = (self.sync_input_open || self.sync_input_enabled) && !docker_active;
        let snip_on = self.dock_panel == DockPanel::Snippets && !docker_active;

        // 1. 40px LeftToolbar (`LeftToolbar.vue`).
        let sid_sftp = session_id.clone();
        let sftp_dir_cur = sess.sftp_dir.clone();
        let sid_mon = session_id.clone();
        let cid_mon = connection_id.clone();
        let sid_docker = session_id.clone();

        let left_toolbar = div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(40.0))
            .h_full()
            .pt(px(8.0))
            .gap(px(5.0))
            .bg(bg_secondary())
            .border_r_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("tool-ai")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(ai_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        this.dock_panel = if ai_on {
                            DockPanel::None
                        } else {
                            DockPanel::Ai
                        };
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/ai.svg")
                            .size(px(16.0))
                            .text_color(if ai_on { accent() } else { icon_muted() }),
                    ),
            )
            .child(
                div()
                    .id("tool-sftp")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(sftp_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        this.dock_panel = if sftp_on {
                            DockPanel::None
                        } else {
                            DockPanel::Sftp
                        };
                        if this.dock_panel == DockPanel::Sftp {
                            this.backend
                                .load_sftp_dir(sid_sftp.clone(), sftp_dir_cur.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .size(px(16.0))
                            .text_color(if sftp_on {
                                text_primary()
                            } else {
                                icon_muted()
                            }),
                    ),
            )
            .child(
                div()
                    .id("tool-monitor")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(mon_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        if mon_on {
                            this.backend.stop_monitor(&cid_mon);
                            this.dock_panel = DockPanel::None;
                        } else {
                            this.dock_panel = DockPanel::Monitor;
                            this.backend.start_monitor(cid_mon.clone(), sid_mon.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/monitor.svg")
                            .size(px(16.0))
                            .text_color(if mon_on { text_primary() } else { icon_muted() }),
                    ),
            )
            .child(
                div()
                    .id("tool-batch")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(batch_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        if batch_on {
                            this.dock_panel = DockPanel::None;
                        } else {
                            if this.batch_selected_ids.is_empty() {
                                this.batch_selected_ids =
                                    this.sessions.iter().map(|s| s.session_id.clone()).collect();
                            }
                            this.dock_panel = DockPanel::Batch;
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/batch-command.svg")
                            .size(px(16.0))
                            .text_color(if batch_on {
                                text_primary()
                            } else {
                                icon_muted()
                            }),
                    ),
            )
            .child(
                div()
                    .id("tool-sync")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(sync_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(if self.sync_input_enabled {
                                accent()
                            } else {
                                border_color()
                            })
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        this.sync_input_open = !this.sync_input_open;
                        if this.sync_input_open && this.sync_target_ids.is_empty() {
                            this.sync_target_ids =
                                this.sessions.iter().map(|s| s.session_id.clone()).collect();
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/terminal-sync.svg")
                            .size(px(16.0))
                            .text_color(if self.sync_input_enabled {
                                accent()
                            } else if sync_on {
                                text_primary()
                            } else {
                                icon_muted()
                            }),
                    ),
            )
            .child(
                div()
                    .id("tool-snippets")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(snip_on, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        this.dock_panel = if snip_on {
                            DockPanel::None
                        } else {
                            DockPanel::Snippets
                        };
                        cx.notify();
                    }))
                    .child(svg().path("icons/snippets.svg").size(px(16.0)).text_color(
                        if snip_on {
                            text_primary()
                        } else {
                            icon_muted()
                        },
                    )),
            )
            .child(
                div()
                    .id("tool-docker")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(docker_active, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_open = true;
                        this.sessions[idx].docker_selected = !docker_active;
                        if this.sessions[idx].docker_selected {
                            this.backend.load_docker(sid_docker.clone());
                        }
                        cx.notify();
                    }))
                    .child(svg().path("icons/docker.svg").size(px(16.0)).text_color(
                        if docker_active {
                            accent()
                        } else {
                            icon_muted()
                        },
                    )),
            );

        // 2. Side-by-side AI / SFTP / Monitor drawer.
        let drawer = if !docker_active && self.dock_panel != DockPanel::None {
            let drawer_w = if self.dock_panel == DockPanel::Ai {
                340.0
            } else {
                290.0
            };
            let content = match self.dock_panel {
                DockPanel::Ai => self.render_ai_drawer(cx).into_any_element(),
                DockPanel::Sftp => self.render_sftp_drawer(idx, cx).into_any_element(),
                DockPanel::Monitor => self
                    .render_monitor_drawer(&connection_id)
                    .into_any_element(),
                DockPanel::Batch => self.render_batch_drawer(cx).into_any_element(),
                DockPanel::Snippets => self.render_snippets_drawer(cx).into_any_element(),
                DockPanel::None => div().into_any_element(),
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .w(px(drawer_w))
                    .h_full()
                    .bg(bg_panel())
                    .border_r_1()
                    .border_color(border_subtle())
                    .p(px(10.0))
                    .child(content),
            )
        } else {
            None
        };

        // 3. SubTabBar + Terminal/Docker main area.
        let sid_sub_docker = session_id.clone();
        let cid_dup = connection_id.clone();
        let cid_reconnect = connection_id.clone();
        let sibling_tabs: Vec<(usize, usize, bool)> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.connection_id == connection_id)
            .map(|(i, s)| (i, s.tab_number, s.disconnected))
            .collect();

        let mut left_subtabs = div().flex().items_center().gap(px(5.0));
        for (s_idx, tab_no, is_disc) in sibling_tabs {
            let is_cur = s_idx == idx && !docker_active;
            left_subtabs = left_subtabs.child(
                div()
                    .id(("subtab-term", s_idx))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .when(is_cur, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                            .text_color(text_primary())
                    })
                    .when(!is_cur, |d| {
                        d.text_color(text_secondary())
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_session_idx = Some(s_idx);
                        this.sessions[s_idx].docker_selected = false;
                        cx.notify();
                    }))
                    .child(format!("终端 {tab_no}"))
                    .when(is_disc, |d| {
                        d.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(danger())
                                .child("已断开"),
                        )
                    }),
            );
        }

        let sub_tab_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(32.0))
            .w_full()
            .px(px(10.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                left_subtabs
                    .when(sess.docker_open, |d| {
                        d.child(
                            div()
                                .id("subtab-docker")
                                .px(px(9.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .when(docker_active, |d| {
                                    d.bg(bg_active_pill())
                                        .border_1()
                                        .border_color(border_color())
                                        .text_color(text_primary())
                                })
                                .when(!docker_active, |d| {
                                    d.text_color(text_secondary())
                                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sessions[idx].docker_selected = true;
                                    this.backend.load_docker(sid_sub_docker.clone());
                                    cx.notify();
                                }))
                                .child("Docker"),
                        )
                    })
                    .child(
                        div()
                            .id("subtab-add-term")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !cid_dup.starts_with("adhoc:") {
                                    this.backend.connect_saved(cid_dup.clone(), 120, 36);
                                    cx.notify();
                                }
                            }))
                            .child(
                                svg()
                                    .path("icons/plus.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .when(
                        sess.disconnected && !cid_reconnect.starts_with("adhoc:"),
                        |d| {
                            d.child(
                                div()
                                    .id("subtab-reconnect")
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(accent())
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_session(idx);
                                        this.backend.connect_saved(cid_reconnect.clone(), 120, 36);
                                        cx.notify();
                                    }))
                                    .child("重新连接"),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("term-zoom-out")
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sessions[idx].terminal.zoom(-1.0);
                                this.last_term_px = (0.0, 0.0);
                                cx.notify();
                            }))
                            .child("A-"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(text_secondary())
                            .child(format!("{:.0}px", sess.terminal.font_size())),
                    )
                    .child(
                        div()
                            .id("term-zoom-in")
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sessions[idx].terminal.zoom(1.0);
                                this.last_term_px = (0.0, 0.0);
                                cx.notify();
                            }))
                            .child("A+"),
                    )
                    .child({
                        let is_split = self.split_secondary_idx.is_some();
                        let cid_split = connection_id.clone();
                        div()
                            .id("term-split-toggle")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(is_split, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(if is_split { accent() } else { text_secondary() })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.split_secondary_idx.is_some() {
                                    this.split_secondary_idx = None;
                                    this.split_focus_secondary = false;
                                } else if let Some(other) =
                                    (0..this.sessions.len()).find(|&i| i != idx)
                                {
                                    this.split_secondary_idx = Some(other);
                                    this.split_focus_secondary = false;
                                } else if !cid_split.starts_with("adhoc:") {
                                    "正在为分屏开启第二个终端…".clone_into(&mut this.status_line);
                                    this.backend.connect_saved(cid_split.clone(), 80, 36);
                                }
                                this.last_term_px = (0.0, 0.0);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path(if is_split {
                                        "icons/split-exit-v.svg"
                                    } else {
                                        "icons/split-v.svg"
                                    })
                                    .size(px(13.0))
                                    .text_color(if is_split { accent() } else { icon_muted() }),
                            )
                            .child(if is_split { "退出分屏" } else { "分屏" })
                    })
                    .child(
                        div()
                            .id("term-search-toggle")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(self.term_search_open, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.term_search_open = !this.term_search_open;
                                this.active_field = if this.term_search_open {
                                    ActiveInputField::TermSearch
                                } else {
                                    ActiveInputField::None
                                };
                                cx.notify();
                            }))
                            .child(svg().path("icons/search.svg").size(px(12.0)).text_color(
                                if self.term_search_open {
                                    accent()
                                } else {
                                    icon_muted()
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("term-clear-btn")
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = if this.split_focus_secondary
                                    && let Some(sec) = this.split_secondary_idx
                                    && sec < this.sessions.len()
                                {
                                    sec
                                } else {
                                    idx
                                };
                                this.sessions[target].terminal.clear_screen();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/clear.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            )
                            .child("清屏"),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child(sess.host_label.clone()),
                    ),
            );

        let main_pane = if docker_active {
            self.render_docker_view(idx, cx).into_any_element()
        } else if let Some(sec_idx) = self
            .split_secondary_idx
            .filter(|&s| s < self.sessions.len() && s != idx)
        {
            let left_pane = self.render_terminal_pane(idx, !self.split_focus_secondary, false, cx);
            let right_pane =
                self.render_terminal_pane(sec_idx, self.split_focus_secondary, true, cx);
            div()
                .flex()
                .flex_1()
                .size_full()
                .overflow_hidden()
                .child(left_pane)
                .child(div().w(px(2.0)).h_full().bg(border_color()))
                .child(right_pane)
                .into_any_element()
        } else {
            self.render_terminal_pane(idx, true, false, cx)
                .into_any_element()
        };

        let show_sync_bar = !docker_active && (self.sync_input_open || self.sync_input_enabled);
        let sync_bar = if show_sync_bar {
            Some(self.render_sync_input_bar(cx).into_any_element())
        } else {
            None
        };
        let search_bar = if !docker_active && self.term_search_open {
            Some(self.render_term_search_bar(cx).into_any_element())
        } else {
            None
        };

        div()
            .flex()
            .size_full()
            .child(left_toolbar)
            .children(drawer)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .child(sub_tab_bar)
                    .children(sync_bar)
                    .children(search_bar)
                    .child(main_pane),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_term_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.active_field == ActiveInputField::TermSearch;
        let query_txt = if self.term_search_query.is_empty() {
            if focused {
                "|".to_owned()
            } else {
                "搜索终端输出，回车查找…".to_owned()
            }
        } else if focused {
            format!("{}|", self.term_search_query)
        } else {
            self.term_search_query.clone()
        };
        let match_label = if self.term_search_hits.is_empty() {
            String::new()
        } else {
            format!(
                "{}/{}",
                self.term_search_idx + 1,
                self.term_search_hits.len()
            )
        };
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(5.0))
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("term-search-input")
                    .w(px(230.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(5.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .cursor_text()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.5))
                    .text_color(if self.term_search_query.is_empty() && !focused {
                        text_secondary()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::TermSearch;
                        cx.notify();
                    }))
                    .child(query_txt),
            )
            .when(!match_label.is_empty(), |d| {
                d.child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(11.0))
                        .text_color(accent())
                        .child(match_label),
                )
            })
            .child(
                div()
                    .id("term-search-find")
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(accent())
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(accent_text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_term_search();
                        cx.notify();
                    }))
                    .child("查找"),
            )
            .child(
                div()
                    .id("term-search-prev")
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_term_search(false);
                        cx.notify();
                    }))
                    .child("上一个"),
            )
            .child(
                div()
                    .id("term-search-next")
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_term_search(true);
                        cx.notify();
                    }))
                    .child("下一个"),
            )
            .child(
                div()
                    .id("term-search-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.term_search_open = false;
                        this.active_field = ActiveInputField::None;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/close.svg")
                            .size(px(11.0))
                            .text_color(icon_muted()),
                    ),
            )
    }

    fn render_terminal_pane(
        &self,
        sess_idx: usize,
        focused: bool,
        is_secondary: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[sess_idx];
        let entity_weak = cx.entity().downgrade();
        let in_split = self.split_secondary_idx.is_some();
        div()
            .id(("term-pane", sess_idx))
            .relative()
            .flex_1()
            .size_full()
            .bg(bg_primary())
            .when(in_split && focused, |d| {
                d.border_t_2().border_color(accent())
            })
            .overflow_hidden()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.active_field = ActiveInputField::None;
                    this.split_focus_secondary = is_secondary;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(pt) => pt.y,
                    ScrollDelta::Pixels(pt) => f32::from(pt.y) / 20.0,
                };
                #[allow(clippy::cast_possible_truncation)]
                let lines = (dy * 3.0).round() as isize;
                if lines != 0
                    && let Some(s) = this.sessions.get_mut(sess_idx)
                {
                    s.terminal.scroll_lines(lines);
                    cx.notify();
                }
            }))
            .child(sess.terminal.render_lines())
            .child(
                canvas(
                    move |bounds, _window, cx| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let _ = entity_weak.update(cx, |this, cx| {
                            if let Some(sess) = this.sessions.get_mut(sess_idx) {
                                let (cw, ch) = sess.terminal.cell_metrics();
                                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                                let cols = (((w - 24.0).max(160.0)) / cw).floor() as u16;
                                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                                let rows = (((h - 16.0).max(100.0)) / ch).floor() as u16;
                                if let Some((c, r)) = sess.terminal.resize_if_needed(cols, rows) {
                                    this.backend.resize_ssh(sess.session_id.clone(), c, r);
                                    cx.notify();
                                }
                            }
                        });
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_drawer(&self, idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = &self.sessions[idx];
        let sid_upload = sess.session_id.clone();
        let dir_upload = sess.sftp_dir.clone();
        let sid_up = sess.session_id.clone();
        let sid_refresh = sess.session_id.clone();
        let cur_dir = sess.sftp_dir.clone();
        let cur_dir_refresh = cur_dir.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(6.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(text_primary())
                    .child("文件管理 · SFTP"),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("sftp-upload-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: true,
                                    prompt: Some("选择要上传的文件".into()),
                                });
                                let backend = Arc::clone(&this.backend);
                                let sid = sid_upload.clone();
                                let dir = if dir_upload.is_empty() {
                                    "/".to_owned()
                                } else {
                                    dir_upload.clone()
                                };
                                cx.spawn(async move |this, cx| {
                                    if let Ok(Ok(Some(paths))) = rx.await {
                                        for p in paths {
                                            backend.upload_sftp_file(sid.clone(), dir.clone(), p);
                                        }
                                        let _ = this.update(cx, |app, cx| {
                                            "正在上传选定文件…".clone_into(&mut app.status_line);
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            }))
                            .child(
                                svg()
                                    .path("icons/upload.svg")
                                    .size(px(13.0))
                                    .text_color(accent()),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-mkdir-toggle")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .when(self.sftp_mkdir_open, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp_mkdir_open = !this.sftp_mkdir_open;
                                this.active_field = if this.sftp_mkdir_open {
                                    ActiveInputField::SftpMkdir
                                } else {
                                    ActiveInputField::None
                                };
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/folder-plus.svg")
                                    .size(px(13.0))
                                    .text_color(if self.sftp_mkdir_open {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-up-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let trimmed = cur_dir.trim_end_matches('/');
                                let parent = trimmed
                                    .rsplit_once('/')
                                    .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
                                this.backend
                                    .load_sftp_dir(sid_up.clone(), parent.to_owned());
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/arrow-up.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-refresh-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.backend
                                    .load_sftp_dir(sid_refresh.clone(), cur_dir_refresh.clone());
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/refresh.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            );

        let path_pill = div()
            .w_full()
            .px(px(8.0))
            .py(px(4.0))
            .mb(px(8.0))
            .rounded(px(6.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .font_family("Cascadia Mono")
            .text_size(px(11.0))
            .text_color(text_secondary())
            .overflow_hidden()
            .whitespace_nowrap()
            .child(if sess.sftp_dir.is_empty() {
                "/".to_owned()
            } else {
                sess.sftp_dir.clone()
            });

        let mut list = div()
            .id("sftp-entries-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(2.0))
            .overflow_y_scroll();

        for (i, entry) in sess.sftp_entries.iter().enumerate() {
            let sid_click = sess.session_id.clone();
            let path_click = entry.path.clone();
            let is_dir = entry.is_dir;
            let row = div()
                .id(("sftp-row", i))
                .flex()
                .items_center()
                .justify_between()
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .hover(|s| s.bg(bg_hover()))
                .child(
                    div()
                        .id(("sftp-open", i))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_1()
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if is_dir {
                                this.backend
                                    .load_sftp_dir(sid_click.clone(), path_click.clone());
                            } else {
                                this.backend
                                    .sftp_open_editor(sid_click.clone(), path_click.clone());
                            }
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path(if is_dir {
                                    "icons/folder.svg"
                                } else {
                                    "icons/file.svg"
                                })
                                .size(px(14.0))
                                .text_color(if is_dir { file_folder() } else { file_code() }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(entry.name.clone()),
                        ),
                )
                .child({
                    let sid_dl = sess.session_id.clone();
                    let path_dl = entry.path.clone();
                    let path_ren = entry.path.clone();
                    let name_ren = entry.name.clone();
                    let path_chmod = entry.path.clone();
                    let perm_init = entry
                        .permissions
                        .map_or_else(|| "644".to_owned(), |p| format!("{:03o}", p & 0o777));
                    let delete_session_id = sess.session_id.clone();
                    let parent_del = sess.sftp_dir.clone();
                    let path_del = entry.path.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .when(!is_dir, |d| {
                            d.child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(text_secondary())
                                    .child(fmt_bytes(entry.size)),
                            )
                            .child(
                                div()
                                    .id(("sftp-dl", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(19.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_tertiary()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.backend
                                            .download_sftp_file(sid_dl.clone(), path_dl.clone());
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/download.svg")
                                            .size(px(11.5))
                                            .text_color(accent()),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id(("sftp-rename", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(19.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_tertiary()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sftp_inline_op = Some(SftpInlineOp::Rename {
                                        path: path_ren.clone(),
                                        value: name_ren.clone(),
                                    });
                                    this.active_field = ActiveInputField::SftpInlineAction;
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/edit.svg")
                                        .size(px(11.0))
                                        .text_color(icon_muted()),
                                ),
                        )
                        .child(
                            div()
                                .id(("sftp-chmod", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(19.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_tertiary()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sftp_inline_op = Some(SftpInlineOp::Chmod {
                                        path: path_chmod.clone(),
                                        value: perm_init.clone(),
                                    });
                                    this.active_field = ActiveInputField::SftpInlineAction;
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/lock.svg")
                                        .size(px(11.0))
                                        .text_color(icon_muted()),
                                ),
                        )
                        .child(
                            div()
                                .id(("sftp-del", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(19.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0x0046_2929)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.sftp_delete(
                                        delete_session_id.clone(),
                                        parent_del.clone(),
                                        path_del.clone(),
                                        is_dir,
                                    );
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/trash.svg")
                                        .size(px(11.0))
                                        .text_color(danger()),
                                ),
                        )
                });
            list = list.child(row);
        }

        let inline_op_bar = if let Some(op) = &self.sftp_inline_op {
            let (tag, value) = match op {
                SftpInlineOp::Rename { value, .. } => ("重命名", value.as_str()),
                SftpInlineOp::Chmod { value, .. } => ("权限", value.as_str()),
            };
            let focused = self.active_field == ActiveInputField::SftpInlineAction;
            let txt = if focused {
                format!("{value}|")
            } else {
                value.to_owned()
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .mb(px(6.0))
                    .child(div().text_size(px(10.5)).text_color(accent()).child(tag))
                    .child(
                        div()
                            .id("sftp-inline-op-input")
                            .flex_1()
                            .h(px(26.0))
                            .px(px(7.0))
                            .flex()
                            .items_center()
                            .rounded(px(5.0))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(if focused { accent() } else { border_subtle() })
                            .cursor_text()
                            .font_family("Cascadia Mono")
                            .text_size(px(11.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveInputField::SftpInlineAction;
                                cx.notify();
                            }))
                            .child(txt),
                    )
                    .child(
                        div()
                            .id("sftp-inline-op-ok")
                            .px(px(7.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(accent())
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_sftp_inline_op();
                                cx.notify();
                            }))
                            .child("确定"),
                    )
                    .child(
                        div()
                            .id("sftp-inline-op-cancel")
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(bg_tertiary())
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp_inline_op = None;
                                this.active_field = ActiveInputField::None;
                                cx.notify();
                            }))
                            .child("×"),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let mkdir_bar = if self.sftp_mkdir_open {
            let focused = self.active_field == ActiveInputField::SftpMkdir;
            let txt = if self.sftp_mkdir_name.is_empty() {
                if focused {
                    "|".to_owned()
                } else {
                    "新目录名，回车创建…".to_owned()
                }
            } else if focused {
                format!("{}|", self.sftp_mkdir_name)
            } else {
                self.sftp_mkdir_name.clone()
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .mb(px(6.0))
                    .child(
                        div()
                            .id("sftp-mkdir-input")
                            .flex_1()
                            .h(px(26.0))
                            .px(px(7.0))
                            .flex()
                            .items_center()
                            .rounded(px(5.0))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(if focused { accent() } else { border_subtle() })
                            .cursor_text()
                            .text_size(px(11.0))
                            .text_color(if self.sftp_mkdir_name.is_empty() && !focused {
                                text_secondary()
                            } else {
                                text_primary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveInputField::SftpMkdir;
                                cx.notify();
                            }))
                            .child(txt),
                    )
                    .child(
                        div()
                            .id("sftp-mkdir-ok")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(accent())
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_sftp_mkdir();
                                cx.notify();
                            }))
                            .child("创建"),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .children(mkdir_bar)
            .children(inline_op_bar)
            .child(path_pill)
            .child(list)
    }

    #[allow(clippy::too_many_lines)]
    fn render_monitor_drawer(&self, connection_id: &str) -> impl IntoElement {
        let mut root = div().flex().flex_col().size_full().gap(px(8.0)).child(
            div()
                .pb(px(6.0))
                .border_b_1()
                .border_color(border_subtle())
                .text_size(px(12.5))
                .text_color(text_primary())
                .child("服务器监控"),
        );

        let Some(data) = self.monitors.get(connection_id) else {
            return root.child(
                div()
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("正在采集系统指标..."),
            );
        };

        #[allow(clippy::cast_possible_truncation)]
        let cpu_pct = (data.cpu.usage / 100.0).clamp(0.0, 1.0) as f32;
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
        let mem_pct = if data.memory.total > 0 {
            (data.memory.used as f64 / data.memory.total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        let mut body = div()
            .id("monitor-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(8.0))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child(data.hostname.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child(format!("{} · {}", data.kernel, data.uptime)),
                    ),
            )
            .child(render_metric_bar(
                &format!("CPU {:.1}%", data.cpu.usage),
                cpu_pct,
                accent(),
            ))
            .child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(format!(
                        "Load: {:.2} / {:.2} / {:.2}",
                        data.cpu.load_avg[0], data.cpu.load_avg[1], data.cpu.load_avg[2]
                    )),
            )
            .child(render_metric_bar(
                &format!(
                    "内存 {} / {}",
                    fmt_bytes(data.memory.used),
                    fmt_bytes(data.memory.total)
                ),
                mem_pct,
                success(),
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .text_size(px(11.5))
                    .text_color(text_secondary())
                    .child("磁盘挂载"),
            );

        for d in &data.disk {
            #[allow(clippy::cast_possible_truncation)]
            let pct = (d.usage_percent / 100.0).clamp(0.0, 1.0) as f32;
            body = body.child(render_metric_bar(
                &format!("{}  {:.0}%", d.mount_point, d.usage_percent),
                pct,
                warning(),
            ));
        }

        body = body.child(
            div()
                .pt(px(4.0))
                .text_size(px(11.5))
                .text_color(text_secondary())
                .child("Top 进程"),
        );
        for p in &data.processes {
            body = body.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
                    .text_color(text_primary())
                    .child(format!("{:>5.1}%  {:>4.1}%  {}", p.cpu, p.mem, p.command)),
            );
        }

        root = root.child(body);
        root
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_view(&self, idx: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = &self.sessions[idx];
        let sid_refresh = sess.session_id.clone();

        // If an interactive container terminal is active, render it full-pane with a return header.
        if let Some(exec_pane) = &sess.docker_exec {
            let tid_close = exec_pane.terminal_id.clone();
            let cname = exec_pane.container_name.clone();
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .child(format!("容器终端 · {cname}")),
                        )
                        .child(
                            div()
                                .id("docker-exec-close")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(bg_active_pill()))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(text_primary())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.backend.stop_docker_exec(&tid_close);
                                    this.sessions[idx].docker_exec = None;
                                    cx.notify();
                                }))
                                .child("返回容器列表"),
                        ),
                )
                .child({
                    let entity_weak = cx.entity().downgrade();
                    let last_px = self.last_term_px;
                    div()
                        .relative()
                        .flex_1()
                        .size_full()
                        .overflow_hidden()
                        .child(exec_pane.terminal.render_lines())
                        .child(
                            canvas(
                                move |bounds, _window, cx| {
                                    let w = f32::from(bounds.size.width);
                                    let h = f32::from(bounds.size.height);
                                    if (w - last_px.0).abs() > 8.0 || (h - last_px.1).abs() > 14.0 {
                                        let _ = entity_weak.update(cx, |this, cx| {
                                            this.last_term_px = (w, h);
                                            if let Some(sess) = this.sessions.get_mut(idx)
                                                && let Some(ex) = &mut sess.docker_exec
                                            {
                                                let (cw, ch) = ex.terminal.cell_metrics();
                                                #[allow(
                                                    clippy::cast_possible_truncation,
                                                    clippy::cast_sign_loss
                                                )]
                                                let cols =
                                                    (((w - 24.0).max(160.0)) / cw).floor() as u16;
                                                #[allow(
                                                    clippy::cast_possible_truncation,
                                                    clippy::cast_sign_loss
                                                )]
                                                let rows =
                                                    (((h - 16.0).max(100.0)) / ch).floor() as u16;
                                                if let Some((c, r)) =
                                                    ex.terminal.resize_if_needed(cols, rows)
                                                {
                                                    this.backend.resize_docker_exec(
                                                        ex.terminal_id.clone(),
                                                        c,
                                                        r,
                                                    );
                                                    cx.notify();
                                                }
                                            }
                                        });
                                    }
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                });
        }

        // If a live container log stream is active, render the log viewer with stop/back header.
        if let Some(log_pane) = &sess.docker_logs {
            let sid_stop = log_pane.stream_id.clone();
            let cname = log_pane.container_name.clone();
            let mut log_scroll = div()
                .id("docker-logs-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .p(px(12.0))
                .gap(px(2.0))
                .bg(bg_secondary())
                .font_family("Cascadia Mono")
                .text_size(px(12.0))
                .text_color(text_primary())
                .overflow_y_scroll();
            for line in &log_pane.lines {
                log_scroll = log_scroll.child(div().whitespace_nowrap().child(line.clone()));
            }
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .child(format!("实时日志 · {cname} ({} 行)", log_pane.lines.len())),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("docker-logs-clear")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(bg_tertiary())
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(text_secondary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(p) = &mut this.sessions[idx].docker_logs {
                                                p.lines.clear();
                                            }
                                            cx.notify();
                                        }))
                                        .child("清空"),
                                )
                                .child(
                                    div()
                                        .id("docker-logs-close")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.stop_docker_logs(&sid_stop);
                                            this.sessions[idx].docker_logs = None;
                                            cx.notify();
                                        }))
                                        .child("返回容器列表"),
                                ),
                        ),
                )
                .child(log_scroll);
        }

        let status_label = match &sess.docker_avail {
            Some(DockerAvailability::Available {
                engine_version,
                api_version,
            }) => format!("Engine {engine_version} · API {api_version}"),
            Some(DockerAvailability::NotInstalled) => "远端未检测到 Docker".to_owned(),
            Some(DockerAvailability::PermissionDenied { .. }) => {
                "当前用户无权访问 Docker Socket".to_owned()
            }
            Some(DockerAvailability::DaemonUnavailable { message }) => message.clone(),
            Some(_) => "Docker 暂不可用".to_owned(),
            None => "正在检测远端 Docker Engine…".to_owned(),
        };

        let mut list = div()
            .id("docker-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(7.0))
            .overflow_y_scroll();

        for (i, c) in sess.docker_containers.iter().enumerate() {
            let running = c.state == "running";
            let sid_act = sess.session_id.clone();
            let cid_act = c.id.clone();
            let sid_restart = sess.session_id.clone();
            let cid_restart = c.id.clone();
            let sid_logs = sess.session_id.clone();
            let cid_logs = c.id.clone();
            let cname_logs = c.display_name.clone();
            let sid_exec = sess.session_id.clone();
            let cid_exec = c.id.clone();
            let cname_exec = c.display_name.clone();

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().size(px(8.0)).rounded_full().bg(if running {
                                success()
                            } else {
                                text_secondary()
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .child(c.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(text_secondary())
                                            .child(format!("{} · {}", c.image, c.status)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(("docker-logs", i))
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.backend.start_docker_logs(
                                            sid_logs.clone(),
                                            cid_logs.clone(),
                                            cname_logs.clone(),
                                        );
                                        cx.notify();
                                    }))
                                    .child("日志"),
                            )
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .id(("docker-exec", i))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(6.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .text_color(accent())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.start_docker_exec(
                                                sid_exec.clone(),
                                                cid_exec.clone(),
                                                cname_exec.clone(),
                                                DockerExecShell::Sh,
                                            );
                                            cx.notify();
                                        }))
                                        .child("终端"),
                                )
                            })
                            .child(
                                div()
                                    .id(("docker-toggle", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let act = if running {
                                            DockerContainerAction::Stop
                                        } else {
                                            DockerContainerAction::Start
                                        };
                                        this.backend.docker_action(
                                            sid_act.clone(),
                                            cid_act.clone(),
                                            act,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path(if running {
                                                "icons/stop.svg"
                                            } else {
                                                "icons/play.svg"
                                            })
                                            .size(px(13.0))
                                            .text_color(if running { danger() } else { success() }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("docker-restart", i))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.backend.docker_action(
                                            sid_restart.clone(),
                                            cid_restart.clone(),
                                            DockerContainerAction::Restart,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/refresh.svg")
                                            .size(px(13.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .p(px(16.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("docker-refresh-all")
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.backend.load_docker(sid_refresh.clone());
                                cx.notify();
                            }))
                            .child("刷新"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(success())
                            .child(status_label),
                    ),
            )
            .child(list)
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_editor_modal(
        &self,
        ed: &SftpEditorModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.active_field == ActiveInputField::SftpEditor;
        let display = if focused {
            format!("{}|", ed.content)
        } else {
            ed.content.clone()
        };
        let sid = ed.session_id.clone();
        let path = ed.path.clone();
        let rev = ed.revision.clone();

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08b0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(760.0))
                    .h(px(520.0))
                    .p(px(16.0))
                    .gap(px(10.0))
                    .rounded(px(12.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(13.0))
                                    .text_color(text_primary())
                                    .child(format!("在线编辑 · {}", ed.path)),
                            )
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.5))
                                    .text_color(text_secondary())
                                    .child(format!(
                                        "SHA-256: {}",
                                        &ed.revision[..ed.revision.len().min(12)]
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-editor-body")
                            .flex_1()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(if focused { accent() } else { border_subtle() })
                            .font_family("Cascadia Mono")
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(text_primary())
                            .overflow_y_scroll()
                            .cursor_text()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveInputField::SftpEditor;
                                cx.notify();
                            }))
                            .child(display),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("sftp-editor-close")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sftp_editor = None;
                                        this.active_field = ActiveInputField::None;
                                        cx.notify();
                                    }))
                                    .child("关闭"),
                            )
                            .child(
                                div()
                                    .id("sftp-editor-save")
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(cur) = &this.sftp_editor {
                                            this.backend.sftp_save_editor(
                                                sid.clone(),
                                                path.clone(),
                                                cur.content.clone(),
                                                rev.clone(),
                                            );
                                            "正在校验 revision 并保存..."
                                                .clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }))
                                    .child("安全保存"),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_connection_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let masked_pw = "•".repeat(self.conn_modal.password.chars().count());
        let modal_title = if self.conn_modal.editing_id.is_some() {
            "编辑 SSH 连接"
        } else {
            "新建 SSH 连接"
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08a8))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(430.0))
                    .p(px(20.0))
                    .gap(px(10.0))
                    .rounded(px(12.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg()
                    .child(
                        div()
                            .text_size(px(15.5))
                            .text_color(text_primary())
                            .child(modal_title),
                    )
                    .child(self.render_modal_field(
                        "名称",
                        &self.conn_modal.name,
                        "如 生产 Web 节点",
                        ActiveInputField::ModalName,
                        cx,
                    ))
                    .child(self.render_modal_field(
                        "主机",
                        &self.conn_modal.host,
                        "IP 或域名",
                        ActiveInputField::ModalHost,
                        cx,
                    ))
                    .child(self.render_modal_field(
                        "端口",
                        &self.conn_modal.port,
                        "22",
                        ActiveInputField::ModalPort,
                        cx,
                    ))
                    .child(self.render_modal_field(
                        "用户名",
                        &self.conn_modal.username,
                        "root",
                        ActiveInputField::ModalUsername,
                        cx,
                    ))
                    .child(self.render_modal_field(
                        "密码",
                        &masked_pw,
                        if self.conn_modal.editing_id.is_some() {
                            "留空保留已保存密码"
                        } else {
                            "本地加密保存 (支持 Ctrl+V)"
                        },
                        ActiveInputField::ModalPassword,
                        cx,
                    ))
                    .child(self.render_modal_field(
                        "私钥",
                        if self.conn_modal.private_key.is_empty() {
                            ""
                        } else {
                            "已粘贴私钥内容"
                        },
                        "可选，粘贴 OpenSSH / PEM 私钥 (Ctrl+V)",
                        ActiveInputField::ModalPrivateKey,
                        cx,
                    ))
                    .child({
                        let mut grp_row = div().flex().flex_wrap().items_center().gap(px(5.0));
                        let none_sel = self.conn_modal.group_id.is_none();
                        grp_row = grp_row.child(
                            div()
                                .id("modal-grp-none")
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .bg(if none_sel { accent() } else { bg_tertiary() })
                                .text_color(if none_sel {
                                    accent_text()
                                } else {
                                    text_secondary()
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.conn_modal.group_id = None;
                                    cx.notify();
                                }))
                                .child("未分组"),
                        );
                        for (gi, g) in self.groups.iter().enumerate() {
                            let gid = g.id.clone();
                            let is_sel = self.conn_modal.group_id.as_deref() == Some(g.id.as_str());
                            grp_row = grp_row.child(
                                div()
                                    .id(("modal-grp", gi))
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .bg(if is_sel { accent() } else { bg_tertiary() })
                                    .text_color(if is_sel {
                                        accent_text()
                                    } else {
                                        text_secondary()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conn_modal.group_id = Some(gid.clone());
                                        cx.notify();
                                    }))
                                    .child(g.name.clone()),
                            );
                        }
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(64.0))
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child("分组"),
                            )
                            .child(grp_row)
                    })
                    .child({
                        let mut swatch_row = div().flex().items_center().gap(px(7.0));
                        for (ci, &(tag_id, _label, hex)) in COLOR_TAG_SWATCHES.iter().enumerate() {
                            let is_sel = self.conn_modal.color_tag == tag_id;
                            swatch_row = swatch_row.child(
                                div()
                                    .id(("modal-tag-color", ci))
                                    .size(px(18.0))
                                    .rounded_full()
                                    .bg(rgb(hex))
                                    .border_2()
                                    .border_color(if is_sel {
                                        text_primary()
                                    } else {
                                        border_subtle()
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        tag_id.clone_into(&mut this.conn_modal.color_tag);
                                        cx.notify();
                                    })),
                            );
                        }
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(64.0))
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child("颜色标签"),
                            )
                            .child(swatch_row)
                    })
                    .child(self.render_modal_field(
                        "备注",
                        &self.conn_modal.note,
                        "可选备注说明",
                        ActiveInputField::ModalNote,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt(px(8.0))
                            .child(
                                div()
                                    .id("modal-test-conn")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let host = this.conn_modal.host.trim().to_owned();
                                        let user = this.conn_modal.username.trim().to_owned();
                                        let port = this
                                            .conn_modal
                                            .port
                                            .trim()
                                            .parse::<u16>()
                                            .unwrap_or(22);
                                        if host.is_empty() || user.is_empty() {
                                            "请先填写主机和用户名"
                                                .clone_into(&mut this.status_line);
                                        } else {
                                            let label = if this.conn_modal.name.trim().is_empty() {
                                                format!("{user}@{host}")
                                            } else {
                                                this.conn_modal.name.trim().to_owned()
                                            };
                                            let pk = this.conn_modal.private_key.trim();
                                            let req = SshConnectRequest {
                                                connection_id: this.conn_modal.editing_id.clone(),
                                                host,
                                                port,
                                                username: user,
                                                password: (!this.conn_modal.password.is_empty())
                                                    .then(|| this.conn_modal.password.clone()),
                                                private_key: (!pk.is_empty())
                                                    .then(|| pk.to_owned()),
                                                passphrase: None,
                                                cols: 80,
                                                rows: 24,
                                                keepalive_interval_secs: Some(0),
                                                connect_timeout_secs: Some(10),
                                            };
                                            "正在测试连接…".clone_into(&mut this.status_line);
                                            this.backend.test_connection_params(req, label);
                                        }
                                        cx.notify();
                                    }))
                                    .child("测试连接"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("modal-cancel")
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .bg(bg_tertiary())
                                            .cursor_pointer()
                                            .text_size(px(12.5))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.conn_modal.open = false;
                                                this.active_field = ActiveInputField::None;
                                                cx.notify();
                                            }))
                                            .child("取消"),
                                    )
                                    .child(
                                        div()
                                            .id("modal-save")
                                            .px(px(14.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .bg(accent())
                                            .hover(|s| s.bg(accent_hover()))
                                            .cursor_pointer()
                                            .text_size(px(12.5))
                                            .text_color(accent_text())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.commit_new_connection();
                                                cx.notify();
                                            }))
                                            .child("保存"),
                                    ),
                            ),
                    ),
            )
    }

    pub(crate) fn render_modal_field(
        &self,
        label: &str,
        value: &str,
        placeholder: &str,
        field: ActiveInputField,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.active_field == field;
        let display = if value.is_empty() {
            if focused {
                "|".to_owned()
            } else {
                placeholder.to_owned()
            }
        } else if focused {
            format!("{value}|")
        } else {
            value.to_owned()
        };

        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .w(px(64.0))
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("modal-f-{label}")))
                    .flex_1()
                    .h(px(30.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .cursor_text()
                    .text_size(px(12.5))
                    .text_color(if value.is_empty() && !focused {
                        text_secondary()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_field = field;
                        cx.notify();
                    }))
                    .child(display),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_host_key_modal(pending: &PendingHostKey, cx: &mut Context<Self>) -> impl IntoElement {
        let is_mismatch = pending.existing_fingerprint.is_some();
        let pending_trust = pending.clone();

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08a8))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(480.0))
                    .p(px(20.0))
                    .gap(px(10.0))
                    .rounded(px(12.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if is_mismatch {
                        danger()
                    } else {
                        border_color()
                    })
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path("icons/shield.svg")
                                    .size(px(18.0))
                                    .text_color(if is_mismatch { danger() } else { accent() }),
                            )
                            .child(div().text_size(px(15.0)).text_color(text_primary()).child(
                                if is_mismatch {
                                    "警告：远程主机指纹已变更"
                                } else {
                                    "首次连接：确认主机指纹"
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_secondary())
                            .child(format!("目标主机：{}:{}", pending.host, pending.port)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .p(px(10.0))
                            .rounded(px(7.0))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(border_subtle())
                            .font_family("Cascadia Mono")
                            .text_size(px(11.5))
                            .when_some(pending.existing_fingerprint.clone(), |d, old_fp| {
                                d.child(
                                    div()
                                        .text_color(danger())
                                        .child(format!("本地原指纹: {old_fp}")),
                                )
                            })
                            .child(
                                div()
                                    .text_color(if is_mismatch { warning() } else { accent() })
                                    .child(format!("SHA-256: {}", pending.fingerprint)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .pt(px(6.0))
                            .child(
                                div()
                                    .id("hk-reject")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_host_key = None;
                                        "已拒绝未信任主机指纹".clone_into(&mut this.status_line);
                                        cx.notify();
                                    }))
                                    .child("拒绝连接"),
                            )
                            .child(
                                div()
                                    .id("hk-trust")
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_size(px(12.5))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pending_host_key = None;
                                        if let Err(err) = this.backend.trust_host_key(
                                            &pending_trust.host,
                                            pending_trust.port,
                                            &pending_trust.fingerprint,
                                        ) {
                                            this.status_line = format!("保存指纹失败: {err}");
                                        } else if let Some(cid) = &pending_trust.connection_id {
                                            this.backend.connect_saved(cid.clone(), 120, 36);
                                        } else if let Some(req) = &pending_trust.adhoc_request {
                                            this.backend.connect_adhoc(
                                                req.clone(),
                                                pending_trust.title.clone(),
                                            );
                                        }
                                        cx.notify();
                                    }))
                                    .child("信任并继续连接"),
                            ),
                    ),
            )
    }
}

impl Render for LiteConnectGpuiApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace_content = if self.show_settings {
            self.render_settings_page(cx).into_any_element()
        } else {
            match self.app_mode {
                AppMode::Ssh if self.home_active || self.active_session_idx.is_none() => {
                    self.render_connections_home(cx).into_any_element()
                }
                AppMode::Ssh => self.render_ssh_workspace(cx).into_any_element(),
                AppMode::Database => self.render_database_workbench(cx).into_any_element(),
                AppMode::Mcp => self.render_mcp_view_full(cx).into_any_element(),
            }
        };

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_secondary())
            .text_color(text_primary())
            .font_family("Microsoft YaHei UI")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(self.render_titlebar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(self.render_module_rail(cx))
                    .child(
                        // Rounded `.workspace` card matching `AppWorkspaceShell.vue`.
                        div()
                            .flex_1()
                            .h_full()
                            .pr(px(6.0))
                            .pb(px(4.0))
                            .child(
                                div()
                                    .size_full()
                                    .rounded(px(10.0))
                                    .bg(bg_primary())
                                    .border_1()
                                    .border_color(border_color())
                                    .shadow_md()
                                    .overflow_hidden()
                                    .child(workspace_content),
                            ),
                    ),
            )
            // Compact bottom status strip.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(22.0))
                    .px(px(12.0))
                    .bg(bg_secondary())
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(self.status_line.clone())
                            .when_some(self.transfer_line.clone(), |d, line| {
                                d.child(div().text_color(accent()).child(line))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(0x007c_746c))
                            .child(format!("活跃会话: {}", self.sessions.len())),
                    ),
            );

        if self.conn_modal.open {
            root = root.child(self.render_connection_modal(cx));
        }
        if self.db_ui.modal.open {
            root = root.child(self.render_db_connection_modal(cx));
        }
        if let Some(ed) = &self.sftp_editor {
            root = root.child(self.render_sftp_editor_modal(ed, cx));
        }
        if let Some(pending) = &self.pending_host_key {
            root = root.child(Self::render_host_key_modal(pending, cx));
        }
        if self.show_resources_popup {
            root = root.child(self.render_resources_popup(cx));
        }
        if self.show_shortcuts {
            root = root.child(Self::render_shortcuts_overlay(cx));
        }
        if self.jump_open {
            root = root.child(self.render_jump_palette(cx));
        }

        root
    }
}

fn render_metric_bar(label: &str, ratio: f32, color: gpui::Rgba) -> impl IntoElement {
    let pct = (ratio.clamp(0.0, 1.0) * 100.0).round();
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(text_primary())
                .child(label.to_owned()),
        )
        .child(
            div()
                .w_full()
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(bg_tertiary())
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(pct / 100.0))
                        .rounded(px(3.0))
                        .bg(color),
                ),
        )
}

fn fmt_bytes(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", b / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.2} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    }
}
