#[path = "terminal_input.rs"]
mod terminal_input;
use crate::backend::{
    AiChatSegment, AiKnowledgeDoc, AiKnowledgeMode, AiProviderProfile, AiTargetHost,
    AiToolPermission, AiToolRunStatus, AppPreferences, GpuiBackend, LoadedAiMessage,
    PendingHostKey, SftpLoadSource, UiEvent,
};
use crate::inputs::InputId;
use crate::pwd_tracker::TerminalPwdTracker;
use crate::terminal::{GpuiTerminal, translate_gpui_key};
use crate::theme::{
    accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, set_theme_by_id, success, text_primary,
    text_secondary,
};
use crate::ui::spx;
use crate::ui::{IconButton, TextInput, WorkspaceToolUi as _, make_tooltip, metrics};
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
    Subscription, Window, WindowControlArea, canvas, div, prelude::*, px, rgb, svg,
};
use lc_ai::{AiMessage, AiRole, AiStreamEvent};
use lc_db::DbConnectionConfig;
use lc_docker::{DockerAvailability, DockerContainerSummary, DockerExecEvent, DockerLogEvent};
use lc_mcp::McpServerStatus;
use lc_protocol::{
    Connection, Group, KnownHostEntry, SessionId, SftpEntry, SshConnectProfile, TransferEvent,
};
use lc_ssh::{MonitorData, SftpEditorSaveResult};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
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

