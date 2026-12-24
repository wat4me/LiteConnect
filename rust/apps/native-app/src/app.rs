use crate::backend::{NativeBackend, PendingHostKey, UiEvent};
use crate::terminal_view::NativeTerminal;
use crate::theme::{
    ACCENT, BG_PRIMARY, BG_SECONDARY, BG_TERTIARY, BORDER, DANGER, SUCCESS, TEXT_PRIMARY,
    TEXT_SECONDARY, WARNING,
};
use eframe::egui::{self, Color32, RichText, ScrollArea, Stroke, Vec2};
use lc_docker::{DockerAvailability, DockerContainerAction, DockerContainerSummary};
use lc_protocol::{
    Connection, SessionId, SftpEntry, SshConnectProfile, SshConnectRequest, TransferEvent,
};
use lc_ssh::MonitorData;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceTab {
    Terminal,
    Sftp,
    Docker,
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
    docker_avail: Option<DockerAvailability>,
    docker_containers: Vec<DockerContainerSummary>,
}

#[derive(Default)]
struct NewConnectionDraft {
    name: String,
    host: String,
    port: String,
    username: String,
    password: String,
    show_form: bool,
}

pub struct LiteConnectNativeApp {
    backend: NativeBackend,
    connections: Vec<Connection>,
    sessions: Vec<OpenSession>,
    active_session_idx: Option<usize>,
    active_tab: WorkspaceTab,
    monitors: HashMap<String, MonitorData>,
    pending_host_key: Option<PendingHostKey>,
    draft: NewConnectionDraft,
    status_line: String,
    transfer_line: Option<String>,
    self_mem_bytes: u64,
    last_mem_sample: Instant,
    show_sidebar: bool,
}

