use crate::backend::{NativeBackend, PendingHostKey, UiEvent};
use crate::icons::{Icon, icon_button, paint_icon};
use crate::terminal_view::NativeTerminal;
use crate::theme::{
    ACCENT, BG_ACTIVE_PILL, BG_HOVER, BG_PANEL, BG_PRIMARY, BG_SECONDARY, BG_TERTIARY, BORDER,
    BORDER_SUBTLE, DANGER, FILE_CODE, FILE_FOLDER, ICON_MUTED, SUCCESS, TEXT_PRIMARY,
    TEXT_SECONDARY, WARNING, danger_button, primary_button, subtle_button,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    Vec2,
};
use lc_docker::{DockerAvailability, DockerContainerAction, DockerContainerSummary};
use lc_mcp::McpServerStatus;
use lc_protocol::{
    Connection, Group, SessionId, SftpEntry, SshConnectProfile, SshConnectRequest, TransferEvent,
};
use lc_ssh::MonitorData;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppMode {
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
    Sftp,
    Monitor,
}

struct OpenSession {
    session_id: SessionId,
    connection_id: String,
    title: String,
    host_label: String,
    terminal: NativeTerminal,
    disconnected: bool,
    sftp_dir: String,
    sftp_entries: Vec<SftpEntry>,
    docker_open: bool,
    docker_selected: bool,
    docker_avail: Option<DockerAvailability>,
    docker_containers: Vec<DockerContainerSummary>,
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
}

pub struct LiteConnectNativeApp {
    backend: NativeBackend,
    app_mode: AppMode,
    home_active: bool,
    group_filter: GroupFilter,
    search_query: String,
    connections: Vec<Connection>,
    groups: Vec<Group>,
    sessions: Vec<OpenSession>,
    active_session_idx: Option<usize>,
    dock_panel: DockPanel,
    monitors: HashMap<String, MonitorData>,
    mcp_status: McpServerStatus,
    mcp_port_draft: String,
    pending_host_key: Option<PendingHostKey>,
    conn_modal: ConnectionModal,
    status_line: String,
    transfer_line: Option<String>,
    self_mem_bytes: u64,
    last_mem_sample: Instant,
}

impl LiteConnectNativeApp {
    pub fn new(mut backend: NativeBackend) -> Self {
        let connections = backend.list_connections();
        let groups = backend.list_groups();
        let self_mem_bytes = backend.sample_self_memory_bytes();
        Self {
            backend,
            app_mode: AppMode::Ssh,
            home_active: true,
            group_filter: GroupFilter::All,
            search_query: String::new(),
            connections,
            groups,
            sessions: Vec::new(),
            active_session_idx: None,
            dock_panel: DockPanel::Sftp,
            monitors: HashMap::new(),
            mcp_status: McpServerStatus {
                running: false,
                url: String::new(),
                port: 18_921,
                token: String::new(),
            },
            mcp_port_draft: "18921".to_owned(),
            pending_host_key: None,
            conn_modal: ConnectionModal {
                port: "22".to_owned(),
                username: "root".to_owned(),
                ..ConnectionModal::default()
            },
            status_line: "就绪 · Clay Dark 原生 GPU 模式".to_owned(),
            transfer_line: None,
            self_mem_bytes,
            last_mem_sample: Instant::now(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.backend.ui_rx.try_recv() {
            match ev {
                UiEvent::SshConnected { title, snapshot } => {
                    let host_label =
                        format!("{}@{}:{}", snapshot.username, snapshot.host, snapshot.port);
                    let mut term = NativeTerminal::new(120, 36);
                    term.feed_bytes(
                        format!("\x1b[32m[Connected to {host_label}]\x1b[0m\r\n").as_bytes(),
                    );
                    let sid = snapshot.session_id.clone();
                    let cid = snapshot.connection_id.clone();
                    self.sessions.push(OpenSession {
                        session_id: snapshot.session_id,
                        connection_id: snapshot.connection_id,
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
                    });
                    self.active_session_idx = Some(self.sessions.len() - 1);
                    self.app_mode = AppMode::Ssh;
                    self.home_active = false;
                    self.status_line = format!("已连接 {title}");
                    if self.dock_panel == DockPanel::Sftp {
                        self.backend.load_sftp_dir(sid, String::new(), ctx.clone());
                    } else if self.dock_panel == DockPanel::Monitor {
                        self.backend.start_monitor(cid, sid, ctx.clone());
                    }
                }
                UiEvent::SshHostKeyRequired { pending } => {
                    self.status_line =
                        format!("等待确认主机指纹 {}:{}", pending.host, pending.port);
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
                            format!("\r\n\x1b[33m[SSH disconnected: {reason}]\x1b[0m\r\n")
                                .as_bytes(),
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
                            "SFTP 流水线: {} / {} ({}/s)",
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
                UiEvent::MonitorSample {
                    connection_id,
                    data,
                } => {
                    self.monitors.insert(connection_id, data);
                }
                UiEvent::McpStatusUpdated(status) => {
                    self.status_line = if status.running {
                        format!("MCP 服务已启动 · {}", status.url)
                    } else {
                        "MCP 服务已停止".to_owned()
                    };
                    self.mcp_status = status;
                }
                UiEvent::StatusNotice(msg) => {
                    self.status_line = msg;
                }
            }
        }

        if self.last_mem_sample.elapsed() >= Duration::from_secs(2) {
            self.self_mem_bytes = self.backend.sample_self_memory_bytes();
            self.last_mem_sample = Instant::now();
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }

    /// Top 36px chrome bar matching `AppTitlebar.vue` + `TabBar.vue`.
    #[allow(clippy::too_many_lines)]
    fn render_top_titlebar(&mut self, ui: &mut egui::Ui) {
        let mut close_idx: Option<usize> = None;

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;

            // Home zone aligned with the 48px module rail below.
            let home_selected = self.app_mode == AppMode::Ssh && self.home_active;
            if icon_button(ui, Icon::Home, 28.0, home_selected, "连接列表").clicked() {
                self.app_mode = AppMode::Ssh;
                self.home_active = true;
            }

            ui.add_space(6.0);

            // Browser-style raised host tabs (matching `.ui-window-tab`).
            if self.app_mode == AppMode::Ssh {
                for (idx, sess) in self.sessions.iter().enumerate() {
                    let is_active = !self.home_active && self.active_session_idx == Some(idx);
                    let tab_bg = if is_active {
                        BG_PRIMARY
                    } else {
                        Color32::TRANSPARENT
                    };
                    let tab_stroke = if is_active {
                        Stroke::new(1.0, BORDER)
                    } else {
                        Stroke::NONE
                    };
                    let tab_resp = egui::Frame::new()
                        .fill(tab_bg)
                        .stroke(tab_stroke)
                        .corner_radius(CornerRadius {
                            nw: 7,
                            ne: 7,
                            sw: 0,
                            se: 0,
                        })
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dot_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                                ui.painter().circle_filled(
                                    dot_rect.center(),
                                    3.2,
                                    if sess.disconnected { DANGER } else { SUCCESS },
                                );
                                let text_col = if is_active {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_SECONDARY
                                };
                                let label_resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(&sess.title).size(12.5).color(text_col),
                                    )
                                    .sense(Sense::click()),
                                );
                                if label_resp.clicked() {
                                    self.active_session_idx = Some(idx);
                                    self.home_active = false;
                                }
                                if icon_button(ui, Icon::Close, 18.0, false, "关闭会话").clicked()
                                {
                                    close_idx = Some(idx);
                                }
                            });
                        });
                    if tab_resp.response.clicked() {
                        self.active_session_idx = Some(idx);
                        self.home_active = false;
                    }
                }

