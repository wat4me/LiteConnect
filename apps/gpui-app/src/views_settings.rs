use crate::app::{AppMode, LiteConnectGpuiApp};
use crate::inputs::InputId;
use crate::theme::{
    THEMES, accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary,
    bg_tertiary, border_color, border_subtle, current_theme, danger, icon_muted, set_theme_by_id,
    success, text_primary, text_secondary,
};
use crate::ui::metrics;
use gpui::{Context, PathPromptOptions, SharedString, div, prelude::*, px, rgb, svg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Appearance,
    App,
    Terminal,
    Files,
    HostKeys,
    Shortcuts,
    About,
}

type NavJumpAction = (&'static str, &'static str, fn(&mut LiteConnectGpuiApp));

const SHORTCUTS_LIST: &[(&str, &str, &str)] = &[
    ("Ctrl + P", "全局快速跳转", "全局"),
    ("Ctrl + K", "快速运行命令片段", "终端"),
    ("R", "重新连接当前终端", "断线后"),
    ("/", "聚焦连接搜索", "连接页"),
    ("↑ / ↓ / Enter", "选择服务器并连接", "连接页"),
    ("Space", "切换当前行的勾选状态", "连接页"),
    ("Ctrl + B", "切换 SFTP", "工作区"),
    ("Ctrl + Shift + A", "切换 AI 助手", "工作区"),
    ("Ctrl + Shift + M", "切换服务器监控", "工作区"),
    ("Ctrl + Shift + B", "切换批量命令", "工作区"),
    ("Ctrl + Shift + S", "切换命令片段", "工作区"),
    ("Ctrl + Shift + D", "切换 Docker", "工作区"),
    ("Ctrl + Shift + T", "新建同主机终端", "终端"),
    ("Ctrl + Tab / Ctrl + Shift + Tab", "切换同主机终端", "终端"),
    ("Ctrl + = / − / 0", "放大、缩小、恢复字号", "终端"),
    ("Ctrl + F", "搜索历史输出", "终端"),
    ("Enter / Shift + Enter", "下一处、上一处", "终端搜索"),
    ("Shift + PgUp / PgDn", "按页滚动", "终端"),
    ("双击 / 三击", "选中单词或整行", "终端"),
    ("Ctrl + ,", "打开 / 关闭设置", "全局"),
    ("Ctrl + /", "打开快捷键说明", "全局"),
    ("Esc", "关闭当前弹窗或返回", "全局"),
    ("Ctrl + Shift + C", "复制终端选中文本", "终端"),
    ("Ctrl + Shift + V", "向终端粘贴剪贴板文本", "终端"),
    ("Ctrl + V", "在输入框中粘贴文本", "输入框"),
    ("Ctrl + C / Ctrl + D", "中断 / 结束当前命令", "终端"),
    ("鼠标滚轮", "查看终端历史回滚内容", "终端"),
    ("Tab", "在表单字段间顺序切换", "弹窗"),
];

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_settings_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let nav_groups: &[(&str, &[(SettingsTab, &str)])] = &[
            (
                "常规",
                &[
                    (SettingsTab::Appearance, "外观"),
                    (SettingsTab::App, "应用"),
                ],
            ),
            (
                "功能",
                &[
                    (SettingsTab::Terminal, "终端"),
                    (SettingsTab::Files, "文件"),
                    (SettingsTab::HostKeys, "主机信任"),
                ],
            ),
            (
                "帮助",
                &[
                    (SettingsTab::Shortcuts, "快捷键"),
                    (SettingsTab::About, "关于"),
                ],
            ),
        ];

        let mut sidebar = div()
            .flex()
            .flex_col()
            .id("settings-navigation")
            .w(px(metrics::SIDEBAR))
            .flex_shrink_0()
            .overflow_y_scroll()
            .h_full()
            .p(px(14.0))
            .gap(px(metrics::INSET))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(text_primary())
                            .child("设置"),
                    )
                    .child(
                        div()
                            .id("settings-close-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_settings = false;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            );

        for (group_label, items) in nav_groups {
            let mut g_box = div().flex().flex_col().gap(px(3.0)).child(
                div()
                    .px(px(8.0))
                    .pb(px(3.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(*group_label),
            );
            for (tab, label) in *items {
                let active = self.settings_tab == *tab;
                let target = *tab;
                let icon_path = match target {
                    SettingsTab::Appearance => "icons/palette.svg",
                    SettingsTab::App => "icons/settings.svg",
                    SettingsTab::Terminal => "icons/terminal.svg",
                    SettingsTab::Files => "icons/folder.svg",
                    SettingsTab::HostKeys => "icons/shield.svg",
                    SettingsTab::Shortcuts => "icons/key.svg",
                    SettingsTab::About => "icons/help-circle.svg",
                };
                g_box = g_box.child(
                    div()
                        .id(SharedString::from(format!("settings-nav-{label}")))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .h(px(metrics::TOOL))
                        .rounded(px(metrics::RADIUS))
                        .cursor_pointer()
                        .text_size(px(metrics::BODY))
                        .when(active, |d| {
                            d.bg(bg_active_pill())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(accent())
                        })
                        .when(!active, |d| {
                            d.text_color(text_secondary())
                                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings_tab = target;
                            if target == SettingsTab::HostKeys {
                                this.known_hosts = this.backend.list_known_hosts();
                            }
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path(icon_path)
                                .size(px(13.5))
                                .flex_shrink_0()
                                .text_color(if active { accent() } else { icon_muted() }),
                        )
                        .child(*label),
                );
            }
            sidebar = sidebar.child(g_box);
        }

        let content = match self.settings_tab {
            SettingsTab::Appearance => Self::render_settings_appearance(cx).into_any_element(),
            SettingsTab::App => Self::render_settings_app(cx).into_any_element(),
            SettingsTab::Terminal => self.render_settings_terminal(cx).into_any_element(),
            SettingsTab::Files => self.render_settings_files(cx).into_any_element(),
            SettingsTab::HostKeys => self.render_settings_host_keys(cx).into_any_element(),
            SettingsTab::Shortcuts => Self::render_settings_shortcuts().into_any_element(),
            SettingsTab::About => self.render_settings_about().into_any_element(),
        };

        div()
            .flex()
            .size_full()
            .bg(bg_primary())
            .child(sidebar)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .min_h_0()
                    .child(
                        div()
                            .id("settings-main-scroll")
                            .track_scroll(&self.settings_scroll)
                            .flex()
                            .flex_col()
                            .flex_1()
                            .h_full()
                            .p(px(24.0))
                            .overflow_y_scroll()
                            .child(content),
                    )
                    .child(crate::ui::vertical_scrollbar(
                        "settings-main-sb",
                        self.settings_scroll.clone(),
                    )),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_appearance(cx: &mut Context<Self>) -> impl IntoElement {
        let active_id = current_theme().id;
        let mut grid = div().flex().flex_wrap().gap(px(10.0)).pt(px(8.0));

        for (i, theme) in THEMES.iter().enumerate() {
            let is_cur = theme.id == active_id;
            let theme_id = theme.id;
            let theme_label = theme.label;
            grid = grid.child(
                div()
                    .id(("settings-theme-card", i))
                    .flex()
                    .flex_col()
                    .w(px(186.0))
                    .p(px(10.0))
                    .gap(px(metrics::GAP))
                    .rounded(px(metrics::PANEL_RADIUS))
                    .bg(rgb(theme.bg_panel))
                    .border_1()
                    .border_color(if is_cur {
                        accent()
                    } else {
                        rgb(theme.border_color)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        set_theme_by_id(theme_id);
                        theme_id.clone_into(&mut this.prefs.theme);
                        this.backend.save_preferences(&this.prefs);
                        this.status_line = format!("已切换主题：{theme_label}");
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(metrics::BODY))
                                    .text_color(rgb(theme.text_primary))
                                    .child(theme.label),
                            )
                            .when(is_cur, |d| {
                                d.child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(px(13.0))
                                        .text_color(rgb(theme.accent)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .p(px(metrics::GAP))
                            .bg(rgb(theme.bg_primary))
                            .rounded(px(metrics::RADIUS))
                            .border_1()
                            .border_color(rgb(theme.border_subtle))
                            .font_family(metrics::MONO_FONT)
                            .text_size(px(metrics::CAPTION))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(div().text_color(rgb(theme.accent)).child("$"))
                                    .child(
                                        div().text_color(rgb(theme.text_primary)).child("ssh dev"),
                                    ),
                            )
                            .child(div().text_color(rgb(theme.success)).child("Connected")),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("外观"),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("选择应用主题配色，切换后立即生效并自动保存。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child("主题配色"),
                    )
                    .child(grid),
            )
    }

    fn render_settings_app(cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE)).font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("应用"),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("管理常规偏好设置与默认配置。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .child("恢复默认设置"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(metrics::CAPTION))
                                            .text_color(text_secondary())
                                            .child("重置主题、列表密度、终端外观、心跳间隔与默认下载路径（不影响已保存连接）。"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-reset-defaults")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(metrics::RADIUS))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prefs = crate::backend::AppPreferences::default();
                                        set_theme_by_id(&this.prefs.theme);
                                        this.conn_compact = this.prefs.compact_connections;
                                        this.apply_terminal_appearance();
                                        this.backend.save_preferences(&this.prefs);
                                        "已恢复默认设置".clone_into(&mut this.status_line);
                                        cx.notify();
                                    }))
                                    .child("恢复默认"),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_terminal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cur_fs = self.prefs.terminal_font_size;
        let entity = cx.entity().downgrade();
        let spacing = crate::ui::segmented_control(
            [
                ("spacing-tight", "紧凑", 140u16),
                ("spacing-normal", "标准", 160),
                ("spacing-loose", "宽松", 180),
            ]
            .into_iter()
            .map(|(id, label, value)| crate::ui::SegmentedOption {
                id: id.into(),
                label: label.into(),
                value,
            })
            .collect(),
            &self.prefs.line_spacing,
            move |value, _, cx| {
                let _ = entity.update(cx, |app, cx| {
                    app.prefs.line_spacing = value;
                    app.apply_terminal_appearance();
                    app.backend.save_preferences(&app.prefs);
                    cx.notify();
                });
            },
        );
        let preview = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(0.0))
            .rounded(px(metrics::RADIUS))
            .bg(bg_primary())
            .p(px(metrics::INSET))
            .font_family(metrics::MONO_FONT)
            .text_size(px(cur_fs))
            .line_height(px(
                (cur_fs * f32::from(self.prefs.line_spacing) / 100.0).round()
            ))
            .child(
                div()
                    .flex()
                    .gap(px(metrics::GAP))
                    .child(div().text_color(success()).child("dev@server"))
                    .child(div().text_color(accent()).child("~/app $"))
                    .child("ls -lh"),
            )
            .child("drwxr-xr-x  4 dev  4.0K  src")
            .child("-rw-r--r--  1 dev  1.2K  Cargo.toml");
        let cur_ka = self.prefs.keepalive_secs;

        let mut ka_row = div().flex().gap(px(6.0));
        for &(secs, label) in &[(0_u32, "关闭"), (15, "15 秒"), (30, "30 秒"), (60, "60 秒")] {
            let active = cur_ka == secs;
            ka_row = ka_row.child(
                div()
                    .id(("settings-ka", secs as usize))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(metrics::RADIUS))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .bg(if active { accent() } else { bg_tertiary() })
                    .text_color(if active {
                        accent_text()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.prefs.keepalive_secs = secs;
                        this.backend.save_preferences(&this.prefs);
                        this.status_line = format!("已保存默认心跳间隔：{label}");
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("终端"),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("字号和行距会同步应用到已打开的终端。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .child("字体大小"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(metrics::CAPTION))
                                            .text_color(text_secondary())
                                            .child(
                                                "应用于新建和已打开的所有终端会话（10 – 24 px）。",
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(metrics::GAP))
                                    .child(
                                        div()
                                            .id("settings-font-dec")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let next = (this.prefs.terminal_font_size - 1.0)
                                                    .clamp(10.0, 24.0);
                                                this.apply_terminal_font_size(next);
                                                cx.notify();
                                            }))
                                            .child("−"),
                                    )
                                    .child(
                                        div()
                                            .w(px(52.0))
                                            .text_center()
                                            .font_family(metrics::MONO_FONT)
                                            .text_size(px(metrics::BODY))
                                            .text_color(text_primary())
                                            .child(format!("{cur_fs:.1} px")),
                                    )
                                    .child(
                                        div()
                                            .id("settings-font-inc")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let next = (this.prefs.terminal_font_size + 1.0)
                                                    .clamp(10.0, 24.0);
                                                this.apply_terminal_font_size(next);
                                                cx.notify();
                                            }))
                                            .child("+"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("终端行距")
                            .child(spacing),
                    )
                    .child(preview)
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(text_primary())
                                            .child("默认心跳保活"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(metrics::CAPTION))
                                            .text_color(text_secondary())
                                            .child("定期发送保活包，防止空闲连接被防火墙断开。"),
                                    ),
                            )
                            .child(ka_row),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dir_display = if self.prefs.download_dir.trim().is_empty() {
            dirs::download_dir().map_or_else(
                || "系统默认下载目录".to_owned(),
                |p| p.display().to_string(),
            )
        } else {
            self.prefs.download_dir.clone()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("文件传输"),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("配置 SFTP 下载文件的本地保存目录。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child("默认下载目录"),
                    )
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(metrics::RADIUS))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(border_subtle())
                            .font_family(metrics::MONO_FONT)
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .child(dir_display),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(metrics::GAP))
                            .child(
                                div()
                                    .id("settings-pick-download-dir")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(metrics::RADIUS))
                                    .bg(accent())
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(|_this, _, _, cx| {
                                        let rx = cx.prompt_for_paths(PathPromptOptions {
                                            files: false,
                                            directories: true,
                                            multiple: false,
                                            prompt: Some("选择默认下载目录".into()),
                                        });
                                        cx.spawn(async move |entity, cx| {
                                            if let Ok(Ok(Some(mut paths))) = rx.await
                                                && let Some(dir) = paths.pop()
                                            {
                                                let _ = entity.update(cx, |app, cx| {
                                                    app.prefs.download_dir =
                                                        dir.display().to_string();
                                                    app.backend.save_preferences(&app.prefs);
                                                    app.status_line = format!(
                                                        "已更新默认下载目录：{}",
                                                        app.prefs.download_dir
                                                    );
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                    }))
                                    .child("选择目录"),
                            )
                            .child(
                                div()
                                    .id("settings-reset-download-dir")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(metrics::RADIUS))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prefs.download_dir.clear();
                                        this.backend.save_preferences(&this.prefs);
                                        "已恢复系统默认下载目录".clone_into(&mut this.status_line);
                                        cx.notify();
                                    }))
                                    .child("恢复系统默认"),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_host_keys(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(px(6.0)).pt(px(6.0));
        if self.known_hosts.is_empty() {
            list = list.child(
                div()
                    .py(px(24.0))
                    .text_center()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("暂无已信任的主机指纹记录。"),
            );
        } else {
            for (i, entry) in self.known_hosts.iter().enumerate() {
                let host = entry.host.clone();
                let port = entry.port;
                list = list.child(
                    div()
                        .id(("known-host-row", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(7.0))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_size(px(metrics::BODY))
                                        .text_color(text_primary())
                                        .child(format!("{}:{}", entry.host, entry.port)),
                                )
                                .child(
                                    div()
                                        .font_family(metrics::MONO_FONT)
                                        .text_size(px(11.0))
                                        .text_color(text_secondary())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(entry.fingerprint.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("known-host-del", i))
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(rgb(0x0046_2929)))
                                .cursor_pointer()
                                .text_size(px(metrics::CAPTION))
                                .text_color(danger())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.backend.remove_known_host(&host, port).is_ok() {
                                        this.known_hosts = this.backend.list_known_hosts();
                                        this.status_line = format!("已移除主机信任 {host}:{port}");
                                    }
                                    cx.notify();
                                }))
                                .child("删除"),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(680.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(metrics::TITLE)).font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child("主机信任"),
                    )
                    .child(
                        div()
                            .id("known-hosts-refresh")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.known_hosts = this.backend.list_known_hosts();
                                cx.notify();
                            }))
                            .child("刷新"),
                    ),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("首次连接确认后的 SSH 服务器公钥指纹保存在此，若服务器重装系统可在此移除旧指纹。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(14.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(list),
            )
    }

    fn render_settings_shortcuts() -> impl IntoElement {
        let mut rows = div().flex().flex_col().gap(px(6.0));
        for &(keys, desc, scope) in SHORTCUTS_LIST {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(metrics::BODY))
                                    .text_color(text_primary())
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(text_secondary())
                                    .child(scope),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_color())
                            .font_family(metrics::MONO_FONT)
                            .text_size(px(metrics::CAPTION))
                            .text_color(accent())
                            .child(keys),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("快捷键"),
            )
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(text_secondary())
                    .child("常用全局及终端操作快捷键速查。"),
            )
            .child(rows)
    }

    fn render_settings_about(&self) -> impl IntoElement {
        #[allow(clippy::cast_precision_loss)]
        let mem_mb = (self.self_mem_bytes as f64) / (1024.0 * 1024.0);

        div()
            .flex()
            .flex_col()
            .gap(px(metrics::INSET))
            .max_w(px(640.0))
            .child(
                div()
                    .text_size(px(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("关于 LiteConnect"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(metrics::GAP))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(text_primary())
                            .child("LiteConnect v1.0.22"),
                    )
                    .child(
                        div()
                            .text_size(px(metrics::BODY))
                            .text_color(text_secondary())
                            .child(
                                "轻量、安全的一体化 SSH、SFTP、Docker、数据库与 AI 运维客户端。",
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(16.0))
                            .child(Self::stat_chip("内存占用", format!("{mem_mb:.1} MB")))
                            .child(Self::stat_chip("活跃会话", self.sessions.len().to_string()))
                            .child(Self::stat_chip(
                                "已保存连接",
                                self.connections.len().to_string(),
                            ))
                            .child(Self::stat_chip(
                                "已信任主机",
                                self.known_hosts.len().to_string(),
                            )),
                    ),
            )
    }

    fn stat_chip(label: &'static str, value: String) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(label),
            )
            .child(
                div()
                    .font_family(metrics::MONO_FONT)
                    .text_size(px(14.0))
                    .text_color(success())
                    .child(value),
            )
    }

    pub(crate) fn render_resources_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        #[allow(clippy::cast_precision_loss)]
        let mem_mb = (self.self_mem_bytes as f64) / (1024.0 * 1024.0);
        div()
            .absolute()
            .top(px(40.0))
            .right(px(148.0))
            .w(px(270.0))
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .rounded(px(10.0))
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
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child("应用资源"),
                    )
                    .child(
                        div()
                            .id("res-popup-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_resources_popup = false;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(11.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(Self::resource_row(
                        "当前内存占用",
                        format!("{mem_mb:.1} MB"),
                    ))
                    .child(Self::resource_row(
                        "活跃 SSH 会话",
                        format!("{}", self.sessions.len()),
                    ))
                    .child(Self::resource_row(
                        "已保存 SSH 连接",
                        format!("{}", self.connections.len()),
                    ))
                    .child(Self::resource_row(
                        "已保存数据库连接",
                        format!("{}", self.db_ui.connections.len()),
                    ))
                    .child(Self::resource_row(
                        "当前主题",
                        current_theme().label.to_owned(),
                    )),
            )
    }

    fn resource_row(label: &'static str, value: String) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(metrics::RADIUS))
            .bg(bg_secondary())
            .child(
                div()
                    .text_size(px(metrics::CAPTION))
                    .text_color(text_secondary())
                    .child(label),
            )
            .child(
                div()
                    .font_family(metrics::MONO_FONT)
                    .text_size(px(metrics::CAPTION))
                    .text_color(text_primary())
                    .child(value),
            )
    }

    pub(crate) fn render_shortcuts_overlay(cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("shortcut-scroll")
            .flex()
            .flex_col()
            .max_h(px(460.0))
            .overflow_y_scroll()
            .gap(px(6.0));
        for &(keys, desc, scope) in SHORTCUTS_LIST {
            list = list.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(metrics::RADIUS))
                    .bg(bg_secondary())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(metrics::GAP))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(text_secondary())
                                    .child(scope),
                            ),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(bg_tertiary())
                            .font_family(metrics::MONO_FONT)
                            .text_size(px(11.0))
                            .text_color(accent())
                            .child(keys),
                    ),
            );
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08a0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(560.0))
                    .max_w_full()
                    .max_h_full()
                    .p(px(18.0))
                    .gap(px(metrics::INSET))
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
                                    .text_size(px(15.0))
                                    .text_color(text_primary())
                                    .child("快捷键"),
                            )
                            .child(
                                div()
                                    .id("shortcuts-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.0))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_shortcuts = false;
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(px(12.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    )
                    .child(list),
            )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_jump_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.jump_query.trim().to_lowercase();

        let mut results = div()
            .id("jump-results-scroll")
            .flex()
            .flex_col()
            .max_h(px(340.0))
            .gap(px(4.0))
            .overflow_y_scroll();

        // 1. Matching saved SSH connections
        for (i, conn) in self.connections.iter().enumerate() {
            if !q.is_empty()
                && !conn.profile.name.to_lowercase().contains(&q)
                && !conn.profile.host.to_lowercase().contains(&q)
            {
                continue;
            }
            let cid = conn.profile.id.clone();
            let subtitle = format!(
                "{}@{}:{}",
                conn.profile.username, conn.profile.host, conn.profile.port
            );
            results = results.child(
                div()
                    .id(("jump-conn", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(metrics::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_open = false;
                        this.jump_query.clear();
                        this.set_input_value(InputId::JumpSearch, "", cx);
                        this.blur_inputs(window, cx);
                        this.show_settings = false;
                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                        this.backend.connect_saved(cid.clone(), 120, 36);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(metrics::GAP))
                            .child(
                                svg()
                                    .path("icons/terminal.svg")
                                    .size(px(13.0))
                                    .text_color(accent()),
                            )
                            .child(
                                div()
                                    .text_size(px(metrics::BODY))
                                    .text_color(text_primary())
                                    .child(conn.profile.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(metrics::MONO_FONT)
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child(subtitle),
                    ),
            );
        }

        // 2. Quick navigation actions
        let nav_actions: &[NavJumpAction] = &[
            ("连接管理", "切换", |this| {
                this.show_settings = false;
                this.app_mode = AppMode::Ssh;
                this.home_active = true;
            }),
            ("数据库", "切换", |this| {
                this.show_settings = false;
                this.app_mode = AppMode::Database;
            }),
            ("MCP 服务", "切换", |this| {
                this.show_settings = false;
                this.app_mode = AppMode::Mcp;
            }),
            ("应用设置", "打开", |this| {
                this.show_settings = true;
                this.known_hosts = this.backend.list_known_hosts();
            }),
        ];
        for (i, &(label, tag, action)) in nav_actions.iter().enumerate() {
            if !q.is_empty() && !label.to_lowercase().contains(&q) {
                continue;
            }
            results = results.child(
                div()
                    .id(("jump-nav", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(metrics::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_open = false;
                        this.jump_query.clear();
                        this.set_input_value(InputId::JumpSearch, "", cx);
                        this.blur_inputs(window, cx);
                        action(this);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(metrics::BODY))
                            .text_color(text_primary())
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child(tag),
                    ),
            );
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(90.0))
            .bg(gpui::rgba(0x0c0a_0890))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(520.0))
                    .p(px(metrics::INSET))
                    .gap(px(metrics::GAP))
                    .rounded(px(12.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg()
                    .child(self.input_view(InputId::JumpSearch))
                    .child(results),
            )
    }
}