#[derive(Debug, Clone, Copy)]
struct TabContextMenu {
    session_idx: usize,
    is_host_tab: bool,
    pos: gpui::Point<gpui::Pixels>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DockPanel {
    None,
    Ai,
    Sftp,
    Monitor,
    Batch,
    Snippets,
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
pub(crate) enum SftpInlineOp {
    Rename {
        session_id: SessionId,
        parent_dir: String,
        path: String,
        value: String,
    },
}

pub(crate) struct SftpEditorModal {
    pub(crate) session_id: SessionId,
    pub(crate) path: String,
    pub(crate) content: String,
    pub(crate) revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockerStateFilter {
    All,
    Running,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockerDetailTab {
    Overview,
    Logs,
    Terminal,
    Inspect,
}

pub(crate) struct DockerLogPane {
    pub(crate) container_id: String,
    pub(crate) stream_id: String,
    pub(crate) lines: Vec<String>,
}

pub(crate) struct DockerExecPane {
    pub(crate) container_id: String,
    pub(crate) terminal_id: String,
    pub(crate) terminal: GpuiTerminal,
}

pub(crate) struct SftpConflictModal {
    pub(crate) session_id: SessionId,
    pub(crate) remote_path: String,
    pub(crate) download_dir: std::path::PathBuf,
    pub(crate) file_name: String,
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct OpenSession {
    pub(crate) session_id: SessionId,
    pub(crate) connection_id: String,
    pub(crate) tab_number: usize,
    pub(crate) title: String,
    pub(crate) terminal: GpuiTerminal,
    pub(crate) pwd_tracker: TerminalPwdTracker,
    pub(crate) disconnected: bool,
    pub(crate) disconnect_reason: Option<String>,
    pub(crate) reconnect_attempt: u8,
    pub(crate) auto_reconnecting: bool,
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
    pub(crate) docker_selected: bool,
    pub(crate) docker_avail: Option<DockerAvailability>,
    pub(crate) docker_containers: Vec<DockerContainerSummary>,
    pub(crate) docker_filter: DockerStateFilter,
    pub(crate) docker_selected_id: Option<String>,
    pub(crate) docker_detail_tab: DockerDetailTab,
    pub(crate) docker_inspect: Option<lc_docker::DockerContainerInspectResult>,
    pub(crate) docker_inspect_loading: bool,
    pub(crate) docker_inspect_error: Option<String>,
    pub(crate) docker_log_tail: u32,
    pub(crate) docker_log_follow: bool,
    pub(crate) docker_exec_shell: lc_docker::DockerExecShell,
    pub(crate) docker_logs: Option<DockerLogPane>,
    pub(crate) docker_exec: Option<DockerExecPane>,
}

impl OpenSession {
    fn search_terminal(&self) -> Option<&GpuiTerminal> {
        if self.docker_selected {
            self.docker_exec.as_ref().map(|exec| &exec.terminal)
        } else {
            Some(&self.terminal)
        }
    }

    fn search_terminal_mut(&mut self) -> Option<&mut GpuiTerminal> {
        if self.docker_selected {
            self.docker_exec.as_mut().map(|exec| &mut exec.terminal)
        } else {
            Some(&mut self.terminal)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AiTaskFloatEdge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AiTaskFloatDrag {
    pub(crate) start_mouse: gpui::Point<gpui::Pixels>,
    pub(crate) start_left: f32,
    pub(crate) start_top: f32,
    pub(crate) current_left: f32,
    pub(crate) current_top: f32,
    pub(crate) active: bool,
}

pub(crate) struct PendingSftpOutDrag {
    pub(crate) session_idx: usize,
    pub(crate) session_id: SessionId,
    pub(crate) anchor: gpui::Point<gpui::Pixels>,
    pub(crate) entries: Vec<SftpEntry>,
    pub(crate) click_toggle: Option<(SftpEntry, bool, Arc<Vec<SftpEntry>>)>,
}

#[derive(Debug, Clone)]
pub(crate) struct AiTextSelection {
    pub(crate) block_key: u64,
    pub(crate) text: gpui::SharedString,
    pub(crate) anchor: usize,
    pub(crate) head: usize,
    pub(crate) dragging: bool,
}

impl AiTextSelection {
    pub(crate) fn range(&self) -> Option<std::ops::Range<usize>> {
        let len = self.text.len();
        let a = self.anchor.min(len);
        let b = self.head.min(len);
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start >= end || !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return None;
        }
        Some(start..end)
    }

    pub(crate) fn selected_text(&self) -> Option<&str> {
        self.range().map(|r| &self.text[r])
    }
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
    pub(crate) x11_forwarding: bool,
    pub(crate) x11_mode: lc_protocol::X11Mode,
    pub(crate) x11_display: u16,
}

#[allow(clippy::struct_excessive_bools)]
pub struct LiteConnectGpuiApp {
    pub(crate) backend: Arc<GpuiBackend>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) app_mode: AppMode,
    pub(crate) home_active: bool,
    pub(crate) show_settings: bool,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) show_shortcuts: bool,
    pub(crate) show_resources_popup: bool,
    pub(crate) quick_connect: Option<crate::quick_connect::QuickConnect>,
    pub(crate) jump_open: bool,
    pub(crate) jump_query: String,
    pub(crate) prefs: AppPreferences,
    pub(crate) known_hosts: Vec<KnownHostEntry>,
    pub(crate) group_filter: GroupFilter,
    pub(crate) search_query: String,
    pub(crate) group_search_query: String,
    pub(crate) inputs: HashMap<InputId, Entity<TextInput>>,
    input_subs: Vec<Subscription>,
    pub(crate) collapsed_group_ids: HashSet<String>,
    pub(crate) group_rename_id: Option<String>,
    pub(crate) group_rename_draft: String,
    pub(crate) new_group_open: bool,
    pub(crate) new_group_name: String,
    pub(crate) new_group_parent_id: Option<String>,
    pub(crate) group_context_menu: Option<GroupContextMenu>,
    pub(crate) conn_tools_menu_open: bool,
    pub(crate) conn_tag_dropdown_open: bool,
    pub(crate) conn_sort_dropdown_open: bool,
    pub(crate) connections: Vec<Connection>,
    pub(crate) groups: Vec<Group>,
    pub(crate) conn_sort_mode: ConnSortMode,
    pub(crate) conn_color_filter: Option<String>,
    pub(crate) conn_cursor: Option<String>,
    pub(crate) conn_scroll: gpui::ScrollHandle,
    pub(crate) group_panel_scroll: gpui::ScrollHandle,
    pub(crate) settings_scroll: gpui::ScrollHandle,
    pub(crate) docker_list_scroll: gpui::ScrollHandle,
    pub(crate) docker_logs_scroll: gpui::UniformListScrollHandle,
    pub(crate) docker_overview_scroll: gpui::ScrollHandle,
    pub(crate) docker_inspect_scroll: gpui::ScrollHandle,
    pub(crate) docker_search_query: String,
    pub(crate) conn_compact: bool,
    pub(crate) conn_selected_ids: Vec<String>,
    pub(crate) conn_last_selected_id: Option<String>,
    pub(crate) conn_context_menu: Option<ConnContextMenu>,
    pub(crate) term_context_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    host_tabs: crate::host_tabs::HostTabs,
    host_scroll: gpui::ScrollHandle,
    terminal_scroll: gpui::ScrollHandle,
    pub(crate) sessions: Vec<OpenSession>,
    pub(crate) active_session_idx: Option<usize>,
    split_secondary_idx: Option<usize>,
    split_focus_secondary: bool,
    split_mode: crate::ui::SplitMode,
    split_secondary_side: crate::ui::SplitSide,
    split_ratio: f32,
    terminal_area_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    tab_split_drag: Option<crate::ui::TabSplitDrag>,
    suppress_next_tab_click: bool,
    pub(crate) resize_drag: Option<crate::ui::ResizeDrag>,
    ssh_drawer_widths: HashMap<DockPanel, f32>,
    pub(crate) db_nav_width: f32,
    left_dock_panel: DockPanel,
    right_dock_panel: DockPanel,
    workspace_layout: crate::ui::WorkspaceDockLayout,
    tool_drag: Option<crate::ui::ToolDragState>,
    suppress_next_tool_click: bool,
    tool_context_menu: Option<crate::ui::ToolContextMenu>,
    tab_context_menu: Option<TabContextMenu>,
    ssh_workspace_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub(crate) conn_drag: Option<crate::ui::ConnDragState>,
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
    pub(crate) term_search_open: bool,
    pub(crate) term_search_query: String,
    term_search_hits: Vec<crate::terminal::SearchHit>,
    term_search_task: Option<gpui::Task<()>>,
    pub(crate) sftp_scroll: gpui::ScrollHandle,
    term_search_idx: usize,
    // Per-connection test results
    pub(crate) conn_test_badges: HashMap<String, ConnTestBadge>,
    // AI sidebar & standalone workspace state
    pub(crate) ai_profile: AiProviderProfile,
    pub(crate) ai_show_config: bool,
    pub(crate) ai_reveal_key: bool,
    pub(crate) ai_confirm_exec_key: Option<String>,
    pub(crate) ai_threads: Vec<AiThreadSummary>,
    pub(crate) ai_active_scope_id: String,
    pub(crate) ai_active_thread_id: String,
    pub(crate) ai_show_archived: bool,
    pub(crate) ai_show_threads: bool,
    pub(crate) ai_show_model_picker: bool,
    pub(crate) ai_discovered_models: Vec<String>,
    pub(crate) ai_provider_groups: Vec<crate::backend::AiProviderGroup>,
    pub(crate) ai_messages: Vec<AiChatBubble>,
    pub(crate) ai_prompt: String,
    pub(crate) ai_active_request_id: Option<String>,
    pub(crate) ai_active_target_cids: std::collections::HashSet<String>,
    pub(crate) ai_active_target_sids: std::collections::HashSet<SessionId>,
    pub(crate) ai_bg_jobs: Vec<lc_mcp::McpJobSummary>,
    pub(crate) ai_task_expanded_jobs: std::collections::HashSet<String>,
    pub(crate) ai_task_job_details: HashMap<String, lc_mcp::McpJobDetail>,
    pub(crate) ai_task_panel_open: bool,
    pub(crate) ai_task_float_x_ratio: f32,
    pub(crate) ai_task_float_y_ratio: f32,
    pub(crate) ai_task_float_tucked: Option<AiTaskFloatEdge>,
    pub(crate) ai_task_float_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub(crate) ai_task_float_drag: Option<AiTaskFloatDrag>,
    pub(crate) suppress_next_task_click: bool,
    pub(crate) ai_text_selection: Option<AiTextSelection>,
    pub(crate) sftp_out_drag: Option<PendingSftpOutDrag>,
    pub(crate) suppress_next_sftp_dir_click: bool,
    pub(crate) ai_bg_wake_count: u8,
    pub(crate) ai_workspace_open: bool,
    pub(crate) ai_workspace_active: bool,
    pub(crate) ai_workspace_hosts: Vec<String>,
    pub(crate) ai_host_picker_open: bool,
    pub(crate) ai_connected_hosts: HashMap<String, bool>,
    pub(crate) ai_tool_permission: AiToolPermission,
    pub(crate) ai_knowledge_open: bool,
    pub(crate) ai_knowledge_host_id: Option<String>,
    pub(crate) ai_knowledge_mode: AiKnowledgeMode,
    pub(crate) ai_knowledge_docs: Vec<AiKnowledgeDoc>,
    pub(crate) ai_knowledge_total_count: usize,
    pub(crate) ai_knowledge_selected_id: Option<String>,
    pub(crate) ai_knowledge_title_draft: String,
    pub(crate) ai_knowledge_content_draft: String,
    pub(crate) ai_knowledge_always_include: bool,
    pub(crate) ai_knowledge_editing: bool,
    pub(crate) ai_knowledge_history_open: bool,
    pub(crate) ai_knowledge_preview_scroll: gpui::ScrollHandle,
    pub(crate) ai_knowledge_list_scroll: gpui::ScrollHandle,
    pub(crate) ai_usage_popover_msg: Option<usize>,
    pub(crate) ai_history_limit: usize,
    pub(crate) ai_threads_scroll: gpui::ScrollHandle,
    pub(crate) ai_ws_list: gpui::ListState,
    pub(crate) ai_drawer_list: gpui::ListState,
    // Database workbench state
    pub(crate) db_ui: DbWorkbenchState,
    // SFTP full sidebar state (tree, path bar, bookmarks, transfers, context menu, properties)
    pub(crate) sftp_tab: SftpSidebarTab,
    pub(crate) sftp_transfer_dir: TransferDirFilter,
    pub(crate) sftp_transfer_status: TransferStatusFilter,
    pub(crate) sftp_transfers: Vec<TransferRecord>,
    pub(crate) sftp_transfers_unseen: usize,
    pub(crate) sftp_transfers_unseen_error: bool,
    pub(crate) sftp_search_open: bool,
    pub(crate) sftp_filter_query: String,
    pub(crate) sftp_path_editing: bool,
    pub(crate) sftp_path_draft: String,
    pub(crate) sftp_bookmarks_open: bool,
    pub(crate) sftp_more_menu_open: bool,
    pub(crate) sftp_pending_center_dir: Option<String>,
    pub(crate) sftp_pending_center_row: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    pub(crate) sftp_global_bookmarks: Vec<String>,
    pub(crate) sftp_dir_sync_modal: Option<SftpDirSyncModal>,
    pub(crate) sftp_conflict_modal: Option<SftpConflictModal>,
    /// Conflicts that arrived while `sftp_conflict_modal` was already showing
    /// (e.g. multi-select download); shown one by one.
    pub(crate) sftp_conflict_queue: std::collections::VecDeque<SftpConflictModal>,
    pub(crate) sftp_context_menu: Option<SftpContextTarget>,
    pub(crate) sftp_props_modal: Option<SftpPropertiesModal>,
    pub(crate) sftp_mkdir_open: bool,
    pub(crate) sftp_mkdir_name: String,
    pub(crate) sftp_inline_op: Option<SftpInlineOp>,
    pub(crate) sftp_editor: Option<SftpEditorModal>,
    pub(crate) mcp_status: McpServerStatus,
    pub(crate) mcp_port_draft: String,
    pub(crate) mcp_client_tab: McpClientTab,
    pub(crate) pending_host_key: Option<PendingHostKey>,
    pub(crate) conn_modal: ConnectionModal,
    pub(crate) status_line: String,
    pub(crate) toasts: Vec<crate::ui::ToastItem>,
    next_toast_id: u64,
    last_toasted_status: String,
    transfer_line: Option<String>,
    pub(crate) self_mem_bytes: u64,
    pub(crate) available_mono_fonts: Vec<crate::ui::metrics::FontOption>,
    pub(crate) available_ui_fonts: Vec<crate::ui::metrics::FontOption>,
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
        let conn_compact = prefs.compact_connections;
        set_theme_by_id(&prefs.theme);
        let known_hosts = backend.list_known_hosts();
        let connections = backend.list_connections();
        let groups = backend.list_groups();
        let sftp_global_bookmarks = backend.load_sftp_global_bookmarks();
        let snippets: Vec<SnippetEntry> = backend
            .load_snippets()
            .into_iter()
            .map(|s| SnippetEntry {
                id: s.id,
                name: s.name,
                command: s.command,
            })
            .collect();
        let ai_profile = backend.load_ai_profile();
        let ai_discovered_models = backend.load_ai_configured_models();
        let ai_provider_groups = backend.load_ai_provider_groups();
        let mut ai_threads = backend.list_ai_workspace_threads(&connections);
        let (ai_active_scope_id, ai_active_thread_id, ai_workspace_hosts, ai_messages) =
            if let Some(first) = ai_threads.iter().find(|t| !t.archived) {
                let msgs: Vec<AiChatBubble> = backend
                    .load_ai_thread_messages(&first.scope_id, &first.id)
                    .into_iter()
                    .map(|m| AiChatBubble {
                        role: m.role,
                        content: m.content,
                        reasoning: m.reasoning,
                        tool_runs: m.tool_runs,
                        segments: m.segments,
                        expanded_segments: std::collections::HashSet::new(),
                        expanded_steps: std::collections::HashSet::new(),
                        usage: m.usage,
                        streaming: false,
                    })
                    .collect();
                (
                    first.scope_id.clone(),
                    first.id.clone(),
                    first.connection_ids.clone(),
                    msgs,
                )
            } else {
                let now_ms = i64::try_from(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis(),
                )
                .unwrap_or(0);
                let tid = format!("thread-{now_ms}");
                ai_threads.push(AiThreadSummary {
                    scope_id: "global".to_owned(),
                    id: tid.clone(),
                    title: "新对话".to_owned(),
                    host_label: "通用对话".to_owned(),
                    connection_ids: Vec::new(),
                    updated_at: now_ms,
                    message_count: 0,
                    pinned: false,
                    archived: false,
                });
                ("global".to_owned(), tid, Vec::new(), Vec::new())
            };
        let ai_msg_count = ai_messages.len();
        let db_connections = backend.list_db_connections();
        let db_saved_queries = backend.load_db_saved_queries();
        let db_query_history = backend.load_db_query_history();
        let self_mem_bytes = backend.sample_self_memory_bytes();

        // Event-driven background receiver: zero polling, wakes GPUI immediately on every SSH/SFTP/Docker event.
        // Coalesce high-frequency AI streaming deltas (~40fps) so token bursts never starve UI scroll/input.
        cx.spawn(async move |this, cx| {
            const AI_STREAM_FRAME_INTERVAL: Duration = Duration::from_millis(24);
            let mut last_stream_notify = Instant::now()
                .checked_sub(AI_STREAM_FRAME_INTERVAL)
                .unwrap_or_else(Instant::now);
            let stream_dirty = Arc::new(AtomicBool::new(false));

            while let Ok(first) = ui_rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = ui_rx.try_recv() {
                    batch.push(more);
                    if batch.len() >= 64 {
                        break;
                    }
                }
                let pure_ai_stream = batch.iter().all(|ev| {
                    matches!(
                        ev,
                        UiEvent::AiStream(
                            AiStreamEvent::Delta { .. } | AiStreamEvent::Reasoning { .. }
                        )
                    )
                });
                let should_notify_now =
                    !pure_ai_stream || last_stream_notify.elapsed() >= AI_STREAM_FRAME_INTERVAL;

                let ok = this.update(cx, |app, cx| {
                    for ev in batch {
                        if matches!(
                            &ev,
                            UiEvent::DbConnected { .. }
                                | UiEvent::DbConnectFailed { .. }
                                | UiEvent::DbDatabasesLoaded { .. }
                                | UiEvent::DbTablesLoaded { .. }
                                | UiEvent::DbBrowseLoaded { .. }
                                | UiEvent::DbBrowseFailed { .. }
                                | UiEvent::DbStructureLoaded { .. }
                                | UiEvent::DbQueryFinished { .. }
                                | UiEvent::DbTxChanged { .. }
                                | UiEvent::DbRowMutated { .. }
                                | UiEvent::DbObjectMutated { .. }
                                | UiEvent::DbScriptStatus { .. }
                                | UiEvent::DbExportFinished { .. }
                                | UiEvent::DbTestResult { .. }
                        ) {
                            app.handle_db_ui_event(ev, cx);
                            continue;
                        }
                        let sync_editor = matches!(&ev, UiEvent::SftpFileLoaded { .. });
                        let sync_mcp = matches!(&ev, UiEvent::McpStatusUpdated(_));
                        let auto_reconnect_sid = match &ev {
                            UiEvent::TerminalClosed { session_id, reason }
                                if reason != "closed by user" && app.prefs.auto_reconnect =>
                            {
                                Some(session_id.clone())
                            }
                            _ => None,
                        };
                        app.handle_ui_event(ev);
                        if sync_editor && let Some(ed) = &app.sftp_editor {
                            let content = ed.content.clone();
                            app.set_input_value(InputId::SftpEditor, content, cx);
                        }
                        if sync_mcp {
                            let port = app.mcp_port_draft.clone();
                            app.set_input_value(InputId::McpPort, port, cx);
                        }
                        let max_retries = app.prefs.auto_reconnect_max_retries;
                        if let Some(sid) = auto_reconnect_sid
                            && let Some(sess) =
                                app.sessions.iter_mut().find(|s| s.session_id == sid)
                            && sess.disconnected
                            && !sess.connection_id.starts_with("adhoc:")
                            && sess.reconnect_attempt < max_retries
                        {
                            sess.reconnect_attempt = sess.reconnect_attempt.saturating_add(1);
                            sess.auto_reconnecting = true;
                            let attempt = sess.reconnect_attempt;
                            // Exponential backoff, capped at 30s for high retry counts.
                            let delay = (1u64 << attempt.min(5)).min(30);
                            app.status_line = format!(
                                "连接已断开，将在 {delay}s 后自动重连（第 {attempt}/{max_retries} 次）…"
                            );
                            let weak_app = this.clone();
                            cx.spawn(async move |_, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_secs(delay))
                                    .await;
                                let _ = weak_app.update(cx, |a, cx| {
                                    if let Some(idx) = a.sessions.iter().position(|s| {
                                        s.session_id == sid && s.disconnected && s.auto_reconnecting
                                    }) {
                                        a.sessions[idx].auto_reconnecting = false;
                                        a.reconnect_terminal(idx);
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                    }
                    if should_notify_now {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
                if should_notify_now {
                    stream_dirty.store(false, Ordering::Release);
                    if pure_ai_stream {
                        last_stream_notify = Instant::now();
                    }
                } else if !stream_dirty.swap(true, Ordering::AcqRel) {
                    let dirty_flag = Arc::clone(&stream_dirty);
                    let weak_app = this.clone();
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(AI_STREAM_FRAME_INTERVAL)
                            .await;
                        if dirty_flag.swap(false, Ordering::AcqRel) {
                            let _ = weak_app.update(cx, |_, cx| {
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
        })
        .detach();

        // Periodic OS WorkingSet sampler (every 2s), active only while Settings or Resources popup is visible.
        let mem_backend = Arc::clone(&backend);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let visible =
                    this.read_with(cx, |app, _| app.show_settings || app.show_resources_popup);
                match visible {
                    Ok(false) => continue,
                    Err(_) => break,
                    Ok(true) => {}
                }
                let b = Arc::clone(&mem_backend);
                let bytes = cx
                    .background_executor()
                    .spawn(async move { b.sample_self_memory_bytes() })
                    .await;
                if this
                    .update(cx, |app, cx| {
                        if (app.show_settings || app.show_resources_popup)
                            && app.self_mem_bytes != bytes
                        {
                            app.self_mem_bytes = bytes;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let installed_fonts = cx.text_system().all_font_names();
        let mono_candidates: &[(&'static str, &'static str)] = &[
            ("JetBrains Mono", "JetBrains Mono"),
            ("Fira Code", "Fira Code"),
            ("Cascadia Mono", "Cascadia Mono"),
            ("Cascadia Code", "Cascadia Code"),
            ("Consolas", "Consolas"),
            ("Sarasa Mono SC", "更纱黑体 Mono"),
            ("Maple Mono", "Maple Mono"),
            ("Hack", "Hack"),
            ("Source Code Pro", "Source Code Pro"),
            ("MesloLGS NF", "MesloLGS NF"),
            ("Courier New", "Courier New"),
        ];
        let ui_candidates: &[(&'static str, &'static str)] = &[
            ("Segoe UI Variable Text", "Segoe UI Variable"),
            ("Microsoft YaHei UI", "微软雅黑"),
            ("Segoe UI", "Segoe UI"),
            ("Noto Sans SC", "思源黑体"),
            ("Inter", "Inter"),
            ("PingFang SC", "苹方"),
        ];
        let available_mono_fonts = crate::ui::metrics::filter_available_fonts(
            &installed_fonts,
            mono_candidates,
            crate::assets::BUILTIN_MONO_FONTS,
        );
        let available_ui_fonts =
            crate::ui::metrics::filter_available_fonts(&installed_fonts, ui_candidates, &[]);
        crate::ui::metrics::set_mono_font(&prefs.terminal_font_family);
        crate::ui::metrics::set_ui_font(&prefs.ui_font_family);
        window.set_rem_size(px(crate::ui::metrics::BASE_REM_SIZE * prefs.ui_scale));
        let workspace_layout = prefs.workspace_layout.clone();
        let mut app = Self {
            backend,
            focus_handle,
            app_mode: AppMode::Ssh,
            home_active: true,
            show_settings: false,
            settings_tab: SettingsTab::Appearance,
            show_shortcuts: false,
            show_resources_popup: false,
            quick_connect: None,
            jump_open: false,
            jump_query: String::new(),
            prefs,
            known_hosts,
            group_filter: GroupFilter::All,
            search_query: String::new(),
            group_search_query: String::new(),
            inputs: HashMap::new(),
            input_subs: Vec::new(),
            collapsed_group_ids: HashSet::new(),
            group_rename_id: None,
            group_rename_draft: String::new(),
            new_group_open: false,
            new_group_name: String::new(),
            new_group_parent_id: None,
            group_context_menu: None,
            conn_tools_menu_open: false,
            conn_tag_dropdown_open: false,
            conn_sort_dropdown_open: false,
            connections,
            groups,
            conn_sort_mode: ConnSortMode::Default,
            conn_color_filter: None,
            conn_compact,
            conn_cursor: None,
            conn_scroll: gpui::ScrollHandle::new(),
            group_panel_scroll: gpui::ScrollHandle::new(),
            settings_scroll: gpui::ScrollHandle::new(),
            docker_list_scroll: gpui::ScrollHandle::new(),
            docker_logs_scroll: gpui::UniformListScrollHandle::new(),
            docker_overview_scroll: gpui::ScrollHandle::new(),
            docker_inspect_scroll: gpui::ScrollHandle::new(),
            docker_search_query: String::new(),
            conn_selected_ids: Vec::new(),
            conn_last_selected_id: None,
            conn_context_menu: None,
            term_context_menu: None,
            host_tabs: Default::default(),
            host_scroll: gpui::ScrollHandle::new(),
            terminal_scroll: gpui::ScrollHandle::new(),
            sessions: Vec::new(),
            active_session_idx: None,
            split_secondary_idx: None,
            split_focus_secondary: false,
            split_mode: crate::ui::SplitMode::None,
            split_secondary_side: crate::ui::SplitSide::Right,
            split_ratio: 0.5,
            terminal_area_bounds: std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default())),
            tab_split_drag: None,
            suppress_next_tab_click: false,
            resize_drag: None,
            ssh_drawer_widths: HashMap::new(),
            db_nav_width: 268.0,
            left_dock_panel: if workspace_layout.edge_of(crate::ui::WorkspaceTool::Sftp)
                == crate::ui::WorkspaceEdge::Left
            {
                DockPanel::Sftp
            } else {
                DockPanel::None
            },
            right_dock_panel: if workspace_layout.edge_of(crate::ui::WorkspaceTool::Sftp)
                == crate::ui::WorkspaceEdge::Right
            {
                DockPanel::Sftp
            } else {
                DockPanel::None
            },
            workspace_layout,
            tool_drag: None,
            suppress_next_tool_click: false,
            tool_context_menu: None,
            tab_context_menu: None,
            ssh_workspace_bounds: std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default())),
            conn_drag: None,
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
            term_search_task: None,
            sftp_scroll: gpui::ScrollHandle::new(),
            term_search_idx: 0,
            conn_test_badges: HashMap::new(),
            ai_profile,
            ai_show_config: false,
            ai_reveal_key: false,
            ai_confirm_exec_key: None,
            ai_threads,
            ai_active_scope_id,
            ai_active_thread_id,
            ai_show_archived: false,
            ai_show_threads: false,
            ai_show_model_picker: false,
            ai_discovered_models,
            ai_provider_groups,
            ai_messages,
            ai_prompt: String::new(),
            ai_active_request_id: None,
            ai_active_target_cids: std::collections::HashSet::new(),
            ai_active_target_sids: std::collections::HashSet::new(),
            ai_bg_jobs: Vec::new(),
            ai_task_expanded_jobs: std::collections::HashSet::new(),
            ai_task_job_details: HashMap::new(),
            ai_task_panel_open: false,
            ai_task_float_x_ratio: 1.0,
            ai_task_float_y_ratio: 1.0,
            ai_task_float_tucked: None,
            ai_task_float_bounds: std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default())),
            ai_task_float_drag: None,
            suppress_next_task_click: false,
            ai_text_selection: None,
            sftp_out_drag: None,
            suppress_next_sftp_dir_click: false,
            ai_bg_wake_count: 0,
            ai_workspace_open: false,
            ai_workspace_active: false,
            ai_workspace_hosts,
            ai_host_picker_open: false,
            ai_connected_hosts: HashMap::new(),
            ai_tool_permission: AiToolPermission::AutoExec,
            ai_knowledge_open: false,
            ai_knowledge_host_id: None,
            ai_knowledge_mode: AiKnowledgeMode::Off,
            ai_knowledge_docs: Vec::new(),
            ai_knowledge_total_count: 0,
            ai_knowledge_selected_id: None,
            ai_knowledge_title_draft: String::new(),
            ai_knowledge_content_draft: String::new(),
            ai_knowledge_always_include: false,
            ai_knowledge_editing: false,
            ai_knowledge_history_open: false,
            ai_knowledge_preview_scroll: gpui::ScrollHandle::new(),
            ai_knowledge_list_scroll: gpui::ScrollHandle::new(),
            ai_usage_popover_msg: None,
            ai_history_limit: 20,
            ai_threads_scroll: gpui::ScrollHandle::new(),
            ai_ws_list: {
                let s = gpui::ListState::new(ai_msg_count, gpui::ListAlignment::Top, px(420.0));
                s.set_follow_mode(gpui::FollowMode::Tail);
                s
            },
            ai_drawer_list: {
                let s = gpui::ListState::new(ai_msg_count, gpui::ListAlignment::Top, px(420.0));
                s.set_follow_mode(gpui::FollowMode::Tail);
                s
            },
            db_ui: DbWorkbenchState::new(db_connections, db_saved_queries, db_query_history),
            sftp_tab: SftpSidebarTab::Files,
            sftp_transfer_dir: TransferDirFilter::Download,
            sftp_transfer_status: TransferStatusFilter::All,
            sftp_transfers: Vec::new(),
            sftp_transfers_unseen: 0,
            sftp_transfers_unseen_error: false,
            sftp_search_open: false,
            sftp_filter_query: String::new(),
            sftp_path_editing: false,
            sftp_path_draft: String::new(),
            sftp_bookmarks_open: false,
            sftp_more_menu_open: false,
            sftp_pending_center_dir: None,
            sftp_pending_center_row: std::rc::Rc::new(std::cell::Cell::new(None)),
            sftp_global_bookmarks,
            sftp_dir_sync_modal: None,
            sftp_conflict_modal: None,
            sftp_conflict_queue: std::collections::VecDeque::new(),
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
            toasts: Vec::new(),
            next_toast_id: 1,
            last_toasted_status: "就绪".to_owned(),
            transfer_line: None,
            self_mem_bytes,
            available_mono_fonts,
            available_ui_fonts,
        };
        let (inputs, subs) = crate::inputs::init_inputs(&app, window, cx);
        app.inputs = inputs;
        app.input_subs = subs;
        app.refresh_ai_knowledge();
        app
    }

    #[allow(clippy::too_many_lines)]
    fn handle_ui_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::SshConnected {
                title,
                snapshot,
                pane,
            } => {
                use crate::backend::PaneRequest;
                let split_from = match pane {
                    Some(PaneRequest::Reconnect(old)) => {
                        let Some(idx) = self.sessions.iter().position(|s| {
                            s.session_id == old
                                && s.disconnected
                                && s.connection_id == snapshot.connection_id
                        }) else {
                            self.backend.close_ssh(snapshot.session_id);
                            return;
                        };
                        let sess = &mut self.sessions[idx];
                        self.host_tabs.replace_session(&old, &snapshot.session_id);
                        sess.session_id = snapshot.session_id;
                        sess.disconnected = false;
                        sess.disconnect_reason = None;
                        sess.reconnect_attempt = 0;
                        sess.auto_reconnecting = false;
                        sess.pwd_tracker = TerminalPwdTracker::new();
                        sess.terminal.reconnected();
                        sess.sftp_tree_cache.clear();
                        sess.sftp_entries.clear();
                        sess.sftp_dir.clear();
                        sess.sftp_selected_files.clear();
                        if self.active_session_idx == Some(idx) {
                            self.activate_terminal(idx);
                        }
                        self.status_line = format!("已重新连接 {title}");
                        return;
                    }
                    Some(PaneRequest::Split(sid)) => Some(sid),
                    None => None,
                };
                let parent = split_from.as_ref().and_then(|sid| {
                    self.sessions.iter().position(|s| {
                        &s.session_id == sid && s.connection_id == snapshot.connection_id
                    })
                });
                if split_from.is_some() && parent.is_none() {
                    self.backend.close_ssh(snapshot.session_id);
                    return;
                }
                let mut term = GpuiTerminal::new(120, 36);
                term.set_font_size(self.prefs.terminal_font_size);
                term.line_spacing = self.prefs.line_spacing;
                let sid = snapshot.session_id.clone();
                let cid = snapshot.connection_id.clone();
                if let Some(conn) = self.connections.iter_mut().find(|c| c.profile.id == cid)
                    && let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH)
                    && let Ok(ms) = i64::try_from(elapsed.as_millis())
                {
                    conn.last_connected_at = Some(ms);
                }
                let previous_tab = self.host_tabs.selected(&cid).cloned();
                let next_tab_num = self.host_tabs.open(&cid, &sid);
                let sftp_bookmarks = self.backend.load_sftp_bookmarks(&cid);
                self.sessions.push(OpenSession {
                    session_id: snapshot.session_id,
                    connection_id: snapshot.connection_id,
                    tab_number: next_tab_num,
                    title: title.clone(),
                    terminal: term,
                    pwd_tracker: TerminalPwdTracker::new(),
                    disconnected: false,
                    disconnect_reason: None,
                    reconnect_attempt: 0,
                    auto_reconnecting: false,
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
                    docker_filter: DockerStateFilter::All,
                    docker_selected_id: None,
                    docker_detail_tab: DockerDetailTab::Overview,
                    docker_inspect: None,
                    docker_inspect_loading: false,
                    docker_inspect_error: None,
                    docker_log_tail: 200,
                    docker_log_follow: true,
                    docker_exec_shell: lc_docker::DockerExecShell::Sh,
                    docker_logs: None,
                    docker_exec: None,
                });
                let new_idx = self.sessions.len() - 1;
                if let Some(primary) = parent {
                    let p = &self.sessions[primary];
                    if let Some(previous) = previous_tab {
                        self.host_tabs.select(&cid, &previous);
                    }
                    if self.active_session_idx == Some(primary)
                        && self.split_secondary_idx.is_none()
                    {
                        self.host_tabs.select(&p.connection_id, &p.session_id);
                        self.split_secondary_idx = Some(new_idx);
                        if self.split_mode == crate::ui::SplitMode::None {
                            self.split_mode = crate::ui::SplitMode::Vertical;
                            self.split_secondary_side = crate::ui::SplitSide::Right;
                        }
                        self.reveal_tab(new_idx);
                        self.split_focus_secondary = true;
                    }
                } else {
                    self.app_mode = AppMode::Ssh;
                    self.activate_terminal(new_idx);
                }
                self.status_line = format!("已连接 {title}");
            }
            UiEvent::SshHostKeyRequired { pending } => {
                self.status_line = format!("等待确认主机指纹 {}:{}", pending.host, pending.port);
                self.pending_host_key = Some(pending);
            }
            UiEvent::SshConnectFailed { message } => {
                self.status_line = format!("连接失败: {message}");
            }
            UiEvent::TerminalBytes { session_id, bytes } => {
                let sftp_active = self.is_panel_active(DockPanel::Sftp);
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
                        && sftp_active
                        && sess.sftp_dir != new_pwd
                    {
                        self.backend.sftp_follow_to_path(session_id, &new_pwd);
                    }
                }
            }
            UiEvent::TerminalClosed { session_id, reason } => {
                self.backend.cancel_bg_jobs_for_session(session_id.as_str());
                let mut closed_cid = None;
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    sess.disconnected = true;
                    sess.disconnect_reason = (!reason.trim().is_empty()).then(|| reason.clone());
                    closed_cid = Some(sess.connection_id.clone());
                    sess.terminal.feed_bytes(
                        format!("\r\n\x1b[33m[SSH disconnected: {reason}]\x1b[0m\r\n").as_bytes(),
                    );
                }
                self.sync_target_ids.retain(|id| id != &session_id);
                if self.sync_target_ids.len() < 2 {
                    self.sync_input_enabled = false;
                }
                if let Some(cid) = closed_cid {
                    let any_alive = self
                        .sessions
                        .iter()
                        .any(|s| s.connection_id == cid && !s.disconnected);
                    if !any_alive {
                        self.backend.stop_monitor(&cid);
                    }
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
                    sess.sftp_dir = target_dir.clone();
                    let is_active = self
                        .active_session_idx
                        .and_then(|i| self.sessions.get(i))
                        .is_some_and(|s| s.session_id == session_id);
                    if is_active {
                        let norm_target = if target_dir.trim_end_matches('/').is_empty() {
                            "/".to_owned()
                        } else {
                            target_dir.trim_end_matches('/').to_owned()
                        };
                        self.sftp_pending_center_dir = Some(norm_target);
                    }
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
            }
            UiEvent::SftpFileSaved { path, result } => match result {
                SftpEditorSaveResult::Saved { revision, .. } => {
                    if let Some(ed) = &mut self.sftp_editor
                        && ed.path == path
                    {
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
            UiEvent::SftpDownloadConflict {
                session_id,
                remote_path,
                download_dir,
                file_name,
            } => {
                let conflict = SftpConflictModal {
                    session_id,
                    remote_path,
                    download_dir,
                    file_name,
                };
                if self.sftp_conflict_modal.is_some() {
                    self.sftp_conflict_queue.push_back(conflict);
                } else {
                    self.sftp_conflict_modal = Some(conflict);
                }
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
                    if self.sftp_tab != SftpSidebarTab::Transfers {
                        self.sftp_transfers_unseen = self.sftp_transfers_unseen.saturating_add(1);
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
                    if self.sftp_tab != SftpSidebarTab::Transfers {
                        self.sftp_transfers_unseen = self.sftp_transfers_unseen.saturating_add(1);
                        self.sftp_transfers_unseen_error = true;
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
                    if let Some(sel) = &sess.docker_selected_id
                        && !sess.docker_containers.iter().any(|c| &c.id == sel)
                    {
                        sess.docker_selected_id = None;
                        sess.docker_inspect = None;
                        sess.docker_inspect_loading = false;
                        sess.docker_inspect_error = None;
                    }
                }
            }
            UiEvent::DockerInspected {
                session_id,
                container_id,
                result,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                    && sess.docker_selected_id.as_deref() == Some(container_id.as_str())
                {
                    sess.docker_inspect_loading = false;
                    match result {
                        Ok(info) => {
                            sess.docker_inspect = Some(info);
                            sess.docker_inspect_error = None;
                        }
                        Err(err) => {
                            sess.docker_inspect = None;
                            sess.docker_inspect_error = Some(err);
                        }
                    }
                }
            }
            UiEvent::DockerLogStarted {
                session_id,
                container_id,
                stream_id,
                ..
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    if let Some(prev) = sess.docker_logs.take() {
                        self.backend.stop_docker_logs(&prev.stream_id);
                    }
                    sess.docker_logs = Some(DockerLogPane {
                        container_id,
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
                    && let DockerLogEvent::Data {
                        stream_id, entries, ..
                    } = event
                    && stream_id == pane.stream_id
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
                container_id,
                terminal_id,
                ..
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    if let Some(prev_ex) = sess.docker_exec.take() {
                        self.backend.stop_docker_exec(&prev_ex.terminal_id);
                    }
                    sess.docker_exec = Some(DockerExecPane {
                        container_id,
                        terminal_id,
                        terminal: {
                            let mut term = GpuiTerminal::new(110, 30);
                            term.set_font_size(self.prefs.terminal_font_size);
                            term.line_spacing = self.prefs.line_spacing;
                            term
                        },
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
                        DockerExecEvent::Data {
                            terminal_id,
                            data_b64,
                            ..
                        } if terminal_id == pane.terminal_id => {
                            if let Ok(bytes) = BASE64.decode(data_b64) {
                                pane.terminal.feed_bytes(&bytes);
                            }
                        }
                        DockerExecEvent::State {
                            terminal_id, state, ..
                        } if state == "ended"
                            && terminal_id.as_deref() == Some(pane.terminal_id.as_str()) =>
                        {
                            pane.terminal
                                .feed_bytes("\r\n\x1b[33m[容器终端已退出]\x1b[0m\r\n".as_bytes());
                        }
                        _ => {}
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
                AiStreamEvent::Delta {
                    request_id, text, ..
                } => {
                    if self.ai_active_request_id.as_deref() == Some(request_id.as_str())
                        && let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.content.push_str(&text);
                        if let Some(AiChatSegment::Content(seg_text)) = last.segments.last_mut() {
                            seg_text.push_str(&text);
                        } else {
                            last.segments.push(AiChatSegment::Content(text));
                        }
                        self.maybe_autoscroll_ai_bottom();
                    }
                }
                AiStreamEvent::Reasoning {
                    request_id, text, ..
                } => {
                    if self.ai_active_request_id.as_deref() == Some(request_id.as_str())
                        && let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.reasoning.push_str(&text);
                        if let Some(AiChatSegment::Reasoning(seg_text)) = last.segments.last_mut() {
                            seg_text.push_str(&text);
                        } else {
                            last.segments.push(AiChatSegment::Reasoning(text));
                        }
                        self.maybe_autoscroll_ai_bottom();
                    }
                }
                AiStreamEvent::Usage {
                    request_id, usage, ..
                } => {
                    if self.ai_active_request_id.as_deref() == Some(request_id.as_str())
                        && let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.usage = Some(usage);
                    }
                }
                AiStreamEvent::Done { request_id, .. } => {
                    if self.ai_active_request_id.as_deref() != Some(request_id.as_str()) {
                        return;
                    }
                    self.ai_active_request_id = None;
                    self.ai_active_target_cids.clear();
                    self.ai_active_target_sids.clear();
                    if let Some(last) = self.ai_messages.last_mut() {
                        last.streaming = false;
                    }
                    self.maybe_autoscroll_ai_bottom();
                    self.persist_ai_history();
                }
                AiStreamEvent::Error {
                    request_id,
                    message,
                    ..
                } => {
                    if self.ai_active_request_id.as_deref() != Some(request_id.as_str()) {
                        return;
                    }
                    self.ai_active_request_id = None;
                    self.ai_active_target_cids.clear();
                    self.ai_active_target_sids.clear();
                    if let Some(last) = self.ai_messages.last_mut()
                        && last.role == AiRole::Assistant
                    {
                        last.streaming = false;
                        let err_msg = format!("请求失败：{message}");
                        if last.content.is_empty() {
                            last.content.clone_from(&err_msg);
                        }
                        if !last.segments.is_empty() {
                            last.segments.push(AiChatSegment::Content(err_msg));
                        }
                    }
                    self.maybe_autoscroll_ai_bottom();
                    self.persist_ai_history();
                    self.status_line = format!("AI 错误: {message}");
                }
            },
            UiEvent::AiModelsDiscovered(models) => {
                self.ai_discovered_models = models;
                self.ai_provider_groups = self.backend.load_ai_provider_groups();
            }
            UiEvent::AiHostStatus {
                connection_id,
                connected,
                error,
            } => {
                self.ai_connected_hosts.insert(connection_id, connected);
                if let Some(err) = error {
                    self.status_line = format!("AI 后台连接失败: {err}");
                }
            }
            UiEvent::AiToolRunUpdate { request_id, run } => {
                if self.ai_active_request_id.as_deref() == Some(request_id.as_str())
                    && let Some(last) = self.ai_messages.last_mut()
                    && last.role == AiRole::Assistant
                {
                    let run_id = run.id.clone();
                    if let Some(existing) = last.tool_runs.iter_mut().find(|r| r.id == run_id) {
                        *existing = run;
                    } else {
                        last.tool_runs.push(run);
                    }
                    if !last
                        .segments
                        .iter()
                        .any(|s| matches!(s, AiChatSegment::Tool(id) if id == &run_id))
                    {
                        last.segments.push(AiChatSegment::Tool(run_id));
                    }
                    if let Some(active) = last.tool_runs.last()
                        && active.status == AiToolRunStatus::Running
                    {
                        self.status_line = format!("AI 正在执行 {}…", active.name);
                    }
                    self.maybe_autoscroll_ai_bottom();
                }
            }
            UiEvent::AiJobsUpdated(jobs) => {
                self.ai_bg_jobs = jobs;
                for job_id in &self.ai_task_expanded_jobs {
                    if let Some(detail) = self.backend.get_bg_job_detail(job_id) {
                        self.ai_task_job_details.insert(job_id.clone(), detail);
                    }
                }
            }
            UiEvent::AiBackgroundJobSettled(detail) => {
                let job_id = detail.summary.job_id.clone();
                if self.ai_task_expanded_jobs.contains(&job_id) {
                    self.ai_task_job_details.insert(job_id, detail.clone());
                }
                let short_cmd: String = detail.summary.command.chars().take(48).collect();
                match detail.summary.status {
                    lc_mcp::McpJobStatus::Completed => {
                        self.status_line = format!("后台任务完成: {short_cmd}");
                    }
                    lc_mcp::McpJobStatus::Failed | lc_mcp::McpJobStatus::Timeout => {
                        self.ai_task_float_tucked = None;
                        self.status_line = format!("后台任务失败: {short_cmd}");
                    }
                    lc_mcp::McpJobStatus::Cancelled => {
                        self.status_line = format!("后台任务已取消: {short_cmd}");
                    }
                    _ => {}
                }
                if detail.summary.status != lc_mcp::McpJobStatus::Cancelled
                    && detail.summary.ai_scope_id.as_deref()
                        == Some(self.ai_active_scope_id.as_str())
                    && self.ai_active_request_id.is_none()
                    && self.ai_bg_wake_count < 3
                {
                    self.deliver_bg_job_to_ai(&detail);
                }
            }
            UiEvent::AiKnowledgeChanged => {
                self.refresh_ai_knowledge();
            }
            UiEvent::DbConnected { .. }
            | UiEvent::DbConnectFailed { .. }
            | UiEvent::DbDatabasesLoaded { .. }
            | UiEvent::DbTablesLoaded { .. }
            | UiEvent::DbBrowseLoaded { .. }
            | UiEvent::DbBrowseFailed { .. }
            | UiEvent::DbStructureLoaded { .. }
            | UiEvent::DbQueryFinished { .. }
            | UiEvent::DbTxChanged { .. }
            | UiEvent::DbRowMutated { .. }
            | UiEvent::DbObjectMutated { .. }
            | UiEvent::DbScriptStatus { .. }
            | UiEvent::DbExportFinished { .. }
            | UiEvent::DbTestResult { .. } => {}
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

    pub(crate) fn set_ui_scale(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = metrics::clamp_ui_scale(scale);
        self.prefs.ui_scale = clamped;
        window.set_rem_size(px(metrics::BASE_REM_SIZE * clamped));
        self.backend.save_preferences(&self.prefs);
        self.status_line = format!("界面缩放 {}%", metrics::ui_scale_percent(clamped));
        cx.notify();
    }

    pub(crate) fn adjust_ui_scale(
        &mut self,
        delta_steps: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[allow(clippy::cast_precision_loss)]
        let next = self.prefs.ui_scale + (delta_steps as f32) * metrics::UI_SCALE_STEP;
        self.set_ui_scale(next, window, cx);
    }

    #[allow(clippy::too_many_lines)]
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if self.quick_connect.is_some() {
            self.quick_connect_key(&ks.key, window, cx);
            return;
        }
        // Global UI scale shortcuts (`Ctrl + = / - / 0`) work across every view.
        if ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform {
            if ks.key == "=" || ks.key == "+" {
                self.adjust_ui_scale(1, window, cx);
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.shift && ks.key == "-" {
                self.adjust_ui_scale(-1, window, cx);
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.shift && ks.key == "0" {
                self.set_ui_scale(1.0, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        // Terminal-only font zoom shortcuts (`Ctrl + Alt + = / - / 0`).
        if ks.modifiers.control
            && ks.modifiers.alt
            && !ks.modifiers.platform
            && self.app_mode == AppMode::Ssh
            && !self.home_active
            && !self.show_settings
            && let Some(idx) = self.focused_idx().or(self.active_session_idx)
        {
            if ks.key == "=" || ks.key == "+" {
                self.sessions[idx].terminal.zoom(1.0);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.shift && ks.key == "-" {
                self.sessions[idx].terminal.zoom(-1.0);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.shift && ks.key == "0" {
                self.sessions[idx]
                    .terminal
                    .set_font_size(self.prefs.terminal_font_size);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        if self.workspace_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        // Global shortcuts matching LiteConnect (`Ctrl+P`, `Ctrl+,`, `Ctrl+/`, `Esc`).
        if ks.modifiers.control && !ks.modifiers.shift && !ks.modifiers.alt {
            if ks.key.eq_ignore_ascii_case("p") {
                self.jump_open = !self.jump_open;
                self.jump_query.clear();
                self.set_input_value(InputId::JumpSearch, "", cx);
                self.show_shortcuts = false;
                self.show_resources_popup = false;
                if self.jump_open {
                    self.focus_input(InputId::JumpSearch, window, cx);
                } else {
                    self.blur_inputs(window, cx);
                }
                cx.notify();
                return;
            }
            if ks.key == "," {
                self.show_settings = !self.show_settings;
                self.show_resources_popup = false;
                if self.show_settings {
                    self.known_hosts = self.backend.list_known_hosts();
                    self.self_mem_bytes = self.backend.sample_self_memory_bytes();
                    if self.status_line.starts_with("已打开")
                        || self.status_line.starts_with("已切换至")
                    {
                        "就绪".clone_into(&mut self.status_line);
                    }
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
                self.toggle_terminal_search(window, cx);
                return;
            }
        }
        if ks.key == "escape" {
            if self.ai_show_model_picker {
                self.ai_show_model_picker = false;
                cx.notify();
                return;
            }
            if self.ai_task_panel_open {
                self.ai_task_panel_open = false;
                cx.notify();
                return;
            }
            if self.ai_knowledge_open {
                self.ai_knowledge_open = false;
                self.blur_inputs(window, cx);
                cx.notify();
                return;
            }
            if self.conn_modal.open
                || self.db_ui.modal.open
                || self.db_ui.create_db_modal.is_some()
                || self.db_ui.drop_confirm_modal.is_some()
                || self.db_ui.dangerous_sql_modal.is_some()
            {
                self.dismiss_connection_form(window, cx);
                return;
            }
            if self.db_ui.nav_menu.is_some()
                || self.db_ui.cell_menu.is_some()
                || self.db_ui.show_conn_switcher
            {
                self.db_ui.nav_menu = None;
                self.db_ui.cell_menu = None;
                self.db_ui.show_conn_switcher = false;
                cx.notify();
                return;
            }
            if self.group_context_menu.is_some() {
                self.group_context_menu = None;
                cx.notify();
                return;
            }
            if self.conn_tools_menu_open
                || self.conn_tag_dropdown_open
                || self.conn_sort_dropdown_open
            {
                self.conn_tools_menu_open = false;
                self.conn_tag_dropdown_open = false;
                self.conn_sort_dropdown_open = false;
                cx.notify();
                return;
            }
            if self.group_rename_id.is_some() {
                self.group_rename_id = None;
                self.group_rename_draft.clear();
                self.blur_inputs(window, cx);
                cx.notify();
                return;
            }
            if self.conn_context_menu.is_some() {
                self.conn_context_menu = None;
                cx.notify();
                return;
            }
            if self.term_context_menu.is_some() {
                self.term_context_menu = None;
                cx.notify();
                return;
            }
            if self.sftp_more_menu_open {
                self.sftp_more_menu_open = false;
                cx.notify();
                return;
            }
            if self.sftp_conflict_modal.is_some() {
                self.advance_sftp_conflict();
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
                self.blur_inputs(window, cx);
                cx.notify();
                return;
            }
            if self.term_search_open {
                self.term_search_open = false;
                self.clear_term_matches();
                self.blur_inputs(window, cx);
                cx.notify();
                return;
            }
            if self.jump_open {
                self.jump_open = false;
                self.jump_query.clear();
                self.set_input_value(InputId::JumpSearch, "", cx);
                self.blur_inputs(window, cx);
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
            if self.show_settings && !self.any_input_focused(window, cx) {
                self.show_settings = false;
                cx.notify();
                return;
            }
            if self.ai_usage_popover_msg.take().is_some() {
                cx.notify();
                return;
            }
            if self.ai_text_selection.take().is_some() {
                cx.notify();
                return;
            }
        }

        // Native TextInput handles its own keys via GPUI focus dispatch; skip terminal routing when focused.
        if self.any_input_focused(window, cx) {
            return;
        }

        {
            let ks = &event.keystroke;
            let is_copy = (ks.modifiers.control || ks.modifiers.platform)
                && !ks.modifiers.shift
                && !ks.modifiers.alt
                && ks.key.eq_ignore_ascii_case("c");
            if is_copy
                && let Some(sel_text) = self
                    .ai_text_selection
                    .as_ref()
                    .and_then(AiTextSelection::selected_text)
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(sel_text.to_owned()));
                "已复制选中文本".clone_into(&mut self.status_line);
                cx.notify();
                return;
            }
        }

        if self.terminal_input_enabled() {
            let ks = &event.keystroke;
            if ks.modifiers.control && ks.modifiers.shift && ks.key.eq_ignore_ascii_case("c") {
                let target = if self.split_focus_secondary {
                    self.split_secondary_idx
                } else {
                    self.active_session_idx
                };
                if let Some(sess) = target.and_then(|idx| self.sessions.get(idx))
                    && !sess.docker_selected
                    && let Some(text) = sess.terminal.selected_text()
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.status_line = "已复制终端选区".to_owned();
                    cx.notify();
                }
                return;
            }
            if ks.modifiers.control && ks.modifiers.shift && ks.key.eq_ignore_ascii_case("v") {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .filter(|s| !s.is_empty())
                {
                    self.paste_terminal(text);
                    cx.notify();
                }
                return;
            }
            let Some(idx) = self.focused_idx() else {
                return;
            };
            let sess = &self.sessions[idx];
            let native_text = !sess.docker_selected && self.focus_handle.is_focused(window);
            if native_text
                && (!sess.terminal.composition.is_empty()
                    || (!ks.modifiers.control
                        && !ks.modifiers.platform
                        && (ks.key == "space"
                            || ks.key_char.as_ref().is_some_and(|c| {
                                !c.is_empty() && !c.chars().any(char::is_control)
                            }))))
            {
                return;
            }
            if let Some(bytes) = translate_gpui_key(event, sess.terminal.application_cursor()) {
                self.send_bytes_to_focused_terminal(bytes);
                cx.notify();
            }
        }
    }

    pub(crate) fn send_bytes_to_focused_terminal(&mut self, bytes: Bytes) -> bool {
        let Some(primary_idx) = self.active_session_idx else {
            return false;
        };
        if self.sessions[primary_idx].docker_selected {
            if let Some(exec_pane) = &mut self.sessions[primary_idx].docker_exec {
                exec_pane.terminal.reset_scroll();
                let tid = exec_pane.terminal_id.clone();
                self.backend.write_docker_exec(tid, bytes);
                return true;
            }
            return false;
        }
        if self.sync_input_enabled && self.sync_target_ids.len() >= 2 {
            let sftp_active = self.is_panel_active(DockPanel::Sftp);
            let targets = self.sync_target_ids.clone();
            let mut sent = false;
            for sess in &mut self.sessions {
                if !sess.disconnected && targets.contains(&sess.session_id) {
                    let cd_candidate = sess.pwd_tracker.feed_user_input(&bytes);
                    sess.terminal.reset_scroll();
                    self.backend
                        .write_ssh(sess.session_id.clone(), bytes.clone());
                    sent = true;
                    if let Some(candidate) = cd_candidate
                        && sess.sftp_follow_cwd
                        && sftp_active
                    {
                        self.backend
                            .sftp_follow_to_path(sess.session_id.clone(), &candidate);
                    }
                }
            }
            return sent;
        }
        let target_idx = if self.split_focus_secondary
            && let Some(sec_idx) = self.split_secondary_idx
            && sec_idx < self.sessions.len()
        {
            sec_idx
        } else {
            primary_idx
        };
        if self.sessions[target_idx].disconnected {
            return false;
        }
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
            && (self.is_panel_active(DockPanel::Sftp) || sftp_initialized)
        {
            self.backend.sftp_follow_to_path(sid, &candidate);
        }
        true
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

    fn toggle_terminal_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.term_search_open = !self.term_search_open;
        self.clear_term_matches();
        if self.term_search_open {
            self.focus_input(InputId::TermSearch, window, cx);
        } else {
            self.blur_inputs(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn clear_term_matches(&mut self) {
        self.term_search_task = None;
        self.term_search_hits.clear();
        self.term_search_idx = 0;
        self.invalidate_search_targets();
    }

    fn invalidate_search_targets(&mut self) {
        for s in &mut self.sessions {
            s.terminal.search_hit = None;
            s.terminal.search_current = false;
            if let Some(exec) = &mut s.docker_exec {
                exec.terminal.search_hit = None;
                exec.terminal.search_current = false;
            }
        }
    }

    fn search_terminal_index(&self) -> Option<usize> {
        let primary = self.active_session_idx?;
        if self.sessions[primary].docker_selected {
            Some(primary)
        } else {
            self.focused_idx()
        }
    }

    // A new query cancels the previous timer. Waiting until after layout also avoids
    // finding matches in the old terminal grid before the search bar takes space.
    fn schedule_terminal_search(&mut self, cx: &mut Context<Self>) {
        if !self.term_search_open
            || self.term_search_query.trim().is_empty()
            || self.term_search_task.is_some()
            || self.home_active
            || self.show_settings
            || self.app_mode != AppMode::Ssh
        {
            return;
        }
        let Some(idx) = self.search_terminal_index() else {
            return;
        };
        let Some(term) = self.sessions[idx].search_terminal() else {
            return;
        };
        if term.search_current {
            return;
        }
        self.term_search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(110))
                .await;
            let _ = this.update(cx, |app, cx| {
                app.term_search_task = None;
                app.refresh_term_search(false);
                cx.notify();
            });
        }));
    }

    fn refresh_term_search(&mut self, last: bool) {
        self.invalidate_search_targets();
        let Some(idx) = self.search_terminal_index() else {
            return;
        };
        let Some(term) = self.sessions[idx].search_terminal_mut() else {
            return;
        };
        term.search_current = true;
        self.term_search_hits = term.find_matches(&self.term_search_query);
        let n = self.term_search_hits.len();
        self.term_search_idx = if n == 0 {
            0
        } else if last {
            n - 1
        } else {
            self.term_search_idx.min(n - 1)
        };
        if let Some(&hit) = self.term_search_hits.get(self.term_search_idx) {
            term.show_match(hit);
        }
    }

    pub(crate) fn step_term_search(&mut self, forward: bool) {
        self.term_search_task = None;
        let Some(idx) = self.search_terminal_index() else {
            return;
        };
        let Some(term) = self.sessions[idx].search_terminal_mut() else {
            return;
        };
        let n = self.term_search_hits.len();
        if n == 0 || term.search_hit.is_none() {
            self.term_search_idx = 0;
            self.refresh_term_search(!forward);
        } else {
            self.term_search_idx = (self.term_search_idx + if forward { 1 } else { n - 1 }) % n;
            term.show_match(self.term_search_hits[self.term_search_idx]);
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
        let should_probe = !sess.disconnected
            && (tracked.is_none()
                || (tracked == home && sess.sftp_dir == home.clone().unwrap_or_default()));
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

    pub(crate) fn dismiss_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.db_ui.dangerous_sql_modal.is_some() {
            self.db_ui.dangerous_sql_modal = None;
            return;
        }
        if self.db_ui.drop_confirm_modal.is_some() {
            self.db_ui.drop_confirm_modal = None;
        } else if self.db_ui.create_db_modal.is_some() {
            self.db_ui.create_db_modal = None;
        } else if self.db_ui.modal.open {
            self.db_ui.modal.open = false;
            self.db_ui.modal.editing_id = None;
        } else {
            self.conn_modal.open = false;
        }
        self.blur_inputs(window, cx);
        cx.notify();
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
            x11_forwarding: conn.profile.x11_forwarding.unwrap_or(false),
            x11_mode: conn.profile.x11_mode.unwrap_or(lc_protocol::X11Mode::Auto),
            x11_display: conn.profile.x11_display.unwrap_or(0),
        };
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

    #[allow(dead_code)]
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

    #[allow(dead_code)]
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
        match self.backend.duplicate_connection(&conn.profile.id) {
            Ok(copy) => {
                self.connections = self.backend.list_connections();
                self.status_line = format!("已复制连接 {}", copy.profile.name);
            }
            Err(err) => {
                self.status_line = format!("复制连接失败: {err}");
            }
        }
    }

    pub(crate) fn apply_terminal_appearance(&mut self) {
        metrics::set_mono_font(&self.prefs.terminal_font_family);
        metrics::set_ui_font(&self.prefs.ui_font_family);
        for session in &mut self.sessions {
            session
                .terminal
                .set_font_size(self.prefs.terminal_font_size);
            session.terminal.line_spacing = self.prefs.line_spacing;
            if let Some(exec) = &mut session.docker_exec {
                exec.terminal.set_font_size(self.prefs.terminal_font_size);
                exec.terminal.line_spacing = self.prefs.line_spacing;
            }
        }
    }

    pub(crate) fn apply_terminal_font_size(&mut self, size: f32) {
        self.prefs.terminal_font_size = size;
        self.apply_terminal_appearance();
        self.backend.save_preferences(&self.prefs);
        self.status_line = format!("终端字体大小已调整为 {size:.1} px");
    }

    pub(crate) fn sync_ai_lists_reset(&self, scroll_to_end: bool) {
        let len = self.ai_messages.len();
        for list in [&self.ai_ws_list, &self.ai_drawer_list] {
            list.reset(len);
            if scroll_to_end && len > 0 {
                list.set_follow_mode(gpui::FollowMode::Tail);
                list.scroll_to_end();
            }
        }
    }

    pub(crate) fn sync_ai_lists_splice(
        &self,
        old_range: std::ops::Range<usize>,
        new_count: usize,
        follow_tail: bool,
    ) {
        for list in [&self.ai_ws_list, &self.ai_drawer_list] {
            list.splice(old_range.clone(), new_count);
            if follow_tail {
                list.set_follow_mode(gpui::FollowMode::Tail);
                list.scroll_to_end();
            }
        }
    }

    pub(crate) fn sync_ai_lists_remeasure(&self, idx: usize) {
        for list in [&self.ai_ws_list, &self.ai_drawer_list] {
            if idx < list.item_count() {
                list.remeasure_items(idx..idx + 1);
            }
        }
    }

    fn maybe_autoscroll_ai_bottom(&self) {
        if let Some(last_idx) = self.ai_messages.len().checked_sub(1) {
            self.sync_ai_lists_remeasure(last_idx);
        }
    }

    pub(crate) fn persist_ai_history(&self) {
        let items: Vec<LoadedAiMessage> = self
            .ai_messages
            .iter()
            .map(|m| LoadedAiMessage {
                role: m.role,
                content: m.content.clone(),
                reasoning: m.reasoning.clone(),
                tool_runs: m.tool_runs.clone(),
                segments: m.segments.clone(),
                usage: m.usage.clone(),
            })
            .collect();
        let title = self
            .ai_threads
            .iter()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id)
            .map_or("", |t| t.title.as_str());
        self.backend.save_ai_thread_messages(
            &self.ai_active_scope_id,
            &self.ai_active_thread_id,
            title,
            &items,
        );
    }

    fn sort_ai_threads(&mut self) {
        self.ai_threads.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
    }

    fn ai_host_label_for_ids(&self, host_ids: &[String]) -> String {
        if host_ids.is_empty() {
            return "通用对话".to_owned();
        }
        let parts: Vec<String> = host_ids
            .iter()
            .map(|cid| {
                self.connections
                    .iter()
                    .find(|c| &c.profile.id == cid)
                    .map_or_else(|| cid.clone(), |c| c.profile.name.clone())
            })
            .collect();
        parts.join("、")
    }

    pub(crate) fn abort_active_ai_request(&mut self) {
        if let Some(req_id) = self.ai_active_request_id.take() {
            self.backend.abort_ai_stream(&req_id);
            self.ai_active_target_cids.clear();
            self.ai_active_target_sids.clear();
            if let Some(last) = self.ai_messages.last_mut() {
                last.streaming = false;
                for r in &mut last.tool_runs {
                    if r.status == crate::backend::AiToolRunStatus::Running {
                        r.status = crate::backend::AiToolRunStatus::Error;
                        r.is_error = true;
                        if r.output.is_empty() {
                            "已停止".clone_into(&mut r.output);
                        }
                    }
                }
            }
            self.persist_ai_history();
        }
    }

    pub(crate) fn ai_running_task_count(&self) -> usize {
        self.ai_bg_jobs
            .iter()
            .filter(|j| j.status == lc_mcp::McpJobStatus::Running)
            .count()
    }

    pub(crate) fn ai_scheduled_task_count(&self) -> usize {
        self.ai_bg_jobs
            .iter()
            .filter(|j| j.status == lc_mcp::McpJobStatus::Scheduled)
            .count()
    }

    pub(crate) fn host_has_ai_background_task(&self, connection_id: &str) -> bool {
        self.ai_bg_jobs
            .iter()
            .any(|j| j.status.is_active() && j.connection_id.as_deref() == Some(connection_id))
    }

    pub(crate) fn session_has_ai_background_task(&self, session_id: &SessionId) -> bool {
        self.ai_bg_jobs
            .iter()
            .any(|j| j.status.is_active() && j.session_id == session_id.as_str())
    }

    fn deliver_bg_job_to_ai(&mut self, detail: &lc_mcp::McpJobDetail) {
        if self.ai_profile.base_url.trim().is_empty() || self.ai_profile.model.trim().is_empty() {
            return;
        }
        self.ai_bg_wake_count = self.ai_bg_wake_count.saturating_add(1);
        let payload = serde_json::json!({
            "jobId": detail.summary.job_id,
            "connectionId": detail.summary.connection_id,
            "command": detail.summary.command.chars().take(500).collect::<String>(),
            "status": detail.summary.status,
            "exitCode": detail.summary.exit_code,
            "signal": detail.summary.signal,
            "error": detail.summary.error,
            "stdout": detail.stdout.chars().rev().take(6000).collect::<String>().chars().rev().collect::<String>(),
            "stderr": detail.stderr.chars().rev().take(2000).collect::<String>().chars().rev().collect::<String>(),
            "truncated": detail.summary.truncated,
        });
        let notice = format!(
            "[后台任务结果通知] 以下后台任务已结束，请直接分析结果并向用户汇报（不要重新执行或轮询 get_job）：\n{payload}"
        );
        let prev_len = self.ai_messages.len();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::User,
            content: notice,
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            usage: None,
            streaming: false,
        });
        let history: Vec<AiMessage> = self
            .ai_messages
            .iter()
            .map(|m| AiMessage {
                role: m.role,
                content: m.content.clone(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                reasoning_content: (!m.reasoning.is_empty()).then(|| m.reasoning.clone()),
            })
            .collect();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            usage: None,
            streaming: true,
        });
        self.sync_ai_lists_splice(prev_len..prev_len, 2, true);
        let req_id = format!("ai-{}", Uuid::new_v4());
        let (target_hosts, terminal_sessions) = self.build_ai_agent_targets();
        self.ai_active_request_id = Some(req_id.clone());
        self.ai_active_target_cids = target_hosts
            .iter()
            .map(|h| h.connection_id.clone())
            .collect();
        self.ai_active_target_sids = terminal_sessions.values().cloned().collect();
        self.persist_ai_history();
        self.backend.send_ai_agent_stream(
            req_id,
            self.ai_profile.clone(),
            history,
            target_hosts,
            terminal_sessions,
            self.ai_tool_permission,
            Some(self.ai_active_scope_id.clone()),
        );
    }

    pub(crate) fn new_ai_thread(&mut self) {
        self.ai_bg_wake_count = 0;
        if let Some(req_id) = self.ai_active_request_id.take() {
            self.backend.abort_ai_stream(&req_id);
            self.ai_active_target_cids.clear();
            self.ai_active_target_sids.clear();
        }
        self.persist_ai_history();
        let (scope_id, connection_ids) = if self.ai_workspace_active {
            (
                self.backend
                    .ensure_ai_scope_for_hosts(&self.ai_workspace_hosts, &self.connections),
                self.ai_workspace_hosts.clone(),
            )
        } else if let Some(sess) = self.active_session_idx.and_then(|i| self.sessions.get(i)) {
            let ids = vec![sess.connection_id.clone()];
            (
                self.backend
                    .ensure_ai_scope_for_hosts(&ids, &self.connections),
                ids,
            )
        } else {
            ("global".to_owned(), Vec::new())
        };
        let now_ms = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);
        let id = format!("thread-{now_ms}");
        let host_label = self.ai_host_label_for_ids(&connection_ids);
        self.ai_threads.insert(
            0,
            AiThreadSummary {
                scope_id: scope_id.clone(),
                id: id.clone(),
                title: "新对话".to_owned(),
                host_label,
                connection_ids,
                updated_at: now_ms,
                message_count: 0,
                pinned: false,
                archived: false,
            },
        );
        self.sort_ai_threads();
        self.ai_active_scope_id = scope_id;
        self.ai_active_thread_id = id;
        self.ai_messages.clear();
        self.sync_ai_lists_reset(false);
        self.ai_show_archived = false;
        self.ai_show_threads = false;
        self.ai_confirm_exec_key = None;
        self.refresh_ai_knowledge();
    }

    pub(crate) fn switch_ai_thread(&mut self, scope_id: String, thread_id: String) {
        if scope_id == self.ai_active_scope_id && thread_id == self.ai_active_thread_id {
            self.ai_show_threads = false;
            return;
        }
        if let Some(req_id) = self.ai_active_request_id.take() {
            self.backend.abort_ai_stream(&req_id);
            self.ai_active_target_cids.clear();
            self.ai_active_target_sids.clear();
        }
        self.persist_ai_history();
        self.ai_active_scope_id = scope_id;
        self.ai_active_thread_id = thread_id;
        if let Some(t) = self
            .ai_threads
            .iter()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id)
        {
            self.ai_workspace_hosts.clone_from(&t.connection_ids);
        }
        self.ai_messages = self
            .backend
            .load_ai_thread_messages(&self.ai_active_scope_id, &self.ai_active_thread_id)
            .into_iter()
            .map(|m| AiChatBubble {
                role: m.role,
                content: m.content,
                reasoning: m.reasoning,
                tool_runs: m.tool_runs,
                segments: m.segments,
                expanded_segments: std::collections::HashSet::new(),
                expanded_steps: std::collections::HashSet::new(),
                usage: m.usage,
                streaming: false,
            })
            .collect();
        self.sync_ai_lists_reset(true);
        self.ai_show_threads = false;
        self.ai_confirm_exec_key = None;
        self.refresh_ai_knowledge();
    }

    pub(crate) fn toggle_pin_ai_thread(&mut self, scope_id: &str, thread_id: &str) {
        if let Some(t) = self
            .ai_threads
            .iter_mut()
            .find(|t| t.scope_id == scope_id && t.id == thread_id)
        {
            let next = !t.pinned;
            t.pinned = next;
            self.backend
                .update_ai_thread_meta(scope_id, thread_id, Some(next), None);
            self.sort_ai_threads();
        }
    }

    pub(crate) fn toggle_archive_ai_thread(&mut self, scope_id: &str, thread_id: &str) {
        if let Some(t) = self
            .ai_threads
            .iter_mut()
            .find(|t| t.scope_id == scope_id && t.id == thread_id)
        {
            let next = !t.archived;
            t.archived = next;
            self.backend
                .update_ai_thread_meta(scope_id, thread_id, None, Some(next));
            self.sort_ai_threads();
        }
    }

    pub(crate) fn delete_ai_thread(&mut self, scope_id: &str, thread_id: &str) {
        self.backend.delete_ai_thread_in_scope(scope_id, thread_id);
        self.ai_threads
            .retain(|t| !(t.scope_id == scope_id && t.id == thread_id));
        if self.ai_active_scope_id == scope_id && self.ai_active_thread_id == thread_id {
            if let Some(next) = self.ai_threads.iter().find(|t| !t.archived) {
                let ns = next.scope_id.clone();
                let nid = next.id.clone();
                self.ai_workspace_hosts.clone_from(&next.connection_ids);
                self.ai_active_scope_id = ns;
                self.ai_active_thread_id = nid;
                self.ai_messages = self
                    .backend
                    .load_ai_thread_messages(&self.ai_active_scope_id, &self.ai_active_thread_id)
                    .into_iter()
                    .map(|m| AiChatBubble {
                        role: m.role,
                        content: m.content,
                        reasoning: m.reasoning,
                        tool_runs: m.tool_runs,
                        segments: m.segments,
                        expanded_segments: std::collections::HashSet::new(),
                        expanded_steps: std::collections::HashSet::new(),
                        usage: m.usage,
                        streaming: false,
                    })
                    .collect();
                self.sync_ai_lists_reset(true);
            } else {
                self.ai_messages.clear();
                self.new_ai_thread();
            }
            self.refresh_ai_knowledge();
        }
    }

    pub(crate) fn send_quick_ai_prompt(&mut self, prompt: &str) {
        prompt.clone_into(&mut self.ai_prompt);
        self.submit_ai_prompt();
    }

    pub(crate) fn regenerate_last_ai_reply(&mut self) {
        if self.ai_active_request_id.is_some() {
            return;
        }
        let popped = self
            .ai_messages
            .last()
            .is_some_and(|m| m.role == AiRole::Assistant);
        let old_len = self.ai_messages.len();
        if popped {
            self.ai_messages.pop();
        }
        let history: Vec<AiMessage> = self
            .ai_messages
            .iter()
            .map(|m| AiMessage {
                role: m.role,
                content: m.content.clone(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                reasoning_content: (!m.reasoning.is_empty()).then(|| m.reasoning.clone()),
            })
            .collect();
        if history.is_empty() {
            if popped {
                self.sync_ai_lists_splice(old_len - 1..old_len, 0, false);
            }
            return;
        }
        let insert_start = self.ai_messages.len();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            usage: None,
            streaming: true,
        });
        self.sync_ai_lists_splice(insert_start..old_len, 1, true);
        let req_id = format!("ai-{}", Uuid::new_v4());
        let (target_hosts, terminal_sessions) = self.build_ai_agent_targets();
        self.ai_active_request_id = Some(req_id.clone());
        self.ai_active_target_cids = target_hosts
            .iter()
            .map(|h| h.connection_id.clone())
            .collect();
        self.ai_active_target_sids = terminal_sessions.values().cloned().collect();
        self.ai_bg_wake_count = 0;
        self.backend.send_ai_agent_stream(
            req_id,
            self.ai_profile.clone(),
            history,
            target_hosts,
            terminal_sessions,
            self.ai_tool_permission,
            Some(self.ai_active_scope_id.clone()),
        );
    }

    fn close_panel(&mut self, panel: DockPanel) {
        if self.left_dock_panel == panel {
            self.left_dock_panel = DockPanel::None;
        }
        if self.right_dock_panel == panel {
            self.right_dock_panel = DockPanel::None;
        }
    }

    pub(crate) fn close_ai_drawer(&mut self) {
        self.close_panel(DockPanel::Ai);
    }

    pub(crate) fn close_sftp_drawer(&mut self) {
        self.close_panel(DockPanel::Sftp);
    }

    pub(crate) fn open_ai_workspace(&mut self, host_ids: Option<Vec<String>>) {
        self.show_settings = false;
        self.show_resources_popup = false;
        self.app_mode = AppMode::Ssh;
        self.home_active = false;
        self.ai_workspace_open = true;
        self.ai_workspace_active = true;
        self.ai_show_config = false;
        self.ai_host_picker_open = false;
        if let Some(ids) = host_ids
            && !ids.is_empty()
        {
            self.ai_workspace_hosts = ids;
            let scope_id = self
                .backend
                .ensure_ai_scope_for_hosts(&self.ai_workspace_hosts, &self.connections);
            if let Some(existing) = self
                .ai_threads
                .iter()
                .find(|t| !t.archived && t.scope_id == scope_id)
            {
                let es = existing.scope_id.clone();
                let eid = existing.id.clone();
                self.switch_ai_thread(es, eid);
            } else {
                self.new_ai_thread();
            }
            self.status_line = format!(
                "已打开 AI 会话工作台（已关联 {} 台主机）",
                self.ai_workspace_hosts.len()
            );
        } else {
            "已打开独立 AI 会话工作台".clone_into(&mut self.status_line);
        }
        if !self.ai_workspace_hosts.is_empty() {
            let term_map = self.live_terminal_session_map();
            self.backend
                .ensure_ai_hosts_connected(self.ai_workspace_hosts.clone(), term_map);
        }
        self.refresh_ai_knowledge();
    }

    pub(crate) fn close_ai_workspace(&mut self) {
        self.ai_workspace_open = false;
        self.ai_workspace_active = false;
        self.ai_host_picker_open = false;
        if self.active_session_idx.is_none() {
            self.home_active = true;
        }
    }

    pub(crate) fn toggle_ai_workspace_host(&mut self, conn_id: &str) {
        if let Some(pos) = self.ai_workspace_hosts.iter().position(|id| id == conn_id) {
            self.ai_workspace_hosts.remove(pos);
        } else {
            self.ai_workspace_hosts.push(conn_id.to_owned());
            let term_map = self.live_terminal_session_map();
            self.backend
                .ensure_ai_hosts_connected(vec![conn_id.to_owned()], term_map);
        }
        self.refresh_ai_knowledge();
    }

    pub(crate) fn open_host_terminal_from_ai(&mut self, conn_id: &str) {
        if let Some(idx) = self
            .sessions
            .iter()
            .position(|s| s.connection_id == conn_id && !s.disconnected)
        {
            self.activate_terminal(idx);
        } else {
            "正在建立 SSH 连接…".clone_into(&mut self.status_line);
            self.backend.connect_saved(conn_id.to_owned(), 120, 36);
        }
    }

    fn live_terminal_session_map(&self) -> HashMap<String, SessionId> {
        self.sessions
            .iter()
            .filter(|s| !s.disconnected)
            .map(|s| (s.connection_id.clone(), s.session_id.clone()))
            .collect()
    }

    fn build_ai_agent_targets(&self) -> (Vec<AiTargetHost>, HashMap<String, SessionId>) {
        let host_ids: Vec<String> = if self.ai_workspace_active {
            self.ai_workspace_hosts.clone()
        } else if let Some(sess) = self.active_session_idx.and_then(|i| self.sessions.get(i)) {
            vec![sess.connection_id.clone()]
        } else {
            self.ai_workspace_hosts.clone()
        };
        let targets = host_ids
            .iter()
            .filter_map(|cid| {
                let c = self.connections.iter().find(|c| &c.profile.id == cid)?;
                let scope = crate::backend::knowledge_storage_key(
                    &c.profile.id,
                    &c.profile.host,
                    c.profile.port,
                    &c.profile.username,
                );
                let (kmode, _) = self.backend.load_host_knowledge(&scope);
                Some(AiTargetHost {
                    connection_id: c.profile.id.clone(),
                    name: c.profile.name.clone(),
                    username: c.profile.username.clone(),
                    host: c.profile.host.clone(),
                    port: c.profile.port,
                    note: c.note.clone(),
                    knowledge_mode: kmode,
                    knowledge_scope: scope,
                })
            })
            .collect();
        (targets, self.live_terminal_session_map())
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
    }

    pub(crate) fn submit_group_rename(&mut self) {
        let Some(gid) = self.group_rename_id.take() else {
            return;
        };
        let new_name = self.group_rename_draft.trim().to_owned();
        self.group_rename_draft.clear();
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
        let now_ms = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);
        // Auto-title active thread from the first user message & bump recency.
        let is_first = self.ai_messages.is_empty();
        if let Some(t) = self
            .ai_threads
            .iter_mut()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id)
        {
            if is_first || t.title.trim().is_empty() || t.title == "新对话" {
                let short: String = prompt.chars().take(18).collect();
                if !short.is_empty() {
                    t.title = short;
                }
            }
            t.updated_at = now_ms;
            t.message_count = self.ai_messages.len() + 2;
        }
        self.sort_ai_threads();
        let prev_len = self.ai_messages.len();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::User,
            content: prompt,
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            usage: None,
            streaming: false,
        });
        let history: Vec<AiMessage> = self
            .ai_messages
            .iter()
            .map(|m| AiMessage {
                role: m.role,
                content: m.content.clone(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                reasoning_content: (!m.reasoning.is_empty()).then(|| m.reasoning.clone()),
            })
            .collect();
        self.ai_messages.push(AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            usage: None,
            streaming: true,
        });
        self.sync_ai_lists_splice(prev_len..prev_len, 2, true);
        let req_id = format!("ai-{}", Uuid::new_v4());
        let (target_hosts, terminal_sessions) = self.build_ai_agent_targets();
        self.ai_active_request_id = Some(req_id.clone());
        self.ai_active_target_cids = target_hosts
            .iter()
            .map(|h| h.connection_id.clone())
            .collect();
        self.ai_active_target_sids = terminal_sessions.values().cloned().collect();
        self.ai_bg_wake_count = 0;
        self.persist_ai_history();
        self.backend.send_ai_agent_stream(
            req_id,
            self.ai_profile.clone(),
            history,
            target_hosts,
            terminal_sessions,
            self.ai_tool_permission,
            Some(self.ai_active_scope_id.clone()),
        );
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
        let existing_default_qdb = self.db_ui.modal.editing_id.as_deref().and_then(|eid| {
            self.db_ui
                .connections
                .iter()
                .find(|c| c.id == eid)
                .and_then(|c| c.default_query_database.clone())
        });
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
            default_query_database: existing_default_qdb,
            group: (!self.db_ui.modal.group.trim().is_empty())
                .then(|| self.db_ui.modal.group.trim().to_owned()),
            ssl: Some(self.db_ui.modal.ssl),
            ssh_connection_id: self.db_ui.modal.ssh_connection_id.clone(),
            updated_at: Some(now),
        };
        match self.backend.save_db_connection(&cfg) {
            Ok(()) => {
                self.db_ui.connections = self.backend.list_db_connections();
                self.db_ui.modal.open = false;
                self.db_ui.modal.editing_id = None;
                self.status_line = format!("已保存数据库连接 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存数据库连接失败: {err}");
            }
        }
    }

    pub(crate) fn persist_snippets(&self) {
        let items: Vec<crate::backend::CommandSnippet> = self
            .snippets
            .iter()
            .map(|s| crate::backend::CommandSnippet {
                id: s.id.clone(),
                name: s.name.clone(),
                command: s.command.clone(),
            })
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

    /// Close the current download-conflict prompt and show the next queued one.
    pub(crate) fn advance_sftp_conflict(&mut self) {
        self.sftp_conflict_modal = self.sftp_conflict_queue.pop_front();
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

    pub(crate) fn open_sftp_rename(
        &mut self,
        session_id: SessionId,
        path: String,
        current_name: String,
    ) {
        let parent_dir = path
            .rsplit_once('/')
            .map(|(p, _)| if p.is_empty() { "/" } else { p })
            .unwrap_or("/")
            .to_owned();
        self.sftp_inline_op = Some(SftpInlineOp::Rename {
            session_id,
            parent_dir,
            path,
            value: current_name,
        });
    }

    pub(crate) fn submit_sftp_inline_op(&mut self) {
        let Some(op) = self.sftp_inline_op.take() else {
            return;
        };
        match op {
            SftpInlineOp::Rename {
                session_id,
                parent_dir,
                path,
                value,
            } => {
                self.backend
                    .sftp_rename(session_id, parent_dir, path, value);
            }
        }
    }

    pub(crate) fn submit_sftp_mkdir(&mut self) {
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
    }

    fn reveal_tab(&self, idx: usize) {
        let cid = &self.sessions[idx].connection_id;
        if let Some(pos) = self.host_tabs.iter().position(|h| &h.connection_id == cid) {
            self.host_scroll.scroll_to_item(pos);
        }
        let pos = self.sessions[..idx]
            .iter()
            .filter(|s| &s.connection_id == cid)
            .count();
        self.terminal_scroll.scroll_to_item(pos);
    }

    fn activate_terminal(&mut self, idx: usize) {
        self.reveal_tab(idx);
        if self.active_session_idx != Some(idx) {
            if let Some(old) = self.focused_idx().and_then(|i| self.sessions.get_mut(i)) {
                old.terminal.composition.clear();
                old.terminal.composition_cursor = 0;
            }
            self.clear_split();
            self.clear_term_matches();
            self.sftp_inline_op = None;
            self.sftp_mkdir_open = false;
            self.sftp_context_menu = None;
            self.sftp_more_menu_open = false;
        }
        self.active_session_idx = Some(idx);
        self.home_active = false;
        self.ai_workspace_active = false;
        let sess = &self.sessions[idx];
        self.host_tabs.select(&sess.connection_id, &sess.session_id);
        if sess.disconnected {
            return;
        }
        let sid = sess.session_id.clone();
        if self.is_panel_active(DockPanel::Sftp) {
            if sess.sftp_dir.is_empty() {
                self.backend
                    .load_sftp_path_chain(sid.clone(), String::new());
            } else if sess.sftp_follow_cwd
                && let Some(pwd) = sess.pwd_tracker.current_pwd()
                && sess.sftp_dir != pwd
            {
                self.backend.sftp_follow_to_path(sid.clone(), pwd);
            }
        }
        let target_cid = sess.connection_id.clone();
        if self.is_panel_active(DockPanel::Monitor) && self.prefs.monitor_enabled {
            for other in &self.sessions {
                if other.connection_id != target_cid {
                    self.backend.stop_monitor(&other.connection_id);
                }
            }
            self.backend.start_monitor(target_cid, sid);
        }
        if self.is_panel_active(DockPanel::Ai) {
            self.sync_ai_drawer_to_session(idx);
        }
    }

    fn close_session(&mut self, idx: usize) {
        self.close_tabs(idx, false);
    }

    fn close_tabs(&mut self, idx: usize, whole_host: bool) {
        let Some(target) = self.sessions.get(idx) else {
            return;
        };
        let cid = target.connection_id.clone();
        let active_host = self
            .active_session_idx
            .map(|i| self.sessions[i].connection_id.clone());
        let was_home = self.home_active;
        for i in (0..self.sessions.len()).rev() {
            if i == idx || (whole_host && self.sessions[i].connection_id == cid) {
                self.remove_terminal(i);
            }
        }
        if self.host_tabs.selected(&cid).is_none() {
            self.backend.stop_monitor(&cid);
        }
        if self.active_session_idx.is_none() {
            let next = active_host
                .as_deref()
                .and_then(|id| self.host_tabs.selected(id))
                .or_else(|| self.host_tabs.iter().next().map(|h| &h.active));
            if let Some(i) =
                next.and_then(|sid| self.sessions.iter().position(|s| &s.session_id == sid))
            {
                self.activate_terminal(i);
                self.home_active = was_home;
            } else {
                self.home_active = true;
            }
        }
    }

    fn remove_terminal(&mut self, idx: usize) {
        let removed = self.sessions.remove(idx);
        self.host_tabs
            .close(&removed.connection_id, &removed.session_id);
        if let Some(logs) = removed.docker_logs {
            self.backend.stop_docker_logs(&logs.stream_id);
        }
        if let Some(exec) = removed.docker_exec {
            self.backend.stop_docker_exec(&exec.terminal_id);
        }
        self.backend.close_ssh(removed.session_id.clone());
        self.batch_selected_ids
            .retain(|id| id != &removed.session_id);
        self.sync_target_ids.retain(|id| id != &removed.session_id);
        if self.sync_target_ids.len() < 2 {
            self.sync_input_enabled = false;
        }
        if self.split_secondary_idx == Some(idx) {
            self.clear_split();
        } else if let Some(sec) = self.split_secondary_idx
            && sec > idx
        {
            self.split_secondary_idx = Some(sec - 1);
        }
        self.active_session_idx =
            self.active_session_idx
                .and_then(|active| match active.cmp(&idx) {
                    std::cmp::Ordering::Less => Some(active),
                    std::cmp::Ordering::Equal => None,
                    std::cmp::Ordering::Greater => Some(active - 1),
                });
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
        let pk = self.conn_modal.private_key.trim();
        let conn = if let Some(existing) = self
            .conn_modal
            .editing_id
            .as_deref()
            .and_then(|eid| self.connections.iter().find(|c| c.profile.id == eid))
        {
            let mut updated = existing.clone();
            updated.profile.name.clone_from(&name);
            updated.profile.host = host;
            updated.profile.port = port;
            updated.profile.username = username;
            updated.profile.password = self.conn_modal.password.clone();
            updated.profile.x11_forwarding = Some(self.conn_modal.x11_forwarding);
            updated.profile.x11_mode = Some(if self.conn_modal.x11_forwarding {
                self.conn_modal.x11_mode
            } else {
                lc_protocol::X11Mode::Off
            });
            updated.profile.x11_host = self
                .conn_modal
                .x11_forwarding
                .then(|| "127.0.0.1".to_owned());
            updated.profile.x11_display = (self.conn_modal.x11_forwarding
                && self.conn_modal.x11_mode == lc_protocol::X11Mode::Custom)
                .then_some(self.conn_modal.x11_display);
            if !pk.is_empty() {
                updated.profile.private_key = Some(pk.to_owned());
                updated.private_key_encrypted = Some(false);
                updated.has_private_key = Some(true);
            } else {
                updated.profile.private_key = None;
            }
            if !self.conn_modal.password.is_empty() {
                updated.encrypted = Some(false);
            }
            updated.group.clone_from(&self.conn_modal.group_id);
            updated.note = (!self.conn_modal.note.trim().is_empty())
                .then(|| self.conn_modal.note.trim().to_owned());
            updated.color_tag =
                (!self.conn_modal.color_tag.is_empty()).then(|| self.conn_modal.color_tag.clone());
            updated.updated_at = now;
            updated
        } else {
            let id = self
                .conn_modal
                .editing_id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            Connection {
                profile: SshConnectProfile {
                    id,
                    name: name.clone(),
                    host,
                    port,
                    username,
                    password: self.conn_modal.password.clone(),
                    keepalive_interval: Some(self.prefs.keepalive_secs),
                    x11_forwarding: Some(self.conn_modal.x11_forwarding),
                    x11_mode: Some(if self.conn_modal.x11_forwarding {
                        self.conn_modal.x11_mode
                    } else {
                        lc_protocol::X11Mode::Off
                    }),
                    x11_host: self
                        .conn_modal
                        .x11_forwarding
                        .then(|| "127.0.0.1".to_owned()),
                    x11_display: (self.conn_modal.x11_forwarding
                        && self.conn_modal.x11_mode == lc_protocol::X11Mode::Custom)
                        .then_some(self.conn_modal.x11_display),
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
            }
        };
        match self.backend.save_connection(&conn) {
            Ok(()) => {
                self.connections = self.backend.list_connections();
                self.conn_modal.open = false;
                self.status_line = format!("已保存连接 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存失败: {err}");
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let home_active = self.app_mode == AppMode::Ssh
            && self.home_active
            && !self.ai_workspace_active
            && !self.show_settings;

        let mut tabs_row = div()
            .id("host-tabs-scroll")
            .track_scroll(&self.host_scroll)
            .flex()
            .items_end()
            .h_full()
            .min_w_0()
            .overflow_x_scroll()
            .gap(spx(3.0));
        if self.show_settings {
            tabs_row = tabs_row.child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .px(spx(6.0))
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("设置"),
            );
        } else if self.app_mode == AppMode::Ssh {
            if self.ai_workspace_open {
                let is_ai_active = self.ai_workspace_active;
                let mut ai_tab = div()
                    .id("ai-workspace-tab")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(spx(7.0))
                    .h(spx(31.0))
                    .px(spx(11.0))
                    .rounded_t(spx(7.0))
                    .cursor_pointer()
                    .text_size(spx(metrics::BODY))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_settings = false;
                        this.home_active = false;
                        this.ai_workspace_active = true;
                        cx.notify();
                    }));

                if is_ai_active {
                    ai_tab = ai_tab
                        .bg(bg_primary())
                        .border_t_1()
                        .border_x_1()
                        .border_color(border_color())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text_primary());
                } else {
                    ai_tab = ai_tab
                        .text_color(text_secondary())
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()));
                }

                ai_tab = ai_tab
                    .child(
                        svg()
                            .path("icons/ai-chat.svg")
                            .size(spx(13.0))
                            .text_color(if is_ai_active { accent() } else { icon_muted() }),
                    )
                    .child("AI 会话")
                    .when(self.ai_active_request_id.is_some(), |d| {
                        d.child(
                            div()
                                .id("ai-ws-tab-bg-indicator")
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .tooltip(make_tooltip("AI 后台任务运行中"))
                                .child(
                                    svg()
                                        .path("icons/background-tasks.svg")
                                        .size(spx(12.0))
                                        .text_color(accent()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("close-ai-workspace-tab")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(18.0))
                            .rounded(spx(4.0))
                            .hover(|s| s.bg(bg_tertiary()))
                            .tooltip(make_tooltip("关闭 AI 会话"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_ai_workspace();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(11.0))
                                    .text_color(text_secondary()),
                            ),
                    );
                tabs_row = tabs_row.child(ai_tab);
            }

            for (host_idx, host) in self.host_tabs.iter().enumerate() {
                let Some((idx, sess)) = self
                    .sessions
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.session_id == host.active)
                else {
                    continue;
                };

                let is_active = !self.home_active
                    && !self.ai_workspace_active
                    && self.active_session_idx == Some(idx);
                let dot_color = if sess.disconnected {
                    danger()
                } else {
                    success()
                };
                let title = sess.title.clone();
                let drag_title = title.clone();
                let can_drag_host_tab = self.app_mode == AppMode::Ssh
                    && !self.home_active
                    && !self.ai_workspace_active
                    && !self.show_settings
                    && self.active_session_idx.is_some();

                let mut tab = div()
                    .id(("host-tab", host_idx))
                    .flex_shrink_0()
                    .max_w(spx(208.0))
                    .flex()
                    .items_center()
                    .gap(spx(7.0))
                    .h(spx(31.0))
                    .px(spx(11.0))
                    .rounded_t(spx(7.0))
                    .cursor_pointer()
                    .text_size(spx(metrics::BODY))
                    .when(can_drag_host_tab, |d| {
                        d.on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                                this.tab_split_drag = Some(crate::ui::TabSplitDrag {
                                    session_idx: idx,
                                    label: drag_title.clone(),
                                    start: ev.position,
                                    current: ev.position,
                                    active: false,
                                    target: None,
                                });
                            }),
                        )
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.tab_split_drag = None;
                            this.tab_context_menu = Some(TabContextMenu {
                                session_idx: idx,
                                is_host_tab: true,
                                pos: ev.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if std::mem::take(&mut this.suppress_next_tab_click) {
                            return;
                        }
                        this.activate_terminal(idx);
                        cx.notify();
                    }));

                if is_active {
                    tab = tab
                        .bg(bg_primary())
                        .border_t_1()
                        .border_x_1()
                        .border_color(border_color())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text_primary());
                } else {
                    tab = tab
                        .text_color(text_secondary())
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()));
                }

                tab = tab
                    .child(div().size(spx(6.5)).rounded_full().bg(dot_color))
                    .child(div().min_w_0().truncate().child(title))
                    .when(self.host_has_ai_background_task(&host.connection_id), |d| {
                        d.child(
                            div()
                                .id(("host-tab-bg-task", host_idx))
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .tooltip(make_tooltip("AI 后台任务运行中"))
                                .child(
                                    svg()
                                        .path("icons/background-tasks.svg")
                                        .size(spx(12.0))
                                        .text_color(accent()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(("close-tab", host_idx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(18.0))
                            .rounded(spx(4.0))
                            .hover(|s| s.bg(bg_tertiary()))
                            .tooltip(make_tooltip("关闭此连接的所有终端"))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tabs(idx, true);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(11.0))
                                    .text_color(text_secondary()),
                            ),
                    );
                tabs_row = tabs_row.child(tab);
            }

            tabs_row = tabs_row.child(
                div()
                    .id("quick-connect-titlebar-btn")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb(spx(3.0))
                    .size(spx(26.0))
                    .rounded(spx(metrics::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .when(self.quick_connect.is_some(), |d| d.bg(bg_active_pill()))
                    .tooltip(make_tooltip("打开 SSH 连接"))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                        this.open_quick_connect(event.position().x, window, cx);
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(spx(14.0))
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
                    .mb(spx(8.0))
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child(label),
            );
        }

        div()
            .flex()
            .items_center()
            .h(spx(metrics::BAR)).flex_shrink_0()
            .w_full()
            .bg(bg_secondary())
            // Home zone aligned with the 48px left module rail.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(spx(metrics::RAIL))
                    .h_full()
                    .child(
                        div()
                            .id("titlebar-home-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(28.0))
                            .rounded(spx(metrics::RADIUS))
                            .cursor_pointer()
                            .when(home_active, |d| {
                                d.bg(bg_active_pill())
                            })
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("连接管理首页"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_settings = false;
                                this.show_resources_popup = false;
                                this.app_mode = AppMode::Ssh;
                                this.ai_workspace_active = false;
                                this.home_active = true;
                                cx.notify();
                            }))
                            .child(svg().path("icons/home.svg").size(spx(15.0)).text_color(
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
                    .gap(spx(3.0))
                    .mr(spx(8.0))
                    .when(self.prefs.titlebar_shortcuts_visible, |d| {
                        d.child(
                            div()
                                .id("titlebar-shortcuts-btn")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(28.0))
                                .rounded(spx(metrics::RADIUS))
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
                                        .size(spx(14.0))
                                        .text_color(if self.show_shortcuts {
                                            text_primary()
                                        } else {
                                            icon_muted()
                                        }),
                                ),
                        )
                    })
                    .when(self.prefs.titlebar_resources_visible, |d| {
                        d.child(
                            div()
                                .id("titlebar-resources-btn")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(28.0))
                                .rounded(spx(metrics::RADIUS))
                                .cursor_pointer()
                                .when(self.show_resources_popup, |d| d.bg(bg_active_pill()))
                                .hover(|s| s.bg(bg_active_pill()))
                                .tooltip(make_tooltip("资源占用"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_shortcuts = false;
                                    this.show_resources_popup = !this.show_resources_popup;
                                    if this.show_resources_popup {
                                        this.self_mem_bytes =
                                            this.backend.sample_self_memory_bytes();
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/activity.svg")
                                        .size(spx(14.0))
                                        .text_color(if self.show_resources_popup {
                                            accent()
                                        } else {
                                            icon_muted()
                                        }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("titlebar-settings-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(28.0))
                            .rounded(spx(metrics::RADIUS))
                            .cursor_pointer()
                            .when(self.show_settings, |d| {
                                d.bg(bg_active_pill())
                            })
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("设置 (Ctrl+,)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_resources_popup = false;
                                this.show_shortcuts = false;
                                this.show_settings = !this.show_settings;
                                if this.show_settings {
                                    this.known_hosts = this.backend.list_known_hosts();
                                    this.self_mem_bytes =
                                        this.backend.sample_self_memory_bytes();
                                    if this.status_line.starts_with("已打开")
                                        || this.status_line.starts_with("已切换至")
                                    {
                                        "就绪".clone_into(&mut this.status_line);
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/settings.svg")
                                    .size(spx(14.0))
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
                            .w(spx(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Min)
                            .hover(|s| s.bg(bg_hover()))
                            .child(
                                svg()
                                    .path("icons/win-min.svg")
                                    .size(spx(13.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .id("win-max")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(spx(42.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Max)
                            .hover(|s| s.bg(bg_hover()))
                            .child(
                                svg()
                                    .path("icons/win-max.svg")
                                    .size(spx(12.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(spx(44.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Close)
                            .hover(|s| s.bg(rgb(0x00c4_2b1c)))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(13.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
    }

    fn render_module_rail(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rail = div()
            .flex()
            .flex_col()
            .items_center()
            .w(spx(metrics::RAIL))
            .h_full()
            .flex_shrink_0()
            .pt(spx(6.0))
            .gap(spx(5.0))
            .bg(bg_secondary());

        for (idx, (mode, label, icon_path, tip)) in [
            (AppMode::Ssh, "SSH", "icons/terminal.svg", "SSH 终端与连接"),
            (
                AppMode::Database,
                "DB",
                "icons/database.svg",
                "数据库工作台",
            ),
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
                .gap(spx(3.0))
                .flex_shrink_0()
                .w(spx(38.0))
                .h(spx(46.0))
                .rounded(spx(9.0))
                .cursor_pointer()
                .tooltip(make_tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_settings = false;
                    this.show_resources_popup = false;
                    if mode == AppMode::Ssh && this.app_mode == AppMode::Ssh {
                        this.ai_workspace_active = false;
                        this.home_active = true;
                    }
                    this.app_mode = mode;
                    cx.notify();
                }));

            if active {
                btn = btn
                    .bg(bg_active_pill())
                    .border_1()
                    .border_color(border_color())
                    .child(
                        div()
                            .absolute()
                            .left(px(-5.0))
                            .top(px(11.0))
                            .w(spx(3.0))
                            .h(spx(22.0))
                            .rounded_full()
                            .bg(accent()),
                    );
            } else {
                btn = btn.hover(|s| s.bg(bg_hover()));
            }

            let fg = if active { text_primary() } else { icon_muted() };
            btn = btn
                .child(svg().path(icon_path).size(spx(17.0)).text_color(fg))
                .child(
                    div()
                        .text_size(spx(10.0))
                        .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                        .text_color(fg)
                        .child(label),
                );
            rail = rail.child(btn);
        }
        rail
    }

    #[allow(clippy::too_many_lines)]
    fn sync_ai_drawer_to_session(&mut self, idx: usize) {
        let Some(conn_id) = self.sessions.get(idx).map(|s| s.connection_id.clone()) else {
            return;
        };
        let scope_id = self
            .backend
            .ensure_ai_scope_for_hosts(std::slice::from_ref(&conn_id), &self.connections);
        if self.ai_active_scope_id == scope_id {
            self.refresh_ai_knowledge();
            return;
        }
        if let Some(existing) = self
            .ai_threads
            .iter()
            .find(|t| !t.archived && t.scope_id == scope_id)
        {
            let tid = existing.id.clone();
            self.switch_ai_thread(scope_id, tid);
        } else {
            self.ai_workspace_hosts = vec![conn_id];
            self.new_ai_thread();
        }
        self.refresh_ai_knowledge();
    }

    fn toggle_panel(&mut self, idx: usize, panel: DockPanel) {
        let tool = Self::tool_for_panel(panel);
        let edge = tool.map_or(crate::ui::WorkspaceEdge::Left, |t| {
            self.workspace_layout.edge_of(t)
        });
        let slot = match edge {
            crate::ui::WorkspaceEdge::Left => &mut self.left_dock_panel,
            crate::ui::WorkspaceEdge::Right => &mut self.right_dock_panel,
        };
        let sess = &mut self.sessions[idx];
        let closing = !sess.docker_selected && *slot == panel;
        sess.docker_selected = false;
        if *slot == DockPanel::Monitor {
            self.backend.stop_monitor(&sess.connection_id);
        }
        // If panel was open on the opposite edge, close it there too.
        let opp_slot = match edge {
            crate::ui::WorkspaceEdge::Left => &mut self.right_dock_panel,
            crate::ui::WorkspaceEdge::Right => &mut self.left_dock_panel,
        };
        if *opp_slot == panel {
            *opp_slot = DockPanel::None;
        }
        let next = if closing { DockPanel::None } else { panel };
        match edge {
            crate::ui::WorkspaceEdge::Left => self.left_dock_panel = next,
            crate::ui::WorkspaceEdge::Right => self.right_dock_panel = next,
        }
        match next {
            DockPanel::Ai => self.sync_ai_drawer_to_session(idx),
            DockPanel::Sftp => {
                let path = sess
                    .pwd_tracker
                    .current_pwd()
                    .filter(|_| sess.sftp_follow_cwd)
                    .unwrap_or(&sess.sftp_dir)
                    .to_owned();
                self.backend
                    .load_sftp_path_chain(sess.session_id.clone(), path);
            }
            DockPanel::Monitor => self
                .backend
                .start_monitor(sess.connection_id.clone(), sess.session_id.clone()),
            DockPanel::Batch if self.batch_selected_ids.is_empty() => {
                self.batch_selected_ids = self
                    .sessions
                    .iter()
                    .filter(|s| !s.disconnected)
                    .map(|s| s.session_id.clone())
                    .collect();
            }
            _ => {}
        }
    }

    fn toggle_docker(&mut self, idx: usize) {
        let sess = &mut self.sessions[idx];
        sess.docker_open = true;
        sess.docker_selected = !sess.docker_selected;
        if sess.docker_selected {
            self.backend.load_docker(sess.session_id.clone());
        }
    }

    fn reconnect_terminal(&mut self, idx: usize) {
        let sess = &self.sessions[idx];
        if !sess.disconnected || sess.connection_id.starts_with("adhoc:") {
            return;
        }
        self.status_line = format!("正在重新连接 {}…", sess.title);
        self.backend.connect_for_pane(
            sess.connection_id.clone(),
            120,
            36,
            Some(crate::backend::PaneRequest::Reconnect(
                sess.session_id.clone(),
            )),
        );
    }

    pub(crate) fn can_send_snippet(&self, sid: &SessionId) -> bool {
        self.terminal_input_enabled()
            && !self.sync_input_enabled
            && self
                .focused_idx()
                .and_then(|i| self.sessions.get(i))
                .is_some_and(|s| &s.session_id == sid && !s.disconnected && !s.docker_selected)
    }

    fn focused_idx(&self) -> Option<usize> {
        if self.split_focus_secondary {
            self.split_secondary_idx.or(self.active_session_idx)
        } else {
            self.active_session_idx
        }
    }

    fn workspace_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key = ks.key.to_ascii_lowercase();
        if self.app_mode != AppMode::Ssh
            || self.show_settings
            || self.pending_host_key.is_some()
            || self.conn_modal.open
            || self.db_ui.modal.open
            || self.sftp_editor.is_some()
            || self.jump_open
            || self.show_shortcuts
            || self.show_resources_popup
            || self.sftp_context_menu.is_some()
            || self.conn_context_menu.is_some()
            || self.group_context_menu.is_some()
            || self.sftp_props_modal.is_some()
            || self.sftp_dir_sync_modal.is_some()
            || self.sftp_conflict_modal.is_some()
            || mods.alt
            || mods.platform
        {
            return false;
        }
        let focused = self.any_input_focused(window, cx);
        if self.home_active || self.active_session_idx.is_none() {
            if mods.control || mods.shift {
                return false;
            }
            let searching = self
                .inputs
                .get(&InputId::ConnSearch)
                .is_some_and(|input| input.read(cx).is_focused(window));
            if key == "/" && !focused {
                self.focus_input(InputId::ConnSearch, window, cx);
            } else if (!focused || searching)
                && matches!(key.as_str(), "up" | "down" | "enter" | "space")
                && !(searching && key == "space")
            {
                if !event.is_held || matches!(key.as_str(), "up" | "down") {
                    self.navigate_connections(&key, window, cx);
                }
            } else if key == "escape" && self.conn_cursor.take().is_some() {
                cx.notify();
            } else {
                return false;
            }
            return true;
        }
        if focused {
            return false;
        }
        let Some(primary) = self.active_session_idx else {
            return false;
        };
        let idx = self.focused_idx().unwrap_or(primary);
        let cid = self.sessions[primary].connection_id.clone();
        match (mods.control, mods.shift, key.as_str()) {
            (false, false, "r")
                if self.sessions[idx].disconnected && !self.sessions[idx].docker_selected =>
            {
                if !event.is_held {
                    self.reconnect_terminal(idx);
                }
            }
            (true, false, "k") if !self.sessions[idx].docker_selected => {
                if self.sync_input_enabled {
                    self.status_line = "请先关闭同步输入，再快速运行命令片段".to_owned();
                } else if !self.sessions[idx].disconnected {
                    self.open_snippet_picker(self.sessions[idx].session_id.clone(), window, cx);
                }
            }
            (true, false, "b") => self.toggle_panel(primary, DockPanel::Sftp),
            (true, true, "a") => self.toggle_panel(primary, DockPanel::Ai),
            (true, true, "m") => self.toggle_panel(primary, DockPanel::Monitor),
            (true, true, "b") => self.toggle_panel(primary, DockPanel::Batch),
            (true, true, "s") => self.toggle_panel(primary, DockPanel::Snippets),
            (true, true, "d") => self.toggle_docker(primary),
            (true, true, "t") if !cid.starts_with("adhoc:") => {
                if !event.is_held {
                    self.backend.connect_saved(cid, 120, 36);
                }
            }
            (true, _, "tab") => {
                let tabs: Vec<_> = self
                    .sessions
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.connection_id == cid)
                    .map(|(i, _)| i)
                    .collect();
                if let Some(i) = tabs.iter().position(|&n| n == idx) {
                    let next = tabs[if mods.shift {
                        (i + tabs.len() - 1) % tabs.len()
                    } else {
                        (i + 1) % tabs.len()
                    }];
                    if Some(next) == self.split_secondary_idx || next == primary {
                        self.split_focus_secondary = next != primary;
                        self.clear_term_matches();
                    } else {
                        self.activate_terminal(next);
                    }
                    self.sessions[next].docker_selected = false;
                    self.reveal_tab(next);
                }
            }
            (false, true, "pageup" | "pagedown") => {
                self.sessions[idx].terminal.scroll_page(key == "pageup")
            }
            _ => return false,
        }
        cx.notify();
        true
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
        let focused_idx = self.focused_idx().unwrap_or(idx);
        let left_tools = self
            .workspace_layout
            .tools_on(crate::ui::WorkspaceEdge::Left);
        let right_tools = self
            .workspace_layout
            .tools_on(crate::ui::WorkspaceEdge::Right);

        let mut left_toolbar = div()
            .id("session-tools-left")
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(spx(4.0))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if ev.dragging()
                    && let Some(drag) = this.tool_drag.as_mut()
                    && drag.active
                    && drag.target_edge != crate::ui::WorkspaceEdge::Left
                {
                    drag.target_edge = crate::ui::WorkspaceEdge::Left;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .my(spx(5.0))
                    .w(spx(24.0))
                    .h(px(1.0))
                    .flex_shrink_0()
                    .bg(border_subtle()),
            );
        for tool in left_tools {
            left_toolbar =
                left_toolbar.child(self.render_tool_icon_btn(idx, tool, docker_active, cx));
        }

        let right_rail = (!right_tools.is_empty()).then(|| {
            let mut r = div()
                .id("session-tools-right")
                .flex()
                .flex_col()
                .items_center()
                .w(spx(metrics::RAIL))
                .flex_shrink_0()
                .h_full()
                .py(spx(8.0))
                .gap(spx(4.0))
                .bg(bg_secondary())
                .border_l_1()
                .border_color(border_subtle())
                .overflow_y_scroll()
                .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                    if ev.dragging()
                        && let Some(drag) = this.tool_drag.as_mut()
                        && drag.active
                        && drag.target_edge != crate::ui::WorkspaceEdge::Right
                    {
                        drag.target_edge = crate::ui::WorkspaceEdge::Right;
                        cx.notify();
                    }
                }));
            for tool in right_tools {
                r = r.child(self.render_tool_icon_btn(idx, tool, docker_active, cx));
            }
            r
        });

        let left_drawer = (!docker_active && self.left_dock_panel != DockPanel::None)
            .then(|| self.render_drawer_panel(idx, &connection_id, self.left_dock_panel, cx));
        let left_drawer_resizer = left_drawer
            .is_some()
            .then(|| self.render_drawer_resizer(self.left_dock_panel, false, cx));
        let right_drawer = (!docker_active && self.right_dock_panel != DockPanel::None)
            .then(|| self.render_drawer_panel(idx, &connection_id, self.right_dock_panel, cx));
        let right_drawer_resizer = right_drawer
            .is_some()
            .then(|| self.render_drawer_resizer(self.right_dock_panel, true, cx));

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

        let mut left_subtabs = div()
            .id("terminal-tabs")
            .track_scroll(&self.terminal_scroll)
            .flex()
            .items_center()
            .gap(spx(3.0))
            .min_w_0()
            .overflow_x_scroll();
        for (s_idx, tab_no, is_disc) in sibling_tabs {
            let is_cur = s_idx == focused_idx && !docker_active;
            left_subtabs = left_subtabs.child(
                div()
                    .id(("subtab-term", s_idx))
                    .group("terminal-tab")
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .px(spx(8.0))
                    .h(spx(26.0))
                    .rounded(spx(metrics::RADIUS))
                    .cursor_pointer()
                    .text_size(spx(12.0))
                    .when(is_cur, |d| {
                        d.bg(bg_primary())
                            .border_1()
                            .border_color(border_color())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                    })
                    .when(!is_cur, |d| {
                        d.text_color(text_secondary())
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                            this.tab_split_drag = Some(crate::ui::TabSplitDrag {
                                session_idx: s_idx,
                                label: format!("终端 {tab_no}"),
                                start: ev.position,
                                current: ev.position,
                                active: false,
                                target: None,
                            });
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.tab_split_drag = None;
                            this.tab_context_menu = Some(TabContextMenu {
                                session_idx: s_idx,
                                is_host_tab: false,
                                pos: ev.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if std::mem::take(&mut this.suppress_next_tab_click) {
                            return;
                        }
                        if Some(s_idx) == this.split_secondary_idx {
                            this.split_focus_secondary = true;
                        } else if Some(s_idx) == this.active_session_idx {
                            this.split_focus_secondary = false;
                        } else {
                            this.activate_terminal(s_idx);
                        }
                        this.clear_term_matches();
                        this.sessions[s_idx].docker_selected = false;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/terminal.svg")
                            .size(spx(11.5))
                            .text_color(if is_cur { accent() } else { icon_muted() }),
                    )
                    .child(div().size(spx(5.5)).rounded_full().bg(if is_disc {
                        danger()
                    } else {
                        success()
                    }))
                    .child(format!("终端 {tab_no}"))
                    .when(self.session_has_ai_background_task(&sess.session_id), |d| {
                        d.child(
                            div()
                                .id(("subtab-bg-task", s_idx))
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .tooltip(make_tooltip("AI 后台任务运行中"))
                                .child(
                                    svg()
                                        .path("icons/background-tasks.svg")
                                        .size(spx(11.0))
                                        .text_color(accent()),
                                ),
                        )
                    })
                    .when(is_disc, |d| {
                        d.child(
                            div()
                                .text_size(spx(10.0))
                                .text_color(danger())
                                .child("已断开"),
                        )
                    })
                    .child(
                        div()
                            .id(("close-terminal", s_idx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(15.0))
                            .rounded(spx(4.0))
                            .hover(|s| s.bg(bg_tertiary()))
                            .tooltip(make_tooltip("关闭终端"))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_session(s_idx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(10.0))
                                    .text_color(text_secondary()),
                            ),
                    ),
            );
        }

        let sub_tab_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .h(spx(metrics::BAR))
            .flex_shrink_0()
            .w_full()
            .px(spx(8.0))
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                left_subtabs
                    .when(sess.docker_open, |d| {
                        d.child(
                            div()
                                .id("subtab-docker")
                                .flex()
                                .items_center()
                                .gap(spx(5.0))
                                .h(spx(26.0))
                                .px(spx(9.0))
                                .rounded(spx(metrics::RADIUS))
                                .cursor_pointer()
                                .text_size(spx(12.0))
                                .when(docker_active, |d| {
                                    d.bg(bg_primary())
                                        .border_1()
                                        .border_color(border_color())
                                        .font_weight(gpui::FontWeight::MEDIUM)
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
                                .child(svg().path("icons/docker.svg").size(spx(12.0)).text_color(
                                    if docker_active {
                                        accent()
                                    } else {
                                        icon_muted()
                                    },
                                ))
                                .child("Docker"),
                        )
                    })
                    .child(
                        div()
                            .id("subtab-add-term")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(22.0))
                            .rounded(spx(5.0))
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
                                    .size(spx(12.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .when(
                        self.sessions[focused_idx].disconnected
                            && !cid_reconnect.starts_with("adhoc:"),
                        |d| {
                            d.child(
                                div()
                                    .id("subtab-reconnect")
                                    .px(spx(8.0))
                                    .py(px(2.0))
                                    .rounded(spx(5.0))
                                    .bg(accent())
                                    .cursor_pointer()
                                    .text_size(spx(11.0))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reconnect_terminal(focused_idx);
                                        cx.notify();
                                    }))
                                    .child("重新连接 (R)"),
                            )
                        },
                    ),
            )
            .when(self.is_split_active(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(4.0))
                        .child(
                            div()
                                .id("term-split-swap")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(22.0))
                                .rounded(spx(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_active_pill()))
                                .tooltip(make_tooltip("交换分屏"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.swap_split_panes();
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/swap.svg")
                                        .size(spx(12.5))
                                        .text_color(icon_muted()),
                                ),
                        )
                        .child(
                            div()
                                .id("term-split-exit")
                                .flex()
                                .items_center()
                                .gap(spx(3.0))
                                .h(spx(22.0))
                                .px(spx(6.0))
                                .rounded(spx(4.0))
                                .cursor_pointer()
                                .bg(bg_active_pill())
                                .hover(|s| s.opacity(0.88))
                                .tooltip(make_tooltip("退出分屏"))
                                .text_size(spx(11.0))
                                .text_color(accent())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_split();
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/split-exit-v.svg")
                                        .size(spx(12.5))
                                        .text_color(accent()),
                                )
                                .child("退出分屏"),
                        ),
                )
            });

        let bounds_cell = self.terminal_area_bounds.clone();
        let drag_overlay = self
            .tab_split_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| {
                d.target
                    .map(|target| crate::ui::render_split_drop_overlay(target, &d.label))
            });

        let main_pane = if docker_active {
            self.render_docker_view(idx, cx).into_any_element()
        } else {
            let content = if let Some(sec_idx) = self
                .split_secondary_idx
                .filter(|&s| s < self.sessions.len() && s != idx)
            {
                let mode = if self.split_mode == crate::ui::SplitMode::None {
                    crate::ui::SplitMode::Vertical
                } else {
                    self.split_mode
                };
                let is_vert = mode == crate::ui::SplitMode::Vertical;
                let secondary_first = self.split_secondary_side.is_secondary_first();
                let split_resizing = matches!(
                    self.resize_drag,
                    Some(crate::ui::ResizeDrag::TerminalSplit { .. })
                );
                let bounds = self.terminal_area_bounds.get();
                let extent = if is_vert {
                    f32::from(bounds.size.width)
                } else {
                    f32::from(bounds.size.height)
                };
                let first_ratio = if secondary_first {
                    1.0 - self.split_ratio
                } else {
                    self.split_ratio
                };
                let first_px = (extent > 120.0).then(|| {
                    ((extent - 6.0) * first_ratio).clamp(120.0, (extent - 126.0).max(120.0))
                });

                let primary_el =
                    self.render_split_pane_wrapper(idx, !self.split_focus_secondary, false, cx);
                let secondary_el =
                    self.render_split_pane_wrapper(sec_idx, self.split_focus_secondary, true, cx);
                let (first_el, second_el) = if secondary_first {
                    (secondary_el, primary_el)
                } else {
                    (primary_el, secondary_el)
                };

                let first_box = div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .map(|d| match (first_px, is_vert) {
                        (Some(size), true) => d.w(px(size)).h_full().flex_shrink_0(),
                        (Some(size), false) => d.h(px(size)).w_full().flex_shrink_0(),
                        (None, _) => d.flex_1().size_full(),
                    })
                    .child(first_el);
                let second_box = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(second_el);

                let sec_side = self.split_secondary_side;
                let divider = div()
                    .id("term-split-resizer")
                    .group("term-split-resizer")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .when(is_vert, |d| d.w(spx(6.0)).h_full().cursor_col_resize())
                    .when(!is_vert, |d| d.h(spx(6.0)).w_full().cursor_row_resize())
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.click_count >= 2 {
                                this.split_ratio = 0.5;
                                this.resize_drag = None;
                            } else {
                                let start_pos = if is_vert {
                                    f32::from(ev.position.x)
                                } else {
                                    f32::from(ev.position.y)
                                };
                                this.resize_drag = Some(crate::ui::ResizeDrag::TerminalSplit {
                                    start_pos,
                                    start_ratio: this.split_ratio,
                                    container_extent: extent,
                                    mode,
                                    secondary_side: sec_side,
                                });
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .when(is_vert, |d| {
                                d.w(px(if split_resizing { 2.0 } else { 1.0 })).h_full()
                            })
                            .when(!is_vert, |d| {
                                d.h(px(if split_resizing { 2.0 } else { 1.0 })).w_full()
                            })
                            .bg(if split_resizing {
                                accent()
                            } else {
                                border_color()
                            })
                            .group_hover("term-split-resizer", |s| {
                                if is_vert {
                                    s.bg(accent()).w(px(2.0))
                                } else {
                                    s.bg(accent()).h(px(2.0))
                                }
                            }),
                    );

                div()
                    .flex()
                    .when(is_vert, gpui::Styled::flex_row)
                    .when(!is_vert, gpui::Styled::flex_col)
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(first_box)
                    .child(divider)
                    .child(second_box)
                    .into_any_element()
            } else {
                self.render_terminal_pane(idx, true, false, cx)
                    .into_any_element()
            };

            div()
                .relative()
                .flex()
                .flex_1()
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(
                    canvas(
                        move |bounds, _, _| {
                            bounds_cell.set(bounds);
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(content)
                .children(drag_overlay)
                .into_any_element()
        };

        let show_sync_bar = !docker_active && (self.sync_input_open || self.sync_input_enabled);
        let sync_bar = if show_sync_bar {
            Some(self.render_sync_input_bar(cx).into_any_element())
        } else {
            None
        };
        let search_bar = if self.term_search_open {
            Some(self.render_term_search_bar(cx).into_any_element())
        } else {
            None
        };

        let ws_bounds_cell = self.ssh_workspace_bounds.clone();
        let show_right_drop = self
            .tool_drag
            .as_ref()
            .is_some_and(|d| d.active && d.target_edge == crate::ui::WorkspaceEdge::Right);

        div()
            .relative()
            .flex()
            .size_full()
            .child(
                canvas(
                    move |bounds, _, _| {
                        ws_bounds_cell.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(self.render_module_rail(cx).child(left_toolbar))
            .children(left_drawer)
            .children(left_drawer_resizer)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(sub_tab_bar)
                    .children(sync_bar)
                    .children(search_bar)
                    .child(main_pane),
            )
            .children(right_drawer_resizer)
            .children(right_drawer)
            .children(right_rail)
            .when(!self.is_panel_active(DockPanel::Ai), |d| {
                d.when_some(
                    self.render_ai_background_task_float("ssh-ws-task", 16.0, cx),
                    gpui::ParentElement::child,
                )
            })
            .when(show_right_drop, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(spx(56.0))
                        .bg(gpui::Hsla::from(accent()).alpha(0.18))
                        .border_l_2()
                        .border_color(accent())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px(spx(6.0))
                                .py(spx(4.0))
                                .rounded(spx(5.0))
                                .bg(bg_panel())
                                .border_1()
                                .border_color(accent())
                                .text_size(spx(10.5))
                                .text_color(text_primary())
                                .child("右侧"),
                        ),
                )
            })
    }

    #[allow(clippy::too_many_lines)]
    fn render_term_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let match_label = if self
            .search_terminal_index()
            .and_then(|idx| self.sessions[idx].search_terminal())
            .is_none()
        {
            "请先打开容器终端".to_owned()
        } else if self.term_search_query.trim().is_empty() {
            String::new()
        } else if self.term_search_task.is_some() {
            "搜索中…".to_owned()
        } else if self.term_search_hits.is_empty() {
            "无匹配".to_owned()
        } else {
            format!(
                "{}/{}",
                self.term_search_idx + 1,
                self.term_search_hits.len()
            )
        };
        div()
            .flex()
            .flex_shrink_0()
            .w_full()
            .items_center()
            .justify_end()
            .gap(spx(6.0))
            .px(spx(12.0))
            .py(spx(5.0))
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .max_w(spx(340.0))
                    .child(self.input_view(InputId::TermSearch)),
            )
            .when(!match_label.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.0))
                        .text_color(accent())
                        .child(match_label),
                )
            })
            .child(
                div()
                    .id("term-search-prev")
                    .px(spx(6.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .text_size(spx(11.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus_input(InputId::TermSearch, window, cx);
                        this.step_term_search(false);
                        cx.notify();
                    }))
                    .tooltip(make_tooltip("上一个 (Shift+Enter)"))
                    .child("上一个"),
            )
            .child(
                div()
                    .id("term-search-next")
                    .px(spx(6.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .text_size(spx(11.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus_input(InputId::TermSearch, window, cx);
                        this.step_term_search(true);
                        cx.notify();
                    }))
                    .tooltip(make_tooltip("下一个 (Enter)"))
                    .child("下一个"),
            )
            .child(
                div()
                    .id("term-search-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(20.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("关闭搜索 (Esc)"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.term_search_open = false;
                        this.clear_term_matches();
                        this.blur_inputs(window, cx);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/close.svg")
                            .size(spx(11.0))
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
        let (scroll_offset, max_scrollback, visible_rows) = sess.terminal.scrollback_metrics();
        let entity_weak = cx.entity().downgrade();
        let scroll_entity = entity_weak.clone();
        let in_split = self.split_secondary_idx.is_some();
        let is_disconnected = sess.disconnected;
        let disconnect_reason = sess.disconnect_reason.clone();
        let is_saved_conn = !sess.connection_id.starts_with("adhoc:");
        let ime = (focused && self.terminal_input_enabled() && !is_disconnected)
            .then(|| (self.focus_handle.clone(), cx.entity()));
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
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    if this.split_focus_secondary != is_secondary {
                        this.clear_term_matches();
                    }
                    if let Some(sess) = this.sessions.get_mut(sess_idx) {
                        let term = &mut sess.terminal;
                        if event.click_count >= 2 {
                            term.select_unit(event.position, event.click_count >= 3);
                        } else {
                            term.begin_selection(event.position);
                        }
                    }
                    this.term_context_menu = None;
                    this.split_focus_secondary = is_secondary;
                    this.blur_inputs(window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.split_focus_secondary = is_secondary;
                    this.term_context_menu = Some((sess_idx, event.position));
                    this.blur_inputs(window, cx);
                    cx.notify();
                }),
            )
            .cursor_text()
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                if ev.dragging()
                    && let Some(sess) = this.sessions.get_mut(sess_idx)
                    && sess.terminal.extend_selection(ev.position, true)
                {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                    if let Some(sess) = this.sessions.get_mut(sess_idx)
                        && sess.terminal.extend_selection(ev.position, false)
                    {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseUpEvent, _, cx| {
                    if let Some(sess) = this.sessions.get_mut(sess_idx)
                        && sess.terminal.extend_selection(ev.position, false)
                    {
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let Some(sess) = this.sessions.get_mut(sess_idx) else {
                    return;
                };
                let dy = match ev.delta {
                    ScrollDelta::Lines(pt) => pt.y,
                    ScrollDelta::Pixels(pt) => f32::from(pt.y) / sess.terminal.line_height(),
                };
                #[allow(clippy::cast_possible_truncation)]
                let lines = (dy * 3.0).round() as isize;
                if lines != 0 {
                    sess.terminal.scroll_lines(lines);
                    cx.notify();
                }
            }))
            .child(sess.terminal.render_lines())
            .child(crate::ui::terminal_scrollbar(
                format!("term-scroll-{sess_idx}"),
                scroll_offset,
                max_scrollback,
                visible_rows,
                move |offset, _, cx| {
                    let _ = scroll_entity.update(cx, |this, cx| {
                        if let Some(s) = this.sessions.get_mut(sess_idx) {
                            s.terminal.set_scroll_offset(offset);
                            cx.notify();
                        }
                    });
                },
            ))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let _ = entity_weak.update(cx, |this, cx| {
                            if let Some(sess) = this.sessions.get_mut(sess_idx) {
                                let (cols, rows) = sess.terminal.layout_grid(bounds, window);
                                if let Some((c, r)) = sess.terminal.resize_if_needed(cols, rows) {
                                    this.backend.resize_ssh(sess.session_id.clone(), c, r);
                                    cx.notify();
                                }
                            }
                        });
                    },
                    move |bounds, (), window, cx| {
                        if let Some((handle, entity)) = ime
                            && handle.is_focused(window)
                        {
                            window.handle_input(
                                &handle,
                                gpui::ElementInputHandler::new(bounds, entity),
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when(is_disconnected, |d| {
                d.child(
                    div()
                        .id(("term-reconnect-overlay", sess_idx))
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::Hsla::from(bg_primary()).alpha(0.72))
                        .cursor_default()
                        .occlude()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(spx(12.0))
                                .max_w(spx(360.0))
                                .px(spx(32.0))
                                .py(spx(24.0))
                                .rounded(spx(12.0))
                                .bg(bg_secondary())
                                .border_1()
                                .border_color(border_color())
                                .shadow_lg()
                                .child(
                                    svg()
                                        .path("icons/refresh.svg")
                                        .size(spx(24.0))
                                        .text_color(text_secondary()),
                                )
                                .child(
                                    div()
                                        .text_size(spx(14.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(text_primary())
                                        .child("连接已断开"),
                                )
                                .when_some(disconnect_reason, |card, reason| {
                                    card.child(
                                        div()
                                            .max_w(spx(296.0))
                                            .text_size(spx(12.0))
                                            .text_color(text_secondary())
                                            .truncate()
                                            .child(reason),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spx(8.0))
                                        .pt(px(2.0))
                                        .when(is_saved_conn, |row| {
                                            let auto_rec = self
                                                .sessions
                                                .get(sess_idx)
                                                .is_some_and(|s| s.auto_reconnecting);
                                            row.when(auto_rec, |r| {
                                                r.child(
                                                    div()
                                                        .id(("overlay-cancel-autorec", sess_idx))
                                                        .px(spx(12.0))
                                                        .py(spx(6.0))
                                                        .rounded(spx(6.0))
                                                        .bg(bg_tertiary())
                                                        .border_1()
                                                        .border_color(border_color())
                                                        .text_size(spx(12.0))
                                                        .text_color(text_secondary())
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(bg_hover()))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                if let Some(s) =
                                                                    this.sessions.get_mut(sess_idx)
                                                                {
                                                                    s.auto_reconnecting = false;
                                                                }
                                                                "已取消自动重连".clone_into(
                                                                    &mut this.status_line,
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child("取消自动重连"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id(("overlay-reconnect-btn", sess_idx))
                                                    .px(spx(18.0))
                                                    .py(spx(6.0))
                                                    .rounded(spx(6.0))
                                                    .bg(accent())
                                                    .text_size(spx(12.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(accent_text())
                                                    .cursor_pointer()
                                                    .hover(|s| s.opacity(0.9))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        if let Some(s) =
                                                            this.sessions.get_mut(sess_idx)
                                                        {
                                                            s.auto_reconnecting = false;
                                                        }
                                                        this.reconnect_terminal(sess_idx);
                                                        cx.notify();
                                                    }))
                                                    .child("重新连接"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("overlay-close-btn", sess_idx))
                                                .px(spx(14.0))
                                                .py(spx(6.0))
                                                .rounded(spx(6.0))
                                                .bg(bg_tertiary())
                                                .border_1()
                                                .border_color(border_color())
                                                .text_size(spx(12.5))
                                                .text_color(text_primary())
                                                .cursor_pointer()
                                                .hover(|s| s.bg(bg_hover()))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.close_session(sess_idx);
                                                    cx.notify();
                                                }))
                                                .child("关闭终端"),
                                        ),
                                )
                                .when(is_saved_conn, |card| {
                                    card.child(
                                        div()
                                            .text_size(spx(11.0))
                                            .text_color(text_secondary())
                                            .child("按 R 键快速重连"),
                                    )
                                }),
                        ),
                )
            })
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_inline_bars(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let inline_op_bar = if let Some(op) = &self.sftp_inline_op {
            let tag = match op {
                SftpInlineOp::Rename { .. } => "重命名",
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .mb(spx(6.0))
                    .child(div().text_size(spx(10.5)).text_color(accent()).child(tag))
                    .child(div().flex_1().child(self.input_view(InputId::SftpRename)))
                    .child(
                        div()
                            .id("sftp-inline-op-ok")
                            .px(spx(7.0))
                            .py(spx(4.0))
                            .rounded(spx(5.0))
                            .bg(accent())
                            .cursor_pointer()
                            .text_size(spx(11.0))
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
                            .px(spx(6.0))
                            .py(spx(4.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .cursor_pointer()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.sftp_inline_op = None;
                                this.blur_inputs(window, cx);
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
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .mb(spx(6.0))
                    .child(div().flex_1().child(self.input_view(InputId::SftpMkdir)))
                    .child(
                        div()
                            .id("sftp-mkdir-ok")
                            .px(spx(8.0))
                            .py(spx(4.0))
                            .rounded(spx(5.0))
                            .bg(accent())
                            .cursor_pointer()
                            .text_size(spx(11.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_sftp_mkdir();
                                this.set_input_value(InputId::SftpMkdir, "", cx);
                                cx.notify();
                            }))
                            .child("创建"),
                    )
                    .child(
                        div()
                            .id("sftp-mkdir-cancel")
                            .px(spx(6.0))
                            .py(spx(4.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .cursor_pointer()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.sftp_mkdir_open = false;
                                this.set_input_value(InputId::SftpMkdir, "", cx);
                                this.blur_inputs(window, cx);
                                cx.notify();
                            }))
                            .child("×"),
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

impl LiteConnectGpuiApp {
    pub(crate) fn push_toast(
        &mut self,
        tone: crate::ui::ToastTone,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let msg = message.into();
        if self.toasts.last().is_some_and(|t| t.message == msg) {
            return;
        }
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.saturating_add(1);
        self.toasts.push(crate::ui::ToastItem {
            id,
            tone,
            message: msg,
        });
        if self.toasts.len() > 3 {
            let overflow = self.toasts.len() - 3;
            self.toasts.drain(0..overflow);
        }
        let delay = Duration::from_millis(tone.auto_dismiss_ms());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |app, cx| {
                app.dismiss_toast(id, cx);
            });
        })
        .detach();
    }

    pub(crate) fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let prev = self.toasts.len();
        self.toasts.retain(|t| t.id != id);
        if self.toasts.len() != prev {
            cx.notify();
        }
    }

    fn sync_status_toast(&mut self, cx: &mut Context<Self>) {
        if self.status_line == self.last_toasted_status {
            return;
        }
        let msg = self.status_line.clone();
        self.last_toasted_status.clone_from(&msg);
        if let Some(tone) = crate::ui::infer_toast_tone(&msg) {
            self.push_toast(tone, msg, cx);
        }
    }
}

impl Render for LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(metrics::BASE_REM_SIZE * self.prefs.ui_scale));
        self.schedule_terminal_search(cx);
        self.sync_status_toast(cx);
        let workspace_content = if self.show_settings {
            self.render_settings_page(cx).into_any_element()
        } else {
            match self.app_mode {
                AppMode::Ssh if self.ai_workspace_active => {
                    self.render_ai_workspace_page(cx).into_any_element()
                }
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
            .font_family(metrics::ui_font())
            .text_size(spx(metrics::BODY))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                this.handle_root_mouse_move(ev, cx);
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_pointer_drag(cx);
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_pointer_drag(cx);
                }),
            )
            .child(self.render_titlebar(cx))
            .child({
                let show_rail = self.show_settings
                    || self.app_mode != AppMode::Ssh
                    || self.ai_workspace_active
                    || self.home_active
                    || self.active_session_idx.is_none();
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_hidden()
                    .pt(px(2.0))
                    .pr(spx(6.0))
                    .pb(spx(6.0))
                    .when(!show_rail, |d| d.pl(spx(6.0)))
                    .when(show_rail, |d| d.child(self.render_module_rail(cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(spx(10.0))
                            .border_1()
                            .border_color(border_color())
                            .bg(bg_primary())
                            .overflow_hidden()
                            .child(workspace_content),
                    )
            })
            // Compact bottom status strip.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(spx(24.0)).flex_shrink_0().border_t_1().border_color(border_subtle())
                    .px(spx(12.0))
                    .bg(bg_secondary())
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(metrics::GAP)).min_w_0()
                            .child(div().truncate().child(self.status_line.clone()))
                            .when_some(self.transfer_line.clone(), |d, line| {
                                d.child(div().text_color(accent()).child(line))
                            }),
                    )
                    .child({
                        let scale_pct = metrics::ui_scale_percent(self.prefs.ui_scale);
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(10.0))
                            .flex_shrink_0()
                            .when(scale_pct != 100, |d| {
                                d.child(
                                    div()
                                        .id("status-ui-scale-reset")
                                        .px(spx(6.0))
                                        .py(px(1.0))
                                        .rounded(spx(4.0))
                                        .bg(bg_active_pill())
                                        .text_size(spx(10.5))
                                        .text_color(accent_text())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_hover()))
                                        .tooltip(make_tooltip("点击恢复 100% 界面缩放 (Ctrl+0)"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.set_ui_scale(1.0, window, cx);
                                        }))
                                        .child(format!("缩放 {scale_pct}%")),
                                )
                            })
                            .child(
                                div()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .child(format!(
                                        "{} 个连接   /   {} 个终端",
                                        self.host_tabs.iter().count(),
                                        self.sessions.len()
                                    )),
                            )
                    }),
            );

        if self.conn_modal.open {
            root = root.child(self.render_connection_modal(cx));
        }
        if self.ai_knowledge_open {
            root = root.child(self.render_ai_knowledge_modal(cx));
        }
        for el in self.render_db_modals(cx) {
            root = root.child(el);
        }
        if let Some(overlay) = self.render_db_overlays(window.viewport_size(), cx) {
            root = root.child(overlay);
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
        if let Some(conflict) = &self.sftp_conflict_modal {
            let pending = self.sftp_conflict_queue.len();
            root = root.child(Self::render_sftp_conflict_modal(conflict, pending, cx));
        }
        if let Some(ctx_target) = &self.sftp_context_menu {
            root =
                root.child(self.render_sftp_context_menu(ctx_target, window.viewport_size(), cx));
        }
        if let Some(gmenu) = &self.group_context_menu {
            root = root.child(self.render_group_context_menu(gmenu, window.viewport_size(), cx));
        }
        if let Some(menu) = &self.conn_context_menu {
            root = root.child(self.render_conn_context_menu(menu, window.viewport_size(), cx));
        }
        if let Some((sess_idx, pos)) = self.term_context_menu {
            root = root.child(self.render_term_context_menu(
                sess_idx,
                pos,
                window.viewport_size(),
                cx,
            ));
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
        if let Some(picker) = &self.quick_connect {
            root = root.child(self.render_quick_connect(picker, window, cx));
        }
        if self.jump_open {
            root = root.child(self.render_jump_palette(cx));
        }
        if !self.toasts.is_empty() {
            let entity = cx.entity();
            root = root.child(crate::ui::render_toast_stack(
                &self.toasts,
                move |id, _, cx| {
                    entity.update(cx, |app, cx| {
                        app.dismiss_toast(id, cx);
                    });
                },
            ));
        }

        if let Some(menu) = &self.tool_context_menu {
            root = root.child(self.render_tool_context_menu(*menu, window.viewport_size(), cx));
        }
        if let Some(menu) = &self.tab_context_menu {
            root = root.child(self.render_tab_context_menu(*menu, window.viewport_size(), cx));
        }

        if let Some(drag) = &self.tab_split_drag
            && drag.active
        {
            root = root.child(crate::ui::render_tab_drag_pill(drag.current, &drag.label));
        }
        if let Some(drag) = &self.tool_drag
            && drag.active
        {
            let hint = if drag.target_edge == crate::ui::WorkspaceEdge::Right {
                format!("停靠右侧 · {}", drag.tool.label())
            } else {
                format!("调整图标 · {}", drag.tool.label())
            };
            root = root.child(
                div()
                    .absolute()
                    .left(drag.current.x + px(12.0))
                    .top(drag.current.y + px(12.0))
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .px(spx(10.0))
                    .py(spx(5.0))
                    .rounded(spx(metrics::RADIUS))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(accent())
                    .shadow_lg()
                    .text_size(spx(11.5))
                    .text_color(text_primary())
                    .child(
                        svg()
                            .path(drag.tool.icon())
                            .size(spx(12.5))
                            .text_color(accent()),
                    )
                    .child(hint),
            );
        }
        if let Some(drag) = &self.conn_drag
            && drag.active
        {
            let hint = if let Some(gid) = &drag.hover_group_id {
                let gname = self
                    .groups
                    .iter()
                    .find(|g| g.id == *gid)
                    .map_or("分组", |g| g.name.as_str());
                format!("移入 {gname} · {}", drag.label)
            } else {
                format!("拖动连接 · {}", drag.label)
            };
            root = root.child(
                div()
                    .absolute()
                    .left(drag.current.x + px(12.0))
                    .top(drag.current.y + px(12.0))
                    .px(spx(10.0))
                    .py(spx(5.0))
                    .rounded(spx(metrics::RADIUS))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(accent())
                    .shadow_lg()
                    .text_size(spx(11.5))
                    .text_color(text_primary())
                    .child(hint),
            );
        }

        if self.sftp_pending_center_dir.as_deref() == Some("/") {
            self.sftp_pending_center_dir = None;
            self.sftp_pending_center_row.set(None);
            self.sftp_scroll
                .set_offset(gpui::point(self.sftp_scroll.offset().x, px(0.0)));
        } else if let Some(row_ix) = self.sftp_pending_center_row.take() {
            self.sftp_pending_center_dir = None;
            let scroll = self.sftp_scroll.clone();
            let entity = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let viewport = scroll.bounds();
                if let Some(item) = scroll.bounds_for_item(row_ix) {
                    let clamped_y = compute_centered_scroll_y(
                        f32::from(viewport.top()),
                        f32::from(viewport.size.height),
                        f32::from(item.top()),
                        f32::from(item.size.height),
                        f32::from(scroll.max_offset().y),
                    );
                    scroll.set_offset(gpui::point(scroll.offset().x, px(clamped_y)));
                    let _ = entity.update(cx, |_, cx| cx.notify());
                }
            });
        }

        root
    }
}

pub(crate) fn compute_centered_scroll_y(
    viewport_top: f32,
    viewport_h: f32,
    item_top: f32,
    item_h: f32,
    max_offset_y: f32,
) -> f32 {
    let viewport_center = viewport_top + viewport_h * 0.5;
    let item_center = item_top + item_h * 0.5;
    let desired_y = viewport_center - item_center;
    let min_y = -max_offset_y.max(0.0);
    desired_y.clamp(min_y, 0.0)
}

impl LiteConnectGpuiApp {
    const fn tool_for_panel(panel: DockPanel) -> Option<crate::ui::WorkspaceTool> {
        match panel {
            DockPanel::Ai => Some(crate::ui::WorkspaceTool::Ai),
            DockPanel::Sftp => Some(crate::ui::WorkspaceTool::Sftp),
            DockPanel::Monitor => Some(crate::ui::WorkspaceTool::Monitor),
            DockPanel::Batch => Some(crate::ui::WorkspaceTool::Batch),
            DockPanel::Snippets => Some(crate::ui::WorkspaceTool::Snippets),
            DockPanel::None => None,
        }
    }

    const fn panel_for_tool(tool: crate::ui::WorkspaceTool) -> Option<DockPanel> {
        match tool {
            crate::ui::WorkspaceTool::Ai => Some(DockPanel::Ai),
            crate::ui::WorkspaceTool::Sftp => Some(DockPanel::Sftp),
            crate::ui::WorkspaceTool::Monitor => Some(DockPanel::Monitor),
            crate::ui::WorkspaceTool::Batch => Some(DockPanel::Batch),
            crate::ui::WorkspaceTool::Snippets => Some(DockPanel::Snippets),
            crate::ui::WorkspaceTool::Sync | crate::ui::WorkspaceTool::Docker => None,
        }
    }

    fn is_panel_active(&self, panel: DockPanel) -> bool {
        panel != DockPanel::None
            && (self.left_dock_panel == panel || self.right_dock_panel == panel)
    }

    fn is_tool_active(&self, tool: crate::ui::WorkspaceTool, docker_active: bool) -> bool {
        match tool {
            crate::ui::WorkspaceTool::Docker => docker_active,
            crate::ui::WorkspaceTool::Sync => {
                !docker_active && (self.sync_input_open || self.sync_input_enabled)
            }
            _ => {
                !docker_active
                    && Self::panel_for_tool(tool).is_some_and(|p| self.is_panel_active(p))
            }
        }
    }

    fn persist_workspace_layout(&mut self) {
        self.prefs.workspace_layout = self.workspace_layout.clone();
        self.backend.save_preferences(&self.prefs);
    }

    pub(crate) fn sync_workspace_layout_from_prefs(&mut self) {
        self.workspace_layout = self.prefs.workspace_layout.clone();
    }

    pub(crate) fn reset_workspace_layout_default(&mut self) {
        self.workspace_layout = crate::ui::WorkspaceDockLayout::default();
        if self.right_dock_panel != DockPanel::None {
            self.left_dock_panel = self.right_dock_panel;
            self.right_dock_panel = DockPanel::None;
        }
        self.persist_workspace_layout();
        "已恢复默认工具栏布局".clone_into(&mut self.status_line);
    }

    fn render_tab_context_menu(
        &self,
        menu: TabContextMenu,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let idx = menu.session_idx;
        let is_host = menu.is_host_tab;
        let other_sids: Vec<SessionId> = if let Some(target) = self.sessions.get(idx) {
            if is_host {
                let target_cid = &target.connection_id;
                self.host_tabs
                    .iter()
                    .filter(|h| &h.connection_id != target_cid)
                    .map(|h| h.active.clone())
                    .collect()
            } else {
                let target_cid = &target.connection_id;
                let target_sid = &target.session_id;
                self.sessions
                    .iter()
                    .filter(|s| &s.connection_id == target_cid && &s.session_id != target_sid)
                    .map(|s| s.session_id.clone())
                    .collect()
            }
        } else {
            Vec::new()
        };
        let has_others = !other_sids.is_empty();
        let close_label = if is_host {
            "关闭此主机连接"
        } else {
            "关闭当前终端"
        };
        let others_label = if is_host {
            "关闭其他主机"
        } else {
            "关闭其他终端"
        };

        let mut card = crate::ui::menu_container("ssh-tab-ctx-menu", 176.0, viewport)
            .child(crate::ui::menu_item(
                "ssh-tab-ctx-sv",
                "icons/split-v.svg",
                "左右分屏",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tab_context_menu = None;
                    if this.active_session_idx.is_some_and(|a| a != idx) {
                        this.commit_tab_split_drop(
                            idx,
                            crate::ui::SplitMode::Vertical,
                            crate::ui::SplitSide::Right,
                        );
                    } else if idx < this.sessions.len() {
                        this.open_split_mode(idx, crate::ui::SplitMode::Vertical);
                    }
                    cx.notify();
                }),
            ))
            .child(crate::ui::menu_item(
                "ssh-tab-ctx-sh",
                "icons/split-h.svg",
                "上下分屏",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tab_context_menu = None;
                    if this.active_session_idx.is_some_and(|a| a != idx) {
                        this.commit_tab_split_drop(
                            idx,
                            crate::ui::SplitMode::Horizontal,
                            crate::ui::SplitSide::Bottom,
                        );
                    } else if idx < this.sessions.len() {
                        this.open_split_mode(idx, crate::ui::SplitMode::Horizontal);
                    }
                    cx.notify();
                }),
            ))
            .child(crate::ui::menu_divider())
            .child(crate::ui::menu_item(
                "ssh-tab-ctx-close",
                "icons/close.svg",
                close_label,
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tab_context_menu = None;
                    this.close_tabs(idx, is_host);
                    cx.notify();
                }),
            ));
        if has_others {
            card = card.child(crate::ui::menu_item(
                "ssh-tab-ctx-others",
                "icons/trash.svg",
                others_label,
                true,
                cx.listener(move |this, _, _, cx| {
                    this.tab_context_menu = None;
                    for sid in &other_sids {
                        if let Some(pos) = this.sessions.iter().position(|s| &s.session_id == sid) {
                            this.close_tabs(pos, is_host);
                        }
                    }
                    cx.notify();
                }),
            ));
        }

        crate::ui::context_menu(
            "ssh-tab-ctx-backdrop",
            menu.pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.tab_context_menu = None;
                cx.notify();
            }),
        )
    }

    fn relocate_active_panel_for_tool(
        &mut self,
        tool: crate::ui::WorkspaceTool,
        new_edge: crate::ui::WorkspaceEdge,
    ) {
        let Some(panel) = Self::panel_for_tool(tool) else {
            return;
        };
        if !self.is_panel_active(panel) {
            return;
        }
        self.close_panel(panel);
        match new_edge {
            crate::ui::WorkspaceEdge::Left => self.left_dock_panel = panel,
            crate::ui::WorkspaceEdge::Right => self.right_dock_panel = panel,
        }
    }

    fn toggle_workspace_tool(&mut self, idx: usize, tool: crate::ui::WorkspaceTool) {
        match tool {
            crate::ui::WorkspaceTool::Docker => self.toggle_docker(idx),
            crate::ui::WorkspaceTool::Sync => {
                self.sessions[idx].docker_selected = false;
                self.sync_input_open = !self.sync_input_open;
                if self.sync_input_open && self.sync_target_ids.is_empty() {
                    self.sync_target_ids =
                        self.sessions.iter().map(|s| s.session_id.clone()).collect();
                }
            }
            _ => {
                if let Some(panel) = Self::panel_for_tool(tool) {
                    self.toggle_panel(idx, panel);
                }
            }
        }
    }

    fn render_tool_icon_btn(
        &self,
        idx: usize,
        tool: crate::ui::WorkspaceTool,
        docker_active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.is_tool_active(tool, docker_active);
        let locked = self.workspace_layout.locked;
        let marker = self.tool_drag.as_ref().filter(|d| d.active).and_then(|d| {
            d.drop_marker
                .filter(|(id, _)| *id == tool)
                .map(|(_, after)| after)
        });
        let bounds_cell =
            std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let bounds_move = bounds_cell.clone();
        let edge = self.workspace_layout.edge_of(tool);
        let btn_id = tool.btn_id();

        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(marker == Some(false), |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-2.0))
                        .left(px(4.0))
                        .right(px(4.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(accent()),
                )
            })
            .when(marker == Some(true), |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(-2.0))
                        .left(px(4.0))
                        .right(px(4.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(accent()),
                )
            })
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                if ev.dragging()
                    && let Some(drag) = this.tool_drag.as_mut()
                    && drag.active
                    && drag.tool != tool
                {
                    let b = bounds_move.get();
                    let mid_y = f32::from(b.origin.y) + f32::from(b.size.height) * 0.5;
                    let after = f32::from(ev.position.y) >= mid_y;
                    let next_marker = Some((tool, after));
                    if drag.drop_marker != next_marker || drag.target_edge != edge {
                        drag.drop_marker = next_marker;
                        drag.target_edge = edge;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                    if !locked {
                        this.tool_drag = Some(crate::ui::ToolDragState {
                            tool,
                            start: ev.position,
                            current: ev.position,
                            active: false,
                            target_edge: edge,
                            drop_marker: None,
                        });
                    }
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.tool_drag = None;
                    this.tool_context_menu = Some(crate::ui::ToolContextMenu {
                        tool,
                        pos: ev.position,
                    });
                    cx.notify();
                }),
            )
            .child(
                IconButton::rail(btn_id, tool.icon(), tool.tooltip(), active).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if std::mem::take(&mut this.suppress_next_tool_click) {
                            return;
                        }
                        this.toggle_workspace_tool(idx, tool);
                        cx.notify();
                    }),
                ),
            )
            .when(tool == crate::ui::WorkspaceTool::Ai, |d| {
                let running = self.ai_running_task_count();
                let scheduled = self.ai_scheduled_task_count();
                let count = if running > 0 { running } else { scheduled };
                let is_scheduled_only = running == 0 && scheduled > 0;
                d.when(count > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .right(px(2.0))
                            .min_w(spx(14.0))
                            .h(spx(14.0))
                            .px(spx(3.0))
                            .rounded_full()
                            .bg(if is_scheduled_only {
                                bg_tertiary()
                            } else {
                                accent()
                            })
                            .when(is_scheduled_only, |b| {
                                b.border_1().border_color(border_color())
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(spx(9.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if is_scheduled_only {
                                text_secondary()
                            } else {
                                crate::theme::accent_text()
                            })
                            .child(if count > 99 {
                                "99+".to_owned()
                            } else {
                                count.to_string()
                            }),
                    )
                })
            })
    }

    fn render_drawer_panel(
        &self,
        idx: usize,
        connection_id: &str,
        panel: DockPanel,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let drawer_w = self.drawer_width(panel);
        let is_ai_drawer = panel == DockPanel::Ai;
        let content = match panel {
            DockPanel::Ai => self.render_ai_drawer(cx).into_any_element(),
            DockPanel::Sftp => self.render_sftp_sidebar(idx, cx).into_any_element(),
            DockPanel::Monitor => self.render_monitor_drawer(connection_id).into_any_element(),
            DockPanel::Batch => self.render_batch_drawer(cx).into_any_element(),
            DockPanel::Snippets => self.render_snippets_drawer(cx).into_any_element(),
            DockPanel::None => div().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .w(px(drawer_w))
            .flex_shrink_0()
            .h_full()
            .bg(if is_ai_drawer {
                bg_primary()
            } else {
                bg_panel()
            })
            .when(!is_ai_drawer, |d| d.p(spx(10.0)))
            .child(content)
    }

    fn render_drawer_resizer(
        &self,
        panel: DockPanel,
        is_right: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let drawer_w = self.drawer_width(panel);
        let resizing = matches!(
            self.resize_drag,
            Some(crate::ui::ResizeDrag::SshDrawer { is_right: r, .. }) if r == is_right
        );
        let id = if is_right {
            "ssh-right-drawer-resizer"
        } else {
            "ssh-left-drawer-resizer"
        };
        let grp = if is_right {
            "ssh-right-drawer-resizer"
        } else {
            "ssh-left-drawer-resizer"
        };
        div()
            .id(id)
            .group(grp)
            .flex()
            .items_center()
            .justify_center()
            .w(spx(6.0))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        this.ssh_drawer_widths
                            .insert(panel, Self::default_drawer_width(panel));
                        this.resize_drag = None;
                    } else {
                        this.resize_drag = Some(crate::ui::ResizeDrag::SshDrawer {
                            is_right,
                            start_x: f32::from(ev.position.x),
                            start_width: drawer_w,
                        });
                    }
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(if resizing { 2.0 } else { 1.0 }))
                    .h_full()
                    .bg(if resizing { accent() } else { border_subtle() })
                    .group_hover(grp, |s| s.w(px(2.0)).bg(accent())),
            )
    }

    fn render_tool_context_menu(
        &self,
        menu: crate::ui::ToolContextMenu,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tool = menu.tool;
        let edge = self.workspace_layout.edge_of(tool);
        let opp = edge.opposite();
        let locked = self.workspace_layout.locked;
        let siblings = self.workspace_layout.tools_on(edge);
        let pos_idx = siblings.iter().position(|&t| t == tool).unwrap_or(0);
        let can_up = !locked && pos_idx > 0;
        let can_down = !locked && pos_idx + 1 < siblings.len();

        let move_edge_label = match opp {
            crate::ui::WorkspaceEdge::Left => "移到左侧工具栏",
            crate::ui::WorkspaceEdge::Right => "移到右侧工具栏",
        };
        let mut card = crate::ui::menu_container("tool-ctx-menu", 190.0, viewport)
            .child(crate::ui::menu_header(tool.label()));
        if can_up {
            card = card.child(crate::ui::menu_item(
                "tool-ctx-up",
                "icons/arrow-up.svg",
                "上移",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tool_context_menu = None;
                    if this.workspace_layout.reorder_step(tool, -1) {
                        this.persist_workspace_layout();
                        "已更新工具栏顺序".clone_into(&mut this.status_line);
                    }
                    cx.notify();
                }),
            ));
        }
        if can_down {
            card = card.child(crate::ui::menu_item(
                "tool-ctx-down",
                "icons/chevron-down.svg",
                "下移",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tool_context_menu = None;
                    if this.workspace_layout.reorder_step(tool, 1) {
                        this.persist_workspace_layout();
                        "已更新工具栏顺序".clone_into(&mut this.status_line);
                    }
                    cx.notify();
                }),
            ));
        }
        if !locked {
            card = card.child(crate::ui::menu_item(
                "tool-ctx-edge",
                "icons/swap.svg",
                move_edge_label,
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tool_context_menu = None;
                    this.workspace_layout.move_tool(tool, opp, None);
                    this.relocate_active_panel_for_tool(tool, opp);
                    this.persist_workspace_layout();
                    this.status_line = format!(
                        "已将「{}」移到{}",
                        tool.label(),
                        match opp {
                            crate::ui::WorkspaceEdge::Left => "左侧",
                            crate::ui::WorkspaceEdge::Right => "右侧",
                        }
                    );
                    cx.notify();
                }),
            ));
        }
        card = card
            .child(crate::ui::menu_divider())
            .child(crate::ui::menu_item(
                "tool-ctx-lock",
                "icons/lock.svg",
                if locked {
                    "解锁工具栏布局"
                } else {
                    "锁定工具栏布局"
                },
                false,
                cx.listener(move |this, _, _, cx| {
                    this.tool_context_menu = None;
                    this.workspace_layout.locked = !this.workspace_layout.locked;
                    this.persist_workspace_layout();
                    this.status_line = if this.workspace_layout.locked {
                        "已锁定工具栏布局".to_owned()
                    } else {
                        "已解锁工具栏布局".to_owned()
                    };
                    cx.notify();
                }),
            ))
            .child(crate::ui::menu_item(
                "tool-ctx-reset",
                "icons/refresh.svg",
                "恢复默认布局",
                false,
                cx.listener(|this, _, _, cx| {
                    this.tool_context_menu = None;
                    this.workspace_layout = crate::ui::WorkspaceDockLayout::default();
                    if this.right_dock_panel != DockPanel::None {
                        this.left_dock_panel = this.right_dock_panel;
                        this.right_dock_panel = DockPanel::None;
                    }
                    this.persist_workspace_layout();
                    "已恢复默认工具栏布局".clone_into(&mut this.status_line);
                    cx.notify();
                }),
            ));

        crate::ui::context_menu(
            "tool-ctx-backdrop",
            menu.pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.tool_context_menu = None;
                cx.notify();
            }),
        )
    }

    fn commit_tool_drag(&mut self, drag: crate::ui::ToolDragState) {
        if self.workspace_layout.locked {
            return;
        }
        let target_edge = drag.target_edge;
        let before = drag.drop_marker.and_then(|(marker_id, after)| {
            if !after {
                return Some(marker_id);
            }
            let siblings = self.workspace_layout.tools_on(target_edge);
            let idx = siblings.iter().position(|&t| t == marker_id)?;
            siblings
                .iter()
                .skip(idx + 1)
                .copied()
                .find(|&t| t != drag.tool)
        });
        let old_edge = self.workspace_layout.edge_of(drag.tool);
        self.workspace_layout
            .move_tool(drag.tool, target_edge, before);
        if old_edge != target_edge {
            self.relocate_active_panel_for_tool(drag.tool, target_edge);
        }
        self.persist_workspace_layout();
        self.status_line = if old_edge != target_edge {
            format!(
                "已将「{}」停靠到{}",
                drag.tool.label(),
                match target_edge {
                    crate::ui::WorkspaceEdge::Left => "左侧",
                    crate::ui::WorkspaceEdge::Right => "右侧",
                }
            )
        } else {
            "已更新工具栏顺序".to_owned()
        };
    }

    fn commit_conn_drag(&mut self, drag: crate::ui::ConnDragState) {
        if let Some(target_gid) = drag.hover_group_id {
            let Some(mut conn) = self
                .connections
                .iter()
                .find(|c| c.profile.id == drag.conn_id)
                .cloned()
            else {
                return;
            };
            if conn.group.as_deref() == Some(target_gid.as_str()) {
                return;
            }
            conn.group = Some(target_gid.clone());
            let name = conn.profile.name.clone();
            let gname = self
                .groups
                .iter()
                .find(|g| g.id == target_gid)
                .map_or_else(|| "分组".to_owned(), |g| g.name.clone());
            if self.backend.save_connection(&conn).is_ok() {
                self.connections = self.backend.list_connections();
                self.status_line = format!("已将 {name} 移入分组 {gname}");
            }
            return;
        }
        if let Some((target_id, after)) = drag.hover_conn
            && self.conn_sort_mode == ConnSortMode::Default
        {
            let (_, visible, _) = self.filtered_and_sorted_connections();
            let mut order_ids: Vec<String> =
                visible.into_iter().map(|c| c.profile.id.clone()).collect();
            let Some(from_pos) = order_ids.iter().position(|id| id == &drag.conn_id) else {
                return;
            };
            let moved = order_ids.remove(from_pos);
            let Some(target_pos) = order_ids.iter().position(|id| id == &target_id) else {
                return;
            };
            let insert_at = if after { target_pos + 1 } else { target_pos };
            order_ids.insert(insert_at, moved);

            let mut changed = false;
            for (i, cid) in order_ids.iter().enumerate() {
                let next_order = i64::try_from(i).unwrap_or(i64::MAX);
                if let Some(conn) = self.connections.iter_mut().find(|c| c.profile.id == *cid)
                    && conn.order != Some(next_order)
                {
                    conn.order = Some(next_order);
                    let _ = self.backend.save_connection(conn);
                    changed = true;
                }
            }
            if changed {
                self.connections = self.backend.list_connections();
                "已更新连接排序".clone_into(&mut self.status_line);
            }
        }
    }
}