                if icon_button(ui, Icon::Plus, 26.0, false, "新建连接").clicked() {
                    self.open_new_connection_modal();
                }
            } else {
                let mode_title = match self.app_mode {
                    AppMode::Database => "数据库管理 · MySQL / PostgreSQL",
                    AppMode::Mcp => "MCP 服务网关 · Axum HTTP + Tree-sitter Bash",
                    AppMode::Ssh => "",
                };
                ui.label(RichText::new(mode_title).size(12.5).color(TEXT_SECONDARY));
            }

            // Right side: crisp single-process RAM pill.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                #[allow(clippy::cast_precision_loss)]
                let mb = self.self_mem_bytes as f64 / (1024.0 * 1024.0);
                egui::Frame::new()
                    .fill(BG_TERTIARY)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(99.0)
                    .inner_margin(egui::Margin::symmetric(9, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.0, SUCCESS);
                            ui.label(
                                RichText::new(format!("Native GPU · {mb:.1} MB"))
                                    .size(11.5)
                                    .color(TEXT_PRIMARY)
                                    .monospace(),
                            );
                        });
                    })
                    .response
                    .on_hover_text(
                        "当前单进程真实 OS WorkingSet（对比 Electron/WebView2 ~500 MB）",
                    );
            });
        });

        if let Some(idx) = close_idx {
            let removed = self.sessions.remove(idx);
            self.backend.stop_monitor(&removed.connection_id);
            self.backend.close_ssh(removed.session_id);
            if self.sessions.is_empty() {
                self.active_session_idx = None;
                self.home_active = true;
            } else {
                self.active_session_idx = Some(idx.min(self.sessions.len() - 1));
            }
        }
    }

    /// Far-left 48px vertical module rail matching `AppWorkspaceShell.vue` (`.app-module-rail`).
    fn render_module_rail(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            for (mode, label, icon) in [
                (AppMode::Ssh, "SSH", Icon::Terminal),
                (AppMode::Database, "DB", Icon::Database),
                (AppMode::Mcp, "MCP", Icon::Mcp),
            ] {
                let active = self.app_mode == mode;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(38.0, 44.0), Sense::click());
                if ui.is_rect_visible(rect) {
                    if active {
                        ui.painter().rect_filled(rect, 9.0, BG_ACTIVE_PILL);
                        ui.painter().rect_stroke(
                            rect,
                            9.0,
                            Stroke::new(1.0, Color32::from_rgb(0x5c, 0x54, 0x4c)),
                            egui::StrokeKind::Inside,
                        );
                        // Signature 3px left accent indicator bar.
                        let bar = Rect::from_min_max(
                            Pos2::new(rect.min.x - 5.0, rect.min.y + 8.0),
                            Pos2::new(rect.min.x - 2.0, rect.max.y - 8.0),
                        );
                        ui.painter().rect_filled(bar, 2.0, ACCENT);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 9.0, BG_HOVER);
                    }
                    let fg = if active || resp.hovered() {
                        TEXT_PRIMARY
                    } else {
                        ICON_MUTED
                    };
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.min.y + 16.0),
                        Vec2::splat(18.0),
                    );
                    paint_icon(ui.painter(), icon_rect, icon, fg);
                    ui.painter().text(
                        Pos2::new(rect.center().x, rect.max.y - 10.0),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(10.0),
                        fg,
                    );
                }
                if resp.clicked() {
                    if mode == AppMode::Ssh && self.app_mode == AppMode::Ssh {
                        self.home_active = true;
                    }
                    self.app_mode = mode;
                }
                ui.add_space(4.0);
            }
        });
    }

    /// Rounded inner workspace card matching `.workspace` in `AppWorkspaceShell.vue`.
    fn render_workspace_shell(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(BG_PRIMARY)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(10.0)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                match self.app_mode {
                    AppMode::Ssh if self.home_active || self.active_session_idx.is_none() => {
                        self.render_connections_home(ui);
                    }
                    AppMode::Ssh => self.render_ssh_workspace(ui),
                    AppMode::Database => Self::render_database_placeholder(ui),
                    AppMode::Mcp => self.render_mcp_view(ui),
                }
            });
    }

    /// Two-column `ConnectionsView` matching original `LiteConnect` (group panel + search + rows).
    #[allow(clippy::too_many_lines)]
    fn render_connections_home(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();

        egui::Panel::left("home_group_panel")
            .exact_size(210.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::same(12))
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
            )
            .show(ui, |ui| {
                ui.label(
                    RichText::new("连接分组")
                        .size(11.5)
                        .color(TEXT_SECONDARY)
                        .strong(),
                );
                ui.add_space(8.0);

                let total = self.connections.len();
                let pinned = self
                    .connections
                    .iter()
                    .filter(|c| c.pinned.unwrap_or(false))
                    .count();

                if group_nav_item(ui, "全部连接", total, self.group_filter == GroupFilter::All)
                    .clicked()
                {
                    self.group_filter = GroupFilter::All;
                }
                if group_nav_item(
                    ui,
                    "已置顶",
                    pinned,
                    self.group_filter == GroupFilter::Pinned,
                )
                .clicked()
                {
                    self.group_filter = GroupFilter::Pinned;
                }

                if !self.groups.is_empty() {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    for (idx, g) in self.groups.iter().enumerate() {
                        let count = self
                            .connections
                            .iter()
                            .filter(|c| c.group.as_deref() == Some(g.id.as_str()))
                            .count();
                        if group_nav_item(
                            ui,
                            &g.name,
                            count,
                            self.group_filter == GroupFilter::Group(idx),
                        )
                        .clicked()
                        {
                            self.group_filter = GroupFilter::Group(idx);
                        }
                    }
                }
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_PRIMARY)
                    .inner_margin(egui::Margin::symmetric(20, 16)),
            )
            .show(ui, |ui| {
                // Header toolbar: search + primary "+ 新建连接" button.
                ui.horizontal(|ui| {
                    let search_frame = egui::Frame::new()
                        .fill(BG_SECONDARY)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(7.0)
                        .inner_margin(egui::Margin::symmetric(8, 4));
                    search_frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ico_r, _) =
                                ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                            paint_icon(ui.painter(), ico_r, Icon::Search, TEXT_SECONDARY);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search_query)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(240.0)
                                    .hint_text("搜索名称、主机、用户名..."),
                            );
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary_button(ui, "+ 新建连接").clicked() {
                            self.open_new_connection_modal();
                        }
                        if icon_button(ui, Icon::Refresh, 28.0, false, "刷新连接列表").clicked()
                        {
                            self.connections = self.backend.list_connections();
                            self.groups = self.backend.list_groups();
                        }
                    });
                });

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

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

                if filtered.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(90.0);
                        ui.label(
                            RichText::new("当前分组暂无 SSH 连接")
                                .size(17.0)
                                .color(TEXT_PRIMARY)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "点击右上角「+ 新建连接」，所有凭据自动使用 Win32 DPAPI 加密保存。",
                            )
                            .size(12.5)
                            .color(TEXT_SECONDARY),
                        );
                        ui.add_space(14.0);
                        if primary_button(ui, "+ 新建连接").clicked() {
                            self.open_new_connection_modal();
                        }
                    });
                    return;
                }

                let mut action_connect: Option<String> = None;
                let mut action_test: Option<String> = None;
                let mut action_edit: Option<Connection> = None;
                let mut action_pin: Option<Connection> = None;
                let mut action_delete: Option<String> = None;

                ScrollArea::vertical().show(ui, |ui| {
                    for conn in &filtered {
                        let is_live = self
                            .sessions
                            .iter()
                            .any(|s| s.connection_id == conn.profile.id && !s.disconnected);

                        let row_frame = egui::Frame::new()
                            .fill(BG_PANEL)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(8.0)
                            .inner_margin(egui::Margin::symmetric(14, 10));

                        let inner = row_frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (dot, _) =
                                    ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                ui.painter().circle_filled(
                                    dot.center(),
                                    4.0,
                                    if is_live { SUCCESS } else { ACCENT },
                                );
                                ui.add_space(4.0);

                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&conn.profile.name)
                                                .size(13.5)
                                                .color(TEXT_PRIMARY)
                                                .strong(),
                                        );
                                        if conn.pinned.unwrap_or(false) {
                                            ui.label(
                                                RichText::new("置顶").size(10.5).color(ACCENT),
                                            );
                                        }
                                        if is_live {
                                            ui.label(
                                                RichText::new("已连接").size(10.5).color(SUCCESS),
                                            );
                                        }
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "{}@{}:{}",
                                            conn.profile.username,
                                            conn.profile.host,
                                            conn.profile.port
                                        ))
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_SECONDARY),
                                    );
                                });

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if danger_button(ui, "删除").clicked() {
                                            action_delete = Some(conn.profile.id.clone());
                                        }
                                        if subtle_button(ui, "编辑").clicked() {
                                            action_edit = Some(conn.clone());
                                        }
                                        if subtle_button(ui, "测试").clicked() {
                                            action_test = Some(conn.profile.id.clone());
                                        }
                                        if icon_button(
                                            ui,
                                            Icon::Pin,
                                            26.0,
                                            conn.pinned.unwrap_or(false),
                                            "置顶/取消置顶",
                                        )
                                        .clicked()
                                        {
                                            action_pin = Some(conn.clone());
                                        }
                                        if primary_button(ui, "连接").clicked() {
                                            action_connect = Some(conn.profile.id.clone());
                                        }
                                    },
                                );
                            });
                        });

                        if inner.response.double_clicked() {
                            action_connect = Some(conn.profile.id.clone());
                        }
                        ui.add_space(6.0);
                    }
                });

                if let Some(id) = action_connect {
                    "正在通过 DPAPI 解密并建立 SSH 会话...".clone_into(&mut self.status_line);
                    self.backend.connect_saved(id, 120, 36, ctx.clone());
                }
                if let Some(id) = action_test {
                    "正在测试 SSH 连通性...".clone_into(&mut self.status_line);
                    self.backend.test_saved_connection(id, ctx);
                }
                if let Some(conn) = action_edit {
                    self.open_edit_connection_modal(&conn);
                }
                if let Some(conn) = action_pin
                    && self.backend.toggle_pin(&conn).is_ok()
                {
                    self.connections = self.backend.list_connections();
                }
                if let Some(id) = action_delete
                    && self.backend.delete_connection(&id).is_ok()
                {
                    self.connections = self.backend.list_connections();
                    "已删除连接".clone_into(&mut self.status_line);
                }
            });
    }

    /// Active SSH workspace matching `SshWorkspace.vue`:
    /// 40px `LeftToolbar` + optional side-by-side SFTP/Monitor drawer + `SubTabBar` + live terminal/Docker.
    #[allow(clippy::too_many_lines)]
    fn render_ssh_workspace(&mut self, ui: &mut egui::Ui) {
        let Some(idx) = self.active_session_idx else {
            self.home_active = true;
            return;
        };
        let ctx = ui.ctx().clone();
        let session_id = self.sessions[idx].session_id.clone();
        let connection_id = self.sessions[idx].connection_id.clone();
        let docker_active = self.sessions[idx].docker_selected;

        // 1. Inner 40px vertical tool rail (`LeftToolbar.vue`).
        egui::Panel::left("ssh_left_toolbar")
            .exact_size(40.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin::symmetric(4, 8))
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let sftp_on = self.dock_panel == DockPanel::Sftp && !docker_active;
                    if icon_button(ui, Icon::Folder, 30.0, sftp_on, "SFTP 文件侧栏").clicked() {
                        self.sessions[idx].docker_selected = false;
                        self.dock_panel = if sftp_on {
                            DockPanel::None
                        } else {
                            DockPanel::Sftp
                        };
                        if self.dock_panel == DockPanel::Sftp {
                            let dir = self.sessions[idx].sftp_dir.clone();
                            self.backend
                                .load_sftp_dir(session_id.clone(), dir, ctx.clone());
                        }
                    }
                    ui.add_space(4.0);

                    let mon_on = self.dock_panel == DockPanel::Monitor && !docker_active;
                    if icon_button(ui, Icon::Monitor, 30.0, mon_on, "系统资源监控").clicked()
                    {
                        self.sessions[idx].docker_selected = false;
                        self.dock_panel = if mon_on {
                            self.backend.stop_monitor(&connection_id);
                            DockPanel::None
                        } else {
                            self.backend.start_monitor(
                                connection_id.clone(),
                                session_id.clone(),
                                ctx.clone(),
                            );
                            DockPanel::Monitor
                        };
                    }
                    ui.add_space(4.0);

                    if icon_button(ui, Icon::Docker, 30.0, docker_active, "Docker 容器管理")
                        .clicked()
                    {
                        self.sessions[idx].docker_open = true;
                        self.sessions[idx].docker_selected = !docker_active;
                        if self.sessions[idx].docker_selected {
                            self.backend.load_docker(session_id.clone(), ctx.clone());
                        }
                    }
                });
            });

        // 2. Side-by-side dock drawer (SFTP or Monitor alongside live terminal!).
        if !docker_active && self.dock_panel != DockPanel::None {
            egui::Panel::left("ssh_dock_drawer")
                .default_size(300.0)
                .min_size(240.0)
                .max_size(480.0)
                .resizable(true)
                .frame(
                    egui::Frame::new()
                        .fill(BG_PANEL)
                        .inner_margin(egui::Margin::same(10))
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
                )
                .show(ui, |ui| match self.dock_panel {
                    DockPanel::Sftp => self.render_sftp_drawer(ui, idx, &ctx),
                    DockPanel::Monitor => self.render_monitor_drawer(ui, &connection_id),
                    DockPanel::None => {}
                });
        }

        // 3. Right terminal / Docker host area with `SubTabBar`.
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_PRIMARY).inner_margin(0.0))
            .show(ui, |ui| {
                // SubTabBar (`终端 1` / `Docker` / `+`).
                egui::Panel::top("ssh_sub_tab_bar")
                    .exact_size(32.0)
                    .frame(
                        egui::Frame::new()
                            .fill(BG_SECONDARY)
                            .inner_margin(egui::Margin::symmetric(10, 4))
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            let term_active = !self.sessions[idx].docker_selected;
                            if subtab_pill(ui, "终端 1", term_active).clicked() {
                                self.sessions[idx].docker_selected = false;
                            }
                            if self.sessions[idx].docker_open
                                && subtab_pill(ui, "Docker", self.sessions[idx].docker_selected)
                                    .clicked()
                            {
                                self.sessions[idx].docker_selected = true;
                                self.backend.load_docker(session_id.clone(), ctx.clone());
                            }
                            if icon_button(ui, Icon::Plus, 22.0, false, "同主机新建终端").clicked()
                            {
                                let cid = self.sessions[idx].connection_id.clone();
                                if !cid.starts_with("adhoc:") {
                                    self.backend.connect_saved(cid, 120, 36, ctx.clone());
                                }
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(&self.sessions[idx].host_label)
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                    );
                                },
                            );
                        });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG_PRIMARY).inner_margin(0.0))
                    .show(ui, |ui| {
                        if self.sessions[idx].docker_selected {
                            self.render_docker_view(ui, idx, &ctx);
                        } else {
                            let focus_terminal =
                                self.pending_host_key.is_none() && !self.conn_modal.open;
                            let (outbound, resized) =
                                self.sessions[idx].terminal.show(ui, focus_terminal);
                            for bytes in outbound {
                                self.backend.write_ssh(session_id.clone(), bytes);
                            }
                            if let Some((cols, rows)) = resized {
                                self.backend.resize_ssh(session_id, cols, rows);
                            }
                        }
                    });
            });
    }

    fn render_sftp_drawer(&mut self, ui: &mut egui::Ui, idx: usize, ctx: &egui::Context) {
        let session_id = self.sessions[idx].session_id.clone();
        let mut navigate_to: Option<String> = None;
        let mut download_path: Option<String> = None;

        ui.horizontal(|ui| {
            ui.label(RichText::new("文件管理 · SFTP").size(12.5).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Refresh, 22.0, false, "刷新目录").clicked() {
                    navigate_to = Some(self.sessions[idx].sftp_dir.clone());
                }
                if icon_button(ui, Icon::ArrowUp, 22.0, false, "上级目录").clicked() {
                    let cur = self.sessions[idx].sftp_dir.trim_end_matches('/');
                    let parent = cur
                        .rsplit_once('/')
                        .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
                    navigate_to = Some(parent.to_owned());
                }
            });
        });
        ui.add_space(4.0);

        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.sessions[idx].sftp_dir)
                .desired_width(f32::INFINITY)
                .font(FontId::monospace(11.5))
                .hint_text("/root"),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            navigate_to = Some(self.sessions[idx].sftp_dir.clone());
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        ScrollArea::vertical().show(ui, |ui| {
            for entry in &self.sessions[idx].sftp_entries {
                ui.horizontal(|ui| {
                    let (ico_r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    if entry.is_dir {
                        paint_icon(ui.painter(), ico_r, Icon::Folder, FILE_FOLDER);
                        let link = ui.add(
                            egui::Label::new(
                                RichText::new(&entry.name).size(12.0).color(TEXT_PRIMARY),
                            )
                            .truncate()
                            .sense(Sense::click()),
                        );
                        if link.clicked() {
                            navigate_to = Some(entry.path.clone());
                        }
                    } else {
                        paint_icon(ui.painter(), ico_r, Icon::File, FILE_CODE);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&entry.name).size(12.0).color(TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !entry.is_dir
                            && icon_button(ui, Icon::Download, 20.0, false, "32路流水线下载")
                                .clicked()
                        {
                            download_path = Some(entry.path.clone());
                        }
                        if !entry.is_dir {
                            ui.label(
                                RichText::new(fmt_bytes(entry.size))
                                    .monospace()
                                    .size(10.5)
                                    .color(TEXT_SECONDARY),
                            );
                        }
                    });
                });
            }
        });

        if let Some(dir) = navigate_to {
            self.backend
                .load_sftp_dir(session_id.clone(), dir, ctx.clone());
        }
        if let Some(path) = download_path {
            self.backend
                .download_sftp_file(session_id, path, ctx.clone());
        }
    }

    fn render_monitor_drawer(&self, ui: &mut egui::Ui, connection_id: &str) {
        ui.label(RichText::new("服务器监控").size(12.5).strong());
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        let Some(data) = self.monitors.get(connection_id) else {
            ui.label(
                RichText::new("正在采集系统指标...")
                    .size(12.0)
                    .color(TEXT_SECONDARY),
            );
            return;
        };

        ScrollArea::vertical().show(ui, |ui| {
            ui.label(RichText::new(&data.hostname).strong().size(13.0));
            ui.label(
                RichText::new(format!("{} · {}", data.kernel, data.uptime))
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);

            #[allow(clippy::cast_possible_truncation)]
            let cpu_ratio = (data.cpu.usage / 100.0).clamp(0.0, 1.0) as f32;
            metric_bar(
                ui,
                &format!("CPU  {:.1}%", data.cpu.usage),
                cpu_ratio,
                ACCENT,
            );
            ui.label(
                RichText::new(format!(
                    "Load: {:.2} / {:.2} / {:.2}",
                    data.cpu.load_avg[0], data.cpu.load_avg[1], data.cpu.load_avg[2]
                ))
                .monospace()
                .size(11.0)
                .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);

            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let mem_ratio = if data.memory.total > 0 {
                (data.memory.used as f64 / data.memory.total as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            metric_bar(
                ui,
                &format!(
                    "内存  {} / {}",
                    fmt_bytes(data.memory.used),
                    fmt_bytes(data.memory.total)
                ),
                mem_ratio,
                SUCCESS,
            );

            ui.add_space(10.0);
            ui.label(
                RichText::new("磁盘挂载")
                    .size(11.5)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            for d in &data.disk {
                #[allow(clippy::cast_possible_truncation)]
                let r = (d.usage_percent / 100.0).clamp(0.0, 1.0) as f32;
                metric_bar(
                    ui,
                    &format!("{}  {:.0}%", d.mount_point, d.usage_percent),
                    r,
                    WARNING,
                );
            }

            ui.add_space(10.0);
            ui.label(
                RichText::new("Top 进程")
                    .size(11.5)
                    .color(TEXT_SECONDARY)
                    .strong(),
            );
            for p in &data.processes {
                ui.label(
                    RichText::new(format!("{:>5.1}%  {:>4.1}%  {}", p.cpu, p.mem, p.command))
                        .monospace()
                        .size(11.0)
                        .color(TEXT_PRIMARY),
                );
            }
        });
    }

    #[allow(clippy::too_many_lines)]
    fn render_docker_view(&mut self, ui: &mut egui::Ui, idx: usize, ctx: &egui::Context) {
        let session_id = self.sessions[idx].session_id.clone();
        let mut pending_action: Option<(String, DockerContainerAction)> = None;

        egui::Frame::new()
            .fill(BG_PRIMARY)
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if subtle_button(ui, "刷新容器").clicked() {
                        self.backend.load_docker(session_id.clone(), ctx.clone());
                    }
                    if let Some(avail) = &self.sessions[idx].docker_avail {
                        match avail {
                            DockerAvailability::Available {
                                engine_version,
                                api_version,
                            } => {
                                ui.label(
                                    RichText::new(format!(
                                        "Docker {engine_version} · API {api_version}"
                                    ))
                                    .size(12.0)
                                    .color(SUCCESS),
                                );
                            }
                            other => {
                                ui.label(
                                    RichText::new(format!("Docker 状态: {other:?}"))
                                        .size(12.0)
                                        .color(WARNING),
                                );
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                ScrollArea::vertical().show(ui, |ui| {
                    for c in &self.sessions[idx].docker_containers {
                        let running = c.state == "running";
                        egui::Frame::new()
                            .fill(BG_PANEL)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(8.0)
                            .inner_margin(egui::Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (dot, _) =
                                        ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        3.5,
                                        if running { SUCCESS } else { TEXT_SECONDARY },
                                    );
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&c.display_name).strong().size(13.0),
                                        );
                                        ui.label(
                                            RichText::new(format!("{} · {}", c.image, c.status))
                                                .size(11.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if icon_button(
                                                ui,
                                                Icon::Restart,
                                                26.0,
                                                false,
                                                "重启容器",
                                            )
                                            .clicked()
                                            {
                                                pending_action = Some((
                                                    c.id.clone(),
                                                    DockerContainerAction::Restart,
                                                ));
                                            }
                                            if running {
                                                if icon_button(
                                                    ui,
                                                    Icon::Stop,
                                                    26.0,
                                                    false,
                                                    "停止容器",
                                                )
                                                .clicked()
                                                {
                                                    pending_action = Some((
                                                        c.id.clone(),
                                                        DockerContainerAction::Stop,
                                                    ));
                                                }
                                            } else if icon_button(
                                                ui,
                                                Icon::Play,
                                                26.0,
                                                false,
                                                "启动容器",
                                            )
                                            .clicked()
                                            {
                                                pending_action = Some((
                                                    c.id.clone(),
                                                    DockerContainerAction::Start,
                                                ));
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(6.0);
                    }
                });
            });

        if let Some((cid, action)) = pending_action {
            self.backend
                .docker_action(session_id, cid, action, ctx.clone());
        }
    }

    fn render_mcp_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Frame::new()
            .fill(BG_PRIMARY)
            .inner_margin(egui::Margin::symmetric(24, 20))
            .show(ui, |ui| {
                ui.heading(RichText::new("MCP HTTP 服务网关").size(18.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("由 Rust Axum 0.8 + 原生 tree-sitter-bash AST 驱动，供 Claude Code / Codex / Cursor 调用。")
                        .size(12.5)
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(16.0);

                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(16.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("监听端口:").color(TEXT_SECONDARY));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.mcp_port_draft)
                                    .desired_width(80.0),
                            );
                            if self.mcp_status.running {
                                if danger_button(ui, "停止服务").clicked() {
                                    let port = self.mcp_port_draft.parse().unwrap_or(18_921);
                                    self.backend.toggle_mcp(false, port, ctx.clone());
                                }
                                ui.label(RichText::new("● 运行中").color(SUCCESS).strong());
                            } else if primary_button(ui, "启动 MCP 服务").clicked() {
                                let port = self.mcp_port_draft.parse().unwrap_or(18_921);
                                self.backend.toggle_mcp(true, port, ctx.clone());
                            }
                        });

                        if self.mcp_status.running {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(format!("Endpoint: {}", self.mcp_status.url))
                                    .monospace()
                                    .color(ACCENT),
                            );
                            ui.label(
                                RichText::new(format!("Bearer Token: {}", self.mcp_status.token))
                                    .monospace()
                                    .size(11.5)
                                    .color(TEXT_SECONDARY),
                            );
                        }
                    });
            });
    }

    fn render_database_placeholder(ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(BG_PRIMARY)
            .inner_margin(egui::Margin::symmetric(24, 24))
            .show(ui, |ui| {
                ui.heading(RichText::new("数据库工作台 (lc-db)").size(18.0));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("后端 `crates/lc-db`（MySQL + PostgreSQL + SSH direct-tcpip 隧道）已就绪；原生 SQL 编辑器与表格浏览面板可按需接入。")
                        .size(12.5)
                        .color(TEXT_SECONDARY),
                );
            });
    }

    fn open_new_connection_modal(&mut self) {
        self.conn_modal = ConnectionModal {
            open: true,
            editing_id: None,
            name: String::new(),
            host: String::new(),
            port: "22".to_owned(),
            username: "root".to_owned(),
            password: String::new(),
            private_key: String::new(),
        };
    }

    fn open_edit_connection_modal(&mut self, conn: &Connection) {
        self.conn_modal = ConnectionModal {
            open: true,
            editing_id: Some(conn.profile.id.clone()),
            name: conn.profile.name.clone(),
            host: conn.profile.host.clone(),
            port: conn.profile.port.to_string(),
            username: conn.profile.username.clone(),
            password: String::new(),
            private_key: String::new(),
        };
    }

    #[allow(clippy::too_many_lines)]
    fn render_connection_modal(&mut self, ctx: &egui::Context) {
        if !self.conn_modal.open {
            return;
        }
        let title = if self.conn_modal.editing_id.is_some() {
            "编辑 SSH 连接"
        } else {
            "新建 SSH 连接"
        };
        let mut save_clicked = false;
        let mut connect_clicked = false;
        let mut close_clicked = false;

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(420.0, 290.0))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Grid::new("conn_modal_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("名称").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conn_modal.name)
                                .desired_width(300.0)
                                .hint_text("如 生产 Web 节点"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("主机").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conn_modal.host)
                                .desired_width(300.0)
                                .hint_text("IP 或域名"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("端口").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conn_modal.port)
                                .desired_width(90.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("用户名").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conn_modal.username)
                                .desired_width(300.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("密码").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conn_modal.password)
                                .password(true)
                                .desired_width(300.0)
                                .hint_text(if self.conn_modal.editing_id.is_some() {
                                    "留空保留已加密密码"
                                } else {
                                    "使用 Win32 DPAPI 加密保存"
                                }),
                        );
                        ui.end_row();

                        ui.label(RichText::new("私钥 (可选)").color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::multiline(&mut self.conn_modal.private_key)
                                .desired_width(300.0)
                                .desired_rows(3)
                                .font(FontId::monospace(11.0))
                                .hint_text("-----BEGIN OPENSSH PRIVATE KEY-----"),
                        );
                        ui.end_row();
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary_button(ui, "加密保存").clicked() {
                            save_clicked = true;
                        }
                        if subtle_button(ui, "直接连接").clicked() {
                            connect_clicked = true;
                        }
                        if subtle_button(ui, "取消").clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });

        if close_clicked {
            self.conn_modal.open = false;
        } else if save_clicked {
            self.commit_connection_modal();
        } else if connect_clicked {
            let host = self.conn_modal.host.trim().to_owned();
            let user = self.conn_modal.username.trim().to_owned();
            let port = self.conn_modal.port.trim().parse::<u16>().unwrap_or(22);
            if !host.is_empty() && !user.is_empty() {
                let name = if self.conn_modal.name.trim().is_empty() {
                    format!("{user}@{host}")
                } else {
                    self.conn_modal.name.trim().to_owned()
                };
                let req = SshConnectRequest {
                    connection_id: None,
                    host,
                    port,
                    username: user,
                    password: (!self.conn_modal.password.is_empty())
                        .then(|| self.conn_modal.password.clone()),
                    private_key: (!self.conn_modal.private_key.trim().is_empty())
                        .then(|| self.conn_modal.private_key.trim().to_owned()),
                    passphrase: None,
                    cols: 120,
                    rows: 36,
                    keepalive_interval_secs: Some(30),
                    connect_timeout_secs: Some(15),
                };
                self.conn_modal.open = false;
                self.status_line = format!("正在连接 {name}...");
                self.backend.connect_adhoc(req, name, ctx.clone());
            }
        }
    }

    fn commit_connection_modal(&mut self) {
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
                keepalive_interval: Some(30),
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
            group: None,
            order: Some(0),
            note: None,
            color_tag: None,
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
                self.status_line = format!("已加密保存 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存失败: {err}");
            }
        }
    }

    fn render_host_key_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_host_key.clone() else {
            return;
        };

        let is_mismatch = pending.existing_fingerprint.is_some();
        let title = if is_mismatch {
            "警告：远程主机指纹已变更"
        } else {
            "首次连接：验证主机指纹"
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    paint_icon(
                        ui.painter(),
                        r,
                        Icon::Shield,
                        if is_mismatch { DANGER } else { ACCENT },
                    );
                    ui.label(
                        RichText::new(format!("主机 {}:{}", pending.host, pending.port))
                            .strong()
                            .size(13.5),
                    );
                });
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(6.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        if let Some(old_fp) = &pending.existing_fingerprint {
                            ui.label(
                                RichText::new(format!("本地原指纹: {old_fp}"))
                                    .color(DANGER)
                                    .monospace()
                                    .size(11.5),
                            );
                        }
                        ui.label(
                            RichText::new(format!("SHA-256: {}", pending.fingerprint))
                                .color(if is_mismatch { WARNING } else { ACCENT })
                                .monospace()
                                .size(11.5),
                        );
                    });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary_button(ui, "信任并继续连接").clicked() {
                            self.pending_host_key = None;
                            if let Err(err) = self.backend.trust_host_key(
                                &pending.host,
                                pending.port,
                                &pending.fingerprint,
                            ) {
                                self.status_line = format!("保存指纹失败: {err}");
                            } else if let Some(cid) = pending.connection_id {
                                self.backend.connect_saved(cid, 120, 36, ctx.clone());
                            } else if let Some(req) = pending.adhoc_request {
                                self.backend.connect_adhoc(req, pending.title, ctx.clone());
                            }
                        }
                        if subtle_button(ui, "拒绝连接").clicked() {
                            self.pending_host_key = None;
                            "已拒绝未信任主机指纹".clone_into(&mut self.status_line);
                        }
                    });
                });
            });
    }
}

