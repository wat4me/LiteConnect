use crate::backend::{
    AiProviderProfile, AppPreferences, GpuiBackend, PendingHostKey, SftpLoadSource, UiEvent,
};
use crate::pwd_tracker::TerminalPwdTracker;
use crate::terminal::{GpuiTerminal, translate_gpui_key};
use crate::theme::{
    accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, set_theme_by_id, success, text_primary,
    text_secondary,
};
use crate::ui::{TextInput, TextInputEvent, make_tooltip};
use crate::views_ai::{AiChatBubble, AiThreadSummary};
use crate::views_batch_mcp::{BatchExecOutput, McpClientTab};
use crate::views_connections::{ConnContextMenu, ConnSortMode, GroupContextMenu};
use crate::views_db::DbWorkbenchState;
use crate::views_settings::SettingsTab;
use crate::views_sftp::{
    SftpContextTarget, SftpDirSyncModal, SftpPropertiesModal, SftpSidebarTab, TransferDirFilter,
    TransferItemStatus, TransferRecord, TransferStatusFilter,
};
use crate::views_snippets::SnippetEntry;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollDelta, ScrollEvent,
    SharedString, Subscription, Window, WindowControlArea, canvas, div, prelude::*, px, rgb, svg,
};
use lc_ai::{AiMessage, AiRole, AiStreamEvent};
use lc_db::{DbConnectionConfig, DbQueryReply};
use lc_docker::{DockerAvailability, DockerContainerSummary, DockerExecEvent, DockerLogEvent};
use lc_mcp::McpServerStatus;
use lc_protocol::{
    Connection, Group, KnownHostEntry, SessionId, SftpEntry, SshConnectProfile, TransferEvent,
};
use lc_ssh::{MonitorData, SftpEditorSaveResult};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppMode {
    Ssh,
    Database,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupFilter {
    All,
    Pinned,
    Recent,
    Tag(String),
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
    GroupRename,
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
    SftpPathInput,
    SftpFilter,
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
    DbNavSearch,
    DbTableFilter,
    DbResultFilter,
    DbModalName,
    DbModalHost,
    DbModalPort,
    DbModalUser,
    DbModalPassword,
    DbModalDatabase,
}

#[derive(Debug, Clone)]
pub(crate) enum ConnTestBadge {
    Testing,
    Ok(u64),
    Fail,
}

pub(crate) const COLOR_TAG_SWATCHES: &[(&str, &str, u32)] = &[
    ("", "默认", 0x008b_949e),
    ("blue", "蓝", 0x0058_a6ff),
    ("green", "绿", 0x003f_b950),
    ("yellow", "黄", 0x00d2_9922),
    ("orange", "橙", 0x00db_6d28),
    ("red", "红", 0x00f8_5149),
    ("purple", "紫", 0x00bc_8cff),
];

#[derive(Debug, Clone)]
enum SftpInlineOp {
    Rename { path: String, value: String },
}

pub(crate) struct SftpEditorModal {
    pub(crate) session_id: SessionId,
    pub(crate) path: String,
    pub(crate) content: String,
    pub(crate) revision: String,
}

pub(crate) struct DockerLogPane {
    pub(crate) container_name: String,
    pub(crate) stream_id: String,
    pub(crate) lines: Vec<String>,
}

pub(crate) struct DockerExecPane {
    pub(crate) container_name: String,
    pub(crate) terminal_id: String,
    pub(crate) terminal: GpuiTerminal,
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct OpenSession {
    pub(crate) session_id: SessionId,
    pub(crate) connection_id: String,
    pub(crate) tab_number: usize,
    pub(crate) title: String,
    host_label: String,
    pub(crate) terminal: GpuiTerminal,
    pub(crate) pwd_tracker: TerminalPwdTracker,
    pub(crate) disconnected: bool,
    pub(crate) sftp_dir: String,
    pub(crate) sftp_entries: Vec<SftpEntry>,
    pub(crate) sftp_tree_cache: HashMap<String, Vec<SftpEntry>>,
    pub(crate) sftp_expanded: Vec<String>,
    pub(crate) sftp_bookmarks: Vec<String>,
    pub(crate) sftp_follow_cwd: bool,
    pub(crate) sftp_selected_files: Vec<SftpEntry>,
    pub(crate) sftp_last_clicked: Option<String>,
    pub(crate) sftp_file_limits: HashMap<String, usize>,
    docker_open: bool,
    docker_selected: bool,
    pub(crate) docker_avail: Option<DockerAvailability>,
    pub(crate) docker_containers: Vec<DockerContainerSummary>,
    pub(crate) docker_logs: Option<DockerLogPane>,
    pub(crate) docker_exec: Option<DockerExecPane>,
}

#[derive(Default)]
pub(crate) struct ConnectionModal {
    pub(crate) open: bool,
    pub(crate) editing_id: Option<String>,
    pub(crate) name: String,
    pub(crate) host: String,
    pub(crate) port: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) private_key: String,
    pub(crate) group_id: Option<String>,
    pub(crate) color_tag: String,
    pub(crate) note: String,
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
    pub(crate) group_filter: GroupFilter,
    pub(crate) search_query: String,
    pub(crate) group_search_query: String,
    pub(crate) conn_search_input: Entity<TextInput>,
    pub(crate) group_search_input: Entity<TextInput>,
    pub(crate) sftp_filter_input: Entity<TextInput>,
    _input_subs: Vec<Subscription>,
    pub(crate) collapsed_group_ids: HashSet<String>,
    pub(crate) group_rename_id: Option<String>,
    pub(crate) group_rename_draft: String,
    pub(crate) new_group_open: bool,
    pub(crate) new_group_name: String,
    pub(crate) new_group_parent_id: Option<String>,
    pub(crate) group_context_menu: Option<GroupContextMenu>,
    pub(crate) conn_tools_menu_open: bool,
    pub(crate) active_field: ActiveInputField,
    pub(crate) connections: Vec<Connection>,
    pub(crate) groups: Vec<Group>,
    pub(crate) conn_sort_mode: ConnSortMode,
    pub(crate) conn_color_filter: Option<String>,
    pub(crate) conn_compact: bool,
    pub(crate) conn_selected_ids: Vec<String>,
    pub(crate) conn_last_selected_id: Option<String>,
    pub(crate) conn_context_menu: Option<ConnContextMenu>,
    pub(crate) sessions: Vec<OpenSession>,
    pub(crate) active_session_idx: Option<usize>,
    split_secondary_idx: Option<usize>,
    split_focus_secondary: bool,
    dock_panel: DockPanel,
    pub(crate) monitors: HashMap<String, MonitorData>,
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
    pub(crate) conn_test_badges: HashMap<String, ConnTestBadge>,
    // AI sidebar state
    pub(crate) ai_profile: AiProviderProfile,
    pub(crate) ai_show_config: bool,
    pub(crate) ai_reveal_key: bool,
    pub(crate) ai_confirm_exec_key: Option<String>,
    pub(crate) ai_threads: Vec<AiThreadSummary>,
    pub(crate) ai_active_thread_id: String,
    pub(crate) ai_show_threads: bool,
    pub(crate) ai_show_model_picker: bool,
    pub(crate) ai_discovered_models: Vec<String>,
    pub(crate) ai_messages: Vec<AiChatBubble>,
    pub(crate) ai_prompt: String,
    pub(crate) ai_active_request_id: Option<String>,
    // Database workbench state
    pub(crate) db_ui: DbWorkbenchState,
    // SFTP full sidebar state (tree, path bar, bookmarks, transfers, context menu, properties)
    pub(crate) sftp_tab: SftpSidebarTab,
    pub(crate) sftp_transfer_dir: TransferDirFilter,
    pub(crate) sftp_transfer_status: TransferStatusFilter,
    pub(crate) sftp_transfers: Vec<TransferRecord>,
    pub(crate) sftp_search_open: bool,
    pub(crate) sftp_filter_query: String,
    pub(crate) sftp_path_editing: bool,
    pub(crate) sftp_path_draft: String,
    pub(crate) sftp_bookmarks_open: bool,
    pub(crate) sftp_more_menu_open: bool,
    pub(crate) sftp_global_bookmarks: Vec<String>,
    pub(crate) sftp_dir_sync_modal: Option<SftpDirSyncModal>,
    pub(crate) sftp_context_menu: Option<SftpContextTarget>,
    pub(crate) sftp_props_modal: Option<SftpPropertiesModal>,
    pub(crate) sftp_mkdir_open: bool,
    sftp_mkdir_name: String,
    sftp_inline_op: Option<SftpInlineOp>,
    pub(crate) sftp_editor: Option<SftpEditorModal>,
    pub(crate) mcp_status: McpServerStatus,
    pub(crate) mcp_port_draft: String,
    pub(crate) mcp_client_tab: McpClientTab,
    pub(crate) pending_host_key: Option<PendingHostKey>,
    pub(crate) conn_modal: ConnectionModal,
    pub(crate) status_line: String,
    transfer_line: Option<String>,
    pub(crate) self_mem_bytes: u64,
    pub(crate) last_term_px: (f32, f32),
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
        let sftp_global_bookmarks = backend.load_sftp_global_bookmarks();
        let snippets: Vec<SnippetEntry> = backend
            .load_snippets()
            .into_iter()
            .map(|(id, name, command)| SnippetEntry { id, name, command })
            .collect();
        let ai_profile = backend.load_ai_profile();
        let ai_threads: Vec<AiThreadSummary> = backend
            .load_ai_threads()
            .into_iter()
            .map(|(id, title)| AiThreadSummary { id, title })
            .collect();
        let ai_active_thread_id = ai_threads
            .first()
            .map_or_else(|| "global".to_owned(), |t| t.id.clone());
        let ai_messages: Vec<AiChatBubble> = backend
            .load_ai_history(&ai_active_thread_id)
            .into_iter()
            .map(|(role, content, reasoning)| AiChatBubble {
                role,
                content,
                reasoning,
                reasoning_expanded: false,
                usage: None,
                streaming: false,
            })
            .collect();
        let db_connections = backend.list_db_connections();
        let self_mem_bytes = backend.sample_self_memory_bytes();

        let conn_search_input = cx.new(|cx| {
            TextInput::new(cx, "搜索名称、主机、用户名、备注…")
                .with_icon("icons/search.svg")
        });
        let group_search_input = cx.new(|cx| {
            TextInput::new(cx, "搜索分组或连接…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        });
        let sftp_filter_input = cx.new(|cx| {
            TextInput::new(cx, "筛选当前目录树文件…")
                .with_icon("icons/search.svg")
                .with_compact(true)
        });
        let sub_conn = cx.subscribe_in(
            &conn_search_input,
            window,
            |this, _, ev: &TextInputEvent, window, cx| match ev {
                TextInputEvent::Change(val) => {
                    this.search_query.clone_from(val);
                    cx.notify();
                }
                TextInputEvent::Submit(_) | TextInputEvent::Escape => {
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }
            },
        );
        let sub_group = cx.subscribe_in(
            &group_search_input,
            window,
            |this, _, ev: &TextInputEvent, window, cx| match ev {
                TextInputEvent::Change(val) => {
                    this.group_search_query.clone_from(val);
                    cx.notify();
                }
                TextInputEvent::Submit(_) | TextInputEvent::Escape => {
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }
            },
        );
        let sub_sftp = cx.subscribe_in(
            &sftp_filter_input,
            window,
            |this, _, ev: &TextInputEvent, window, cx| match ev {
                TextInputEvent::Change(val) => {
                    this.sftp_filter_query.clone_from(val);
                    cx.notify();
                }
                TextInputEvent::Submit(_) | TextInputEvent::Escape => {
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }
            },
        );
        let input_subs = vec![sub_conn, sub_group, sub_sftp];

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
            group_search_query: String::new(),
            conn_search_input,
            group_search_input,
            sftp_filter_input,
            _input_subs: input_subs,
            collapsed_group_ids: HashSet::new(),
            group_rename_id: None,
            group_rename_draft: String::new(),
            new_group_open: false,
            new_group_name: String::new(),
            new_group_parent_id: None,
            group_context_menu: None,
            conn_tools_menu_open: false,
            active_field: ActiveInputField::None,
            connections,
            groups,
            conn_sort_mode: ConnSortMode::Default,
            conn_color_filter: None,
            conn_compact: false,
            conn_selected_ids: Vec::new(),
            conn_last_selected_id: None,
            conn_context_menu: None,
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
            ai_reveal_key: false,
            ai_confirm_exec_key: None,
            ai_threads,
            ai_active_thread_id,
            ai_show_threads: false,
            ai_show_model_picker: false,
            ai_discovered_models: Vec::new(),
            ai_messages,
            ai_prompt: String::new(),
            ai_active_request_id: None,
            db_ui: DbWorkbenchState::new(db_connections),
            sftp_tab: SftpSidebarTab::Files,
            sftp_transfer_dir: TransferDirFilter::Download,
            sftp_transfer_status: TransferStatusFilter::All,
            sftp_transfers: Vec::new(),
            sftp_search_open: false,
            sftp_filter_query: String::new(),
            sftp_path_editing: false,
            sftp_path_draft: String::new(),
            sftp_bookmarks_open: false,
            sftp_more_menu_open: false,
            sftp_global_bookmarks,
            sftp_dir_sync_modal: None,
            sftp_context_menu: None,
            sftp_props_modal: None,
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
                let sftp_bookmarks = self.backend.load_sftp_bookmarks(&cid);
                self.sessions.push(OpenSession {
                    session_id: snapshot.session_id,
                    connection_id: snapshot.connection_id,
                    tab_number: next_tab_num,
                    title: title.clone(),
                    host_label,
                    terminal: term,
                    pwd_tracker: TerminalPwdTracker::new(),
                    disconnected: false,
                    sftp_dir: String::new(),
                    sftp_entries: Vec::new(),
                    sftp_tree_cache: HashMap::new(),
                    sftp_expanded: Vec::new(),
                    sftp_bookmarks,
                    sftp_follow_cwd: true,
                    sftp_selected_files: Vec::new(),
                    sftp_last_clicked: None,
                    sftp_file_limits: HashMap::new(),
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
                    self.backend.load_sftp_path_chain(sid, String::new());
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
                    let (visible_bytes, probe_pwd) = sess.pwd_tracker.filter_pty_output(&bytes);
                    let detected_pwd = probe_pwd.or_else(|| {
                        if visible_bytes.is_empty() {
                            None
                        } else {
                            sess.pwd_tracker.feed_pty_output(&visible_bytes)
                        }
                    });
                    if !visible_bytes.is_empty() {
                        sess.terminal.feed_bytes(&visible_bytes);
                    }
                    if let Some(new_pwd) = detected_pwd
                        && sess.sftp_follow_cwd
                        && self.dock_panel == DockPanel::Sftp
                        && sess.sftp_dir != new_pwd
                    {
                        self.backend.sftp_follow_to_path(session_id, &new_pwd);
                    }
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
                    let norm = if dir.trim_end_matches('/').is_empty() {
                        "/".to_owned()
                    } else {
                        dir.trim_end_matches('/').to_owned()
                    };
                    sess.sftp_tree_cache.insert(norm.clone(), entries.clone());
                    if sess.sftp_dir.is_empty() || sess.sftp_dir == norm {
                        sess.sftp_dir = norm;
                        sess.sftp_entries = entries;
                    }
                }
            }
            UiEvent::SftpPathChainLoaded {
                session_id,
                target_dir,
                listings,
                source,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    for (d, items) in listings {
                        let norm = if d.trim_end_matches('/').is_empty() {
                            "/".to_owned()
                        } else {
                            d.trim_end_matches('/').to_owned()
                        };
                        if norm != "/" && !sess.sftp_expanded.contains(&norm) {
                            sess.sftp_expanded.push(norm.clone());
                        }
                        if norm == target_dir {
                            sess.sftp_entries.clone_from(&items);
                        }
                        sess.sftp_tree_cache.insert(norm, items);
                    }
                    match source {
                        SftpLoadSource::Initial => {
                            sess.pwd_tracker.init_home(&target_dir);
                            sess.pwd_tracker.set_verified_pwd(&target_dir);
                        }
                        SftpLoadSource::Follow => {
                            sess.pwd_tracker.set_verified_pwd(&target_dir);
                        }
                        SftpLoadSource::Manual => {}
                    }
                    sess.sftp_dir = target_dir;
                }
            }
            UiEvent::SftpTreeChildren {
                session_id,
                dir,
                entries,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    let norm = if dir.trim_end_matches('/').is_empty() {
                        "/".to_owned()
                    } else {
                        dir.trim_end_matches('/').to_owned()
                    };
                    sess.sftp_tree_cache.insert(norm, entries);
                }
            }
            UiEvent::TransferStarted {
                id,
                is_upload,
                file_name,
                local_path,
            } => {
                self.sftp_transfers.push(TransferRecord {
                    id,
                    is_upload,
                    file_name,
                    local_path,
                    transferred: 0,
                    total: 0,
                    bytes_per_sec: 0,
                    status: TransferItemStatus::Running,
                    error: None,
                });
                if self.sftp_transfers.len() > 100 {
                    self.sftp_transfers.remove(0);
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
                    transfer_id,
                    transferred_bytes,
                    total_bytes,
                    bytes_per_sec,
                } => {
                    if let Some(rec) = self.sftp_transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.transferred = transferred_bytes;
                        rec.total = total_bytes;
                        rec.bytes_per_sec = bytes_per_sec;
                        rec.status = TransferItemStatus::Running;
                    }
                    self.transfer_line = Some(format!(
                        "正在传输: {} / {} ({}/s)",
                        fmt_bytes(transferred_bytes),
                        fmt_bytes(total_bytes),
                        fmt_bytes(bytes_per_sec)
                    ));
                }
                TransferEvent::Completed {
                    transfer_id,
                    total_bytes,
                    elapsed_ms,
                } => {
                    if let Some(rec) = self.sftp_transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.transferred = total_bytes;
                        rec.total = total_bytes;
                        rec.status = TransferItemStatus::Completed;
                    }
                    self.transfer_line = Some(format!(
                        "传输完成: {} ({elapsed_ms} ms)",
                        fmt_bytes(total_bytes)
                    ));
                }
                TransferEvent::Cancelled { transfer_id } => {
                    if let Some(rec) = self.sftp_transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.status = TransferItemStatus::Cancelled;
                    }
                    self.transfer_line = Some("传输已取消".to_owned());
                }
                TransferEvent::Failed {
                    transfer_id,
                    message,
                } => {
                    if let Some(rec) = self.sftp_transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.status = TransferItemStatus::Error;
                        rec.error = Some(message.clone());
                    }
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
                DbQueryReply::Ok { result, .. } => {
                    let row_count = if result.rows.is_empty() {
                        usize::try_from(result.affected_rows.unwrap_or(0)).unwrap_or(0)
                    } else {
                        result.rows.len()
                    };
                    let dur = result.duration_ms;
                    self.record_db_history(self.db_ui.sql_input.clone(), true, dur, row_count);
                    self.db_ui.sort_col = None;
                    self.db_ui.apply_query_result(result);
                }
                DbQueryReply::Err { error, .. } => {
                    self.record_db_history(self.db_ui.sql_input.clone(), false, 0, 0);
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
            if self.group_context_menu.is_some() {
                self.group_context_menu = None;
                cx.notify();
                return;
            }
            if self.conn_tools_menu_open {
                self.conn_tools_menu_open = false;
                cx.notify();
                return;
            }
            if self.group_rename_id.is_some() {
                self.group_rename_id = None;
                self.group_rename_draft.clear();
                self.active_field = ActiveInputField::None;
                cx.notify();
                return;
            }
            if self.conn_context_menu.is_some() {
                self.conn_context_menu = None;
                cx.notify();
                return;
            }
            if self.sftp_more_menu_open {
                self.sftp_more_menu_open = false;
                cx.notify();
                return;
            }
            if self.sftp_dir_sync_modal.is_some() {
                self.sftp_dir_sync_modal = None;
                cx.notify();
                return;
            }
            if self.sftp_context_menu.is_some() {
                self.sftp_context_menu = None;
                cx.notify();
                return;
            }
            if self.sftp_props_modal.is_some() {
                self.sftp_props_modal = None;
                cx.notify();
                return;
            }
            if self.sftp_path_editing {
                self.sftp_path_editing = false;
                self.active_field = ActiveInputField::None;
                cx.notify();
                return;
            }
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
                    let cd_candidate = sess.pwd_tracker.feed_user_input(&bytes);
                    sess.terminal.reset_scroll();
                    self.backend
                        .write_ssh(sess.session_id.clone(), bytes.clone());
                    if let Some(candidate) = cd_candidate
                        && sess.sftp_follow_cwd
                        && self.dock_panel == DockPanel::Sftp
                    {
                        self.backend
                            .sftp_follow_to_path(sess.session_id.clone(), &candidate);
                    }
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
        let cd_candidate = self.sessions[target_idx]
            .pwd_tracker
            .feed_user_input(&bytes);
        let follow = self.sessions[target_idx].sftp_follow_cwd;
        let sftp_initialized = !self.sessions[target_idx].sftp_dir.is_empty();
        self.sessions[target_idx].terminal.reset_scroll();
        self.backend.write_ssh(sid.clone(), bytes);
        if let Some(candidate) = cd_candidate
            && follow
            && (self.dock_panel == DockPanel::Sftp || sftp_initialized)
        {
            self.backend.sftp_follow_to_path(sid, &candidate);
        }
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
            if self.active_field == ActiveInputField::DbTableFilter {
                self.apply_db_table_filter();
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
            if self.active_field == ActiveInputField::SftpPathInput {
                let target = self.sftp_path_draft.trim().to_owned();
                self.sftp_path_editing = false;
                self.active_field = ActiveInputField::None;
                if !target.is_empty()
                    && let Some(idx) = self.active_session_idx
                {
                    let sid = self.sessions[idx].session_id.clone();
                    self.backend.load_sftp_path_chain(sid, target);
                }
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
            if self.active_field == ActiveInputField::GroupRename {
                self.submit_group_rename();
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
            ActiveInputField::GroupRename => Some(&mut self.group_rename_draft),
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
                SftpInlineOp::Rename { value, .. } => value,
            }),
            ActiveInputField::SftpPathInput => Some(&mut self.sftp_path_draft),
            ActiveInputField::SftpFilter => Some(&mut self.sftp_filter_query),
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
            ActiveInputField::DbNavSearch => Some(&mut self.db_ui.nav_search),
            ActiveInputField::DbTableFilter => Some(&mut self.db_ui.table_filter),
            ActiveInputField::DbResultFilter => Some(&mut self.db_ui.result_filter),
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

    pub(crate) fn sftp_query_terminal_cwd(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if sess.disconnected {
            "终端已断开，无法查询目录".clone_into(&mut self.status_line);
            return;
        }
        let sid = sess.session_id.clone();
        let cmd = sess.pwd_tracker.start_pwd_probe();
        "正在查询终端当前目录…".clone_into(&mut self.status_line);
        self.backend.write_ssh(sid, Bytes::from(cmd.into_bytes()));
    }

    pub(crate) fn sftp_locate_terminal_cwd(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get(idx) else {
            return;
        };
        let sid = sess.session_id.clone();
        let tracked = sess.pwd_tracker.current_pwd().map(str::to_owned);
        let home = sess.pwd_tracker.home_path().map(str::to_owned);
        let should_probe =
            !sess.disconnected && (tracked.is_none() || (tracked == home && sess.sftp_dir == home.clone().unwrap_or_default()));
        if should_probe {
            self.sftp_query_terminal_cwd(idx);
        }
        "正在定位终端当前目录…".clone_into(&mut self.status_line);
        self.backend.sftp_locate_cwd(sid, tracked);
    }

    pub(crate) fn sftp_refresh_tree(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get(idx) else {
            return;
        };
        let sid = sess.session_id.clone();
        let cur_dir = if sess.sftp_dir.is_empty() {
            "/".to_owned()
        } else {
            sess.sftp_dir.clone()
        };
        let expanded = sess.sftp_expanded.clone();
        "正在刷新目录…".clone_into(&mut self.status_line);
        self.backend.refresh_sftp_tree(sid, cur_dir, expanded);
    }

    pub(crate) fn open_new_conn_modal(&mut self) {
        let default_group = match self.group_filter {
            GroupFilter::Group(i) => self.groups.get(i).map(|g| g.id.clone()),
            _ => None,
        };
        self.conn_modal = ConnectionModal {
            open: true,
            port: "22".to_owned(),
            username: "root".to_owned(),
            group_id: default_group,
            ..ConnectionModal::default()
        };
        self.active_field = ActiveInputField::ModalName;
    }

    pub(crate) fn open_edit_conn_modal(&mut self, conn: &Connection) {
        self.conn_modal = ConnectionModal {
            open: true,
            editing_id: Some(conn.profile.id.clone()),
            name: conn.profile.name.clone(),
            host: conn.profile.host.clone(),
            port: conn.profile.port.to_string(),
            username: conn.profile.username.clone(),
            password: String::new(),
            private_key: String::new(),
            group_id: conn.group.clone(),
            color_tag: conn.color_tag.clone().unwrap_or_default(),
            note: conn.note.clone().unwrap_or_default(),
        };
        self.active_field = ActiveInputField::ModalName;
    }

    pub(crate) fn move_connection_to_group(&mut self, conn_id: &str, group_id: Option<String>) {
        let Some(mut conn) = self
            .connections
            .iter()
            .find(|c| c.profile.id == conn_id)
            .cloned()
        else {
            return;
        };
        conn.group = group_id;
        if self.backend.save_connection(&conn).is_ok() {
            self.connections = self.backend.list_connections();
            self.status_line = format!("已更新连接 {} 的分组", conn.profile.name);
        }
    }

    pub(crate) fn toggle_conn_selection(
        &mut self,
        conn_id: String,
        ctrl: bool,
        shift: bool,
        visible_ids: &[String],
    ) {
        if shift && let Some(anchor) = self.conn_last_selected_id.as_deref() {
            let a = visible_ids.iter().position(|id| id == anchor);
            let b = visible_ids.iter().position(|id| id == &conn_id);
            if let (Some(ia), Some(ib)) = (a, b) {
                let (from, to) = if ia <= ib { (ia, ib) } else { (ib, ia) };
                for id in &visible_ids[from..=to] {
                    if !self.conn_selected_ids.contains(id) {
                        self.conn_selected_ids.push(id.clone());
                    }
                }
                self.conn_last_selected_id = Some(conn_id);
                return;
            }
        }
        if ctrl || !self.conn_selected_ids.is_empty() {
            if let Some(pos) = self.conn_selected_ids.iter().position(|id| id == &conn_id) {
                self.conn_selected_ids.remove(pos);
            } else {
                self.conn_selected_ids.push(conn_id.clone());
            }
        } else {
            self.conn_selected_ids.push(conn_id.clone());
        }
        self.conn_last_selected_id = Some(conn_id);
    }

    pub(crate) fn connect_selected_connections(&mut self) {
        let ids = std::mem::take(&mut self.conn_selected_ids);
        self.conn_last_selected_id = None;
        let count = ids.len();
        for id in ids {
            self.backend.connect_saved(id, 120, 36);
        }
        if count > 0 {
            self.status_line = format!("正在连接 {count} 台主机…");
        }
    }

    pub(crate) fn test_selected_connections(&mut self) {
        let ids = self.conn_selected_ids.clone();
        let count = ids.len();
        for id in ids {
            self.conn_test_badges
                .insert(id.clone(), ConnTestBadge::Testing);
            self.backend.test_saved_connection(id);
        }
        if count > 0 {
            self.status_line = format!("正在批量测试 {count} 台主机…");
        }
    }

    pub(crate) fn duplicate_connection(&mut self, conn: &Connection) {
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
        self.backend
            .save_ai_history(&self.ai_active_thread_id, &items);
        let thread_pairs: Vec<(String, String)> = self
            .ai_threads
            .iter()
            .map(|t| (t.id.clone(), t.title.clone()))
            .collect();
        self.backend.save_ai_threads(&thread_pairs);
    }

    pub(crate) fn new_ai_thread(&mut self) {
        if let Some(req_id) = self.ai_active_request_id.take() {
            self.backend.abort_ai_stream(&req_id);
        }
        self.persist_ai_history();
        let id = format!("thread-{}", Uuid::new_v4());
        let title = format!("新对话 {}", self.ai_threads.len() + 1);
        self.ai_threads.insert(
            0,
            AiThreadSummary {
                id: id.clone(),
                title,
            },
        );
        self.ai_active_thread_id = id;
        self.ai_messages.clear();
        self.ai_show_threads = false;
        self.ai_confirm_exec_key = None;
        self.persist_ai_history();
    }

    pub(crate) fn switch_ai_thread(&mut self, thread_id: String) {
        if thread_id == self.ai_active_thread_id {
            self.ai_show_threads = false;
            return;
        }
        if let Some(req_id) = self.ai_active_request_id.take() {
            self.backend.abort_ai_stream(&req_id);
        }
        self.persist_ai_history();
        self.ai_active_thread_id = thread_id;
        self.ai_messages = self
            .backend
            .load_ai_history(&self.ai_active_thread_id)
            .into_iter()
            .map(|(role, content, reasoning)| AiChatBubble {
                role,
                content,
                reasoning,
                reasoning_expanded: false,
                usage: None,
                streaming: false,
            })
            .collect();
        self.ai_show_threads = false;
        self.ai_confirm_exec_key = None;
    }

    pub(crate) fn delete_ai_thread(&mut self, thread_id: &str) {
        self.ai_threads.retain(|t| t.id != thread_id);
        self.backend.save_ai_history(thread_id, &[]);
        if self.ai_threads.is_empty() {
            self.ai_threads.push(AiThreadSummary {
                id: "global".to_owned(),
                title: "默认对话".to_owned(),
            });
        }
        if self.ai_active_thread_id == thread_id {
            let next_id = self.ai_threads[0].id.clone();
            self.ai_active_thread_id = next_id;
            self.ai_messages = self
                .backend
                .load_ai_history(&self.ai_active_thread_id)
                .into_iter()
                .map(|(role, content, reasoning)| AiChatBubble {
                    role,
                    content,
                    reasoning,
                    reasoning_expanded: false,
                    usage: None,
                    streaming: false,
                })
                .collect();
        }
        self.persist_ai_history();
    }

    pub(crate) fn send_quick_ai_prompt(&mut self, prompt: &str) {
        prompt.clone_into(&mut self.ai_prompt);
        self.submit_ai_prompt();
    }

    pub(crate) fn regenerate_last_ai_reply(&mut self) {
        if self.ai_active_request_id.is_some() {
            return;
        }
        if self
            .ai_messages
            .last()
            .is_some_and(|m| m.role == AiRole::Assistant)
        {
            self.ai_messages.pop();
        }
        let history: Vec<AiMessage> = self
            .ai_messages
            .iter()
            .map(|m| AiMessage {
                role: m.role,
                content: m.content.clone(),
            })
            .collect();
        if history.is_empty() {
            return;
        }
        self.ai_messages.push(AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            reasoning_expanded: false,
            usage: None,
            streaming: true,
        });
        let req_id = format!("ai-{}", Uuid::new_v4());
        self.ai_active_request_id = Some(req_id.clone());
        self.backend
            .send_ai_stream(req_id, self.ai_profile.clone(), history);
    }

    pub(crate) fn close_dock_panel(&mut self) {
        self.dock_panel = DockPanel::None;
    }

    pub(crate) fn open_ai_workspace_from_connections(&mut self) {
        self.dock_panel = DockPanel::Ai;
        if self.active_session_idx.is_some() {
            self.home_active = false;
        } else {
            self.ai_show_config = false;
            "请先打开一个 SSH 会话以使用连接 AI 助手".clone_into(&mut self.status_line);
        }
    }

    pub(crate) fn submit_new_group(&mut self) {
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
            parent_id: self.new_group_parent_id.take(),
        };
        if self.backend.save_group(&group).is_ok() {
            self.groups = self.backend.list_groups();
            self.status_line = format!("已新建分组 {name}");
        }
        self.new_group_name.clear();
        self.new_group_open = false;
        self.active_field = ActiveInputField::None;
    }

    pub(crate) fn submit_group_rename(&mut self) {
        let Some(gid) = self.group_rename_id.take() else {
            return;
        };
        let new_name = self.group_rename_draft.trim().to_owned();
        self.group_rename_draft.clear();
        self.active_field = ActiveInputField::None;
        if new_name.is_empty() {
            return;
        }
        if let Some(mut g) = self.groups.iter().find(|g| g.id == gid).cloned() {
            g.name.clone_from(&new_name);
            if self.backend.save_group(&g).is_ok() {
                self.groups = self.backend.list_groups();
                self.status_line = format!("已重命名分组为 {new_name}");
            }
        }
    }

    pub(crate) fn set_default_group(&mut self, group_id: &str) {
        let mut changed = false;
        for mut g in self.groups.clone() {
            let want = g.id == group_id;
            if g.is_default != want {
                g.is_default = want;
                if self.backend.save_group(&g).is_ok() {
                    changed = true;
                }
            }
        }
        if changed {
            self.groups = self.backend.list_groups();
            "已更新默认分组".clone_into(&mut self.status_line);
        }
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
        // Auto-title active thread from the first user message.
        if self.ai_messages.is_empty()
            && let Some(t) = self
                .ai_threads
                .iter_mut()
                .find(|t| t.id == self.ai_active_thread_id)
        {
            let short: String = prompt.chars().take(18).collect();
            if !short.is_empty() {
                t.title = short;
            }
        }
        self.ai_messages.push(AiChatBubble {
            role: AiRole::User,
            content: prompt,
            reasoning: String::new(),
            reasoning_expanded: false,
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
            reasoning_expanded: false,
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
            id: self
                .db_ui
                .modal
                .editing_id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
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
                self.db_ui.modal.editing_id = None;
                self.active_field = ActiveInputField::None;
                self.status_line = format!("已保存数据库连接 {name}");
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

    pub(crate) fn sftp_select_dir(&mut self, idx: usize, sid: SessionId, path: &str) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let norm = if path.trim_end_matches('/').is_empty() {
            "/".to_owned()
        } else {
            path.trim_end_matches('/').to_owned()
        };
        sess.sftp_dir.clone_from(&norm);
        if norm != "/" && !sess.sftp_expanded.contains(&norm) {
            sess.sftp_expanded.push(norm.clone());
        }
        if let Some(cached) = sess.sftp_tree_cache.get(&norm) {
            sess.sftp_entries = cached.clone();
        }
        self.backend.load_sftp_tree_dir(sid, norm);
    }

    pub(crate) fn sftp_collapse_other_dirs(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let cur = sess.sftp_dir.trim_end_matches('/');
        let mut keep = Vec::new();
        if !cur.is_empty() {
            let mut acc = String::new();
            for seg in cur.split('/').filter(|s| !s.is_empty()) {
                acc.push('/');
                acc.push_str(seg);
                keep.push(acc.clone());
            }
        }
        sess.sftp_expanded = keep;
        "已收起其他目录".clone_into(&mut self.status_line);
    }

    pub(crate) fn sftp_toggle_file_select(
        &mut self,
        idx: usize,
        entry: SftpEntry,
        shift: bool,
        visible_files: &[SftpEntry],
    ) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if shift && let Some(anchor) = sess.sftp_last_clicked.as_deref() {
            let a = visible_files.iter().position(|f| f.path == anchor);
            let b = visible_files.iter().position(|f| f.path == entry.path);
            if let (Some(ia), Some(ib)) = (a, b) {
                let (from, to) = if ia <= ib { (ia, ib) } else { (ib, ia) };
                for item in &visible_files[from..=to] {
                    if !sess.sftp_selected_files.iter().any(|s| s.path == item.path) {
                        sess.sftp_selected_files.push(item.clone());
                    }
                }
                sess.sftp_last_clicked = Some(entry.path);
                return;
            }
        }
        if let Some(pos) = sess
            .sftp_selected_files
            .iter()
            .position(|s| s.path == entry.path)
        {
            sess.sftp_selected_files.remove(pos);
        } else {
            sess.sftp_selected_files.push(entry.clone());
        }
        sess.sftp_last_clicked = Some(entry.path);
    }

    pub(crate) fn sftp_clear_selection(&mut self, idx: usize) {
        if let Some(sess) = self.sessions.get_mut(idx) {
            sess.sftp_selected_files.clear();
            sess.sftp_last_clicked = None;
        }
    }

    pub(crate) fn sftp_download_selected(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let sid = sess.session_id.clone();
        let files = std::mem::take(&mut sess.sftp_selected_files);
        let count = files.len();
        for f in files {
            self.backend.download_sftp_file(sid.clone(), f.path);
        }
        if count > 0 {
            self.status_line = format!("已加入 {count} 个下载任务");
        }
    }

    pub(crate) fn sftp_delete_selected(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let sid = sess.session_id.clone();
        let files = std::mem::take(&mut sess.sftp_selected_files);
        let count = files.len();
        for f in files {
            let parent = f
                .path
                .rsplit_once('/')
                .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p })
                .to_owned();
            self.backend
                .sftp_delete(sid.clone(), parent, f.path, f.is_dir);
        }
        if count > 0 {
            self.status_line = format!("正在删除 {count} 个文件…");
        }
    }

    pub(crate) fn sftp_open_file_default(&mut self, sid: SessionId, entry: SftpEntry) {
        let lower = entry.name.to_lowercase();
        let is_binary = [
            ".zip", ".7z", ".rar", ".tar", ".tgz", ".gz", ".bz2", ".xz", ".png", ".jpg", ".jpeg",
            ".gif", ".webp", ".ico", ".bmp", ".pdf", ".exe", ".dll", ".so", ".bin", ".mp4", ".mp3",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext));
        if is_binary || entry.size > 2 * 1024 * 1024 {
            self.backend.download_sftp_file(sid, entry.path);
            self.status_line = format!("正在下载 {}", entry.name);
        } else {
            self.backend.sftp_open_editor(sid, entry.path);
        }
    }

    pub(crate) fn toggle_sftp_bookmark(&mut self, idx: usize, dir: &str) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if let Some(pos) = sess.sftp_bookmarks.iter().position(|b| b == dir) {
            sess.sftp_bookmarks.remove(pos);
            self.status_line = format!("已移除书签：{dir}");
        } else {
            sess.sftp_bookmarks.push(dir.to_owned());
            self.status_line = format!("已收藏目录：{dir}");
        }
        self.backend
            .save_sftp_bookmarks(&sess.connection_id, &sess.sftp_bookmarks);
    }

    pub(crate) fn toggle_sftp_tree_dir(&mut self, idx: usize, sid: SessionId, path: String) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if let Some(pos) = sess.sftp_expanded.iter().position(|p| p == &path) {
            sess.sftp_expanded.remove(pos);
        } else {
            sess.sftp_expanded.push(path.clone());
            self.backend.load_sftp_tree_dir(sid, path);
        }
    }

    pub(crate) fn open_sftp_rename(&mut self, path: String, current_name: String) {
        self.sftp_inline_op = Some(SftpInlineOp::Rename {
            path,
            value: current_name,
        });
        self.active_field = ActiveInputField::SftpInlineAction;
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

    pub(crate) fn commit_new_connection(&mut self) {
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
                        if this.dock_panel == DockPanel::Sftp
                            && let Some(sess) = this.sessions.get(idx)
                            && sess.sftp_follow_cwd
                            && let Some(pwd) = sess.pwd_tracker.current_pwd().map(str::to_owned)
                            && sess.sftp_dir != pwd
                        {
                            this.backend
                                .sftp_follow_to_path(sess.session_id.clone(), &pwd);
                        }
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
                            .tooltip(make_tooltip("关闭标签"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("新建 SSH 连接"))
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("连接管理首页"))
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("快捷键 (Ctrl+/)"))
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("资源占用"))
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("设置 (Ctrl+,)"))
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

        for (idx, (mode, label, icon_path, tip)) in [
            (AppMode::Ssh, "SSH", "icons/terminal.svg", "SSH 终端与连接"),
            (AppMode::Database, "DB", "icons/database.svg", "数据库工作台"),
            (AppMode::Mcp, "MCP", "icons/plug.svg", "MCP 服务"),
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
                .tooltip(make_tooltip(tip))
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

    pub(crate) fn render_group_row(
        &self,
        label: &str,
        count: usize,
        filter: GroupFilter,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.group_filter == filter;
        let label_owned = label.to_owned();
        let filter_click = filter;
        div()
            .id(SharedString::from(format!("grp-{label}")))
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.0))
            .px(px(9.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(bg_active_pill()).child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(px(3.0))
                        .rounded(px(2.0))
                        .bg(accent()),
                )
            })
            .hover(|s| s.bg(bg_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.group_filter = filter_click.clone();
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.0))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("AI 助手"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("SFTP 文件管理"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sessions[idx].docker_selected = false;
                        this.dock_panel = if sftp_on {
                            DockPanel::None
                        } else {
                            DockPanel::Sftp
                        };
                        if this.dock_panel == DockPanel::Sftp {
                            let target = this
                                .sessions
                                .get(idx)
                                .and_then(|s| {
                                    if s.sftp_follow_cwd {
                                        s.pwd_tracker.current_pwd().map(str::to_owned)
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or_else(|| sftp_dir_cur.clone());
                            this.backend.load_sftp_path_chain(sid_sftp.clone(), target);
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("系统监控"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("批量命令"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("同步输入"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("命令片段"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("Docker 容器管理"))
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
            let drawer_w = match self.dock_panel {
                DockPanel::Ai => 340.0,
                DockPanel::Sftp => 315.0,
                _ => 290.0,
            };
            let content = match self.dock_panel {
                DockPanel::Ai => self.render_ai_drawer(cx).into_any_element(),
                DockPanel::Sftp => self.render_sftp_sidebar(idx, cx).into_any_element(),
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("新建同主机终端"))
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
                            .hover(|s| s.bg(bg_active_pill()).text_color(text_primary()))
                            .tooltip(make_tooltip("缩小字体"))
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
                            .hover(|s| s.bg(bg_active_pill()).text_color(text_primary()))
                            .tooltip(make_tooltip("放大字体"))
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
                            .hover(|s| s.bg(bg_active_pill()).text_color(text_primary()))
                            .tooltip(make_tooltip(if is_split { "退出分屏" } else { "垂直分屏" }))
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
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("终端搜索 (Ctrl+F)"))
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
                            .hover(|s| s.bg(bg_active_pill()).text_color(text_primary()))
                            .tooltip(make_tooltip("清屏"))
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
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("关闭搜索 (Esc)"))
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
    pub(crate) fn render_sftp_inline_bars(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let inline_op_bar = if let Some(op) = &self.sftp_inline_op {
            let (tag, value) = match op {
                SftpInlineOp::Rename { value, .. } => ("重命名", value.as_str()),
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

        if let Some(m) = mkdir_bar {
            out.push(m);
        }
        if let Some(i) = inline_op_bar {
            out.push(i);
        }
        out
    }
}

impl Render for LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace_content = if self.show_settings {
            self.render_settings_page(cx).into_any_element()
        } else {
            match self.app_mode {
                AppMode::Ssh if self.home_active || self.active_session_idx.is_none() => {
                    self.render_connections_home_v2(cx).into_any_element()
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
        if let Some(props) = &self.sftp_props_modal {
            root = root.child(Self::render_sftp_properties_modal(props, cx));
        }
        if let Some(sync) = &self.sftp_dir_sync_modal {
            root = root.child(Self::render_sftp_dir_sync_modal(sync, cx));
        }
        if let Some(ctx_target) = &self.sftp_context_menu {
            root = root.child(self.render_sftp_context_menu(ctx_target, cx));
        }
        if let Some(gmenu) = &self.group_context_menu {
            root = root.child(Self::render_group_context_menu(gmenu, cx));
        }
        if let Some(menu) = &self.conn_context_menu {
            root = root.child(self.render_conn_context_menu(menu, cx));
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

pub(crate) fn fmt_bytes(bytes: u64) -> String {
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