impl LiteConnectGpuiApp {
    const fn default_drawer_width(panel: DockPanel) -> f32 {
        match panel {
            DockPanel::Ai => 380.0,
            DockPanel::Sftp => 315.0,
            DockPanel::None | DockPanel::Monitor | DockPanel::Batch | DockPanel::Snippets => 300.0,
        }
    }

    fn drawer_width(&self, panel: DockPanel) -> f32 {
        self.ssh_drawer_widths
            .get(&panel)
            .copied()
            .unwrap_or_else(|| Self::default_drawer_width(panel))
    }

    pub(crate) fn is_split_active(&self) -> bool {
        self.split_mode != crate::ui::SplitMode::None && self.split_secondary_idx.is_some()
    }

    fn clear_split(&mut self) {
        self.split_secondary_idx = None;
        self.split_focus_secondary = false;
        self.split_mode = crate::ui::SplitMode::None;
        self.split_secondary_side = crate::ui::SplitSide::Right;
        self.split_ratio = 0.5;
    }

    fn open_split_mode(&mut self, idx: usize, mode: crate::ui::SplitMode) {
        let default_side = match mode {
            crate::ui::SplitMode::Horizontal => crate::ui::SplitSide::Bottom,
            crate::ui::SplitMode::Vertical | crate::ui::SplitMode::None => {
                crate::ui::SplitSide::Right
            }
        };
        if self.split_secondary_idx.is_some() {
            if self.split_mode == mode {
                self.clear_split();
            } else {
                self.split_mode = mode;
                self.split_secondary_side = default_side;
                self.status_line = match mode {
                    crate::ui::SplitMode::Horizontal => "已切换为上下分屏".to_owned(),
                    crate::ui::SplitMode::Vertical | crate::ui::SplitMode::None => {
                        "已切换为左右分屏".to_owned()
                    }
                };
            }
            return;
        }
        let cid_split = self.sessions[idx].connection_id.clone();
        if let Some(other) = (0..self.sessions.len())
            .find(|&i| {
                i != idx
                    && self.sessions[i].connection_id == cid_split
                    && !self.sessions[i].disconnected
            })
            .or_else(|| {
                (0..self.sessions.len()).find(|&i| i != idx && !self.sessions[i].disconnected)
            })
        {
            self.split_secondary_idx = Some(other);
            self.split_mode = mode;
            self.split_secondary_side = default_side;
            self.split_focus_secondary = false;
            self.status_line = match mode {
                crate::ui::SplitMode::Horizontal => "已开启上下分屏".to_owned(),
                crate::ui::SplitMode::Vertical | crate::ui::SplitMode::None => {
                    "已开启左右分屏".to_owned()
                }
            };
        } else if !cid_split.starts_with("adhoc:") {
            self.split_mode = mode;
            self.split_secondary_side = default_side;
            "正在为分屏开启第二个终端…".clone_into(&mut self.status_line);
            self.backend.connect_for_pane(
                cid_split,
                80,
                36,
                Some(crate::backend::PaneRequest::Split(
                    self.sessions[idx].session_id.clone(),
                )),
            );
        }
    }