impl eframe::App for LiteConnectNativeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_events(&ctx);

        // Top 36px tab titlebar (`AppTitlebar.vue`).
        egui::Panel::top("top_titlebar")
            .exact_size(36.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 4,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| self.render_top_titlebar(ui));

        // Subtle bottom status bar.
        egui::Panel::bottom("status_bar")
            .exact_size(24.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin::symmetric(12, 3)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(&self.status_line)
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );
                    if let Some(t) = &self.transfer_line {
                        ui.separator();
                        ui.label(RichText::new(t).size(11.0).color(ACCENT));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("SQLite: {}", self.backend.db_path.display()))
                                .size(10.5)
                                .color(Color32::from_rgb(0x7c, 0x74, 0x6c)),
                        );
                    });
                });
            });

        // Far-left 48px module rail (`AppWorkspaceShell.vue`).
        egui::Panel::left("app_module_rail")
            .exact_size(48.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin::symmetric(5, 4)),
            )
            .show(ui, |ui| self.render_module_rail(ui));

        // Central rounded workspace card (`6px` inset like `.app-shell`).
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin {
                        left: 0,
                        right: 6,
                        top: 0,
                        bottom: 4,
                    }),
            )
            .show(ui, |ui| self.render_workspace_shell(ui));

        self.render_connection_modal(&ctx);
        self.render_host_key_modal(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.backend.shutdown();
    }
}

