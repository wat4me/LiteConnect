use crate::app::{LiteConnectGpuiApp, fmt_bytes};
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, file_code, file_folder,
    icon_muted, success, text_primary, text_secondary, warning,
};
use crate::ui::make_tooltip;
use crate::ui::metrics;
use crate::ui::spx;
use gpui::{
    Context, ExternalPaths, Hsla, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point,
    SharedString, div, prelude::*, px, rgb, svg, transparent_black,
};
use lc_protocol::{SessionId, SftpEntry};
use std::sync::Arc;

const INITIAL_FILE_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpSidebarTab {
    Files,
    Transfers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirFilter {
    Download,
    Upload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferStatusFilter {
    All,
    Active,
    Completed,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferItemStatus {
    Running,
    Completed,
    Cancelled,
    Error,
}

#[derive(Debug, Clone)]
pub struct TransferRecord {
    pub id: String,
    pub is_upload: bool,
    pub file_name: String,
    pub local_path: String,
    pub transferred: u64,
    pub total: u64,
    pub bytes_per_sec: u64,
    pub status: TransferItemStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SftpContextTarget {
    pub session_id: SessionId,
    pub parent_dir: String,
    pub entry: SftpEntry,
    pub pos: Point<Pixels>,
}

#[derive(Debug, Clone)]
pub struct SftpPropertiesModal {
    pub session_id: SessionId,
    pub parent_dir: String,
    pub entry: SftpEntry,
    /// Mode being edited (grid and octal input), up to 0o7777.
    pub mode_bits: u32,
    /// False while the octal input holds something that is not 3–4 octal digits.
    pub draft_valid: bool,
    pub recursive: bool,
    pub stat: Option<lc_ssh::SftpFileStat>,
    pub loading: bool,
    pub error: Option<String>,
}

/// 755, or four digits when setuid/setgid/sticky bits are set.
pub(crate) fn fmt_mode(bits: u32) -> String {
    if bits > 0o777 {
        format!("{:04o}", bits & 0o7777)
    } else {
        format!("{bits:03o}")
    }
}

/// Local YYYY-MM-DD HH:MM:SS for a unix-ms timestamp, -- when unknown.
pub(crate) fn fmt_local_ms(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .filter(|v| *v > 0)
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || "--".to_owned(),
            |d| {
                d.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            },
        )
}

#[derive(Debug, Clone)]
pub struct SftpDirSyncModal {
    pub session_id: SessionId,
    pub remote_dir: String,
    pub local_dir: String,
    pub upload: bool,
}

#[derive(Debug, Clone)]
enum TreeFlatRow {
    Entry {
        entry: SftpEntry,
        parent_dir: String,
        depth: usize,
        expanded: bool,
    },
    More {
        parent_dir: String,
        depth: usize,
        shown: usize,
        total: usize,
    },
}

pub fn file_type_icon_and_color(entry: &SftpEntry) -> (&'static str, gpui::Rgba) {
    if entry.is_dir {
        return ("icons/folder.svg", file_folder());
    }
    if entry.is_symlink {
        return ("icons/link.svg", accent());
    }
    let lower = entry.name.to_lowercase();
    if is_archive_name(&lower) {
        return ("icons/file-archive.svg", rgb(0x00b9_a0e6));
    }
    if [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".bmp", ".avif",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
    {
        return ("icons/image.svg", rgb(0x0074_bdb3));
    }
    if [
        ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".vue", ".py", ".rb", ".go", ".rs", ".java",
        ".kt", ".c", ".cc", ".cpp", ".h", ".hpp", ".cs", ".php", ".sh", ".bash", ".zsh", ".ps1",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
    {
        return ("icons/file-code.svg", file_code());
    }
    if [
        ".json",
        ".yaml",
        ".yml",
        ".toml",
        ".ini",
        ".conf",
        ".cfg",
        ".env",
        ".xml",
        ".properties",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
    {
        return ("icons/file-cog.svg", text_secondary());
    }
    if [".md", ".markdown", ".mdx", ".rst", ".txt", ".log"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        return ("icons/file-text.svg", text_secondary());
    }
    if [".sql", ".db", ".sqlite", ".sqlite3"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        return ("icons/database.svg", file_folder());
    }
    ("icons/file.svg", icon_muted())
}

pub fn is_archive_name(lower: &str) -> bool {
    [".zip", ".7z", ".rar", ".tar", ".tgz", ".gz", ".bz2", ".xz"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn clean_remote_dir(raw: &str) -> String {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_ancestor_dir(ancestor: &str, current: &str) -> bool {
    if ancestor == current {
        return false;
    }
    if ancestor == "/" {
        return current != "/";
    }
    current.starts_with(ancestor) && current.as_bytes().get(ancestor.len()) == Some(&b'/')
}

fn path_breadcrumbs(dir: &str) -> Vec<(String, String)> {
    let clean = clean_remote_dir(dir);
    if clean == "/" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut acc = String::new();
    for seg in clean.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(seg);
        out.push((seg.to_owned(), acc.clone()));
    }
    out
}

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_sidebar(
        &self,
        idx: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(sess) = self.sessions.get(idx) else {
            return div().size_full().into_any_element();
        };
        let sid = sess.session_id.clone();
        let cur_dir = clean_remote_dir(&sess.sftp_dir);
        let tab_no = sess.tab_number;
        let selected_count = sess.sftp_selected_files.len();
        let active_transfers = self
            .sftp
            .transfers
            .iter()
            .filter(|t| t.status == TransferItemStatus::Running)
            .count();

        let toolbar = self.render_sftp_toolbar(idx, &sid, &cur_dir, tab_no, active_transfers, cx);

        if self.sftp.tab == SftpSidebarTab::Transfers {
            let body = self.render_sftp_transfers_view(cx);
            let mut container = div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .gap(spx(6.0))
                .child(toolbar)
                .child(body);
            if self.sftp.more_menu_open {
                container = container
                    .child(
                        div()
                            .id("sftp-more-backdrop-tr")
                            .absolute()
                            .inset_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.sftp.more_menu_open = false;
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(30.0))
                            .right(px(0.0))
                            .w(spx(176.0))
                            .rounded(spx(8.0))
                            .bg(bg_panel())
                            .border_1()
                            .border_color(border_color())
                            .shadow_lg()
                            .p(spx(4.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(Self::render_sftp_more_menu(idx, &sid, &cur_dir, cx)),
                    );
            }
            return container.into_any_element();
        }

        let path_bar = self.render_sftp_path_bar(idx, &sid, &cur_dir, cx);
        let search_bar = if self.sftp.search_open {
            Some(self.render_sftp_search_bar(cx).into_any_element())
        } else {
            None
        };
        let inline_bar = self.render_sftp_inline_bars(cx);
        let batch_bar = if selected_count > 0 {
            Some(Self::render_sftp_batch_bar(idx, selected_count, cx).into_any_element())
        } else {
            None
        };
        let tree_body = self.render_sftp_dir_tree(idx, &cur_dir, cx);

        let mut container = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .gap(spx(6.0))
            .child(toolbar)
            .child(path_bar)
            .children(search_bar)
            .children(inline_bar)
            .children(batch_bar)
            .child(tree_body);

        if self.sftp.more_menu_open {
            container = container
                .child(
                    div()
                        .id("sftp-more-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sftp.more_menu_open = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.sftp.more_menu_open = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(30.0))
                        .right(px(0.0))
                        .w(spx(176.0))
                        .rounded(spx(8.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_color())
                        .shadow_lg()
                        .p(spx(4.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Self::render_sftp_more_menu(idx, &sid, &cur_dir, cx)),
                );
        }

        if self.sftp.bookmarks_open {
            container = container
                .child(
                    div()
                        .id("sftp-bm-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sftp.bookmarks_open = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.sftp.bookmarks_open = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(64.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .rounded(spx(8.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_color())
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.render_sftp_bookmarks_panel(idx, &sid, &cur_dir, cx)),
                );
        }

        container.into_any_element()
    }

    fn render_sftp_batch_bar(
        idx: usize,
        selected_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(6.0))
            .px(spx(8.0))
            .py(spx(5.0))
            .rounded(spx(metrics::RADIUS))
            .bg(Hsla::from(accent()).alpha(0.12))
            .border_1()
            .border_color(Hsla::from(accent()).alpha(0.35))
            .child(
                div()
                    .text_size(spx(11.0))
                    .text_color(text_primary())
                    .child(format!("已选 {selected_count} 项")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(4.0))
                    .child(
                        div()
                            .id("sftp-batch-download")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_hover()))
                            .cursor_pointer()
                            .text_size(spx(10.5))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sftp_download_selected(idx);
                                cx.notify();
                            }))
                            .child("下载"),
                    )
                    .child(
                        div()
                            .id("sftp-batch-delete")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(Hsla::from(danger()).alpha(0.16))
                            .hover(|s| s.bg(Hsla::from(danger()).alpha(0.28)))
                            .cursor_pointer()
                            .text_size(spx(10.5))
                            .text_color(danger())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sftp_delete_selected(idx);
                                cx.notify();
                            }))
                            .child("删除"),
                    )
                    .child(
                        div()
                            .id("sftp-batch-cancel")
                            .px(spx(6.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .hover(|s| s.bg(bg_hover()))
                            .cursor_pointer()
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sftp_clear_selection(idx);
                                cx.notify();
                            }))
                            .child("取消"),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_toolbar(
        &self,
        idx: usize,
        sid: &SessionId,
        cur_dir: &str,
        tab_no: usize,
        active_transfers: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sid_up = sid.clone();
        let dir_up = cur_dir.to_owned();
        let in_transfers = self.sftp.tab == SftpSidebarTab::Transfers;
        let follow_on = self
            .sessions
            .get(idx)
            .is_some_and(|sess| sess.sftp_follow_cwd);

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(2.0))
            .pb(spx(4.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    // 1. Locate terminal CWD
                    .child(
                        div()
                            .id("sftp-tb-locate")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("定位到终端当前目录"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sftp.tab = SftpSidebarTab::Files;
                                this.sftp_locate_terminal_cwd(idx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/locate.svg")
                                    .size(spx(14.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    // 2. Refresh current directory chain + expanded dirs
                    .child(
                        div()
                            .id("sftp-tb-refresh")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("刷新目录"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sftp.tab = SftpSidebarTab::Files;
                                this.sftp_refresh_tree(idx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/refresh.svg")
                                    .size(spx(14.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    // 3. Search tree filter
                    .child(
                        div()
                            .id("sftp-tb-search")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(self.sftp.search_open, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("筛选文件"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.sftp.search_open && this.sftp.tab == SftpSidebarTab::Files {
                                    this.close_sftp_search(window, cx);
                                } else {
                                    this.sftp.tab = SftpSidebarTab::Files;
                                    this.sftp.search_open = true;
                                    this.focus_input(InputId::SftpFilter, window, cx);
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/search.svg")
                                    .size(spx(14.0))
                                    .text_color(if self.sftp.search_open {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    )
                    // 4. Transfer list tab toggle with live/unseen badge
                    .child({
                        let unseen = self.sftp.transfers_unseen;
                        let unseen_err = self.sftp.transfers_unseen_error;
                        let (badge_count, badge_bg) = if active_transfers > 0 {
                            (active_transfers, accent())
                        } else if unseen > 0 {
                            (unseen, if unseen_err { danger() } else { success() })
                        } else {
                            (0, accent())
                        };
                        let badge_label = if badge_count > 99 {
                            "99+".to_owned()
                        } else {
                            badge_count.to_string()
                        };
                        let tip = if active_transfers > 0 {
                            format!("传输列表（{active_transfers} 个进行中）")
                        } else if unseen > 0 && unseen_err {
                            format!("传输列表（{unseen} 条新记录，含失败）")
                        } else if unseen > 0 {
                            format!("传输列表（{unseen} 条已完成）")
                        } else {
                            "传输列表".to_owned()
                        };
                        div()
                            .id("sftp-tb-transfers")
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(in_transfers || active_transfers > 0, |d| {
                                d.bg(bg_active_pill())
                            })
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip(tip))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.more_menu_open = false;
                                this.sftp.bookmarks_open = false;
                                if this.sftp.tab == SftpSidebarTab::Transfers {
                                    this.sftp.tab = SftpSidebarTab::Files;
                                } else {
                                    this.sftp.tab = SftpSidebarTab::Transfers;
                                    this.sftp.transfers_unseen = 0;
                                    this.sftp.transfers_unseen_error = false;
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/transfer.svg")
                                    .size(spx(14.0))
                                    .text_color(if in_transfers || active_transfers > 0 {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            )
                            .when(badge_count > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .right(px(-3.0))
                                        .min_w(spx(13.0))
                                        .h(spx(13.0))
                                        .px(spx(3.0))
                                        .rounded_full()
                                        .bg(badge_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(spx(8.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(accent_text())
                                        .child(badge_label),
                                )
                            })
                    })
                    // 6. Upload files
                    .child(
                        div()
                            .id("sftp-tb-upload")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("上传文件"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: true,
                                    prompt: Some("选择要上传的文件".into()),
                                });
                                let backend = Arc::clone(&this.backend);
                                let sid_cloned = sid_up.clone();
                                let dir_cloned = dir_up.clone();
                                cx.spawn(async move |entity, cx| {
                                    if let Ok(Ok(Some(paths))) = rx.await {
                                        for p in paths {
                                            backend.upload_sftp_file(
                                                sid_cloned.clone(),
                                                dir_cloned.clone(),
                                                p,
                                            );
                                        }
                                        let _ = entity.update(cx, |app, cx| {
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
                                    .size(spx(14.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            // Right: bound terminal chip (only in split mode) + follow-terminal-path toggle
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(3.0))
                    .when(self.is_split_active(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(3.0))
                                .px(spx(5.0))
                                .py(px(2.0))
                                .rounded(spx(4.0))
                                .bg(bg_secondary())
                                .text_size(spx(10.0))
                                .text_color(text_secondary())
                                .child(format!("终端 {tab_no}"))
                                .when(follow_on, |d| {
                                    d.child(div().size(spx(5.0)).rounded_full().bg(success()))
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("sftp-tb-follow")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(follow_on, |d| {
                                d.bg(bg_active_pill()).border_1().border_color(accent())
                            })
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip(if follow_on {
                                "自动跟随终端目录（已开启）"
                            } else {
                                "自动跟随终端目录（已关闭）"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let toggled = this.sessions.get_mut(idx).map(|sess| {
                                    sess.sftp_follow_cwd = !sess.sftp_follow_cwd;
                                    sess.sftp_follow_cwd
                                });
                                match toggled {
                                    Some(true) => {
                                        this.sftp.tab = SftpSidebarTab::Files;
                                        "已开启跟随终端目录".clone_into(&mut this.status_line);
                                        this.sftp_locate_terminal_cwd(idx);
                                    }
                                    Some(false) => {
                                        "已关闭跟随终端目录".clone_into(&mut this.status_line);
                                    }
                                    None => {}
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/folder-sync.svg")
                                    .size(spx(14.0))
                                    .text_color(if follow_on { accent() } else { icon_muted() }),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-tb-more")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(self.sftp.more_menu_open, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("更多操作"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.more_menu_open = !this.sftp.more_menu_open;
                                if this.sftp.more_menu_open {
                                    this.sftp.bookmarks_open = false;
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/more.svg")
                                    .size(spx(14.0))
                                    .text_color(if self.sftp.more_menu_open {
                                        accent()
                                    } else {
                                        icon_muted()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id("sftp-tb-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(22.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("关闭侧边栏"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.more_menu_open = false;
                                this.close_sftp_drawer();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(12.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
    }

    fn render_sftp_more_menu(
        idx: usize,
        sid: &SessionId,
        cur_dir: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sid_up = sid.clone();
        let dir_up = cur_dir.to_owned();
        let sid_sync = sid.clone();
        let dir_sync = cur_dir.to_owned();

        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(Self::ctx_menu_btn(
                "sftp-more-mkdir",
                "icons/folder-plus.svg",
                "新建文件夹",
                false,
                cx.listener(|this, _, window, cx| {
                    this.sftp.more_menu_open = false;
                    this.sftp.tab = SftpSidebarTab::Files;
                    this.sftp.mkdir_open = true;
                    this.focus_input(InputId::SftpMkdir, window, cx);
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-more-collapse",
                "icons/list-collapse.svg",
                "折叠其他目录",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.more_menu_open = false;
                    this.sftp_collapse_other_dirs(idx);
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-more-upload-folder",
                "icons/folder-up.svg",
                "上传文件夹…",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.more_menu_open = false;
                    let rx = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("选择要上传的本地文件夹".into()),
                    });
                    let backend = Arc::clone(&this.backend);
                    let sid_c = sid_up.clone();
                    let dir_c = dir_up.clone();
                    cx.spawn(async move |entity, cx| {
                        if let Ok(Ok(Some(mut dirs))) = rx.await
                            && let Some(local_dir) = dirs.pop()
                        {
                            backend.upload_sftp_folder(sid_c, dir_c, local_dir);
                            let _ = entity.update(cx, |app, cx| {
                                app.sftp.tab = SftpSidebarTab::Transfers;
                                app.sftp.transfers_unseen = 0;
                                app.sftp.transfers_unseen_error = false;
                                app.sftp.transfer_dir = TransferDirFilter::Upload;
                                "正在上传文件夹…".clone_into(&mut app.status_line);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-more-dir-sync",
                "icons/folder-sync.svg",
                "目录同步…",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.more_menu_open = false;
                    this.sftp.dir_sync_modal = Some(SftpDirSyncModal {
                        session_id: sid_sync.clone(),
                        remote_dir: dir_sync.clone(),
                        local_dir: String::new(),
                        upload: true,
                    });
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-more-query-cwd",
                "icons/terminal.svg",
                "查询终端当前目录",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.more_menu_open = false;
                    this.sftp_query_terminal_cwd(idx);
                    cx.notify();
                }),
            ))
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_path_bar(
        &self,
        idx: usize,
        sid: &SessionId,
        cur_dir: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_bookmarked = self
            .sessions
            .get(idx)
            .is_some_and(|sess| sess.sftp_bookmarks.iter().any(|b| b == cur_dir));
        let dir_for_bm = cur_dir.to_owned();
        let dir_for_edit = cur_dir.to_owned();

        let path_inner = if self.sftp.path_editing {
            div()
                .flex_1()
                .child(self.input_view(InputId::SftpPath))
                .into_any_element()
        } else {
            let crumbs = path_breadcrumbs(cur_dir);
            let sid_root = sid.clone();
            let dir_for_click = cur_dir.to_owned();
            let dir_for_dbl = cur_dir.to_owned();
            let mut row = div()
                .id("sftp-crumbs-wrap")
                .flex()
                .items_center()
                .flex_1()
                .h(spx(24.0))
                .gap(px(2.0))
                .cursor_text()
                .overflow_hidden()
                .whitespace_nowrap()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sftp.path_editing = true;
                    let path = if let Some(sess) = this.sessions.get(idx) {
                        sess.sftp_dir.clone()
                    } else {
                        dir_for_click.clone()
                    };
                    this.sftp.path_draft.clone_from(&path);
                    this.set_input_value(InputId::SftpPath, path, cx);
                    this.focus_input(InputId::SftpPath, window, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            this.sftp.path_editing = true;
                            let path = if let Some(sess) = this.sessions.get(idx) {
                                sess.sftp_dir.clone()
                            } else {
                                dir_for_dbl.clone()
                            };
                            this.sftp.path_draft.clone_from(&path);
                            this.set_input_value(InputId::SftpPath, path, cx);
                            this.focus_input(InputId::SftpPath, window, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id("sftp-crumb-root")
                        .px(spx(4.0))
                        .py(px(1.0))
                        .rounded(spx(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()))
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.0))
                        .text_color(if cur_dir == "/" {
                            text_primary()
                        } else {
                            text_secondary()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.sftp.path_editing {
                                this.sftp_select_dir(idx, sid_root.clone(), "/");
                            }
                            cx.notify();
                        }))
                        .child("/"),
                );
            let total_crumbs = crumbs.len();
            let start = total_crumbs.saturating_sub(3);
            if start > 0 {
                row = row.child(
                    div()
                        .text_size(spx(10.5))
                        .text_color(text_secondary())
                        .child("…/"),
                );
            }
            for (ci, (seg, full_path)) in crumbs.into_iter().enumerate().skip(start) {
                let is_last = ci + 1 == total_crumbs;
                let sid_nav = sid.clone();
                if ci > start {
                    row = row.child(
                        div()
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child("/"),
                    );
                }
                row = row.child(
                    div()
                        .id(("sftp-crumb", ci))
                        .px(spx(4.0))
                        .py(px(1.0))
                        .rounded(spx(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()))
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.0))
                        .text_color(if is_last {
                            text_primary()
                        } else {
                            text_secondary()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.sftp.path_editing {
                                this.sftp_select_dir(idx, sid_nav.clone(), &full_path);
                            }
                            cx.notify();
                        }))
                        .child(seg),
                );
            }
            row.into_any_element()
        };

        div()
            .flex()
            .items_center()
            .gap(spx(4.0))
            .w_full()
            .px(spx(6.0))
            .py(spx(3.0))
            .rounded(spx(metrics::RADIUS))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .child(path_inner)
            // Toggle manual path editing
            .child(
                div()
                    .id("sftp-path-toggle-edit")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(20.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("编辑路径"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.sftp.path_editing = !this.sftp.path_editing;
                        if this.sftp.path_editing {
                            this.sftp.path_draft.clone_from(&dir_for_edit);
                            this.set_input_value(InputId::SftpPath, dir_for_edit.clone(), cx);
                            this.focus_input(InputId::SftpPath, window, cx);
                        } else {
                            this.blur_inputs(window, cx);
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/edit.svg")
                            .size(spx(11.0))
                            .text_color(if self.sftp.path_editing {
                                accent()
                            } else {
                                icon_muted()
                            }),
                    ),
            )
            // Star bookmark toggle for current path
            .child(
                div()
                    .id("sftp-path-star")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(20.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip(if is_bookmarked {
                        "取消收藏当前目录"
                    } else {
                        "收藏当前目录"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_sftp_bookmark(idx, &dir_for_bm);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if is_bookmarked {
                                "icons/star-fill.svg"
                            } else {
                                "icons/star.svg"
                            })
                            .size(spx(12.0))
                            .text_color(if is_bookmarked {
                                warning()
                            } else {
                                icon_muted()
                            }),
                    ),
            )
            // Expand bookmarks menu
            .child(
                div()
                    .id("sftp-bm-menu-toggle")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(18.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .when(self.sftp.bookmarks_open, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("目录书签"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sftp.bookmarks_open = !this.sftp.bookmarks_open;
                        this.sftp.bookmark_rename = None;
                        if this.sftp.bookmarks_open {
                            this.sftp.more_menu_open = false;
                            this.refresh_sftp_bookmark_names(idx);
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/chevron-down.svg")
                            .size(spx(11.0))
                            .text_color(icon_muted()),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_bookmarks_panel(
        &self,
        idx: usize,
        sid: &SessionId,
        cur_dir: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bookmarks: &[String] = self
            .sessions
            .get(idx)
            .map_or(&[], |s| s.sftp_bookmarks.as_slice());
        let global_bookmarks = &self.sftp.global_bookmarks;
        let cur_in_global = global_bookmarks.iter().any(|b| b == cur_dir);
        let dir_for_global = cur_dir.to_owned();

        let mut box_el = div()
            .id("sftp-bookmarks-scroll")
            .flex()
            .flex_col()
            .gap(spx(4.0))
            .p(spx(6.0))
            .max_h(spx(180.0))
            .overflow_y_scroll()
            .rounded(spx(metrics::RADIUS))
            .bg(bg_panel())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child("当前连接书签"),
                    )
                    .child(
                        div()
                            .id("sftp-bm-add-global")
                            .px(spx(5.0))
                            .py(px(1.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(10.0))
                            .text_color(accent())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this
                                    .sftp
                                    .global_bookmarks
                                    .iter()
                                    .any(|b| b == &dir_for_global)
                                {
                                    this.sftp.global_bookmarks.retain(|b| b != &dir_for_global);
                                } else {
                                    this.sftp.global_bookmarks.push(dir_for_global.clone());
                                }
                                this.backend
                                    .save_sftp_global_bookmarks(&this.sftp.global_bookmarks);
                                cx.notify();
                            }))
                            .child(if cur_in_global {
                                "移出全局"
                            } else {
                                "+ 全局收藏"
                            }),
                    ),
            );
        if bookmarks.is_empty() {
            box_el = box_el.child(
                div()
                    .py(spx(3.0))
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child("暂无当前连接书签，点击路径栏星标收藏。"),
            );
        } else {
            for (bi, path) in bookmarks.iter().enumerate() {
                box_el =
                    box_el.child(self.render_sftp_bookmark_item(idx, sid, path, bi, false, cx));
            }
        }
        if !global_bookmarks.is_empty() {
            box_el = box_el
                .child(div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle()))
                .child(
                    div()
                        .text_size(spx(10.5))
                        .text_color(text_secondary())
                        .child("全局书签"),
                );
            for (gi, path) in global_bookmarks.iter().enumerate() {
                box_el = box_el.child(self.render_sftp_bookmark_item(idx, sid, path, gi, true, cx));
            }
        }
        box_el
    }

    fn sftp_bookmark_scope(&self, idx: usize, global: bool) -> Option<String> {
        if global {
            Some(crate::backend::user_data::GLOBAL_BOOKMARK_SCOPE.to_owned())
        } else {
            self.sessions.get(idx).map(|s| s.connection_id.clone())
        }
    }

    /// Reloads bookmark names for the active connection and the global scope.
    pub(crate) fn refresh_sftp_bookmark_names(&mut self, idx: usize) {
        for global in [false, true] {
            if let Some(scope) = self.sftp_bookmark_scope(idx, global) {
                let names = self.backend.load_sftp_bookmark_names(&scope);
                self.sftp.bookmark_names.insert(scope, names);
            }
        }
    }

    fn sftp_bookmark_name(&self, scope: &str, path: &str) -> String {
        self.sftp
            .bookmark_names
            .get(scope)
            .and_then(|m| m.get(path))
            .cloned()
            .unwrap_or_else(|| crate::backend::user_data::default_bookmark_name(path))
    }

    pub(crate) fn commit_sftp_bookmark_rename(&mut self) {
        let Some((scope, path)) = self.sftp.bookmark_rename.take() else {
            return;
        };
        let draft = std::mem::take(&mut self.sftp.bookmark_rename_draft);
        self.backend.rename_sftp_bookmark(&scope, &path, &draft);
        let names = self.backend.load_sftp_bookmark_names(&scope);
        self.sftp.bookmark_names.insert(scope, names);
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_bookmark_item(
        &self,
        idx: usize,
        sid: &SessionId,
        path: &str,
        pos: usize,
        global: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let key = if global { "sftp-gbm" } else { "sftp-bm" };
        let scope = self.sftp_bookmark_scope(idx, global).unwrap_or_default();
        let name = self.sftp_bookmark_name(&scope, path);
        let renaming = self
            .sftp
            .bookmark_rename
            .as_ref()
            .is_some_and(|(s, p)| s == &scope && p == path);
        let p_open = path.to_owned();
        let p_del = path.to_owned();
        let p_ren = path.to_owned();
        let name_ren = name.clone();
        let sid_open = sid.clone();

        let label: gpui::AnyElement = if renaming {
            div()
                .flex_1()
                .min_w_0()
                .child(self.input_view(InputId::SftpBookmarkRename))
                .into_any_element()
        } else {
            div()
                .id((SharedString::from(format!("{key}-go")), pos))
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .overflow_hidden()
                .whitespace_nowrap()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sftp.bookmarks_open = false;
                    this.backend
                        .load_sftp_path_chain(sid_open.clone(), p_open.clone());
                    cx.notify();
                }))
                .child(
                    div()
                        .truncate()
                        .text_size(spx(11.5))
                        .text_color(if global { accent() } else { text_primary() })
                        .child(name.clone()),
                )
                .when(name != path, |d| {
                    d.child(
                        div()
                            .truncate()
                            .font_family(metrics::mono_font())
                            .text_size(spx(10.0))
                            .text_color(text_secondary())
                            .child(path.to_owned()),
                    )
                })
                .into_any_element()
        };

        div()
            .id((SharedString::from(format!("{key}-item")), pos))
            .flex()
            .items_center()
            .gap(spx(4.0))
            .px(spx(6.0))
            .py(spx(3.0))
            .rounded(spx(4.0))
            .hover(|s| s.bg(bg_hover()))
            .child(label)
            .when(!renaming, |d| {
                d.child(
                    div()
                        .id((SharedString::from(format!("{key}-ren")), pos))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(18.0))
                        .rounded(spx(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_active_pill()))
                        .tooltip(make_tooltip("重命名"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(scope) = this.sftp_bookmark_scope(idx, global) else {
                                return;
                            };
                            this.sftp.bookmark_rename = Some((scope, p_ren.clone()));
                            this.sftp.bookmark_rename_draft.clone_from(&name_ren);
                            this.set_input_value(InputId::SftpBookmarkRename, name_ren.clone(), cx);
                            this.focus_input(InputId::SftpBookmarkRename, window, cx);
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path("icons/edit.svg")
                                .size(spx(11.0))
                                .text_color(icon_muted()),
                        ),
                )
                .child(
                    div()
                        .id((SharedString::from(format!("{key}-del")), pos))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(18.0))
                        .rounded(spx(4.0))
                        .cursor_pointer()
                        .text_size(spx(11.0))
                        .text_color(text_secondary())
                        .hover(|s| s.bg(bg_active_pill()).text_color(danger()))
                        .tooltip(make_tooltip("删除书签"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if global {
                                this.sftp.global_bookmarks.retain(|b| b != &p_del);
                                this.backend
                                    .save_sftp_global_bookmarks(&this.sftp.global_bookmarks);
                            } else {
                                this.toggle_sftp_bookmark(idx, &p_del);
                            }
                            cx.notify();
                        }))
                        .child("×"),
                )
            })
            .into_any_element()
    }

    pub(crate) fn close_sftp_search(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.sftp.search_open = false;
        self.sftp.filter_query.clear();
        self.set_input_value(InputId::SftpFilter, "", cx);
        self.sftp.scroll.scroll_to_top_of_item(0);
        self.blur_inputs(window, cx);
        cx.notify();
    }

    fn render_sftp_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .w_full()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(spx(4.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.input_view(InputId::SftpFilter)),
            )
            .child(
                crate::ui::IconButton::new("sftp-close-search", "icons/close.svg")
                    .tooltip("关闭搜索 (Esc)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_sftp_search(window, cx)),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_dir_tree(
        &self,
        idx: usize,
        cur_dir: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(sess) = self.sessions.get(idx) else {
            return div().flex_1().into_any_element();
        };
        let filter = if self.sftp.search_open {
            self.sftp.filter_query.trim().to_lowercase()
        } else {
            String::new()
        };
        let mut flat: Vec<TreeFlatRow> = Vec::new();
        Self::flatten_sftp_tree(sess, "/", 0, &filter, &mut flat);

        let mut dir_count = 0usize;
        let mut file_count = 0usize;
        let mut hidden_count = 0usize;
        let mut visible_files_vec: Vec<SftpEntry> = Vec::new();
        for row in &flat {
            match row {
                TreeFlatRow::Entry { entry, .. } => {
                    if entry.is_dir {
                        if filter.is_empty() || entry.name.to_lowercase().contains(&filter) {
                            dir_count += 1;
                        }
                    } else {
                        file_count += 1;
                        visible_files_vec.push(entry.clone());
                    }
                }
                TreeFlatRow::More { shown, total, .. } => {
                    hidden_count += total.saturating_sub(*shown);
                }
            }
        }
        let visible_files = Arc::new(visible_files_vec);
        let has_selection = !sess.sftp_selected_files.is_empty();

        let drop_sid_cur = sess.session_id.clone();
        let drop_target_cur = cur_dir.to_owned();
        let mut list = div()
            .id("sftp-tree-scroll")
            .track_scroll(&self.sftp.scroll)
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(1.0))
            .pr(spx(12.0))
            .rounded(spx(metrics::RADIUS))
            .border_1()
            .border_color(transparent_black())
            .overflow_y_scroll()
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_1().border_color(accent()))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                if lc_dnd::is_dragging_out() {
                    return;
                }
                let mut uploaded = 0usize;
                for p in paths.paths() {
                    if p.is_dir() {
                        this.backend.upload_sftp_folder(
                            drop_sid_cur.clone(),
                            drop_target_cur.clone(),
                            p.clone(),
                        );
                        uploaded += 1;
                    } else if p.is_file() {
                        this.backend.upload_sftp_file(
                            drop_sid_cur.clone(),
                            drop_target_cur.clone(),
                            p.clone(),
                        );
                        uploaded += 1;
                    }
                }
                if uploaded > 0 {
                    this.status_line = format!("正在上传拖入的 {uploaded} 个项目…");
                    cx.notify();
                }
            }));

        if flat.is_empty() {
            list = list.child(
                div()
                    .pt(spx(28.0))
                    .text_center()
                    .text_size(spx(metrics::CAPTION))
                    .text_color(text_secondary())
                    .child(if filter.is_empty() {
                        "此目录为空".to_owned()
                    } else {
                        "未匹配到文件或目录".to_owned()
                    }),
            );
        } else {
            for (i, row) in flat.into_iter().enumerate() {
                match row {
                    TreeFlatRow::More {
                        parent_dir,
                        depth,
                        shown,
                        total,
                    } => {
                        let indent =
                            px(f32::from(u16::try_from(depth).unwrap_or(16)) * 12.0 + 22.0);
                        let parent_more = parent_dir.clone();
                        let parent_all = parent_dir;
                        list = list.child(
                            div()
                                .id(("sftp-more-row", i))
                                .flex()
                                .flex_col()
                                .gap(spx(4.0))
                                .pl(indent)
                                .pr(spx(6.0))
                                .py(spx(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(spx(4.0))
                                        .px(spx(7.0))
                                        .py(spx(5.0))
                                        .rounded(spx(5.0))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .child(
                                            div()
                                                .text_size(spx(10.0))
                                                .text_color(text_secondary())
                                                .child(format!("已显示 {shown} / {total} 个文件")),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(spx(6.0))
                                                .child(
                                                    div()
                                                        .id(("sftp-show-more", i))
                                                        .px(spx(6.0))
                                                        .py(px(2.0))
                                                        .rounded(spx(4.0))
                                                        .bg(bg_tertiary())
                                                        .hover(|s| s.bg(bg_hover()))
                                                        .cursor_pointer()
                                                        .text_size(spx(10.5))
                                                        .text_color(text_primary())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(s) =
                                                                    this.sessions.get_mut(idx)
                                                                {
                                                                    let cur_lim = s
                                                                        .sftp_file_limits
                                                                        .entry(parent_more.clone())
                                                                        .or_insert(
                                                                            INITIAL_FILE_LIMIT,
                                                                        );
                                                                    *cur_lim += INITIAL_FILE_LIMIT;
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(format!(
                                                            "显示更多 (+{INITIAL_FILE_LIMIT})"
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id(("sftp-show-all", i))
                                                        .px(spx(6.0))
                                                        .py(px(2.0))
                                                        .rounded(spx(4.0))
                                                        .bg(bg_tertiary())
                                                        .hover(|s| s.bg(bg_hover()))
                                                        .cursor_pointer()
                                                        .text_size(spx(10.5))
                                                        .text_color(accent())
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(s) =
                                                                    this.sessions.get_mut(idx)
                                                                {
                                                                    s.sftp_file_limits.insert(
                                                                        parent_all.clone(),
                                                                        total,
                                                                    );
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(format!("显示全部 (共 {total} 个)")),
                                                ),
                                        ),
                                ),
                        );
                    }
                    TreeFlatRow::Entry {
                        entry,
                        parent_dir,
                        depth,
                        expanded,
                    } => {
                        let (icon_path, icon_color) = file_type_icon_and_color(&entry);
                        let is_dir = entry.is_dir;
                        let entry_norm = clean_remote_dir(&entry.path);
                        let is_current = is_dir && entry_norm == cur_dir;
                        if is_dir
                            && self.sftp.pending_center_dir.as_deref() == Some(entry_norm.as_str())
                        {
                            self.sftp.pending_center_row.set(Some(i));
                        }
                        let is_branch =
                            is_dir && !is_current && is_ancestor_dir(&entry_norm, cur_dir);
                        let is_selected = !is_dir
                            && sess
                                .sftp_selected_files
                                .iter()
                                .any(|sel| sel.path == entry.path);

                        let indent = px(f32::from(u16::try_from(depth).unwrap_or(16)) * 12.0 + 6.0);
                        let sid_toggle = sess.session_id.clone();
                        let path_toggle = entry_norm.clone();
                        let sid_open = sess.session_id.clone();
                        let path_open = entry_norm.clone();
                        let entry_open = entry.clone();
                        let visible_files_row = Arc::clone(&visible_files);

                        let sid_ctx = sess.session_id.clone();
                        let parent_ctx = parent_dir.clone();
                        let entry_ctx = entry.clone();

                        let sid_btn = sess.session_id.clone();
                        let parent_btn = parent_dir;
                        let entry_btn = entry.clone();

                        let row_group: SharedString = format!("sftp-row-{i}").into();
                        let row_group_hover = row_group.clone();
                        let size_label = if is_dir {
                            String::new()
                        } else {
                            fmt_bytes(entry.size)
                        };
                        let is_editable = !is_dir && !is_archive_name(&entry.name.to_lowercase());
                        let sid_quick_dl = sid_btn.clone();
                        let path_quick_dl = entry_btn.path.clone();
                        let sid_quick_ed = sid_btn;
                        let path_quick_ed = entry_btn.path.clone();
                        let _ = parent_btn;

                        let mut row_el = div()
                            .id(("sftp-tree-row", i))
                            .group(row_group)
                            .relative()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pl(indent)
                            .pr(spx(4.0))
                            .py(spx(3.5))
                            .rounded(spx(5.0))
                            .border_1()
                            .border_color(if is_selected {
                                Hsla::from(accent())
                            } else {
                                transparent_black()
                            })
                            .when(is_current || is_selected, |d| d.bg(bg_active_pill()))
                            .when(is_branch, |d| d.bg(Hsla::from(accent()).alpha(0.07)))
                            .hover(|s| s.bg(bg_hover()))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.sftp.context_menu = Some(SftpContextTarget {
                                        session_id: sid_ctx.clone(),
                                        parent_dir: parent_ctx.clone(),
                                        entry: entry_ctx.clone(),
                                        pos: ev.position,
                                    });
                                    cx.notify();
                                }),
                            );

                        if is_dir {
                            let sid_drop_dir = sess.session_id.clone();
                            let target_drop_dir = entry_norm;
                            row_el = row_el
                                .drag_over::<ExternalPaths>(|s, _, _, _| {
                                    s.border_1()
                                        .border_color(accent())
                                        .bg(Hsla::from(accent()).alpha(0.14))
                                })
                                .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                                    cx.stop_propagation();
                                    if lc_dnd::is_dragging_out() {
                                        return;
                                    }
                                    let mut uploaded = 0usize;
                                    for p in paths.paths() {
                                        if p.is_dir() {
                                            this.backend.upload_sftp_folder(
                                                sid_drop_dir.clone(),
                                                target_drop_dir.clone(),
                                                p.clone(),
                                            );
                                            uploaded += 1;
                                        } else if p.is_file() {
                                            this.backend.upload_sftp_file(
                                                sid_drop_dir.clone(),
                                                target_drop_dir.clone(),
                                                p.clone(),
                                            );
                                            uploaded += 1;
                                        }
                                    }
                                    if uploaded > 0 {
                                        this.status_line =
                                            format!("正在上传拖入的 {uploaded} 个项目…");
                                        cx.notify();
                                    }
                                }));
                        }

                        if is_current {
                            row_el = row_el.child(
                                div()
                                    .absolute()
                                    .left(px(2.0))
                                    .top(px(5.0))
                                    .bottom(px(5.0))
                                    .w(spx(2.5))
                                    .rounded_full()
                                    .bg(accent()),
                            );
                        }

                        let lead_slot = if is_dir {
                            div()
                                .id(("sftp-exp", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(16.0))
                                .rounded(spx(3.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_tertiary()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_sftp_tree_dir(
                                        idx,
                                        sid_toggle.clone(),
                                        path_toggle.clone(),
                                    );
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(if expanded {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        })
                                        .size(spx(11.0))
                                        .text_color(if is_current || is_branch {
                                            accent()
                                        } else {
                                            text_secondary()
                                        }),
                                )
                                .into_any_element()
                        } else if is_selected {
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(16.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(spx(12.0))
                                        .rounded(spx(3.0))
                                        .bg(accent())
                                        .child(
                                            svg()
                                                .path("icons/check.svg")
                                                .size(spx(9.0))
                                                .text_color(accent_text()),
                                        ),
                                )
                                .into_any_element()
                        } else if has_selection {
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(16.0))
                                .child(
                                    div()
                                        .size(spx(12.0))
                                        .rounded(spx(3.0))
                                        .border_1()
                                        .border_color(border_color()),
                                )
                                .into_any_element()
                        } else {
                            div().w(spx(16.0)).into_any_element()
                        };

                        let mut node_click = div()
                            .id(("sftp-node-click", i))
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .flex_1()
                            .overflow_hidden()
                            .cursor_pointer();

                        if is_dir {
                            let sid_drag_dir = sess.session_id.clone();
                            let entry_drag_dir = entry_open.clone();
                            node_click = node_click
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                                        if ev.click_count == 1 && lc_dnd::is_supported() {
                                            this.sftp.out_drag =
                                                Some(crate::app::PendingSftpOutDrag {
                                                    session_idx: idx,
                                                    session_id: sid_drag_dir.clone(),
                                                    anchor: ev.position,
                                                    entries: vec![entry_drag_dir.clone()],
                                                    click_toggle: None,
                                                });
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.suppress_next_sftp_dir_click {
                                        this.suppress_next_sftp_dir_click = false;
                                        return;
                                    }
                                    this.sftp_select_dir(idx, sid_open.clone(), &path_open);
                                    cx.notify();
                                }));
                        } else {
                            node_click = node_click.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    if ev.click_count >= 2 {
                                        this.sftp.out_drag = None;
                                        this.sftp_open_file_default(
                                            sid_open.clone(),
                                            entry_open.clone(),
                                        );
                                        cx.notify();
                                    } else if lc_dnd::is_supported() {
                                        let drag_entries = this
                                            .sessions
                                            .get(idx)
                                            .filter(|s| {
                                                s.sftp_selected_files
                                                    .iter()
                                                    .any(|sel| sel.path == entry_open.path)
                                            })
                                            .map_or_else(
                                                || vec![entry_open.clone()],
                                                |s| s.sftp_selected_files.clone(),
                                            );
                                        this.sftp.out_drag = Some(crate::app::PendingSftpOutDrag {
                                            session_idx: idx,
                                            session_id: sid_open.clone(),
                                            anchor: ev.position,
                                            entries: drag_entries,
                                            click_toggle: Some((
                                                entry_open.clone(),
                                                ev.modifiers.shift,
                                                Arc::clone(&visible_files_row),
                                            )),
                                        });
                                    } else {
                                        this.sftp_toggle_file_select(
                                            idx,
                                            entry_open.clone(),
                                            ev.modifiers.shift,
                                            &visible_files_row,
                                        );
                                        cx.notify();
                                    }
                                }),
                            );
                        }

                        let name_color = if is_current { accent() } else { text_primary() };

                        node_click = node_click
                            .child(svg().path(icon_path).size(spx(14.0)).text_color(icon_color))
                            .child(
                                div()
                                    .text_size(spx(12.0))
                                    .text_color(name_color)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(entry.name),
                            );

                        list = list.child(
                            row_el
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spx(4.0))
                                        .flex_1()
                                        .overflow_hidden()
                                        .child(lead_slot)
                                        .child(node_click),
                                )
                                .when(!is_dir, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(spx(3.0))
                                            .flex_shrink_0()
                                            .when(!size_label.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .font_family(metrics::mono_font())
                                                        .text_size(spx(10.0))
                                                        .text_color(text_secondary())
                                                        .child(size_label),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(1.0))
                                                    .opacity(0.0)
                                                    .group_hover(row_group_hover, |s| {
                                                        s.opacity(1.0)
                                                    })
                                                    .child(
                                                        div()
                                                            .id(("sftp-qdl-btn", i))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .size(spx(18.0))
                                                            .rounded(spx(4.0))
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(bg_tertiary()))
                                                            .tooltip(make_tooltip("下载"))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.backend
                                                                        .download_sftp_file(
                                                                            sid_quick_dl.clone(),
                                                                            path_quick_dl.clone(),
                                                                        );
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(
                                                                svg()
                                                                    .path("icons/download.svg")
                                                                    .size(spx(11.5))
                                                                    .text_color(text_secondary()),
                                                            ),
                                                    )
                                                    .when(is_editable, |d| {
                                                        d.child(
                                                            div()
                                                                .id(("sftp-qed-btn", i))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .size(spx(18.0))
                                                                .rounded(spx(4.0))
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(bg_tertiary()))
                                                                .tooltip(make_tooltip("编辑"))
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| {
                                                                        cx.stop_propagation()
                                                                    },
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.backend
                                                                            .sftp_open_editor(
                                                                                sid_quick_ed
                                                                                    .clone(),
                                                                                path_quick_ed
                                                                                    .clone(),
                                                                            );
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(
                                                                    svg()
                                                                        .path("icons/edit.svg")
                                                                        .size(spx(11.5))
                                                                        .text_color(
                                                                            text_secondary(),
                                                                        ),
                                                                ),
                                                        )
                                                    }),
                                            ),
                                    )
                                }),
                        );
                    }
                }
            }
        }

        let dnd_hint = if lc_dnd::is_supported() {
            "支持拖入上传 / 拖出下载"
        } else {
            "拖入文件可上传"
        };
        let footer_text = if !filter.is_empty() {
            format!("已展开目录中匹配 {} 项", dir_count + file_count)
        } else if hidden_count > 0 {
            format!("{dir_count} 个目录 · {file_count} 个文件 (+{hidden_count}) · {dnd_hint}")
        } else {
            format!("{dir_count} 个目录 · {file_count} 个文件 · {dnd_hint}")
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .gap(spx(4.0))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(crate::ui::vertical_scrollbar(
                        "sftp-tree-scrollbar",
                        self.sftp.scroll.clone(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(spx(4.0))
                    .px(spx(4.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .text_size(spx(10.0))
                    .text_color(text_secondary())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(footer_text),
            )
            .into_any_element()
    }

    fn flatten_sftp_tree(
        sess: &crate::app::OpenSession,
        dir: &str,
        depth: usize,
        filter: &str,
        out: &mut Vec<TreeFlatRow>,
    ) {
        if depth > 16 {
            return;
        }
        let parent_norm = clean_remote_dir(dir);
        let entries: &[SftpEntry] = if depth == 0 {
            sess.sftp_tree_cache
                .get("/")
                .map_or(sess.sftp_entries.as_slice(), Vec::as_slice)
        } else if let Some(cached) = sess.sftp_tree_cache.get(&parent_norm) {
            cached.as_slice()
        } else {
            return;
        };

        let mut dirs: Vec<&SftpEntry> = Vec::new();
        let mut files: Vec<&SftpEntry> = Vec::new();
        for entry in entries {
            if entry.is_dir {
                dirs.push(entry);
            } else {
                files.push(entry);
            }
        }
        dirs.sort_by_cached_key(|e| e.name.to_lowercase());
        files.sort_by_cached_key(|e| e.name.to_lowercase());

        for d in dirs {
            let dir_norm = clean_remote_dir(&d.path);
            let expanded = sess
                .sftp_expanded
                .iter()
                .any(|p| clean_remote_dir(p) == dir_norm);
            let name_matches = filter.is_empty() || d.name.to_lowercase().contains(filter);
            if name_matches || expanded {
                out.push(TreeFlatRow::Entry {
                    entry: d.clone(),
                    parent_dir: parent_norm.clone(),
                    depth,
                    expanded,
                });
            }
            if expanded {
                let children_start = out.len();
                Self::flatten_sftp_tree(sess, &dir_norm, depth + 1, filter, out);
                if !name_matches && out.len() == children_start {
                    out.pop();
                }
            }
        }

        if filter.is_empty() {
            let limit = sess
                .sftp_file_limits
                .get(&parent_norm)
                .copied()
                .unwrap_or(INITIAL_FILE_LIMIT);
            let shown = files.len().min(limit);
            for f in files.iter().take(shown) {
                out.push(TreeFlatRow::Entry {
                    entry: (*f).clone(),
                    parent_dir: parent_norm.clone(),
                    depth,
                    expanded: false,
                });
            }
            if files.len() > shown {
                out.push(TreeFlatRow::More {
                    parent_dir: parent_norm,
                    depth,
                    shown,
                    total: files.len(),
                });
            }
        } else {
            for f in files {
                if f.name.to_lowercase().contains(filter) {
                    out.push(TreeFlatRow::Entry {
                        entry: f.clone(),
                        parent_dir: parent_norm.clone(),
                        depth,
                        expanded: false,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_sftp_transfers_view(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dir_is_upload = self.sftp.transfer_dir == TransferDirFilter::Upload;
        let status_filter = self.sftp.transfer_status;

        let filtered: Vec<&TransferRecord> = self
            .sftp
            .transfers
            .iter()
            .rev()
            .filter(|t| t.is_upload == dir_is_upload)
            .filter(|t| match status_filter {
                TransferStatusFilter::All => true,
                TransferStatusFilter::Active => t.status == TransferItemStatus::Running,
                TransferStatusFilter::Completed => t.status == TransferItemStatus::Completed,
                TransferStatusFilter::Error => {
                    matches!(
                        t.status,
                        TransferItemStatus::Error | TransferItemStatus::Cancelled
                    )
                }
            })
            .collect();

        let dl_count = self.sftp.transfers.iter().filter(|t| !t.is_upload).count();
        let ul_count = self.sftp.transfers.iter().filter(|t| t.is_upload).count();

        let dir_tabs = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .gap(spx(4.0))
                    .child(
                        div()
                            .id("tr-dir-dl")
                            .px(spx(8.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .text_size(spx(metrics::CAPTION))
                            .bg(if dir_is_upload {
                                bg_tertiary()
                            } else {
                                bg_active_pill()
                            })
                            .text_color(if dir_is_upload {
                                text_secondary()
                            } else {
                                text_primary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.transfer_dir = TransferDirFilter::Download;
                                cx.notify();
                            }))
                            .child(format!("下载 ({dl_count})")),
                    )
                    .child(
                        div()
                            .id("tr-dir-ul")
                            .px(spx(8.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .text_size(spx(metrics::CAPTION))
                            .bg(if dir_is_upload {
                                bg_active_pill()
                            } else {
                                bg_tertiary()
                            })
                            .text_color(if dir_is_upload {
                                text_primary()
                            } else {
                                text_secondary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.transfer_dir = TransferDirFilter::Upload;
                                cx.notify();
                            }))
                            .child(format!("上传 ({ul_count})")),
                    ),
            )
            .child(
                div()
                    .id("tr-clear-done")
                    .px(spx(6.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sftp
                            .transfers
                            .retain(|t| t.status == TransferItemStatus::Running);
                        cx.notify();
                    }))
                    .child("清空已完成"),
            );

        let mut status_row = div().flex().gap(spx(4.0));
        for &(st, label) in &[
            (TransferStatusFilter::All, "全部"),
            (TransferStatusFilter::Active, "进行中"),
            (TransferStatusFilter::Completed, "已完成"),
            (TransferStatusFilter::Error, "异常"),
        ] {
            let active = st == status_filter;
            status_row = status_row.child(
                div()
                    .id(SharedString::from(format!("tr-st-{label}")))
                    .px(spx(6.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .bg(if active { accent() } else { bg_secondary() })
                    .text_color(if active {
                        accent_text()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sftp.transfer_status = st;
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut list = div()
            .id("sftp-transfers-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(spx(6.0))
            .overflow_y_scroll();

        if filtered.is_empty() {
            list = list.child(crate::ui::empty_state(
                if dir_is_upload {
                    "icons/upload.svg"
                } else {
                    "icons/download.svg"
                },
                if dir_is_upload {
                    "暂无上传记录"
                } else {
                    "暂无下载记录"
                },
                "开始传输后，可在这里查看进度。",
            ));
        } else {
            for (i, item) in filtered.into_iter().enumerate() {
                let pct = if item.total > 0 {
                    #[allow(clippy::cast_precision_loss)]
                    let ratio = (item.transferred as f32 / item.total as f32).clamp(0.0, 1.0);
                    ratio
                } else if item.status == TransferItemStatus::Completed {
                    1.0
                } else {
                    0.0
                };
                let tid_cancel = item.id.clone();
                let tid_remove = item.id.clone();
                let can_reveal = !item.is_upload
                    && item.status == TransferItemStatus::Completed
                    && !item.local_path.is_empty();
                let reveal_path = item.local_path.clone();
                let status_line = match item.status {
                    TransferItemStatus::Running => format!(
                        "{} / {} · {}/s",
                        fmt_bytes(item.transferred),
                        fmt_bytes(item.total),
                        fmt_bytes(item.bytes_per_sec)
                    ),
                    TransferItemStatus::Completed => {
                        if item.local_path.is_empty() {
                            "已完成 · 拖出下载".to_owned()
                        } else {
                            format!("已完成 · {}", item.local_path)
                        }
                    }
                    TransferItemStatus::Cancelled => "已取消".to_owned(),
                    TransferItemStatus::Error => {
                        item.error.clone().unwrap_or_else(|| "传输失败".to_owned())
                    }
                };
                let (icon_name, icon_col) = match item.status {
                    TransferItemStatus::Completed => ("icons/check.svg", success()),
                    TransferItemStatus::Error | TransferItemStatus::Cancelled => {
                        ("icons/close.svg", danger())
                    }
                    TransferItemStatus::Running if item.is_upload => ("icons/upload.svg", accent()),
                    TransferItemStatus::Running => ("icons/download.svg", accent()),
                };

                list = list.child(
                    div()
                        .id(("tr-item", i))
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .p(spx(8.0))
                        .rounded(spx(7.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spx(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spx(6.0))
                                        .flex_1()
                                        .overflow_hidden()
                                        .child(
                                            svg()
                                                .path(icon_name)
                                                .size(spx(12.0))
                                                .text_color(icon_col),
                                        )
                                        .child(
                                            div()
                                                .text_size(spx(12.0))
                                                .text_color(text_primary())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(item.file_name.clone()),
                                        ),
                                )
                                .child(if item.status == TransferItemStatus::Running {
                                    div()
                                        .id(("tr-cancel", i))
                                        .px(spx(5.0))
                                        .py(px(1.0))
                                        .rounded(spx(4.0))
                                        .bg(Hsla::from(danger()).alpha(0.16))
                                        .cursor_pointer()
                                        .text_size(spx(10.0))
                                        .text_color(danger())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.backend.cancel_transfer(&tid_cancel);
                                            cx.notify();
                                        }))
                                        .child("取消")
                                        .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .when(can_reveal, |d| {
                                            d.child(
                                                div()
                                                    .id(("tr-reveal", i))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .size(spx(20.0))
                                                    .rounded(spx(4.0))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(bg_active_pill()))
                                                    .tooltip(make_tooltip("在文件夹中显示"))
                                                    .on_click(cx.listener(move |_, _, _, _| {
                                                        crate::backend::GpuiBackend::open_local_in_explorer(
                                                            &reveal_path,
                                                        );
                                                    }))
                                                    .child(
                                                        svg()
                                                            .path("icons/folder.svg")
                                                            .size(spx(12.0))
                                                            .text_color(icon_muted()),
                                                    ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("tr-rm", i))
                                                .px(spx(4.0))
                                                .cursor_pointer()
                                                .text_size(spx(11.0))
                                                .text_color(text_secondary())
                                                .hover(|s| s.text_color(danger()))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.sftp.transfers
                                                        .retain(|t| t.id != tid_remove);
                                                    cx.notify();
                                                }))
                                                .child("×"),
                                        )
                                        .into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(10.5))
                                .text_color(match item.status {
                                    TransferItemStatus::Completed => success(),
                                    TransferItemStatus::Error | TransferItemStatus::Cancelled => {
                                        danger()
                                    }
                                    TransferItemStatus::Running => text_secondary(),
                                })
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(status_line),
                        )
                        .when(item.status == TransferItemStatus::Running, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .h(spx(4.0))
                                    .rounded_full()
                                    .bg(bg_tertiary())
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(pct))
                                            .rounded_full()
                                            .bg(accent()),
                                    ),
                            )
                        }),
                );
            }
        }

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(spx(4.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .child(
                        div()
                            .id("tr-back-files")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(22.0))
                            .rounded(spx(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("返回文件列表"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sftp.tab = SftpSidebarTab::Files;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/chevron-left.svg")
                                    .size(spx(13.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .child("传输列表"),
                    ),
            )
            .child(
                div()
                    .id("tr-close-sidebar")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(22.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .tooltip(make_tooltip("关闭侧边栏"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_sftp_drawer();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/close.svg")
                            .size(spx(12.0))
                            .text_color(icon_muted()),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(spx(6.0))
            .overflow_hidden()
            .child(header)
            .child(dir_tabs)
            .child(status_row)
            .child(list)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_context_menu(
        &self,
        target: &SftpContextTarget,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entry = &target.entry;
        let is_dir = entry.is_dir;
        let is_archive = !is_dir && is_archive_name(&entry.name.to_lowercase());
        let sid = target.session_id.clone();
        let parent_dir = target.parent_dir.clone();
        let path = entry.path.clone();
        let name = entry.name.clone();
        let entry_for_props = entry.clone();
        let cur_idx = self.active_session_idx.unwrap_or(0);
        let is_bookmarked = self
            .sessions
            .get(cur_idx)
            .is_some_and(|s| s.sftp_bookmarks.iter().any(|b| b == &path));

        let mut menu = crate::ui::menu_container("sftp-ctx-menu-card", 188.0, viewport);

        if is_dir {
            let sid_open = sid.clone();
            let path_open = path.clone();
            let sid_dl_dir = sid.clone();
            let path_dl_dir = path.clone();
            let path_bm = path.clone();
            menu = menu
                .child(Self::ctx_menu_btn(
                    "sftp-ctx-open",
                    "icons/folder.svg",
                    "打开",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        this.sftp_select_dir(cur_idx, sid_open.clone(), &path_open);
                        cx.notify();
                    }),
                ))
                .child(Self::ctx_menu_btn(
                    "sftp-ctx-bm",
                    if is_bookmarked {
                        "icons/star-fill.svg"
                    } else {
                        "icons/star.svg"
                    },
                    if is_bookmarked {
                        "取消收藏"
                    } else {
                        "收藏此目录"
                    },
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        this.toggle_sftp_bookmark(cur_idx, &path_bm);
                        cx.notify();
                    }),
                ))
                .child(Self::ctx_menu_btn(
                    "sftp-ctx-dl-folder",
                    "icons/download.svg",
                    "下载文件夹",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("选择保存文件夹的本地目录".into()),
                        });
                        let backend = Arc::clone(&this.backend);
                        let sid_c = sid_dl_dir.clone();
                        let path_c = path_dl_dir.clone();
                        cx.spawn(async move |entity, cx| {
                            if let Ok(Ok(Some(mut dirs))) = rx.await
                                && let Some(dest) = dirs.pop()
                            {
                                backend.download_sftp_folder(sid_c, path_c, &dest);
                                let _ = entity.update(cx, |app, cx| {
                                    app.sftp.tab = SftpSidebarTab::Transfers;
                                    app.sftp.transfer_dir = TransferDirFilter::Download;
                                    "正在下载文件夹…".clone_into(&mut app.status_line);
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                        cx.notify();
                    }),
                ));
        } else {
            let sid_dl = sid.clone();
            let path_dl = path.clone();
            let sid_dl_to = sid.clone();
            let path_dl_to = path.clone();
            let sid_ed = sid.clone();
            let path_ed = path.clone();
            menu = menu
                .child(Self::ctx_menu_btn(
                    "sftp-ctx-dl",
                    "icons/download.svg",
                    "下载",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        this.backend
                            .download_sftp_file(sid_dl.clone(), path_dl.clone());
                        cx.notify();
                    }),
                ))
                .child(Self::ctx_menu_btn(
                    "sftp-ctx-dl-to",
                    "icons/folder.svg",
                    "下载到指定目录…",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some("选择保存目录".into()),
                        });
                        let backend = Arc::clone(&this.backend);
                        let sid_c = sid_dl_to.clone();
                        let path_c = path_dl_to.clone();
                        let strategy = this.prefs.sftp_conflict_strategy;
                        cx.spawn(async move |_entity, _cx| {
                            if let Ok(Ok(Some(mut dirs))) = rx.await
                                && let Some(dest) = dirs.pop()
                            {
                                // The backend raises `SftpDownloadConflict` for `ask`.
                                backend.download_sftp_file_to(sid_c, path_c, &dest, Some(strategy));
                            }
                        })
                        .detach();
                        cx.notify();
                    }),
                ));
            if is_archive {
                let archive_sid = sid.clone();
                let path_ex = path.clone();
                let dir_ex = parent_dir.clone();
                menu = menu.child(Self::ctx_menu_btn(
                    "sftp-ctx-extract",
                    "icons/file-archive.svg",
                    "远端解压",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        "正在解压归档文件…".clone_into(&mut this.status_line);
                        this.backend.sftp_extract_archive(
                            archive_sid.clone(),
                            path_ex.clone(),
                            dir_ex.clone(),
                        );
                        cx.notify();
                    }),
                ));
            } else {
                menu = menu.child(Self::ctx_menu_btn(
                    "sftp-ctx-edit",
                    "icons/edit.svg",
                    "编辑",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.sftp.context_menu = None;
                        this.backend
                            .sftp_open_editor(sid_ed.clone(), path_ed.clone());
                        cx.notify();
                    }),
                ));
            }
        }

        let path_ren = path.clone();
        let name_ren = name;
        let sid_ren = sid.clone();
        let sid_props = sid.clone();
        let dir_props = parent_dir.clone();
        let delete_sid = sid;
        let dir_del = parent_dir;
        let path_del = path;

        menu = menu
            .child(Self::ctx_menu_btn(
                "sftp-ctx-rename",
                "icons/edit.svg",
                "重命名",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.sftp.context_menu = None;
                    this.open_sftp_rename(sid_ren.clone(), path_ren.clone(), name_ren.clone());
                    this.set_input_value(InputId::SftpRename, name_ren.clone(), cx);
                    this.focus_input(InputId::SftpRename, window, cx);
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-ctx-props",
                "icons/settings.svg",
                "属性",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.context_menu = None;
                    let bits = entry_for_props.permissions.unwrap_or(0o644) & 0o7777;
                    this.sftp.props_modal = Some(SftpPropertiesModal {
                        session_id: sid_props.clone(),
                        parent_dir: dir_props.clone(),
                        entry: entry_for_props.clone(),
                        mode_bits: bits,
                        draft_valid: true,
                        recursive: false,
                        stat: None,
                        loading: true,
                        error: None,
                    });
                    this.set_input_value(InputId::SftpChmodOctal, fmt_mode(bits), cx);
                    this.backend
                        .sftp_stat(sid_props.clone(), entry_for_props.path.clone());
                    cx.notify();
                }),
            ))
            .child(Self::ctx_menu_btn(
                "sftp-ctx-del",
                "icons/trash.svg",
                "删除",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.sftp.context_menu = None;
                    this.backend.sftp_delete(
                        delete_sid.clone(),
                        dir_del.clone(),
                        path_del.clone(),
                        is_dir,
                    );
                    cx.notify();
                }),
            ));

        crate::ui::context_menu(
            "sftp-ctx-backdrop",
            target.pos,
            menu,
            cx.listener(|this, _, _, cx| {
                this.sftp.context_menu = None;
                cx.notify();
            }),
        )
    }

    fn ctx_menu_btn(
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        is_danger: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        crate::ui::menu_item(id, icon, label, is_danger, on_click)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_properties_modal(
        &self,
        props: &SftpPropertiesModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let roles: [(&str, u32); 3] = [("所有者", 6), ("所属组", 3), ("其他", 0)];
        let bits_def: [(&str, &str, u32); 3] = [("r", "读", 4), ("w", "写", 2), ("x", "执行", 1)];
        let current_mode = props
            .stat
            .as_ref()
            .and_then(|s| crate::backend::parse_chmod_mode(&s.mode));
        let draft_valid = props.draft_valid;
        let unchanged = current_mode == Some(props.mode_bits) && !props.recursive;
        let can_apply = draft_valid && !unchanged && !props.loading;
        let is_dir = props
            .stat
            .as_ref()
            .map_or(props.entry.is_dir, |s| s.is_directory);

        let label = |t: &'static str| {
            div()
                .w(spx(84.0))
                .flex_shrink_0()
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(t)
        };
        let row = |l: &'static str, v: gpui::AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(spx(8.0))
                .min_h(spx(24.0))
                .child(label(l))
                .child(div().flex_1().min_w_0().child(v))
        };
        let value = |t: String| {
            div()
                .text_size(spx(12.0))
                .text_color(text_primary())
                .child(t)
                .into_any_element()
        };
        let section_title = |t: &'static str| {
            div()
                .pt(spx(6.0))
                .text_size(spx(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(text_secondary())
                .child(t)
        };

        // Permission grid: header + one row per role, cells show the bit letter or '-'.
        let cell_w = spx(44.0);
        let mut grid = div().flex().flex_col().gap(spx(4.0)).child(
            div()
                .flex()
                .items_center()
                .gap(spx(6.0))
                .child(div().w(spx(84.0)))
                .children(bits_def.iter().map(|(_, name, _)| {
                    div()
                        .w(cell_w)
                        .flex()
                        .justify_center()
                        .text_size(spx(11.0))
                        .text_color(text_secondary())
                        .child(*name)
                })),
        );
        for (ri, &(role, shift)) in roles.iter().enumerate() {
            let mut r = div().flex().items_center().gap(spx(6.0)).child(label(role));
            for (bi, &(letter, name, mask)) in bits_def.iter().enumerate() {
                let bit = mask << shift;
                let on = props.mode_bits & bit != 0;
                r = r.child(
                    div()
                        .id(("perm-bit", ri * 3 + bi))
                        .w(cell_w)
                        .h(spx(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(spx(5.0))
                        .border_1()
                        .border_color(if on { accent() } else { border_subtle() })
                        .bg(if on {
                            Hsla::from(accent()).alpha(0.16)
                        } else {
                            bg_tertiary().into()
                        })
                        .cursor_pointer()
                        .hover(|s| s.border_color(accent()))
                        .font_family(metrics::mono_font())
                        .text_size(spx(12.0))
                        .text_color(if on { accent() } else { text_secondary() })
                        .tooltip(make_tooltip(format!("{role} {name}")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = this.sftp.props_modal.as_mut().map(|m| {
                                m.mode_bits ^= bit;
                                m.draft_valid = true;
                                m.mode_bits
                            });
                            if let Some(bits) = next {
                                this.set_input_value(InputId::SftpChmodOctal, fmt_mode(bits), cx);
                            }
                            cx.notify();
                        }))
                        .child(if on { letter } else { "-" }),
                );
            }
            grid = grid.child(r);
        }

        let sid_apply = props.session_id.clone();
        let dir_apply = props.parent_dir.clone();
        let path_apply = props.entry.path.clone();
        let recursive = props.recursive;

        let mut body = div().flex().flex_col().gap(spx(4.0)).child(
            div()
                .flex()
                .flex_col()
                .gap(spx(2.0))
                .p(spx(10.0))
                .rounded(spx(8.0))
                .bg(bg_secondary())
                .child(
                    div()
                        .text_size(spx(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text_primary())
                        .child(props.entry.name.clone()),
                )
                .child(
                    div()
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.0))
                        .text_color(text_secondary())
                        .child(props.entry.path.clone()),
                ),
        );
        if let Some(err) = &props.error {
            body = body.child(
                div()
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(6.0))
                    .bg(Hsla::from(danger()).alpha(0.12))
                    .text_size(spx(12.0))
                    .text_color(danger())
                    .child(err.clone()),
            );
        }
        if props.loading && props.stat.is_none() {
            body = body.child(
                div()
                    .py(spx(4.0))
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child("正在读取属性…"),
            );
        }
        let size = props.stat.as_ref().map_or(props.entry.size, |s| s.size);
        body = body
            .child(section_title("基本信息"))
            .child(row(
                "类型",
                value(if is_dir { "目录" } else { "文件" }.to_owned()),
            ))
            .child(row(
                "大小",
                value(format!("{} ({size} 字节)", fmt_bytes(size))),
            ));
        if let Some(stat) = &props.stat {
            body = body
                .child(row("修改时间", value(fmt_local_ms(stat.mtime))))
                .child(row("访问时间", value(fmt_local_ms(stat.atime))));
        }
        body = body
            .child(section_title("权限"))
            .child(row(
                "当前权限",
                div()
                    .font_family(metrics::mono_font())
                    .text_size(spx(12.0))
                    .text_color(accent())
                    .child(current_mode.map_or_else(|| "--".to_owned(), fmt_mode))
                    .into_any_element(),
            ))
            .child(grid)
            .child(row(
                "八进制",
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .child(
                        div()
                            .w(spx(90.0))
                            .child(self.input_view(InputId::SftpChmodOctal)),
                    )
                    .when(!draft_valid, |d| {
                        d.child(
                            div()
                                .text_size(spx(11.0))
                                .text_color(danger())
                                .child("需为 3–4 位 0-7 数字"),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("props-apply")
                            .px(spx(12.0))
                            .py(spx(4.0))
                            .rounded(spx(metrics::RADIUS))
                            .text_size(spx(12.0))
                            .when(can_apply, |d| {
                                d.bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_color(accent_text())
                            })
                            .when(!can_apply, |d| {
                                d.bg(bg_tertiary()).text_color(text_secondary())
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(m) = this.sftp.props_modal.as_mut() else {
                                    return;
                                };
                                if !m.draft_valid || m.loading {
                                    return;
                                }
                                m.loading = true;
                                m.error = None;
                                let mode = fmt_mode(m.mode_bits);
                                this.backend.sftp_chmod(
                                    sid_apply.clone(),
                                    dir_apply.clone(),
                                    path_apply.clone(),
                                    mode,
                                    recursive,
                                );
                                cx.notify();
                            }))
                            .child("应用"),
                    )
                    .into_any_element(),
            ));
        if is_dir {
            body = body.child(
                div()
                    .id("props-recursive")
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .pl(spx(92.0))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(m) = this.sftp.props_modal.as_mut() {
                            m.recursive = !m.recursive;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(spx(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(spx(3.0))
                            .border_1()
                            .border_color(if recursive { accent() } else { border_color() })
                            .when(recursive, |d| d.bg(accent()))
                            .when(recursive, |d| {
                                d.child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(spx(10.0))
                                        .text_color(accent_text()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .child("同时应用到所有子目录和文件 (chmod -R)"),
                    ),
            );
        }
        if let Some(stat) = &props.stat {
            body = body
                .child(section_title("所有者"))
                .child(row(
                    "用户",
                    value(format!("{} (uid {})", stat.owner, stat.uid)),
                ))
                .child(row(
                    "组",
                    value(format!("{} (gid {})", stat.group, stat.gid)),
                ));
        }

        crate::ui::modal_backdrop("sftp-props-backdrop").child(
            crate::ui::modal_card(
                "sftp-props-card",
                "props-close",
                460.0,
                "文件属性",
                cx.listener(|this, _, _, cx| {
                    this.sftp.props_modal = None;
                    cx.notify();
                }),
            )
            .child(body)
            .child(
                div().flex().justify_end().pt(spx(8.0)).child(
                    div()
                        .id("props-cancel")
                        .px(spx(12.0))
                        .py(spx(6.0))
                        .rounded(spx(metrics::RADIUS))
                        .bg(bg_tertiary())
                        .hover(|s| s.bg(bg_hover()))
                        .cursor_pointer()
                        .text_size(spx(12.0))
                        .text_color(text_primary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sftp.props_modal = None;
                            cx.notify();
                        }))
                        .child("关闭"),
                ),
            ),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_dir_sync_modal(
        modal: &SftpDirSyncModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_upload = modal.upload;
        let local_label = if modal.local_dir.is_empty() {
            "未选择本地文件夹…".to_owned()
        } else {
            modal.local_dir.clone()
        };
        let remote_dir = modal.remote_dir.clone();
        let local_dir_go = modal.local_dir.clone();
        let sid_go = modal.session_id.clone();

        crate::ui::modal_backdrop("sftp-dir-sync-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.sftp.dir_sync_modal = None;
                    cx.notify();
                }),
            )
            .child(
                crate::ui::modal_card(
                    "sftp-dir-sync-card",
                    "dir-sync-x",
                    420.0,
                    "目录同步",
                    cx.listener(|this, _, _, cx| {
                        this.sftp.dir_sync_modal = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .gap(spx(6.0))
                        .child(
                            div()
                                .id("dir-sync-mode-up")
                                .flex_1()
                                .py(spx(6.0))
                                .text_center()
                                .rounded(spx(metrics::RADIUS))
                                .cursor_pointer()
                                .bg(if is_upload { accent() } else { bg_tertiary() })
                                .text_size(spx(12.0))
                                .text_color(if is_upload {
                                    accent_text()
                                } else {
                                    text_primary()
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = &mut this.sftp.dir_sync_modal {
                                        m.upload = true;
                                    }
                                    cx.notify();
                                }))
                                .child("本地 → 远程（上传）"),
                        )
                        .child(
                            div()
                                .id("dir-sync-mode-down")
                                .flex_1()
                                .py(spx(6.0))
                                .text_center()
                                .rounded(spx(metrics::RADIUS))
                                .cursor_pointer()
                                .bg(if is_upload { bg_tertiary() } else { accent() })
                                .text_size(spx(12.0))
                                .text_color(if is_upload {
                                    text_primary()
                                } else {
                                    accent_text()
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = &mut this.sftp.dir_sync_modal {
                                        m.upload = false;
                                    }
                                    cx.notify();
                                }))
                                .child("远程 → 本地（下载）"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .child(
                            div()
                                .text_size(spx(metrics::CAPTION))
                                .text_color(text_secondary())
                                .child("远程目录"),
                        )
                        .child(
                            div()
                                .px(spx(10.0))
                                .py(spx(6.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(bg_secondary())
                                .border_1()
                                .border_color(border_subtle())
                                .font_family(metrics::mono_font())
                                .text_size(spx(12.0))
                                .text_color(text_primary())
                                .child(remote_dir.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .child(
                            div()
                                .text_size(spx(metrics::CAPTION))
                                .text_color(text_secondary())
                                .child("本地目录"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .px(spx(10.0))
                                        .py(spx(6.0))
                                        .rounded(spx(metrics::RADIUS))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(metrics::CAPTION))
                                        .text_color(if modal.local_dir.is_empty() {
                                            text_secondary()
                                        } else {
                                            text_primary()
                                        })
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(local_label),
                                )
                                .child(
                                    div()
                                        .id("dir-sync-pick")
                                        .px(spx(10.0))
                                        .py(spx(6.0))
                                        .rounded(spx(metrics::RADIUS))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(spx(metrics::CAPTION))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(|_this, _, _, cx| {
                                            let rx = cx.prompt_for_paths(PathPromptOptions {
                                                files: false,
                                                directories: true,
                                                multiple: false,
                                                prompt: Some("选择本地同步目录".into()),
                                            });
                                            cx.spawn(async move |entity, cx| {
                                                if let Ok(Ok(Some(mut dirs))) = rx.await
                                                    && let Some(dir) = dirs.pop()
                                                {
                                                    let path_s = dir.display().to_string();
                                                    let _ = entity.update(cx, |app, cx| {
                                                        if let Some(m) =
                                                            &mut app.sftp.dir_sync_modal
                                                        {
                                                            m.local_dir = path_s;
                                                        }
                                                        cx.notify();
                                                    });
                                                }
                                            })
                                            .detach();
                                        }))
                                        .child("选择…"),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(spx(metrics::GAP))
                        .pt(spx(6.0))
                        .child(
                            div()
                                .id("dir-sync-cancel")
                                .px(spx(12.0))
                                .py(spx(6.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(bg_active_pill()))
                                .cursor_pointer()
                                .text_size(spx(12.0))
                                .text_color(text_primary())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sftp.dir_sync_modal = None;
                                    cx.notify();
                                }))
                                .child("取消"),
                        )
                        .child(
                            div()
                                .id("dir-sync-start")
                                .px(spx(14.0))
                                .py(spx(6.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(accent())
                                .hover(|s| s.bg(accent_hover()))
                                .cursor_pointer()
                                .text_size(spx(12.0))
                                .text_color(accent_text())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if local_dir_go.trim().is_empty() {
                                        "请先选择本地目录".clone_into(&mut this.status_line);
                                        cx.notify();
                                        return;
                                    }
                                    let local_path = std::path::PathBuf::from(&local_dir_go);
                                    if is_upload {
                                        this.backend.upload_sftp_folder(
                                            sid_go.clone(),
                                            remote_dir.clone(),
                                            local_path,
                                        );
                                        this.sftp.transfer_dir = TransferDirFilter::Upload;
                                        "正在执行目录上传同步…".clone_into(&mut this.status_line);
                                    } else {
                                        this.backend.download_sftp_folder(
                                            sid_go.clone(),
                                            remote_dir.clone(),
                                            &local_path,
                                        );
                                        this.sftp.transfer_dir = TransferDirFilter::Download;
                                        "正在执行目录下载同步…".clone_into(&mut this.status_line);
                                    }
                                    this.sftp.dir_sync_modal = None;
                                    this.sftp.tab = SftpSidebarTab::Transfers;
                                    cx.notify();
                                }))
                                .child("开始同步"),
                        ),
                ),
            )
    }

    pub(crate) fn render_sftp_conflict_modal(
        conflict: &crate::app::SftpConflictModal,
        pending: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sid_ov = conflict.session_id.clone();
        let path_ov = conflict.remote_path.clone();
        let dir_ov = conflict.download_dir.clone();
        let sid_rn = conflict.session_id.clone();
        let path_rn = conflict.remote_path.clone();
        let dir_rn = conflict.download_dir.clone();
        let name = conflict.file_name.clone();
        let message = if pending > 0 {
            format!("目标目录中已存在同名文件：{name}（还有 {pending} 个冲突待处理）")
        } else {
            format!("目标目录中已存在同名文件：{name}")
        };
        crate::ui::modal_backdrop("sftp-conflict-backdrop").child(
            crate::ui::modal_card(
                "sftp-conflict-card",
                "sftp-conflict-close",
                420.0,
                "本地文件已存在",
                cx.listener(|this, _, _, cx| {
                    this.advance_sftp_conflict();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(text_secondary())
                    .child(message),
            )
            .child(
                crate::ui::modal_footer()
                    .child(
                        crate::ui::Button::new("sftp-conflict-skip", "跳过")
                            .variant(crate::ui::ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.advance_sftp_conflict();
                                "已跳过下载".clone_into(&mut this.status_line);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(spx(8.0))
                            .child(
                                crate::ui::Button::new("sftp-conflict-rename", "自动重命名")
                                    .variant(crate::ui::ButtonVariant::Secondary)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.advance_sftp_conflict();
                                        this.backend.download_sftp_file_to(
                                            sid_rn.clone(),
                                            path_rn.clone(),
                                            &dir_rn,
                                            Some(crate::backend::ConflictStrategy::Rename),
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::ui::Button::new("sftp-conflict-overwrite", "覆盖")
                                    .variant(crate::ui::ButtonVariant::Danger)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.advance_sftp_conflict();
                                        this.backend.download_sftp_file_to(
                                            sid_ov.clone(),
                                            path_ov.clone(),
                                            &dir_ov,
                                            Some(crate::backend::ConflictStrategy::Overwrite),
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::app::compute_centered_scroll_y;

    #[test]
    fn centers_located_sftp_row_and_clamps_to_bounds() {
        // Middle item: viewport [0, 400] (center 200), item [500, 524] (center 512), max_offset 600
        let y_mid = compute_centered_scroll_y(0.0, 400.0, 500.0, 24.0, 600.0);
        assert!((y_mid - (-312.0)).abs() < 0.01);

        // Near top: desired offset would be positive -> clamped to 0
        let y_top = compute_centered_scroll_y(0.0, 400.0, 20.0, 24.0, 600.0);
        assert!((y_top - 0.0).abs() < 0.01);

        // Near bottom: desired offset would exceed -max_offset -> clamped to -max_offset
        let y_bottom = compute_centered_scroll_y(0.0, 400.0, 950.0, 24.0, 600.0);
        assert!((y_bottom - (-600.0)).abs() < 0.01);
    }
}