    fn swap_split_panes(&mut self) {
        let (Some(primary), Some(sec)) = (self.active_session_idx, self.split_secondary_idx) else {
            return;
        };
        if primary >= self.sessions.len() || sec >= self.sessions.len() || primary == sec {
            return;
        }
        self.active_session_idx = Some(sec);
        self.split_secondary_idx = Some(primary);
        self.split_focus_secondary = !self.split_focus_secondary;
        let new_primary = &self.sessions[sec];
        self.host_tabs
            .select(&new_primary.connection_id, &new_primary.session_id);
        "已交换分屏位置".clone_into(&mut self.status_line);
    }

    fn commit_tab_split_drop(
        &mut self,
        dragged_idx: usize,
        mode: crate::ui::SplitMode,
        side: crate::ui::SplitSide,
    ) {
        if self.app_mode != AppMode::Ssh
            || self.home_active
            || self.ai_workspace_active
            || self.show_settings
            || mode == crate::ui::SplitMode::None
        {
            return;
        }
        let Some(active_idx) = self.active_session_idx else {
            return;
        };
        if dragged_idx >= self.sessions.len() || active_idx >= self.sessions.len() {
            return;
        }
        if dragged_idx != active_idx {
            self.split_secondary_idx = Some(dragged_idx);
            self.split_mode = mode;
            self.split_secondary_side = side;
            self.split_focus_secondary = true;
            self.sessions[active_idx].docker_selected = false;
        } else if self.split_secondary_idx.is_some() {
            self.split_mode = mode;
            self.split_secondary_side = side.opposite();
        } else {
            let cid = self.sessions[active_idx].connection_id.clone();
            if let Some(other) = (0..self.sessions.len())
                .find(|&i| i != active_idx && self.sessions[i].connection_id == cid)
                .or_else(|| (0..self.sessions.len()).find(|&i| i != active_idx))
            {
                self.split_secondary_idx = Some(other);
                self.split_mode = mode;
                self.split_secondary_side = side.opposite();
                self.split_focus_secondary = false;
            } else if !cid.starts_with("adhoc:") {
                self.split_mode = mode;
                self.split_secondary_side = side.opposite();
                "正在为分屏开启第二个终端…".clone_into(&mut self.status_line);
                self.backend.connect_for_pane(
                    cid,
                    80,
                    36,
                    Some(crate::backend::PaneRequest::Split(
                        self.sessions[active_idx].session_id.clone(),
                    )),
                );
                return;
            } else {
                return;
            }
        }
        self.status_line = match mode {
            crate::ui::SplitMode::Horizontal => "已开启上下分屏".to_owned(),
            crate::ui::SplitMode::Vertical | crate::ui::SplitMode::None => {
                "已开启左右分屏".to_owned()
            }
        };
    }