fn group_nav_item(ui: &mut egui::Ui, label: &str, count: usize, active: bool) -> egui::Response {
    let desired = Vec2::new(ui.available_width(), 30.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            BG_ACTIVE_PILL
        } else if resp.hovered() {
            BG_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 7.0, bg);
        }
        if active {
            let bar = Rect::from_min_max(
                Pos2::new(rect.min.x, rect.min.y + 6.0),
                Pos2::new(rect.min.x + 3.0, rect.max.y - 6.0),
            );
            ui.painter().rect_filled(bar, 2.0, ACCENT);
        }
        ui.painter().text(
            Pos2::new(rect.min.x + 12.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.5),
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
        );
        ui.painter().text(
            Pos2::new(rect.max.x - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            count.to_string(),
            FontId::monospace(11.0),
            TEXT_SECONDARY,
        );
    }
    resp
}

fn subtab_pill(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(12.0).color(if active {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    }))
    .fill(if active {
        BG_ACTIVE_PILL
    } else {
        Color32::TRANSPARENT
    })
    .stroke(if active {
        Stroke::new(1.0, BORDER)
    } else {
        Stroke::NONE
    })
    .corner_radius(6.0);
    ui.add(btn)
}

fn metric_bar(ui: &mut egui::Ui, label: &str, ratio: f32, color: Color32) {
    ui.label(RichText::new(label).size(11.5).color(TEXT_PRIMARY));
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, BG_TERTIARY);
    let fill_w = (rect.width() * ratio.clamp(0.0, 1.0)).max(0.0);
    if fill_w > 0.5 {
        let filled = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        ui.painter().rect_filled(filled, 3.0, color);
    }
    ui.add_space(4.0);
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
