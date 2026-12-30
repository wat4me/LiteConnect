use crate::app::{AppMode, LiteConnectGpuiApp};
use crate::backend::ConflictStrategy;
use crate::inputs::InputId;
use crate::theme::{
    THEMES, accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary,
    bg_tertiary, border_color, border_subtle, current_theme, danger, icon_muted, set_theme_by_id,
    success, text_primary, text_secondary,
};
use crate::ui::metrics;
use crate::ui::spx;
use gpui::{Context, PathPromptOptions, SharedString, div, prelude::*, px, rgb, svg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Appearance,
    App,
    Terminal,
    Files,
    Database,
    Network,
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
    ("Ctrl + = / − / 0", "放大、缩小、重置界面缩放", "全局"),
    ("Ctrl + Alt + = / − / 0", "放大、缩小、恢复终端字号", "终端"),
    ("Ctrl + F", "搜索历史输出", "终端"),
    ("Enter / Shift + Enter", "下一处、上一处", "终端搜索"),
    ("Shift + PgUp / PgDn", "按页滚动", "终端"),
    ("双击 / 三击", "选中单词或整行", "终端"),
    ("拖动标签到终端边缘", "左右 / 上下 / 跨主机分屏", "终端"),
    ("右键工具栏图标", "自定义左右停靠与顺序", "工作区"),
    ("Ctrl + ,", "打开 / 关闭设置", "全局"),
    ("Ctrl + /", "打开快捷键说明", "全局"),
    ("Esc", "关闭当前弹窗或返回", "全局"),
    (
        "Ctrl + C / Ctrl + Shift + C",
        "复制终端选中文本（无选区时 Ctrl + C 发送中断）",
        "终端",
    ),
    (
        "Ctrl + V / Ctrl + Shift + V",
        "向终端粘贴剪贴板文本",
        "终端",
    ),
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
                    (SettingsTab::Database, "数据库"),
                    (SettingsTab::Network, "网络"),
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
            .w(spx(metrics::SIDEBAR))
            .flex_shrink_0()
            .overflow_y_scroll()
            .h_full()
            .p(spx(14.0))
            .gap(spx(metrics::INSET))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(6.0))
                    .child(
                        div()
                            .text_size(spx(15.0))
                            .text_color(text_primary())
                            .child("设置"),
                    )
                    .child(
                        div()
                            .id("settings-close-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(24.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_settings = false;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(13.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            );

        for (group_label, items) in nav_groups {
            let mut g_box = div().flex().flex_col().gap(spx(3.0)).child(
                div()
                    .px(spx(8.0))
                    .pb(spx(3.0))
                    .text_size(spx(11.0))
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
                    SettingsTab::Database => "icons/database.svg",
                    SettingsTab::Network => "icons/activity.svg",
                    SettingsTab::HostKeys => "icons/shield.svg",
                    SettingsTab::Shortcuts => "icons/key.svg",
                    SettingsTab::About => "icons/help-circle.svg",
                };
                g_box = g_box.child(
                    div()
                        .id(SharedString::from(format!("settings-nav-{label}")))
                        .px(spx(10.0))
                        .flex()
                        .items_center()
                        .gap(spx(8.0))
                        .flex_shrink_0()
                        .h(spx(metrics::TOOL))
                        .rounded(spx(metrics::RADIUS))
                        .cursor_pointer()
                        .text_size(spx(metrics::BODY))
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
                                .size(spx(13.5))
                                .flex_shrink_0()
                                .text_color(if active { accent() } else { icon_muted() }),
                        )
                        .child(*label),
                );
            }
            sidebar = sidebar.child(g_box);
        }

        let content = match self.settings_tab {
            SettingsTab::Appearance => self.render_settings_appearance(cx).into_any_element(),
            SettingsTab::App => self.render_settings_app(cx).into_any_element(),
            SettingsTab::Terminal => self.render_settings_terminal(cx).into_any_element(),
            SettingsTab::Files => self.render_settings_files(cx).into_any_element(),
            SettingsTab::Database => self.render_settings_database(cx).into_any_element(),
            SettingsTab::Network => self.render_settings_network(cx).into_any_element(),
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
                            .p(spx(24.0))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .max_w(spx(760.0))
                                    .mx_auto()
                                    .child(content),
                            ),
                    )
                    .child(crate::ui::vertical_scrollbar(
                        "settings-main-sb",
                        self.settings_scroll.clone(),
                    )),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_id = current_theme().id;
        let mut grid = div().flex().flex_wrap().gap(spx(10.0)).pt(spx(8.0));

        for (i, theme) in THEMES.iter().enumerate() {
            let is_cur = theme.id == active_id;
            let theme_id = theme.id;
            let theme_label = theme.label;
            grid = grid.child(
                div()
                    .id(("settings-theme-card", i))
                    .flex()
                    .flex_col()
                    .w(spx(228.0))
                    .p(spx(10.0))
                    .gap(spx(metrics::GAP))
                    .rounded(spx(metrics::PANEL_RADIUS))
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
                                    .text_size(spx(metrics::BODY))
                                    .text_color(rgb(theme.text_primary))
                                    .child(theme.label),
                            )
                            .when(is_cur, |d| {
                                d.child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(spx(13.0))
                                        .text_color(rgb(theme.accent)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(4.0))
                            .p(spx(metrics::GAP))
                            .bg(rgb(theme.bg_primary))
                            .rounded(spx(metrics::RADIUS))
                            .border_1()
                            .border_color(rgb(theme.border_subtle))
                            .font_family(metrics::mono_font())
                            .text_size(spx(metrics::CAPTION))
                            .child(
                                div()
                                    .flex()
                                    .gap(spx(6.0))
                                    .child(div().text_color(rgb(theme.accent)).child("$"))
                                    .child(
                                        div().text_color(rgb(theme.text_primary)).child("ssh dev"),
                                    ),
                            )
                            .child(div().text_color(rgb(theme.success)).child("Connected")),
                    ),
            );
        }

        let density_entity = cx.entity().downgrade();
        let density_toggle = crate::ui::segmented_control(
            [
                ("settings-density-standard", "标准", false),
                ("settings-density-compact", "紧凑", true),
            ]
            .into_iter()
            .map(|(id, label, value)| crate::ui::SegmentedOption {
                id: id.into(),
                label: label.into(),
                value,
            })
            .collect(),
            &self.conn.compact,
            move |compact, _, cx| {
                let _ = density_entity.update(cx, |app, cx| {
                    app.conn.compact = compact;
                    app.prefs.compact_connections = compact;
                    app.backend.save_preferences(&app.prefs);
                    cx.notify();
                });
            },
        );
        let res_vis = self.prefs.titlebar_resources_visible;
        let sc_vis = self.prefs.titlebar_shortcuts_visible;
        let scale_pct = metrics::ui_scale_percent(self.prefs.ui_scale);
        let at_min_scale = scale_pct <= metrics::ui_scale_percent(metrics::UI_SCALE_MIN);
        let at_max_scale = scale_pct >= metrics::ui_scale_percent(metrics::UI_SCALE_MAX);
        let mut scale_controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(spx(6.0))
            .justify_end();
        for (pi, &(preset_scale, preset_label)) in metrics::UI_SCALE_PRESETS.iter().enumerate() {
            let preset_pct = metrics::ui_scale_percent(preset_scale);
            let active = scale_pct == preset_pct;
            scale_controls = scale_controls.child(
                div()
                    .id(("settings-ui-scale-preset", pi))
                    .px(spx(9.0))
                    .py(spx(4.0))
                    .rounded(spx(metrics::RADIUS))
                    .border_1()
                    .border_color(if active { accent() } else { border_subtle() })
                    .bg(if active {
                        gpui::Hsla::from(accent()).alpha(0.14)
                    } else {
                        gpui::Hsla::from(bg_tertiary())
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .text_size(spx(11.5))
                    .text_color(if active { accent() } else { text_primary() })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_ui_scale(preset_scale, window, cx);
                    }))
                    .child(format!("{preset_label} {preset_pct}%")),
            );
        }
        scale_controls = scale_controls.child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(spx(metrics::RADIUS))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_tertiary())
                .child(
                    div()
                        .id("settings-ui-scale-dec")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(22.0))
                        .rounded(spx(4.0))
                        .text_size(spx(13.0))
                        .text_color(if at_min_scale {
                            text_secondary()
                        } else {
                            text_primary()
                        })
                        .when(!at_min_scale, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(bg_active_pill()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.adjust_ui_scale(-1, window, cx);
                                }))
                        })
                        .child("−"),
                )
                .child(
                    div()
                        .w(spx(44.0))
                        .text_center()
                        .text_size(spx(11.5))
                        .text_color(text_primary())
                        .child(format!("{scale_pct}%")),
                )
                .child(
                    div()
                        .id("settings-ui-scale-inc")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(22.0))
                        .rounded(spx(4.0))
                        .text_size(spx(13.0))
                        .text_color(if at_max_scale {
                            text_secondary()
                        } else {
                            text_primary()
                        })
                        .when(!at_max_scale, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(bg_active_pill()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.adjust_ui_scale(1, window, cx);
                                }))
                        })
                        .child("+"),
                ),
        );
        if scale_pct != 100 {
            scale_controls = scale_controls.child(
                div()
                    .id("settings-ui-scale-reset")
                    .px(spx(8.0))
                    .py(spx(4.0))
                    .rounded(spx(metrics::RADIUS))
                    .border_1()
                    .border_color(border_subtle())
                    .bg(bg_tertiary())
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_ui_scale(1.0, window, cx);
                    }))
                    .child("重置"),
            );
        }
        let cur_ui_font = self.prefs.ui_font_family.clone();
        let mut ui_font_chips = div().flex().flex_wrap().gap(spx(6.0)).justify_end();
        for (fi, opt) in self.available_ui_fonts.iter().enumerate() {
            let active = cur_ui_font.eq_ignore_ascii_case(opt.family);
            let fam = opt.family;
            let lbl = opt.label;
            ui_font_chips = ui_font_chips.child(
                div()
                    .id(("settings-ui-font", fi))
                    .px(spx(10.0))
                    .py(spx(4.0))
                    .rounded(spx(metrics::RADIUS))
                    .border_1()
                    .border_color(if active { accent() } else { border_subtle() })
                    .bg(if active {
                        gpui::Hsla::from(accent()).alpha(0.14)
                    } else {
                        gpui::Hsla::from(bg_tertiary())
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .font_family(fam)
                    .text_size(spx(11.5))
                    .text_color(if active { accent() } else { text_primary() })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        fam.clone_into(&mut this.prefs.ui_font_family);
                        metrics::set_ui_font(fam);
                        this.backend.save_preferences(&this.prefs);
                        this.status_line = format!("已切换界面字体：{lbl}");
                        cx.notify();
                    }))
                    .child(lbl),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("外观"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("选择应用主题配色、列表密度与标题栏快捷按钮，修改后立即生效并自动保存。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child("主题配色"),
                    )
                    .child(grid),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("界面与标题栏"),
                    )
                    .child(setting_row(
                        "界面缩放",
                        "等比调整全局文字、图标与控件尺寸（快捷键 Ctrl + = / − / 0），终端字号保持独立。",
                        scale_controls,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "连接列表密度",
                        "控制首页连接行的行高与留白密度。",
                        density_toggle,
                    ))
                    .when(!self.available_ui_fonts.is_empty(), |d| {
                        d.child(div().h(px(1.0)).w_full().bg(border_subtle()))
                            .child(setting_row(
                                "界面字体",
                                "应用于菜单、标题栏、按钮与正文文本（按本机已安装字体过滤）。",
                                ui_font_chips,
                            ))
                    })
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "标题栏显示资源监控图标",
                        "控制右上角内存与会话资源图标是否显示。",
                        setting_toggle_pill(
                            "settings-tb-res",
                            res_vis,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.titlebar_resources_visible =
                                    !this.prefs.titlebar_resources_visible;
                                if !this.prefs.titlebar_resources_visible {
                                    this.show_resources_popup = false;
                                }
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "标题栏显示快捷键图标",
                        "控制右上角快捷键速查图标是否显示。",
                        setting_toggle_pill(
                            "settings-tb-shortcuts",
                            sc_vis,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.titlebar_shortcuts_visible =
                                    !this.prefs.titlebar_shortcuts_visible;
                                if !this.prefs.titlebar_shortcuts_visible {
                                    this.show_shortcuts = false;
                                }
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    )),
            )
    }

    fn render_settings_app(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.prefs.workspace_layout.locked;
        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("应用"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("管理常规偏好设置、工具栏布局与默认配置。"),
            )
            .child(self.render_update_card(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("工作区工具栏布局"),
                    )
                    .child(setting_row(
                        "锁定工具栏布局",
                        "锁定后禁止拖拽工具栏图标调整顺序或停靠侧边。",
                        setting_toggle_pill(
                            "settings-lock-dock",
                            locked,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.workspace_layout.locked =
                                    !this.prefs.workspace_layout.locked;
                                this.sync_workspace_layout_from_prefs();
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "恢复默认工具栏",
                        "将所有 SSH 工作区图标恢复至左侧默认顺序。",
                        div()
                            .id("settings-reset-dock")
                            .px(spx(12.0))
                            .py(spx(6.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_workspace_layout_default();
                                cx.notify();
                            }))
                            .child("恢复工具栏"),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(10.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(setting_row(
                        "恢复默认设置",
                        "重置主题、密度、终端、文件、数据库、网络与工具栏配置（不影响已保存连接）。",
                        div()
                            .id("settings-reset-defaults")
                            .px(spx(12.0))
                            .py(spx(6.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prefs = crate::backend::AppPreferences::default();
                                set_theme_by_id(&this.prefs.theme);
                                this.conn.compact = this.prefs.compact_connections;
                                this.sync_workspace_layout_from_prefs();
                                this.apply_terminal_appearance();
                                this.backend.save_preferences(&this.prefs);
                                "已恢复默认设置".clone_into(&mut this.status_line);
                                cx.notify();
                            }))
                            .child("恢复默认"),
                    )),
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
            .rounded(spx(metrics::RADIUS))
            .bg(bg_primary())
            .p(spx(metrics::INSET))
            .font_family(metrics::mono_font())
            .text_size(spx(cur_fs))
            .line_height(spx(
                (cur_fs * f32::from(self.prefs.line_spacing) / 100.0).round()
            ))
            .child(
                div()
                    .flex()
                    .gap(spx(metrics::GAP))
                    .child(div().text_color(success()).child("dev@server"))
                    .child(div().text_color(accent()).child("~/app $"))
                    .child("ls -lh"),
            )
            .child("drwxr-xr-x  4 dev  4.0K  src")
            .child("-rw-r--r--  1 dev  1.2K  Cargo.toml");
        let cur_ka = self.prefs.keepalive_secs;

        let mut ka_row = div().flex().gap(spx(6.0));
        for &(secs, label) in &[(0_u32, "关闭"), (15, "15 秒"), (30, "30 秒"), (60, "60 秒")] {
            let active = cur_ka == secs;
            ka_row = ka_row.child(
                div()
                    .id(("settings-ka", secs as usize))
                    .px(spx(10.0))
                    .py(spx(4.0))
                    .rounded(spx(metrics::RADIUS))
                    .cursor_pointer()
                    .text_size(spx(12.0))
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

        let cur_mono = self.prefs.terminal_font_family.clone();
        let mut mono_chips = div().flex().flex_wrap().gap(spx(6.0)).pt(spx(6.0));
        for (fi, opt) in self.available_mono_fonts.iter().enumerate() {
            let active = cur_mono.eq_ignore_ascii_case(opt.family);
            let fam = opt.family;
            let lbl = opt.label;
            let builtin = opt.builtin;
            mono_chips = mono_chips.child(
                div()
                    .id(("settings-mono-font", fi))
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(metrics::RADIUS))
                    .border_1()
                    .border_color(if active { accent() } else { border_subtle() })
                    .bg(if active {
                        gpui::Hsla::from(accent()).alpha(0.14)
                    } else {
                        gpui::Hsla::from(bg_secondary())
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_active_pill()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        fam.clone_into(&mut this.prefs.terminal_font_family);
                        this.apply_terminal_appearance();
                        this.backend.save_preferences(&this.prefs);
                        this.status_line = format!("已切换终端与代码字体：{lbl}");
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font_family(fam)
                            .text_size(spx(12.0))
                            .text_color(if active { accent() } else { text_primary() })
                            .child(lbl),
                    )
                    .when(builtin, |d| {
                        d.child(
                            div()
                                .px(spx(5.0))
                                .py(px(1.0))
                                .rounded(spx(4.0))
                                .bg(gpui::Hsla::from(success()).alpha(0.16))
                                .text_size(spx(9.5))
                                .text_color(success())
                                .child("内置"),
                        )
                    }),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("终端"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("字体、字号和行距会同步应用到已打开的终端与 SQL/代码编辑器。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(14.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(4.0))
                            .child(
                                div()
                                    .text_size(spx(13.0))
                                    .text_color(text_primary())
                                    .child("终端与代码字体"),
                            )
                            .child(
                                div()
                                    .text_size(spx(metrics::CAPTION))
                                    .text_color(text_secondary())
                                    .child("内置 JetBrains Mono 与 Fira Code，并自动列出本机已安装的等宽字体。"),
                            )
                            .child(mono_chips),
                    )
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
                                            .text_size(spx(13.0))
                                            .text_color(text_primary())
                                            .child("字体大小"),
                                    )
                                    .child(
                                        div()
                                            .text_size(spx(metrics::CAPTION))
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
                                    .gap(spx(metrics::GAP))
                                    .child(
                                        div()
                                            .id("settings-font-dec")
                                            .px(spx(10.0))
                                            .py(spx(4.0))
                                            .rounded(spx(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(spx(13.0))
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
                                            .w(spx(52.0))
                                            .text_center()
                                            .font_family(metrics::mono_font())
                                            .text_size(spx(metrics::BODY))
                                            .text_color(text_primary())
                                            .child(format!("{cur_fs:.1} px")),
                                    )
                                    .child(
                                        div()
                                            .id("settings-font-inc")
                                            .px(spx(10.0))
                                            .py(spx(4.0))
                                            .rounded(spx(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(spx(13.0))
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
                                            .text_size(spx(13.0))
                                            .text_color(text_primary())
                                            .child("默认心跳保活"),
                                    )
                                    .child(
                                        div()
                                            .text_size(spx(metrics::CAPTION))
                                            .text_color(text_secondary())
                                            .child("定期发送保活包，防止空闲连接被防火墙断开。"),
                                    ),
                            )
                            .child(ka_row),
                    ),
            )
            .child(self.render_paste_settings_card(cx))
            .child(self.render_suggest_settings_card(cx))
            .child(self.render_highlight_settings_card(cx))
    }

    fn render_update_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = crate::backend::update::CURRENT_VERSION;
        let auto = self.prefs.auto_update_check;
        let mut card = div()
            .flex()
            .flex_col()
            .gap(spx(12.0))
            .p(spx(16.0))
            .rounded(spx(10.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .child(format!("版本与更新（当前 v{current}）")),
            )
            .child(setting_row(
                "启动时检查更新",
                "启动时查询 GitHub 上的最新发布版本，有新版本时提示。不会自动下载或安装。",
                setting_toggle_pill(
                    "settings-auto-update",
                    auto,
                    cx.listener(|this, _, _, cx| {
                        this.prefs.auto_update_check = !this.prefs.auto_update_check;
                        this.backend.save_preferences(&this.prefs);
                        cx.notify();
                    }),
                ),
            ))
            .child(setting_row(
                "检查更新",
                "立即查询最新版本。",
                crate::ui::Button::new("settings-check-update", "检查更新")
                    .variant(crate::ui::ButtonVariant::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        "正在检查更新…".clone_into(&mut this.status_line);
                        this.backend.check_for_update(true);
                        cx.notify();
                    })),
            ));
        if let Some(info) = &self.update_available {
            let url = info.url.clone();
            let version = info.version.clone();
            card = card
                .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                .child(
                    div()
                        .text_size(spx(13.0))
                        .text_color(crate::theme::accent())
                        .child(format!("发现新版本 v{}", info.version)),
                )
                .child(setting_row(
                    "下载新版本",
                    "前往发布页下载新版本压缩包，解压后替换旧版本即可，数据不受影响。",
                    div()
                        .flex()
                        .gap(spx(8.0))
                        .child(
                            crate::ui::Button::new("settings-skip-update", "跳过此版本")
                                .variant(crate::ui::ButtonVariant::Ghost)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.prefs.skipped_update_version.clone_from(&version);
                                    this.backend.save_preferences(&this.prefs);
                                    this.update_available = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            crate::ui::Button::new("settings-open-release", "前往下载")
                                .variant(crate::ui::ButtonVariant::Primary)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.open_url(&url);
                                })),
                        ),
                ));
        }
        card
    }

    #[allow(clippy::too_many_lines)]
    fn render_highlight_settings_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use lc_protocol::terminal_highlight::HighlightColor;
        fn chip_color(c: HighlightColor) -> gpui::Hsla {
            let idx = match c {
                HighlightColor::Red => 1,
                HighlightColor::Green => 2,
                HighlightColor::Yellow => 3,
                HighlightColor::Blue => 4,
                HighlightColor::Magenta => 5,
                HighlightColor::Cyan => 6,
            };
            crate::theme::vt_color_to_hsla(vt100::Color::Idx(idx), text_primary().into())
        }
        fn next_color(c: HighlightColor) -> HighlightColor {
            let all = HighlightColor::ALL;
            let i = all.iter().position(|x| *x == c).unwrap_or(0);
            all[(i + 1) % all.len()]
        }

        let enabled = self.prefs.terminal_highlight_enabled;
        let mut card = div()
            .flex()
            .flex_col()
            .gap(spx(12.0))
            .p(spx(16.0))
            .rounded(spx(10.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .child("关键字高亮"),
            )
            .child(setting_row(
                "高亮终端输出",
                "按规则给 ERROR、WARN、IP 等关键字着色。已有颜色的文字和全屏程序（vim、htop）不受影响，只作用于新输出。",
                setting_toggle_pill(
                    "settings-hl-enabled",
                    enabled,
                    cx.listener(|this, _, _, cx| {
                        this.prefs.terminal_highlight_enabled =
                            !this.prefs.terminal_highlight_enabled;
                        this.backend.save_preferences(&this.prefs);
                        this.apply_terminal_highlight();
                        cx.notify();
                    }),
                ),
            ));
        if !enabled {
            return card;
        }

        let mut list = div().flex().flex_col().gap(spx(4.0));
        for (i, rule) in self.prefs.terminal_highlight_rules.iter().enumerate() {
            let color = chip_color(rule.color);
            let on = rule.enabled;
            let mut meta = Vec::new();
            if rule.is_regex {
                meta.push("正则");
            }
            if rule.case_sensitive {
                meta.push("区分大小写");
            }
            if rule.bold {
                meta.push("粗体");
            }
            if rule.background {
                meta.push("背景");
            }
            list = list.child(
                div()
                    .id(("hl-rule", i))
                    .flex()
                    .items_center()
                    .gap(spx(10.0))
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(6.0))
                    .bg(bg_secondary())
                    .when(!on, |d| d.opacity(0.55))
                    .child(
                        div()
                            .id(("hl-color", i))
                            .size(spx(14.0))
                            .flex_shrink_0()
                            .rounded(spx(4.0))
                            .bg(color)
                            .cursor_pointer()
                            .tooltip(crate::ui::make_tooltip("切换颜色"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(r) = this.prefs.terminal_highlight_rules.get_mut(i) {
                                    r.color = next_color(r.color);
                                }
                                this.backend.save_preferences(&this.prefs);
                                this.apply_terminal_highlight();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(6.0))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(spx(12.5))
                                            .text_color(color)
                                            .when(rule.bold, |d| {
                                                d.font_weight(gpui::FontWeight::BOLD)
                                            })
                                            .child(rule.name.clone()),
                                    )
                                    .when(!meta.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(spx(10.5))
                                                .text_color(text_secondary())
                                                .child(meta.join(" · ")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(metrics::mono_font())
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .child(rule.pattern.clone()),
                            ),
                    )
                    .child(setting_toggle_pill(
                        ("hl-toggle", i),
                        on,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(r) = this.prefs.terminal_highlight_rules.get_mut(i) {
                                r.enabled = !r.enabled;
                            }
                            this.backend.save_preferences(&this.prefs);
                            this.apply_terminal_highlight();
                            cx.notify();
                        }),
                    ))
                    .when(!rule.builtin, |d| {
                        d.child(
                            div()
                                .id(("hl-del", i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(22.0))
                                .rounded(spx(5.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()))
                                .tooltip(crate::ui::make_tooltip("删除规则"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.prefs.terminal_highlight_rules.len() {
                                        this.prefs.terminal_highlight_rules.remove(i);
                                    }
                                    this.backend.save_preferences(&this.prefs);
                                    this.apply_terminal_highlight();
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/trash.svg")
                                        .size(spx(12.0))
                                        .text_color(danger()),
                                ),
                        )
                    }),
            );
        }
        card = card.child(list);

        // Add-rule row: pattern, regex toggle, color, add.
        let draft_color = self.term.hl_color;
        let draft_regex = self.term.hl_regex;
        let mut colors = div().flex().items_center().gap(spx(4.0));
        for c in HighlightColor::ALL {
            let selected = c == draft_color;
            colors = colors.child(
                div()
                    .id(SharedString::from(format!("hl-new-color-{}", c.as_str())))
                    .size(spx(16.0))
                    .rounded(spx(4.0))
                    .bg(chip_color(c))
                    .border_2()
                    .border_color(if selected {
                        gpui::Hsla::from(text_primary())
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.term.hl_color = c;
                        cx.notify();
                    })),
            );
        }
        let at_limit =
            self.prefs.terminal_highlight_rules.len() >= lc_protocol::terminal_highlight::MAX_RULES;
        card = card
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.input_view(InputId::HighlightPattern)),
                    )
                    .child(
                        div()
                            .id("hl-new-regex")
                            .px(spx(8.0))
                            .py(spx(4.0))
                            .rounded(spx(5.0))
                            .border_1()
                            .border_color(if draft_regex {
                                accent()
                            } else {
                                border_color()
                            })
                            .text_size(spx(11.5))
                            .text_color(if draft_regex {
                                accent()
                            } else {
                                text_secondary()
                            })
                            .cursor_pointer()
                            .tooltip(crate::ui::make_tooltip("按正则表达式匹配"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.term.hl_regex = !this.term.hl_regex;
                                this.term.hl_error = None;
                                cx.notify();
                            }))
                            .child(".*"),
                    )
                    .child(colors)
                    .child(
                        crate::ui::Button::new("hl-new-add", "添加")
                            .variant(crate::ui::ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_highlight_rule(window, cx);
                            })),
                    ),
            )
            .when_some(self.term.hl_error.clone(), |d, err| {
                d.child(div().text_size(spx(11.5)).text_color(danger()).child(err))
            })
            .when(at_limit, |d| {
                d.child(
                    div()
                        .text_size(spx(11.5))
                        .text_color(text_secondary())
                        .child("规则已达上限（50 条）。"),
                )
            })
            .child(div().flex().justify_end().child(
                crate::ui::Button::new("hl-reset", "恢复默认规则").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.prefs.terminal_highlight_rules =
                            lc_protocol::terminal_highlight::default_rules();
                        this.backend.save_preferences(&this.prefs);
                        this.apply_terminal_highlight();
                        "已恢复默认高亮规则".clone_into(&mut this.status_line);
                        cx.notify();
                    },
                )),
            ));
        card
    }

    pub(crate) fn add_highlight_rule(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let pattern = self.term.hl_draft.trim().to_owned();
        if let Some(err) = crate::terminal_highlight::validate_pattern(&pattern, self.term.hl_regex)
        {
            self.term.hl_error = Some(err);
            cx.notify();
            return;
        }
        if self.prefs.terminal_highlight_rules.len() >= lc_protocol::terminal_highlight::MAX_RULES {
            return;
        }
        let name: String = pattern
            .chars()
            .take(lc_protocol::terminal_highlight::MAX_NAME_LEN)
            .collect();
        self.prefs.terminal_highlight_rules.push(
            lc_protocol::terminal_highlight::TerminalHighlightRule {
                id: format!("rule-{}", uuid::Uuid::new_v4()),
                name,
                pattern,
                is_regex: self.term.hl_regex,
                case_sensitive: false,
                color: self.term.hl_color,
                bold: true,
                background: false,
                override_color: false,
                enabled: true,
                builtin: false,
            },
        );
        self.backend.save_preferences(&self.prefs);
        self.apply_terminal_highlight();
        self.term.hl_draft.clear();
        self.term.hl_error = None;
        self.set_input_value(InputId::HighlightPattern, "", cx);
        self.blur_inputs(window, cx);
        cx.notify();
    }

    fn render_suggest_settings_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.prefs.terminal_command_suggest;
        div()
            .flex()
            .flex_col()
            .gap(spx(12.0))
            .p(spx(16.0))
            .rounded(spx(10.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .child("命令推荐"),
            )
            .child(setting_row(
                "输入时推荐命令",
                "根据本连接执行成功过的命令、常用参数和目录书签给出候选。↑↓ 选择，Enter 填入，Esc 关闭，Shift+Del 删除一条历史。",
                setting_toggle_pill(
                    "settings-cmd-suggest",
                    enabled,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.prefs.terminal_command_suggest;
                        this.set_command_suggest(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(setting_row(
                "命令历史",
                "只记录在提示符下输入、输出没有报错的命令；以空格开头或含密码、令牌的命令不会记录。",
                crate::ui::Button::new("settings-clear-shell-history", "清空全部历史").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.clear_all_shell_history();
                        "已清空命令历史".clone_into(&mut this.status_line);
                        cx.notify();
                    }),
                ),
            ))
    }
    fn render_paste_settings_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.prefs.terminal_paste_confirm;
        let max_entity = cx.entity().downgrade();
        let max_control = crate::ui::segmented_control(
            crate::backend::settings::PASTE_CONFIRM_MAX_CHARS_OPTIONS
                .into_iter()
                .map(|n| crate::ui::SegmentedOption {
                    id: format!("paste-max-{n}").into(),
                    label: n.to_string().into(),
                    value: n,
                })
                .collect(),
            &self.prefs.terminal_paste_confirm_max_chars,
            move |n, _, cx| {
                let _ = max_entity.update(cx, |app, cx| {
                    app.prefs.terminal_paste_confirm_max_chars = n;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("单行粘贴超过 {n} 个字符时确认");
                    cx.notify();
                });
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(spx(12.0))
            .p(spx(16.0))
            .rounded(spx(10.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(13.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .child("粘贴保护"),
            )
            .child(setting_row(
                "粘贴前确认",
                "多行内容或较长的单行内容粘贴前先确认，并提示高风险命令。超过 64 KB 的内容始终确认。",
                setting_toggle_pill(
                    "settings-paste-confirm",
                    enabled,
                    cx.listener(|this, _, _, cx| {
                        this.prefs.terminal_paste_confirm = !this.prefs.terminal_paste_confirm;
                        this.backend.save_preferences(&this.prefs);
                        cx.notify();
                    }),
                ),
            ))
            .when(enabled, |el| {
                el.child(setting_row(
                    "单行确认阈值",
                    "单行内容超过这个字符数时也需要确认。",
                    max_control,
                ))
            })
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

        let conflict_entity = cx.entity().downgrade();
        let conflict_control = crate::ui::segmented_control(
            [
                ("sftp-cf-ask", "询问", ConflictStrategy::Ask),
                ("sftp-cf-overwrite", "覆盖", ConflictStrategy::Overwrite),
                ("sftp-cf-skip", "跳过", ConflictStrategy::Skip),
                ("sftp-cf-rename", "保留两份", ConflictStrategy::Rename),
            ]
            .into_iter()
            .map(|(id, label, value)| crate::ui::SegmentedOption {
                id: id.into(),
                label: label.into(),
                value,
            })
            .collect(),
            &self.prefs.sftp_conflict_strategy,
            move |value, _, cx| {
                let _ = conflict_entity.update(cx, |app, cx| {
                    app.prefs.sftp_conflict_strategy = value;
                    app.backend.save_preferences(&app.prefs);
                    "已保存 SFTP 冲突策略".clone_into(&mut app.status_line);
                    cx.notify();
                });
            },
        );
        let conc_entity = cx.entity().downgrade();
        let conc_control = crate::ui::segmented_control(
            [1u8, 2, 3, 5]
                .into_iter()
                .map(|n| crate::ui::SegmentedOption {
                    id: format!("sftp-conc-{n}").into(),
                    label: n.to_string().into(),
                    value: n,
                })
                .collect(),
            &self.prefs.sftp_concurrency,
            move |n, _, cx| {
                let _ = conc_entity.update(cx, |app, cx| {
                    app.prefs.sftp_concurrency = n;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存目录传输并发数：{n}");
                    cx.notify();
                });
            },
        );

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("文件传输"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("配置 SFTP 默认下载目录、同名冲突策略与目录传输并发数。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(10.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child("默认下载目录"),
                    )
                    .child(
                        div()
                            .px(spx(10.0))
                            .py(spx(7.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(border_subtle())
                            .font_family(metrics::mono_font())
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .child(dir_display),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(spx(metrics::GAP))
                            .child(
                                div()
                                    .id("settings-pick-download-dir")
                                    .px(spx(12.0))
                                    .py(spx(6.0))
                                    .rounded(spx(metrics::RADIUS))
                                    .bg(accent())
                                    .cursor_pointer()
                                    .text_size(spx(12.0))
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
                                    .px(spx(10.0))
                                    .py(spx(6.0))
                                    .rounded(spx(metrics::RADIUS))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(spx(12.0))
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("传输行为"),
                    )
                    .child(setting_row(
                        "同名文件冲突策略",
                        "上传或下载遇到同名目标文件时的默认处理方式。",
                        conflict_control,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "目录传输并发数",
                        "批量递归传输目录时的同时传输文件数上限。",
                        conc_control,
                    )),
            )
    }

    fn render_settings_database(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page_entity = cx.entity().downgrade();
        let page_control = crate::ui::segmented_control(
            [50u32, 100, 200, 500]
                .into_iter()
                .map(|n| crate::ui::SegmentedOption {
                    id: format!("db-ps-{n}").into(),
                    label: n.to_string().into(),
                    value: n,
                })
                .collect(),
            &self.prefs.db_page_size,
            move |n, _, cx| {
                let _ = page_entity.update(cx, |app, cx| {
                    app.prefs.db_page_size = n;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存默认分页大小：{n}");
                    cx.notify();
                });
            },
        );
        let max_entity = cx.entity().downgrade();
        let max_control = crate::ui::segmented_control(
            [500u32, 1000, 5000, 10_000]
                .into_iter()
                .map(|n| crate::ui::SegmentedOption {
                    id: format!("db-mr-{n}").into(),
                    label: n.to_string().into(),
                    value: n,
                })
                .collect(),
            &self.prefs.db_max_rows,
            move |n, _, cx| {
                let _ = max_entity.update(cx, |app, cx| {
                    app.prefs.db_max_rows = n;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存最大返回行数：{n}");
                    cx.notify();
                });
            },
        );
        let timeout_entity = cx.entity().downgrade();
        let timeout_control = crate::ui::segmented_control(
            [15u32, 30, 60, 120]
                .into_iter()
                .map(|s| crate::ui::SegmentedOption {
                    id: format!("db-to-{s}").into(),
                    label: format!("{s}s").into(),
                    value: s,
                })
                .collect(),
            &self.prefs.db_timeout_secs,
            move |s, _, cx| {
                let _ = timeout_entity.update(cx, |app, cx| {
                    app.prefs.db_timeout_secs = s;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存查询超时：{s}s");
                    cx.notify();
                });
            },
        );
        let confirm_sql = self.prefs.db_confirm_dangerous_sql;

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("数据库"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("配置新建查询标签页与表数据浏览标签页的默认参数。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("查询与浏览默认值"),
                    )
                    .child(setting_row(
                        "默认分页大小",
                        "打开表数据浏览页时的每页行数。",
                        page_control,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "最大返回行数",
                        "新建 SQL 查询标签页单次执行允许返回的最大行数。",
                        max_control,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "查询超时时间",
                        "单条 SQL 执行超时后自动取消。",
                        timeout_control,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "高危 SQL 执行前确认",
                        "执行 DROP、TRUNCATE 或无条件 DELETE/UPDATE 前提示确认。",
                        setting_toggle_pill(
                            "settings-db-confirm-danger",
                            confirm_sql,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.db_confirm_dangerous_sql =
                                    !this.prefs.db_confirm_dangerous_sql;
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    )),
            )
    }

    fn render_settings_network(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ka_entity = cx.entity().downgrade();
        let ka_control = crate::ui::segmented_control(
            [(0u32, "关闭"), (15, "15s"), (30, "30s"), (60, "60s")]
                .into_iter()
                .map(|(secs, label)| crate::ui::SegmentedOption {
                    id: format!("net-ka-{secs}").into(),
                    label: label.into(),
                    value: secs,
                })
                .collect(),
            &self.prefs.keepalive_secs,
            move |secs, _, cx| {
                let _ = ka_entity.update(cx, |app, cx| {
                    app.prefs.keepalive_secs = secs;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = if secs == 0 {
                        "已关闭默认心跳保活".to_owned()
                    } else {
                        format!("已保存默认心跳间隔：{secs}s")
                    };
                    cx.notify();
                });
            },
        );
        let retries_entity = cx.entity().downgrade();
        let retries_control = crate::ui::segmented_control(
            [3u8, 5, 10, 20]
                .into_iter()
                .map(|n| crate::ui::SegmentedOption {
                    id: format!("net-rr-{n}").into(),
                    label: format!("{n} 次").into(),
                    value: n,
                })
                .collect(),
            &self.prefs.auto_reconnect_max_retries,
            move |n, _, cx| {
                let _ = retries_entity.update(cx, |app, cx| {
                    app.prefs.auto_reconnect_max_retries = n;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存自动重连次数上限：{n} 次");
                    cx.notify();
                });
            },
        );
        let mon_interval_entity = cx.entity().downgrade();
        let mon_interval_control = crate::ui::segmented_control(
            [2_000u32, 5_000, 10_000, 30_000]
                .into_iter()
                .map(|ms| crate::ui::SegmentedOption {
                    id: format!("net-mi-{ms}").into(),
                    label: format!("{}s", ms / 1000).into(),
                    value: ms,
                })
                .collect(),
            &self.prefs.monitor_interval_ms,
            move |ms, _, cx| {
                let _ = mon_interval_entity.update(cx, |app, cx| {
                    app.prefs.monitor_interval_ms = ms;
                    app.backend.save_preferences(&app.prefs);
                    app.status_line = format!("已保存监控采样间隔：{}s", ms / 1000);
                    cx.notify();
                });
            },
        );
        let auto_rec = self.prefs.auto_reconnect;
        let mon_on = self.prefs.monitor_enabled;
        let x11_auto = self.prefs.x11_auto_start;
        let custom_exe = (!self.prefs.x11_executable_path.trim().is_empty())
            .then_some(self.prefs.x11_executable_path.as_str());
        let detected_x11 = lc_ssh::detect_x11_executable(custom_exe);
        let x11_status_text = detected_x11.as_ref().map_or_else(
            || "未检测到本地 X11 服务（可安装 VcXsrv / Xming 或手动指定路径）".to_owned(),
            |p| format!("已检测到本地 X11：{}", p.display()),
        );
        let x11_found = detected_x11.is_some();
        let x11_exe_display = if self.prefs.x11_executable_path.trim().is_empty() {
            "自动检测（默认搜索 VcXsrv / Xming）".to_owned()
        } else {
            self.prefs.x11_executable_path.clone()
        };

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("网络"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("配置 SSH 连接保活、断线自动重连与监控采集偏好。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("连接与监控"),
                    )
                    .child(setting_row(
                        "默认心跳保活",
                        "定期发送保活包，防止空闲连接被防火墙断开。",
                        ka_control,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "断线自动重连",
                        "SSH 会话意外中断时自动尝试按退避策略重连。",
                        setting_toggle_pill(
                            "settings-net-autoreconnect",
                            auto_rec,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.auto_reconnect = !this.prefs.auto_reconnect;
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    ))
                    .when(auto_rec, |el| {
                        el.child(setting_row(
                            "自动重连次数上限",
                            "每次断线最多尝试的重连次数，间隔按 2、4、8…秒递增，最长 30 秒。",
                            retries_control,
                        ))
                    })
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "启用服务器资源监控",
                        "打开监控抽屉时采集远端 CPU、内存、磁盘与进程信息。",
                        setting_toggle_pill(
                            "settings-net-monitor",
                            mon_on,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.monitor_enabled = !this.prefs.monitor_enabled;
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    ))
                    .when(mon_on, |el| {
                        el.child(setting_row(
                            "监控采样间隔",
                            "两次采集之间的间隔。修改后在下次打开监控时生效。",
                            mon_interval_control,
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(12.0))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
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
                                    .text_size(spx(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(text_primary())
                                    .child("X11 图形转发"),
                            )
                            .child(crate::ui::badge_pill(
                                if x11_found {
                                    "已就绪"
                                } else {
                                    "未检测到"
                                },
                                if x11_found {
                                    success()
                                } else {
                                    text_secondary()
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::CAPTION))
                            .text_color(if x11_found {
                                success()
                            } else {
                                text_secondary()
                            })
                            .child(x11_status_text),
                    )
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(setting_row(
                        "自动启动本地 X11 服务",
                        "连接启用 X11 转发的主机时，如本地端口未监听则自动启动 VcXsrv / Xming。",
                        setting_toggle_pill(
                            "settings-x11-autostart",
                            x11_auto,
                            cx.listener(|this, _, _, cx| {
                                this.prefs.x11_auto_start = !this.prefs.x11_auto_start;
                                this.backend.save_preferences(&this.prefs);
                                cx.notify();
                            }),
                        ),
                    ))
                    .child(div().h(px(1.0)).w_full().bg(border_subtle()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(8.0))
                            .child(
                                div()
                                    .text_size(spx(13.0))
                                    .text_color(text_primary())
                                    .child("X11 可执行文件路径"),
                            )
                            .child(
                                div()
                                    .px(spx(10.0))
                                    .py(spx(7.0))
                                    .rounded(spx(metrics::RADIUS))
                                    .bg(bg_secondary())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .font_family(metrics::mono_font())
                                    .text_size(spx(12.0))
                                    .text_color(text_primary())
                                    .child(x11_exe_display),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(spx(metrics::GAP))
                                    .child(
                                        div()
                                            .id("settings-pick-x11-exe")
                                            .px(spx(12.0))
                                            .py(spx(6.0))
                                            .rounded(spx(metrics::RADIUS))
                                            .bg(accent())
                                            .cursor_pointer()
                                            .text_size(spx(12.0))
                                            .text_color(accent_text())
                                            .on_click(cx.listener(|_this, _, _, cx| {
                                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                                    files: true,
                                                    directories: false,
                                                    multiple: false,
                                                    prompt: Some(
                                                        "选择 VcXsrv / Xming 可执行文件".into(),
                                                    ),
                                                });
                                                cx.spawn(async move |entity, cx| {
                                                    if let Ok(Ok(Some(mut paths))) = rx.await
                                                        && let Some(exe) = paths.pop()
                                                    {
                                                        let _ = entity.update(cx, |app, cx| {
                                                            app.prefs.x11_executable_path =
                                                                exe.display().to_string();
                                                            app.backend
                                                                .save_preferences(&app.prefs);
                                                            "已更新 X11 可执行文件路径"
                                                                .clone_into(&mut app.status_line);
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            }))
                                            .child("选择程序"),
                                    )
                                    .child(
                                        div()
                                            .id("settings-reset-x11-exe")
                                            .px(spx(10.0))
                                            .py(spx(6.0))
                                            .rounded(spx(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(spx(12.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.prefs.x11_executable_path.clear();
                                                this.backend.save_preferences(&this.prefs);
                                                "已恢复 X11 路径自动检测"
                                                    .clone_into(&mut this.status_line);
                                                cx.notify();
                                            }))
                                            .child("恢复自动检测"),
                                    )
                                    .child(
                                        div()
                                            .id("settings-test-x11")
                                            .px(spx(10.0))
                                            .py(spx(6.0))
                                            .rounded(spx(metrics::RADIUS))
                                            .bg(bg_tertiary())
                                            .hover(|s| s.bg(bg_active_pill()))
                                            .cursor_pointer()
                                            .text_size(spx(12.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                "正在测试内置 X11 服务…"
                                                    .clone_into(&mut this.status_line);
                                                this.backend.test_x11_runtime(
                                                    this.prefs.x11_executable_path.clone(),
                                                );
                                                cx.notify();
                                            }))
                                            .child("测试内置 X11"),
                                    ),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings_host_keys(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(spx(6.0)).pt(spx(6.0));
        if self.known_hosts.is_empty() {
            list = list.child(
                div()
                    .py(spx(24.0))
                    .text_center()
                    .text_size(spx(metrics::BODY))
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
                        .gap(spx(10.0))
                        .px(spx(12.0))
                        .py(spx(9.0))
                        .rounded(spx(7.0))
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
                                        .text_size(spx(metrics::BODY))
                                        .text_color(text_primary())
                                        .child(format!("{}:{}", entry.host, entry.port)),
                                )
                                .child(
                                    div()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(11.0))
                                        .text_color(text_secondary())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(entry.fingerprint.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("known-host-del", i))
                                .px(spx(9.0))
                                .py(spx(4.0))
                                .rounded(spx(5.0))
                                .bg(bg_tertiary())
                                .hover(|s| s.bg(rgb(0x0046_2929)))
                                .cursor_pointer()
                                .text_size(spx(metrics::CAPTION))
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
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(spx(metrics::TITLE)).font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child("主机信任"),
                    )
                    .child(
                        div()
                            .id("known-hosts-refresh")
                            .px(spx(10.0))
                            .py(spx(4.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(spx(12.0))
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
                    .text_size(spx(metrics::BODY))
                    .text_color(text_secondary())
                    .child("首次连接确认后的 SSH 服务器公钥指纹保存在此，若服务器重装系统可在此移除旧指纹。"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(spx(14.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(list),
            )
    }

    fn render_settings_shortcuts() -> impl IntoElement {
        let mut rows = div().flex().flex_col().gap(spx(6.0));
        for &(keys, desc, scope) in SHORTCUTS_LIST {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(12.0))
                    .py(spx(8.0))
                    .rounded(spx(7.0))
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
                                    .text_size(spx(metrics::BODY))
                                    .text_color(text_primary())
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .child(scope),
                            ),
                    )
                    .child(
                        div()
                            .px(spx(8.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_color())
                            .font_family(metrics::mono_font())
                            .text_size(spx(metrics::CAPTION))
                            .text_color(accent())
                            .child(keys),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("快捷键"),
            )
            .child(
                div()
                    .text_size(spx(metrics::BODY))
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
            .gap(spx(metrics::INSET))
            .w_full()
            .child(
                div()
                    .text_size(spx(metrics::TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("关于 LiteConnect"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(metrics::GAP))
                    .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(15.0))
                            .text_color(text_primary())
                            .child("LiteConnect v1.0.22"),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::BODY))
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
                            .gap(spx(16.0))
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
            .px(spx(12.0))
            .py(spx(8.0))
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child(label),
            )
            .child(
                div()
                    .font_family(metrics::mono_font())
                    .text_size(spx(14.0))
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
            .w(spx(270.0))
            .p(spx(14.0))
            .flex()
            .flex_col()
            .gap(spx(10.0))
            .rounded(spx(10.0))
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
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child("应用资源"),
                    )
                    .child(
                        div()
                            .id("res-popup-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(20.0))
                            .rounded(spx(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_resources_popup = false;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(11.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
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
            .px(spx(8.0))
            .py(spx(5.0))
            .rounded(spx(metrics::RADIUS))
            .bg(bg_secondary())
            .child(
                div()
                    .text_size(spx(metrics::CAPTION))
                    .text_color(text_secondary())
                    .child(label),
            )
            .child(
                div()
                    .font_family(metrics::mono_font())
                    .text_size(spx(metrics::CAPTION))
                    .text_color(text_primary())
                    .child(value),
            )
    }

    pub(crate) fn render_shortcuts_overlay(cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("shortcut-scroll")
            .flex()
            .flex_col()
            .max_h(spx(460.0))
            .overflow_y_scroll()
            .gap(spx(6.0));
        for &(keys, desc, scope) in SHORTCUTS_LIST {
            list = list.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(metrics::RADIUS))
                    .bg(bg_secondary())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(metrics::GAP))
                            .child(
                                div()
                                    .text_size(spx(12.0))
                                    .text_color(text_primary())
                                    .child(desc),
                            )
                            .child(
                                div()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .child(scope),
                            ),
                    )
                    .child(
                        div()
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.0))
                            .text_color(accent())
                            .child(keys),
                    ),
            );
        }

        div()
            .id("shortcuts-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08a0))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_shortcuts = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(spx(560.0))
                    .max_w_full()
                    .max_h_full()
                    .p(spx(18.0))
                    .gap(spx(metrics::INSET))
                    .rounded(spx(12.0))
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
                                    .text_size(spx(15.0))
                                    .text_color(text_primary())
                                    .child("快捷键"),
                            )
                            .child(
                                div()
                                    .id("shortcuts-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(22.0))
                                    .rounded(spx(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_shortcuts = false;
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
            .max_h(spx(340.0))
            .gap(spx(4.0))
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
                    .px(spx(10.0))
                    .py(spx(7.0))
                    .rounded(spx(metrics::RADIUS))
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
                            .gap(spx(metrics::GAP))
                            .child(
                                svg()
                                    .path("icons/terminal.svg")
                                    .size(spx(13.0))
                                    .text_color(accent()),
                            )
                            .child(
                                div()
                                    .text_size(spx(metrics::BODY))
                                    .text_color(text_primary())
                                    .child(conn.profile.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.0))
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
                    .px(spx(10.0))
                    .py(spx(7.0))
                    .rounded(spx(metrics::RADIUS))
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
                            .text_size(spx(metrics::BODY))
                            .text_color(text_primary())
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .child(tag),
                    ),
            );
        }

        div()
            .id("jump-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_start()
            .justify_center()
            .pt(spx(90.0))
            .bg(gpui::rgba(0x0c0a_0890))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.jump_open = false;
                    this.blur_inputs(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(spx(520.0))
                    .p(spx(metrics::INSET))
                    .gap(spx(metrics::GAP))
                    .rounded(spx(12.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg()
                    .child(self.input_view(InputId::JumpSearch))
                    .child(results),
            )
    }
}

fn setting_row(title: &'static str, desc: &'static str, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(spx(16.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(spx(13.0))
                        .text_color(text_primary())
                        .child(title),
                )
                .child(
                    div()
                        .text_size(spx(metrics::CAPTION))
                        .text_color(text_secondary())
                        .child(desc),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

fn setting_toggle_pill(
    id: impl Into<gpui::ElementId>,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .min_w(spx(58.0))
        .px(spx(12.0))
        .py(spx(5.0))
        .rounded(spx(99.0))
        .border_1()
        .border_color(if enabled { accent() } else { border_color() })
        .bg(if enabled {
            gpui::Hsla::from(accent()).alpha(0.16)
        } else {
            gpui::Hsla::from(bg_tertiary())
        })
        .cursor_pointer()
        .hover(|s| s.opacity(0.88))
        .text_size(spx(11.5))
        .font_weight(if enabled {
            gpui::FontWeight::MEDIUM
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(if enabled { accent() } else { text_secondary() })
        .on_click(on_click)
        .child(if enabled { "已开启" } else { "已关闭" })
}