    fn render_split_pane_wrapper(
        &self,
        sess_idx: usize,
        focused: bool,
        is_secondary: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sess = &self.sessions[sess_idx];
        let header_label = format!("{} · 终端 {}", sess.title, sess.tab_number);
        let dot_color = if sess.disconnected {
            danger()
        } else {
            success()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(spx(24.0))
                    .flex_shrink_0()
                    .px(spx(8.0))
                    .bg(bg_secondary())
                    .border_b_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .min_w_0()
                            .child(div().size(spx(5.5)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(spx(11.0))
                                    .font_weight(if focused {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if focused {
                                        text_primary()
                                    } else {
                                        text_secondary()
                                    })
                                    .child(header_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id(("split-pane-swap", sess_idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(18.0))
                                    .rounded(spx(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .tooltip(make_tooltip("交换分屏"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.swap_split_panes();
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/swap.svg")
                                            .size(spx(11.0))
                                            .text_color(icon_muted()),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("split-pane-close", sess_idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(18.0))
                                    .rounded(spx(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .tooltip(make_tooltip("退出分屏"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_split();
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(spx(10.5))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    ),
            )
            .child(self.render_terminal_pane(sess_idx, focused, is_secondary, cx))
    }

    #[allow(clippy::too_many_lines)]
    fn handle_root_mouse_move(&mut self, ev: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(drag) = self.resize_drag {
            if !ev.dragging() {
                self.resize_drag = None;
                cx.notify();
                return;
            }
            match drag {
                crate::ui::ResizeDrag::TerminalSplit {
                    start_pos,
                    start_ratio,
                    container_extent,
                    mode,
                    secondary_side,
                } => {
                    let cur = if mode == crate::ui::SplitMode::Vertical {
                        f32::from(ev.position.x)
                    } else {
                        f32::from(ev.position.y)
                    };
                    self.split_ratio = crate::ui::compute_split_ratio(
                        start_ratio,
                        cur - start_pos,
                        container_extent,
                        secondary_side,
                    );
                }
                crate::ui::ResizeDrag::SshDrawer {
                    is_right,
                    start_x,
                    start_width,
                } => {
                    let delta = f32::from(ev.position.x) - start_x;
                    let w = if is_right {
                        (start_width - delta).clamp(240.0, 640.0)
                    } else {
                        (start_width + delta).clamp(240.0, 640.0)
                    };
                    let panel = if is_right {
                        self.right_dock_panel
                    } else {
                        self.left_dock_panel
                    };
                    self.ssh_drawer_widths.insert(panel, w);
                }
                crate::ui::ResizeDrag::DbNav {
                    start_x,
                    start_width,
                } => {
                    self.db_nav_width =
                        (start_width + (f32::from(ev.position.x) - start_x)).clamp(200.0, 460.0);
                }
                crate::ui::ResizeDrag::DbQueryEditor {
                    start_y,
                    start_height,
                } => {
                    let h =
                        (start_height + (f32::from(ev.position.y) - start_y)).clamp(90.0, 480.0);
                    if let Some(q) = self.db_ui.active_query_tab_mut() {
                        q.editor_height = h;
                    }
                }
            }
            cx.notify();
            return;
        }

        if let Some(drag) = self.tab_split_drag.as_mut() {
            if !ev.dragging() {
                self.tab_split_drag = None;
                cx.notify();
                return;
            }
            if !drag.active {
                let dx = f32::from(ev.position.x - drag.start.x);
                let dy = f32::from(ev.position.y - drag.start.y);
                if dx.hypot(dy) > 14.0 {
                    drag.active = true;
                    self.suppress_next_tab_click = true;
                }
            }
            if drag.active {
                drag.current = ev.position;
                drag.target = crate::ui::resolve_split_drop_target(
                    ev.position,
                    self.terminal_area_bounds.get(),
                );
                cx.notify();
            }
            return;
        }

        if let Some(drag) = self.tool_drag.as_mut() {
            if !ev.dragging() {
                self.tool_drag = None;
                cx.notify();
                return;
            }
            if !drag.active {
                let dx = f32::from(ev.position.x - drag.start.x);
                let dy = f32::from(ev.position.y - drag.start.y);
                if dx.hypot(dy) > 10.0 {
                    drag.active = true;
                    self.suppress_next_tool_click = true;
                }
            }
            if drag.active {
                drag.current = ev.position;
                let b = self.ssh_workspace_bounds.get();
                let w = f32::from(b.size.width);
                if w > 0.0 {
                    let rel_x = f32::from(ev.position.x - b.origin.x) / w;
                    let edge = if rel_x > 0.72 {
                        crate::ui::WorkspaceEdge::Right
                    } else if rel_x < 0.28 {
                        crate::ui::WorkspaceEdge::Left
                    } else {
                        drag.target_edge
                    };
                    if edge != drag.target_edge {
                        drag.target_edge = edge;
                        drag.drop_marker = None;
                    }
                }
                cx.notify();
            }
            return;
        }

        if let Some(drag) = self.ai_task_float_drag.as_mut() {
            if !ev.dragging() {
                self.ai_task_float_drag = None;
                cx.notify();
                return;
            }
            let dx = f32::from(ev.position.x - drag.start_mouse.x);
            let dy = f32::from(ev.position.y - drag.start_mouse.y);
            if !drag.active && dx.hypot(dy) >= 5.0 {
                drag.active = true;
                self.suppress_next_task_click = true;
                self.ai_task_panel_open = false;
            }
            if drag.active {
                let bounds = self.ai_task_float_bounds.get();
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let size = 38.0_f32;
                let max_x = (w - size).max(0.0);
                let max_y = (h - size).max(0.0);
                drag.current_left = (drag.start_left + dx).clamp(0.0, max_x);
                drag.current_top = (drag.start_top + dy).clamp(0.0, max_y);
                cx.notify();
            }
            return;
        }

        if let Some(pending) = self.sftp_out_drag.as_ref() {
            if !ev.dragging() {
                self.sftp_out_drag = None;
                return;
            }
            let dx = f32::from(ev.position.x - pending.anchor.x);
            let dy = f32::from(ev.position.y - pending.anchor.y);
            if dx.hypot(dy) >= 6.0
                && let Some(drag) = self.sftp_out_drag.take()
            {
                self.start_sftp_external_drag(drag.session_id, drag.entries, cx);
            }
            return;
        }

        if let Some(drag) = self.conn_drag.as_mut() {
            if !ev.dragging() {
                self.conn_drag = None;
                cx.notify();
                return;
            }
            if !drag.active {
                let dx = f32::from(ev.position.x - drag.start.x);
                let dy = f32::from(ev.position.y - drag.start.y);
                if dx.hypot(dy) > 12.0 {
                    drag.active = true;
                }
            }
            if drag.active {
                drag.current = ev.position;
                cx.notify();
            }
        }
    }

    fn finish_pointer_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = self.ai_text_selection.as_mut() {
            sel.dragging = false;
        }
        let mut changed = self.resize_drag.take().is_some();
        let mut clear_tab_suppress = false;
        let mut clear_tool_suppress = false;
        let mut clear_task_suppress = false;
        if let Some(drag) = self.ai_task_float_drag.take()
            && drag.active
        {
            changed = true;
            clear_task_suppress = true;
            let bounds = self.ai_task_float_bounds.get();
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let size = 38.0_f32;
            let max_x = (w - size).max(0.0);
            let max_y = (h - size).max(0.0);
            let x = drag.current_left.clamp(0.0, max_x);
            let y = drag.current_top.clamp(0.0, max_y);
            let snap = 18.0_f32;
            let distances = [
                (AiTaskFloatEdge::Left, x),
                (AiTaskFloatEdge::Right, max_x - x),
                (AiTaskFloatEdge::Top, y),
                (AiTaskFloatEdge::Bottom, max_y - y),
            ];
            let nearest = distances.into_iter().min_by(|a, b| a.1.total_cmp(&b.1));
            self.ai_task_float_x_ratio = if max_x > 0.0 {
                (x / max_x).clamp(0.0, 1.0)
            } else {
                1.0
            };
            self.ai_task_float_y_ratio = if max_y > 0.0 {
                (y / max_y).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if let Some((edge, dist)) = nearest
                && dist <= snap
            {
                self.ai_task_float_tucked = Some(edge);
            } else {
                self.ai_task_float_tucked = None;
            }
        }
        if let Some(drag) = self.tab_split_drag.take()
            && drag.active
        {
            changed = true;
            clear_tab_suppress = true;
            if let Some(target) = drag.target
                && target.mode != crate::ui::SplitMode::None
                && let Some(side) = target.side
            {
                self.commit_tab_split_drop(drag.session_idx, target.mode, side);
            }
        }
        if let Some(drag) = self.tool_drag.take()
            && drag.active
        {
            changed = true;
            clear_tool_suppress = true;
            self.commit_tool_drag(drag);
        }
        if let Some(pending) = self.sftp_out_drag.take()
            && let Some((entry, shift, visible_files)) = pending.click_toggle
        {
            self.sftp_toggle_file_select(pending.session_idx, entry, shift, &visible_files);
            changed = true;
        }
        if let Some(drag) = self.conn_drag.take()
            && drag.active
        {
            changed = true;
            self.commit_conn_drag(drag);
        }
        if clear_tab_suppress || clear_tool_suppress || clear_task_suppress {
            let entity = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = entity.update(cx, |this, _| {
                    if clear_tab_suppress {
                        this.suppress_next_tab_click = false;
                    }
                    if clear_tool_suppress {
                        this.suppress_next_tool_click = false;
                    }
                    if clear_task_suppress {
                        this.suppress_next_task_click = false;
                    }
                });
            });
        }
        if changed {
            cx.notify();
        }
    }

    fn start_sftp_external_drag(
        &mut self,
        session_id: SessionId,
        entries: Vec<SftpEntry>,
        cx: &mut Context<Self>,
    ) {
        if entries.is_empty() || !lc_dnd::is_supported() || lc_dnd::is_dragging_out() {
            return;
        }
        let label = if entries.len() == 1 {
            entries[0].name.clone()
        } else {
            format!("{} 个项目", entries.len())
        };
        let provider = self.backend.create_sftp_drag_provider(session_id, entries);
        self.suppress_next_sftp_dir_click = true;
        self.status_line = format!("正在拖出 {label} 到桌面或资源管理器…");
        cx.notify();

        // Dispatch onto the main UI thread outside any active GPUI event/entity borrow
        // so Win32 `DoDragDrop`'s modal loop can re-enter WndProc safely.
        cx.spawn(async move |this, cx| {
            let outcome = lc_dnd::start_virtual_file_drag(provider);
            let _ = this.update(cx, |app, cx| {
                app.suppress_next_sftp_dir_click = false;
                match outcome {
                    Ok(lc_dnd::DragOutcome::Copied) => {
                        app.status_line = format!("已开始拖出下载 {label}…");
                    }
                    Ok(lc_dnd::DragOutcome::Cancelled) => {
                        app.status_line = "已取消拖出下载".to_owned();
                    }
                    Ok(lc_dnd::DragOutcome::Unsupported) => {
                        app.status_line = "当前系统暂不支持拖出下载".to_owned();
                    }
                    Err(err) => {
                        app.status_line = format!("拖出下载失败: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl LiteConnectGpuiApp {
    pub(crate) fn knowledge_scope_for_host(&self, conn_id: &str) -> Option<String> {
        let c = self.connections.iter().find(|c| c.profile.id == conn_id)?;
        Some(crate::backend::knowledge_storage_key(
            &c.profile.id,
            &c.profile.host,
            c.profile.port,
            &c.profile.username,
        ))
    }

    pub(crate) fn current_ai_host_ids(&self) -> Vec<String> {
        if self.ai_workspace_active {
            self.ai_workspace_hosts.clone()
        } else if let Some(sess) = self.active_session_idx.and_then(|i| self.sessions.get(i)) {
            vec![sess.connection_id.clone()]
        } else {
            self.ai_workspace_hosts.clone()
        }
    }

    pub(crate) fn refresh_ai_knowledge(&mut self) {
        let host_ids = self.current_ai_host_ids();
        let mut total = 0usize;
        for cid in &host_ids {
            if let Some(scope) = self.knowledge_scope_for_host(cid) {
                let (_, docs) = self.backend.load_host_knowledge(&scope);
                total += docs.len();
            }
        }
        self.ai_knowledge_total_count = total;

        let active_id = self
            .ai_knowledge_host_id
            .clone()
            .filter(|id| host_ids.contains(id))
            .or_else(|| host_ids.first().cloned());
        self.ai_knowledge_host_id.clone_from(&active_id);

        if let Some(cid) = active_id
            && let Some(scope) = self.knowledge_scope_for_host(&cid)
        {
            let (mode, docs) = self.backend.load_host_knowledge(&scope);
            self.ai_knowledge_mode = mode;
            self.ai_knowledge_docs = docs;
        } else {
            self.ai_knowledge_mode = AiKnowledgeMode::Off;
            self.ai_knowledge_docs.clear();
        }
    }

    pub(crate) fn set_ai_knowledge_mode(&mut self, mode: AiKnowledgeMode) {
        self.refresh_ai_knowledge();
        let Some(cid) = self.ai_knowledge_host_id.clone() else {
            return;
        };
        let Some(scope) = self.knowledge_scope_for_host(&cid) else {
            return;
        };
        self.backend.set_host_knowledge_mode(&scope, mode);
        self.ai_knowledge_mode = mode;
        self.status_line = format!("知识库 AI 使用已切换为：{}", mode.label());
    }

    pub(crate) fn cycle_ai_knowledge_mode(&mut self) {
        let next = self.ai_knowledge_mode.next();
        self.set_ai_knowledge_mode(next);
    }

    pub(crate) fn open_ai_knowledge_modal(&mut self, cx: &mut Context<Self>) {
        self.refresh_ai_knowledge();
        self.ai_knowledge_open = true;
        self.ai_knowledge_editing = false;
        self.ai_knowledge_history_open = false;
        if let Some(first) = self.ai_knowledge_docs.first().cloned() {
            self.ai_knowledge_selected_id = Some(first.id);
            self.ai_knowledge_title_draft = first.title;
            self.ai_knowledge_content_draft = first.content;
            self.ai_knowledge_always_include = first.always_include;
        } else {
            self.ai_knowledge_selected_id = None;
            self.ai_knowledge_title_draft.clear();
            self.ai_knowledge_content_draft.clear();
            self.ai_knowledge_always_include = false;
        }
        let t = self.ai_knowledge_title_draft.clone();
        let c = self.ai_knowledge_content_draft.clone();
        self.set_input_value(InputId::KnowledgeTitle, &t, cx);
        self.set_input_value(InputId::KnowledgeContent, &c, cx);
    }

    pub(crate) fn select_ai_knowledge_doc(&mut self, doc_id: &str, cx: &mut Context<Self>) {
        let Some(doc) = self
            .ai_knowledge_docs
            .iter()
            .find(|d| d.id == doc_id)
            .cloned()
        else {
            return;
        };
        self.ai_knowledge_selected_id = Some(doc.id);
        self.ai_knowledge_editing = false;
        self.ai_knowledge_history_open = false;
        self.ai_knowledge_title_draft.clone_from(&doc.title);
        self.ai_knowledge_content_draft.clone_from(&doc.content);
        self.ai_knowledge_always_include = doc.always_include;
        self.set_input_value(InputId::KnowledgeTitle, &doc.title, cx);
        self.set_input_value(InputId::KnowledgeContent, &doc.content, cx);
    }

    pub(crate) fn new_ai_knowledge_doc(&mut self, cx: &mut Context<Self>) {
        self.ai_knowledge_selected_id = None;
        self.ai_knowledge_editing = true;
        self.ai_knowledge_history_open = false;
        self.ai_knowledge_title_draft.clear();
        self.ai_knowledge_content_draft.clear();
        self.ai_knowledge_always_include = false;
        self.set_input_value(InputId::KnowledgeTitle, "", cx);
        self.set_input_value(InputId::KnowledgeContent, "", cx);
    }

    pub(crate) fn save_ai_knowledge_doc(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.ai_knowledge_host_id.clone() else {
            return;
        };
        let Some(scope) = self.knowledge_scope_for_host(&cid) else {
            return;
        };
        match self.backend.save_host_knowledge_doc(
            &scope,
            self.ai_knowledge_selected_id.as_deref(),
            &self.ai_knowledge_title_draft,
            &self.ai_knowledge_content_draft,
            self.ai_knowledge_always_include,
        ) {
            Ok(doc) => {
                self.ai_knowledge_selected_id = Some(doc.id);
                self.ai_knowledge_editing = false;
                self.ai_knowledge_history_open = false;
                self.refresh_ai_knowledge();
                self.status_line = format!("已保存知识文档：{}", doc.title);
            }
            Err(err) => {
                self.status_line = format!("保存知识文档失败：{err}");
            }
        }
        cx.notify();
    }

    pub(crate) fn delete_ai_knowledge_doc(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.ai_knowledge_host_id.clone() else {
            return;
        };
        let Some(doc_id) = self.ai_knowledge_selected_id.clone() else {
            return;
        };
        let Some(scope) = self.knowledge_scope_for_host(&cid) else {
            return;
        };
        self.backend.delete_host_knowledge_doc(&scope, &doc_id);
        self.refresh_ai_knowledge();
        if let Some(first) = self.ai_knowledge_docs.first().cloned() {
            self.select_ai_knowledge_doc(&first.id, cx);
        } else {
            self.ai_knowledge_selected_id = None;
            self.ai_knowledge_editing = false;
            self.ai_knowledge_history_open = false;
            self.ai_knowledge_title_draft.clear();
            self.ai_knowledge_content_draft.clear();
            self.ai_knowledge_always_include = false;
            self.set_input_value(InputId::KnowledgeTitle, "", cx);
            self.set_input_value(InputId::KnowledgeContent, "", cx);
        }
        "已删除知识文档".clone_into(&mut self.status_line);
        cx.notify();
    }

    pub(crate) fn restore_ai_knowledge_revision(&mut self, revision: u64, cx: &mut Context<Self>) {
        let Some(doc_id) = self.ai_knowledge_selected_id.clone() else {
            return;
        };
        let Some(entry) = self
            .ai_knowledge_docs
            .iter()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.history.iter().find(|h| h.revision == revision))
            .cloned()
        else {
            return;
        };
        self.ai_knowledge_content_draft.clone_from(&entry.content);
        self.set_input_value(InputId::KnowledgeContent, &entry.content, cx);
        self.save_ai_knowledge_doc(cx);
        self.status_line = format!("已恢复到历史版本 rev {revision}");
        cx.notify();
    }

    pub(crate) fn distill_ai_conversation_knowledge(&mut self) {
        if self.ai_active_request_id.is_some() || self.ai_messages.is_empty() {
            return;
        }
        self.refresh_ai_knowledge();
        if let Some(cid) = self.ai_knowledge_host_id.clone()
            && let Some(scope) = self.knowledge_scope_for_host(&cid)
            && self.ai_knowledge_mode != AiKnowledgeMode::ReadWrite
        {
            self.backend
                .set_host_knowledge_mode(&scope, AiKnowledgeMode::ReadWrite);
            self.ai_knowledge_mode = AiKnowledgeMode::ReadWrite;
        }
        self.send_quick_ai_prompt(
            "请把当前对话中验证过的关键服务器知识（路径、服务名、排障结论、注意事项）精炼整理为 Markdown，并调用 `knowledge_save` 保存到本机知识库。",
        );
    }

    pub(crate) fn select_docker_container(&mut self, idx: usize, container_id: String) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if let Some(prev) = sess.docker_logs.take() {
            self.backend.stop_docker_logs(&prev.stream_id);
        }
        if let Some(prev_ex) = sess.docker_exec.take() {
            self.backend.stop_docker_exec(&prev_ex.terminal_id);
        }
        let sid = sess.session_id.clone();
        sess.docker_selected_id = Some(container_id.clone());
        sess.docker_detail_tab = DockerDetailTab::Overview;
        sess.docker_inspect = None;
        sess.docker_inspect_error = None;
        sess.docker_inspect_loading = true;
        self.docker_overview_scroll.scroll_to_top_of_item(0);
        self.docker_inspect_scroll.scroll_to_top_of_item(0);
        self.backend.inspect_docker_container(sid, container_id);
    }

    pub(crate) fn set_docker_detail_tab(&mut self, idx: usize, tab: DockerDetailTab) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if sess.docker_detail_tab == tab {
            return;
        }
        sess.docker_detail_tab = tab;
        if tab != DockerDetailTab::Logs
            && let Some(prev) = sess.docker_logs.take()
        {
            self.backend.stop_docker_logs(&prev.stream_id);
        }
        let Some(cid) = sess.docker_selected_id.clone() else {
            return;
        };
        let sid = sess.session_id.clone();
        match tab {
            DockerDetailTab::Logs => {
                let tail = sess.docker_log_tail;
                let follow = sess.docker_log_follow;
                self.backend.start_docker_logs(sid, cid, tail, follow);
            }
            DockerDetailTab::Overview | DockerDetailTab::Inspect => {
                if sess.docker_inspect.is_none() && !sess.docker_inspect_loading {
                    sess.docker_inspect_loading = true;
                    sess.docker_inspect_error = None;
                    self.backend.inspect_docker_container(sid, cid);
                }
            }
            DockerDetailTab::Terminal => {}
        }
    }

    pub(crate) fn restart_docker_logs_for_selected(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if let Some(prev) = sess.docker_logs.take() {
            self.backend.stop_docker_logs(&prev.stream_id);
        }
        let Some(cid) = sess.docker_selected_id.clone() else {
            return;
        };
        self.backend.start_docker_logs(
            sess.session_id.clone(),
            cid,
            sess.docker_log_tail,
            sess.docker_log_follow,
        );
    }

    pub(crate) fn close_docker_detail(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if let Some(prev) = sess.docker_logs.take() {
            self.backend.stop_docker_logs(&prev.stream_id);
        }
        if let Some(prev_ex) = sess.docker_exec.take() {
            self.backend.stop_docker_exec(&prev_ex.terminal_id);
        }
        sess.docker_selected_id = None;
        sess.docker_inspect = None;
        sess.docker_inspect_loading = false;
        sess.docker_inspect_error = None;
    }

    #[allow(clippy::too_many_lines)]
    fn render_term_context_menu(
        &self,
        sess_idx: usize,
        pos: gpui::Point<gpui::Pixels>,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(sess) = self.sessions.get(sess_idx) else {
            return div().into_any_element();
        };
        let selected = sess.terminal.selected_text();
        let disconnected = sess.disconnected;
        let conn_id = sess.connection_id.clone();
        let is_saved = !conn_id.starts_with("adhoc:");

        let mut card = crate::ui::menu_container("term-ctx-menu", 200.0, viewport);
        if let Some(text) = selected.clone() {
            let copy_text = text.clone();
            card = card.child(crate::ui::menu_item(
                "term-ctx-copy",
                "icons/copy.svg",
                "复制选中内容",
                false,
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text.clone()));
                    this.term_context_menu = None;
                    "已复制终端选区".clone_into(&mut this.status_line);
                    cx.notify();
                }),
            ));
            let ai_text = text;
            card = card.child(crate::ui::menu_item(
                "term-ctx-ai",
                "icons/ai-chat.svg",
                "发送到 AI 分析",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.term_context_menu = None;
                    if !this.is_panel_active(DockPanel::Ai) {
                        this.toggle_panel(sess_idx, DockPanel::Ai);
                    }
                    this.sync_ai_drawer_to_session(sess_idx);
                    this.send_quick_ai_prompt(&format!(
                        "请分析这段终端输出：\n```\n{ai_text}\n```"
                    ));
                    cx.notify();
                }),
            ));
        }

        card = card
            .child(crate::ui::menu_item(
                "term-ctx-paste",
                "icons/file-text.svg",
                "粘贴",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.term_context_menu = None;
                    if let Some(text) = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .filter(|s| !s.is_empty())
                    {
                        this.paste_terminal(text);
                    }
                    cx.notify();
                }),
            ))
            .child(crate::ui::menu_divider())
            .child(crate::ui::menu_item(
                "term-ctx-search",
                "icons/search.svg",
                "搜索终端 (Ctrl+F)",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.term_context_menu = None;
                    if this.term_search_open {
                        this.focus_input(InputId::TermSearch, window, cx);
                        cx.notify();
                    } else {
                        this.toggle_terminal_search(window, cx);
                    }
                }),
            ))
            .child(crate::ui::menu_item(
                "term-ctx-clear",
                "icons/clear.svg",
                "清屏",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.term_context_menu = None;
                    if let Some(s) = this.sessions.get_mut(sess_idx) {
                        s.terminal.clear_screen();
                    }
                    cx.notify();
                }),
            ));

        if is_saved {
            let cid_new = conn_id.clone();
            card = card.child(crate::ui::menu_item(
                "term-ctx-new",
                "icons/plus.svg",
                "新建终端",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.term_context_menu = None;
                    this.backend.connect_saved(cid_new.clone(), 120, 36);
                    cx.notify();
                }),
            ));
            if disconnected {
                card = card.child(crate::ui::menu_item(
                    "term-ctx-reconnect",
                    "icons/refresh.svg",
                    "重新连接",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.term_context_menu = None;
                        this.reconnect_terminal(sess_idx);
                        cx.notify();
                    }),
                ));
            }
        }

        crate::ui::context_menu(
            "term-ctx-backdrop",
            pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.term_context_menu = None;
                cx.notify();
            }),
        )
        .into_any_element()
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