impl LiteConnectNativeApp {
    pub fn new(mut backend: NativeBackend) -> Self {
        let connections = backend.list_connections();
        let self_mem_bytes = backend.sample_self_memory_bytes();
        Self {
            backend,
            connections,
            sessions: Vec::new(),
            active_session_idx: None,
            active_tab: WorkspaceTab::Terminal,
            monitors: HashMap::new(),
            pending_host_key: None,
            draft: NewConnectionDraft {
                port: "22".to_owned(),
                username: "root".to_owned(),
                ..NewConnectionDraft::default()
            },
            status_line: "纯 Rust 原生 GPU 客户端就绪（零 WebView2 / 零 Chromium）".to_owned(),
            transfer_line: None,
            self_mem_bytes,
            last_mem_sample: Instant::now(),
            show_sidebar: true,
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
                        format!(
                            "\x1b[32m[Connected to {host_label} via pure-Rust russh]\x1b[0m\r\n"
                        )
                        .as_bytes(),
                    );
                    self.sessions.push(OpenSession {
                        session_id: snapshot.session_id,
                        connection_id: snapshot.connection_id,
                        title: title.clone(),
                        host_label,
                        terminal: term,
                        disconnected: false,
                        sftp_dir: String::new(),
                        sftp_entries: Vec::new(),
                        docker_avail: None,
                        docker_containers: Vec::new(),
                    });
                    self.active_session_idx = Some(self.sessions.len() - 1);
                    self.active_tab = WorkspaceTab::Terminal;
                    self.status_line = format!("已连接 {title}");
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
                            "SFTP 流水线传输: {} / {} ({}/s)",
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
                            "SFTP 下载完成: {} (耗时 {elapsed_ms} ms)",
                            fmt_bytes(total_bytes)
                        ));
                    }
                    TransferEvent::Cancelled { .. } => {
                        self.transfer_line = Some("SFTP 传输已取消".to_owned());
                    }
                    TransferEvent::Failed { message, .. } => {
                        self.transfer_line = Some(format!("SFTP 传输失败: {message}"));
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

    fn render_top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut close_idx: Option<usize> = None;

        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.show_sidebar, "☰ 主机")
                .on_hover_text("展开/收起连接侧栏")
                .clicked()
            {
                self.show_sidebar = !self.show_sidebar;
            }
            ui.separator();

            for (idx, sess) in self.sessions.iter().enumerate() {
                let is_active = self.active_session_idx == Some(idx);
                let dot = if sess.disconnected { "○" } else { "●" };
                let label = format!("{dot} {}", sess.title);
                if ui.selectable_label(is_active, label).clicked() {
                    self.active_session_idx = Some(idx);
                }
                if ui.small_button("×").clicked() {
                    close_idx = Some(idx);
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                #[allow(clippy::cast_precision_loss)]
                let mb = self.self_mem_bytes as f64 / (1024.0 * 1024.0);
                let mem_badge = RichText::new(format!("⚡ 纯 Rust 原生内存: {mb:.1} MB"))
                    .color(SUCCESS)
                    .strong();
                ui.label(mem_badge).on_hover_text(
                    "当前单进程真实 OS WorkingSet（对比 WebView2/Electron ~500 MB）",
                );
            });
        });

        if let Some(idx) = close_idx {
            let removed = self.sessions.remove(idx);
            self.backend.stop_monitor(&removed.connection_id);
            self.backend.close_ssh(removed.session_id);
            if self.sessions.is_empty() {
                self.active_session_idx = None;
            } else {
                self.active_session_idx = Some(idx.min(self.sessions.len() - 1));
            }
            ctx.request_repaint();
        }
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.heading(RichText::new("SSH 连接").size(15.0).color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(if self.draft.show_form {
                        "收起"
                    } else {
                        "+ 新建"
                    })
                    .clicked()
                {
                    self.draft.show_form = !self.draft.show_form;
                }
                if ui.small_button("↻").on_hover_text("刷新列表").clicked() {
                    self.connections = self.backend.list_connections();
                }
            });
        });
        ui.separator();

        if self.draft.show_form {
            self.render_new_connection_form(ui, &ctx);
            ui.separator();
        }

        let mut connect_id: Option<String> = None;
        let mut delete_id: Option<String> = None;

        ScrollArea::vertical().show(ui, |ui| {
            if self.connections.is_empty() {
                ui.label(
                    RichText::new("暂无已保存连接，点击上方「+ 新建」添加。")
                        .color(TEXT_SECONDARY)
                        .size(12.0),
                );
            }
            for conn in &self.connections {
                egui::Frame::new()
                    .fill(BG_PRIMARY)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(6.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&conn.profile.name).strong().size(13.0));
                                ui.label(
                                    RichText::new(format!(
                                        "{}@{}:{}",
                                        conn.profile.username, conn.profile.host, conn.profile.port
                                    ))
                                    .monospace()
                                    .size(11.0)
                                    .color(TEXT_SECONDARY),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("删").clicked() {
                                        delete_id = Some(conn.profile.id.clone());
                                    }
                                    if ui.button(RichText::new("连接").color(ACCENT)).clicked() {
                                        connect_id = Some(conn.profile.id.clone());
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(4.0);
            }
        });

        if let Some(id) = connect_id {
            "正在通过 DPAPI 解密并建立 SSH 会话...".clone_into(&mut self.status_line);
            self.backend.connect_saved(id, 120, 36, ctx);
        }
        if let Some(id) = delete_id
            && self.backend.delete_connection(&id).is_ok()
        {
            self.connections = self.backend.list_connections();
            "已删除连接".clone_into(&mut self.status_line);
        }
    }

    fn render_new_connection_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::new()
            .fill(BG_TERTIARY)
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.label(RichText::new("快速新建连接").strong().size(12.0));
                ui.horizontal(|ui| {
                    ui.label("名称:");
                    ui.text_edit_singleline(&mut self.draft.name);
                });
                ui.horizontal(|ui| {
                    ui.label("主机:");
                    ui.text_edit_singleline(&mut self.draft.host);
                });
                ui.horizontal(|ui| {
                    ui.label("端口:");
                    ui.add(egui::TextEdit::singleline(&mut self.draft.port).desired_width(60.0));
                    ui.label("用户:");
                    ui.text_edit_singleline(&mut self.draft.username);
                });
                ui.horizontal(|ui| {
                    ui.label("密码:");
                    ui.add(egui::TextEdit::singleline(&mut self.draft.password).password(true));
                });

                ui.horizontal(|ui| {
                    if ui.button("加密保存").clicked() {
                        self.save_draft_connection();
                    }
                    if ui.button(RichText::new("直接连接").color(ACCENT)).clicked() {
                        let host = self.draft.host.trim().to_owned();
                        let user = self.draft.username.trim().to_owned();
                        let port = self.draft.port.trim().parse::<u16>().unwrap_or(22);
                        if !host.is_empty() && !user.is_empty() {
                            let title = if self.draft.name.trim().is_empty() {
                                format!("{user}@{host}")
                            } else {
                                self.draft.name.trim().to_owned()
                            };
                            let req = SshConnectRequest {
                                connection_id: None,
                                host,
                                port,
                                username: user,
                                password: (!self.draft.password.is_empty())
                                    .then(|| self.draft.password.clone()),
                                private_key: None,
                                passphrase: None,
                                cols: 120,
                                rows: 36,
                                keepalive_interval_secs: Some(30),
                                connect_timeout_secs: Some(15),
                            };
                            self.status_line = format!("正在连接 {title}...");
                            self.backend.connect_adhoc(req, title, ctx.clone());
                        }
                    }
                });
            });
    }

    fn save_draft_connection(&mut self) {
        let host = self.draft.host.trim().to_owned();
        let username = self.draft.username.trim().to_owned();
        if host.is_empty() || username.is_empty() {
            "请填写主机和用户名".clone_into(&mut self.status_line);
            return;
        }
        let port = self.draft.port.trim().parse::<u16>().unwrap_or(22);
        let name = if self.draft.name.trim().is_empty() {
            format!("{username}@{host}")
        } else {
            self.draft.name.trim().to_owned()
        };
        let now = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);
        let conn = Connection {
            profile: SshConnectProfile {
                id: Uuid::new_v4().to_string(),
                name: name.clone(),
                host,
                port,
                username,
                password: self.draft.password.clone(),
                keepalive_interval: Some(30),
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                private_key: None,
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
            has_private_key: Some(false),
            has_jump_password: Some(false),
            has_jump_private_key: Some(false),
            created_at: now,
            updated_at: now,
            extra: BTreeMap::new(),
        };
        match self.backend.save_connection(&conn) {
            Ok(()) => {
                self.connections = self.backend.list_connections();
                self.draft.password.clear();
                self.draft.show_form = false;
                self.status_line = format!("已使用 Win32 DPAPI 加密保存 {name}");
            }
            Err(err) => {
                self.status_line = format!("保存失败: {err}");
            }
        }
    }

    fn render_workspace(&mut self, ui: &mut egui::Ui) {
        let Some(active_idx) = self.active_session_idx else {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(120.0);
                    ui.heading(RichText::new("LiteConnect Native (Pure Rust + GPU)").color(ACCENT));
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "共享同一套 7-Crate 纯 Rust 引擎与 SQLite + DPAPI 数据，彻底脱离 Chromium / WebView2",
                        )
                        .color(TEXT_SECONDARY),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("请在左侧选择一个已保存主机点击「连接」开始。")
                            .color(TEXT_SECONDARY),
                    );
                });
            });
            return;
        };

        let ctx = ui.ctx().clone();
        let session_id = self.sessions[active_idx].session_id.clone();
        let connection_id = self.sessions[active_idx].connection_id.clone();
        let host_label = self.sessions[active_idx].host_label.clone();

        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.active_tab == WorkspaceTab::Terminal, "终端 PTY")
                .clicked()
            {
                self.active_tab = WorkspaceTab::Terminal;
            }
            if ui
                .selectable_label(self.active_tab == WorkspaceTab::Sftp, "SFTP 文件")
                .clicked()
            {
                self.active_tab = WorkspaceTab::Sftp;
                let dir = self.sessions[active_idx].sftp_dir.clone();
                self.backend
                    .load_sftp_dir(session_id.clone(), dir, ctx.clone());
            }
            if ui
                .selectable_label(self.active_tab == WorkspaceTab::Docker, "Docker 容器")
                .clicked()
            {
                self.active_tab = WorkspaceTab::Docker;
                self.backend.load_docker(session_id.clone(), ctx.clone());
            }
            if ui
                .selectable_label(self.active_tab == WorkspaceTab::Monitor, "实时监控")
                .clicked()
            {
                self.active_tab = WorkspaceTab::Monitor;
                self.backend
                    .start_monitor(connection_id.clone(), session_id.clone(), ctx.clone());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(host_label)
                        .monospace()
                        .size(11.5)
                        .color(TEXT_SECONDARY),
                );
            });
        });
        ui.separator();

        match self.active_tab {
            WorkspaceTab::Terminal => {
                let focus_terminal = self.pending_host_key.is_none() && !self.draft.show_form;
                let (outbound, resized) =
                    self.sessions[active_idx].terminal.show(ui, focus_terminal);
                for bytes in outbound {
                    self.backend.write_ssh(session_id.clone(), bytes);
                }
                if let Some((cols, rows)) = resized {
                    self.backend.resize_ssh(session_id, cols, rows);
                }
            }
            WorkspaceTab::Sftp => self.render_sftp_tab(ui, active_idx, &ctx),
            WorkspaceTab::Docker => self.render_docker_tab(ui, active_idx, &ctx),
            WorkspaceTab::Monitor => self.render_monitor_tab(ui, &connection_id),
        }
    }

    fn render_sftp_tab(&mut self, ui: &mut egui::Ui, idx: usize, ctx: &egui::Context) {
        let session_id = self.sessions[idx].session_id.clone();
        let mut navigate_to: Option<String> = None;
        let mut download_path: Option<String> = None;

        ui.horizontal(|ui| {
            if ui.button("上级").clicked() {
                let cur = self.sessions[idx].sftp_dir.trim_end_matches('/');
                let parent = cur
                    .rsplit_once('/')
                    .map_or("/", |(p, _)| if p.is_empty() { "/" } else { p });
                navigate_to = Some(parent.to_owned());
            }
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.sessions[idx].sftp_dir)
                    .desired_width(ui.available_width() - 90.0),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                navigate_to = Some(self.sessions[idx].sftp_dir.clone());
            }
            if ui.button("刷新").clicked() {
                navigate_to = Some(self.sessions[idx].sftp_dir.clone());
            }
        });
        ui.separator();

        ScrollArea::vertical().show(ui, |ui| {
            for entry in &self.sessions[idx].sftp_entries {
                ui.horizontal(|ui| {
                    if entry.is_dir {
                        if ui
                            .link(RichText::new(format!("📁 {}", entry.name)).color(ACCENT))
                            .clicked()
                        {
                            navigate_to = Some(entry.path.clone());
                        }
                    } else {
                        ui.label(format!("📄 {}", entry.name));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !entry.is_dir && ui.small_button("32路流水线下载").clicked() {
                            download_path = Some(entry.path.clone());
                        }
                        if !entry.is_dir {
                            ui.label(
                                RichText::new(fmt_bytes(entry.size))
                                    .monospace()
                                    .size(11.5)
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

    fn render_docker_tab(&mut self, ui: &mut egui::Ui, idx: usize, ctx: &egui::Context) {
        let session_id = self.sessions[idx].session_id.clone();
        let mut pending_action: Option<(String, DockerContainerAction)> = None;

        ui.horizontal(|ui| {
            if ui.button("↻ 刷新容器").clicked() {
                self.backend.load_docker(session_id.clone(), ctx.clone());
            }
            if let Some(avail) = &self.sessions[idx].docker_avail {
                match avail {
                    DockerAvailability::Available {
                        engine_version,
                        api_version,
                    } => {
                        ui.label(
                            RichText::new(format!("Docker {engine_version} (API {api_version})"))
                                .color(SUCCESS),
                        );
                    }
                    other => {
                        ui.label(RichText::new(format!("Docker 状态: {other:?}")).color(WARNING));
                    }
                }
            }
        });
        ui.separator();

        ScrollArea::vertical().show(ui, |ui| {
            for c in &self.sessions[idx].docker_containers {
                let running = c.state == "running";
                egui::Frame::new()
                    .fill(BG_PRIMARY)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(6.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if running { "●" } else { "○" }).color(if running {
                                    SUCCESS
                                } else {
                                    TEXT_SECONDARY
                                }),
                            );
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&c.display_name).strong());
                                ui.label(
                                    RichText::new(format!("{} · {}", c.image, c.status))
                                        .size(11.5)
                                        .color(TEXT_SECONDARY),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("重启").clicked() {
                                        pending_action =
                                            Some((c.id.clone(), DockerContainerAction::Restart));
                                    }
                                    if running {
                                        if ui.small_button("停止").clicked() {
                                            pending_action =
                                                Some((c.id.clone(), DockerContainerAction::Stop));
                                        }
                                    } else if ui.small_button("启动").clicked() {
                                        pending_action =
                                            Some((c.id.clone(), DockerContainerAction::Start));
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(4.0);
            }
        });

        if let Some((cid, action)) = pending_action {
            self.backend
                .docker_action(session_id, cid, action, ctx.clone());
        }
    }

    fn render_monitor_tab(&self, ui: &mut egui::Ui, connection_id: &str) {
        let Some(data) = self.monitors.get(connection_id) else {
            ui.label(RichText::new("正在采集远程服务器监控数据...").color(TEXT_SECONDARY));
            return;
        };

        ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} · Kernel {} ({}) · 运行 {}",
                    data.hostname, data.kernel, data.arch, data.uptime
                ))
                .strong(),
            );
            ui.add_space(8.0);

            #[allow(clippy::cast_possible_truncation)]
            let cpu_ratio = (data.cpu.usage / 100.0).clamp(0.0, 1.0) as f32;
            ui.horizontal(|ui| {
                ui.label(format!("CPU: {:.1}%", data.cpu.usage));
                ui.add(egui::ProgressBar::new(cpu_ratio).desired_width(240.0));
                ui.label(
                    RichText::new(format!(
                        "负载 {:.2} / {:.2} / {:.2}",
                        data.cpu.load_avg[0], data.cpu.load_avg[1], data.cpu.load_avg[2]
                    ))
                    .color(TEXT_SECONDARY),
                );
            });

            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let mem_ratio = if data.memory.total > 0 {
                (data.memory.used as f64 / data.memory.total as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            ui.horizontal(|ui| {
                ui.label(format!(
                    "内存: {} / {}",
                    fmt_bytes(data.memory.used),
                    fmt_bytes(data.memory.total)
                ));
                ui.add(egui::ProgressBar::new(mem_ratio).desired_width(240.0));
            });

            ui.add_space(10.0);
            ui.label(RichText::new("磁盘挂载").strong());
            for d in &data.disk {
                ui.label(
                    RichText::new(format!(
                        "{} ({}) — {} / {} ({:.0}%)",
                        d.mount_point,
                        d.filesystem,
                        fmt_bytes(d.used),
                        fmt_bytes(d.total),
                        d.usage_percent
                    ))
                    .monospace()
                    .size(12.0),
                );
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Top 进程").strong());
            for p in &data.processes {
                ui.label(
                    RichText::new(format!(
                        "PID {:<6} {:<10} CPU {:5.1}%  MEM {:5.1}%  {}",
                        p.pid, p.user, p.cpu, p.mem, p.command
                    ))
                    .monospace()
                    .size(11.5),
                );
            }
        });
    }

    fn render_host_key_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_host_key.clone() else {
            return;
        };

        let is_mismatch = pending.existing_fingerprint.is_some();
        let title = if is_mismatch {
            "⚠ 警告：远程主机指纹已变更"
        } else {
            "首次连接：确认主机 SHA-256 指纹"
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("目标主机: {}:{}", pending.host, pending.port));
                if let Some(old_fp) = &pending.existing_fingerprint {
                    ui.label(
                        RichText::new(format!("本地原指纹: {old_fp}"))
                            .color(DANGER)
                            .monospace(),
                    );
                }
                ui.label(
                    RichText::new(format!("当前指纹: {}", pending.fingerprint))
                        .color(if is_mismatch { WARNING } else { ACCENT })
                        .monospace(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("拒绝连接").clicked() {
                        self.pending_host_key = None;
                        "已拒绝未信任主机指纹".clone_into(&mut self.status_line);
                    }
                    if ui
                        .button(RichText::new("信任并继续连接").color(SUCCESS))
                        .clicked()
                    {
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
                });
            });
    }
}

impl eframe::App for LiteConnectNativeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_events(&ctx);

        egui::Panel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| self.render_top_bar(ui));

        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_SECONDARY)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.status_line)
                            .size(11.5)
                            .color(TEXT_SECONDARY),
                    );
                    if let Some(t) = &self.transfer_line {
                        ui.separator();
                        ui.label(RichText::new(t).size(11.5).color(ACCENT));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("SQLite: {}", self.backend.db_path.display()))
                                .size(10.5)
                                .color(Color32::from_rgb(0x88, 0x80, 0x77)),
                        );
                    });
                });
            });

        if self.show_sidebar {
            egui::Panel::left("connections_sidebar")
                .default_size(270.0)
                .min_size(220.0)
                .frame(
                    egui::Frame::new()
                        .fill(BG_SECONDARY)
                        .inner_margin(10.0)
                        .stroke(Stroke::new(1.0, BORDER)),
                )
                .show(ui, |ui| self.render_sidebar(ui));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_PRIMARY).inner_margin(8.0))
            .show(ui, |ui| self.render_workspace(ui));

        self.render_host_key_modal(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.backend.shutdown();
    }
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
