use crate::ui::spx;
use super::{
    DbCellContextMenu, DbConfirmDropModal, DbCreateDbModal, DbDangerousSqlModal, DbModalTab,
    DbNavContextMenu, DbTablePanel, DropTargetKind, engine_label, is_system_database,
};
use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary,
    border_color, border_subtle, danger, icon_muted, success, text_primary, text_secondary,
};
use crate::ui::{
    Button, ButtonVariant, context_menu, form_field, menu_container, menu_divider, menu_header,
    menu_item, metrics, modal_backdrop, modal_card, modal_footer,
};
use gpui::{ClipboardItem, Context, Point, Size, div, prelude::*, px, rgb, svg};
use lc_db::sql_util::{quote_mysql_ident, quote_pg_ident, split_pg_table};
use lc_db::{DbColumnFilter, DbConnectionConfig, DbDropTarget, DbEngine};

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_db_connection_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let m = &self.db_ui.modal;
        let is_editing = m.editing_id.is_some();
        let title = if is_editing {
            "连接设置"
        } else {
            "新建数据库连接"
        };
        let eng_color = match m.engine {
            DbEngine::Mysql => rgb(0x00d9_7706),
            DbEngine::Postgres => rgb(0x0025_63eb),
            DbEngine::Oracle => rgb(0x00dc_2626),
        };

        let mut eng_row = div().flex().gap(spx(6.0));
        for (eng, label, port_str, user_str) in [
            (DbEngine::Mysql, "MySQL", "3306", "root"),
            (DbEngine::Postgres, "PostgreSQL", "5432", "postgres"),
            (DbEngine::Oracle, "Oracle", "1521", "system"),
        ] {
            let active = m.engine == eng;
            eng_row = eng_row.child(
                div()
                    .id(gpui::SharedString::from(format!("db-eng-{label}")))
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(spx(30.0))
                    .rounded(spx(metrics::RADIUS))
                    .border_1()
                    .border_color(if active {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .bg(if active {
                        bg_active_pill()
                    } else {
                        bg_primary()
                    })
                    .when(!is_editing, |d| d.cursor_pointer().hover(|s| s.bg(bg_hover())))
                    .when(is_editing && !active, |d| d.opacity(0.45))
                    .text_size(spx(12.0))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .when(!is_editing, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            let prev_eng = this.db_ui.modal.engine;
                            this.db_ui.modal.engine = eng;
                            let cur_port = this.db_ui.modal.port.trim();
                            if cur_port.is_empty()
                                || cur_port == prev_eng.default_port().to_string()
                            {
                                port_str.clone_into(&mut this.db_ui.modal.port);
                                this.set_input_value(InputId::DbModalPort, port_str, cx);
                            }
                            let cur_user = this.db_ui.modal.username.trim();
                            let prev_default_user = match prev_eng {
                                DbEngine::Mysql => "root",
                                DbEngine::Postgres => "postgres",
                                DbEngine::Oracle => "system",
                            };
                            if cur_user.is_empty() || cur_user == prev_default_user {
                                user_str.clone_into(&mut this.db_ui.modal.username);
                                this.set_input_value(InputId::DbModalUser, user_str, cx);
                            }
                            cx.notify();
                        }))
                    })
                    .child(label),
            );
        }

        let driver_bar = div()
            .flex()
            .items_center()
            .gap(spx(14.0))
            .pb(spx(10.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(spx(4.0))
                    .size(spx(60.0))
                    .flex_shrink_0()
                    .rounded(spx(10.0))
                    .bg(gpui::Hsla::from(eng_color).alpha(0.10))
                    .border_1()
                    .border_color(gpui::Hsla::from(eng_color).alpha(0.32))
                    .child(
                        svg()
                            .path("icons/server.svg")
                            .size(spx(22.0))
                            .text_color(eng_color),
                    )
                    .child(
                        div()
                            .text_size(spx(10.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(eng_color)
                            .child(engine_label(m.engine)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(spx(6.0))
                    .child(stacked_field("数据库类型", "", eng_row))
                    .child(stacked_field("连接名称", "", self.input_view(InputId::DbModalName))),
            );

        let mut tab_bar = div()
            .flex()
            .items_center()
            .gap(spx(4.0))
            .border_b_1()
            .border_color(border_subtle());
        for (idx, (tab, label)) in [
            (DbModalTab::Main, "常规"),
            (DbModalTab::Ssh, "SSH 隧道"),
            (DbModalTab::Ssl, "SSL"),
            (DbModalTab::Advanced, "高级"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = m.active_tab == tab;
            tab_bar = tab_bar.child(
                div()
                    .id(("db-modal-tab", idx))
                    .px(spx(12.0))
                    .py(spx(6.0))
                    .border_b_2()
                    .border_color(if active {
                        gpui::Hsla::from(accent())
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .text_size(spx(12.0))
                    .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .hover(|s| s.text_color(text_primary()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.db_ui.modal.active_tab = tab;
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let panel_body = match m.active_tab {
            DbModalTab::Main => self.render_db_modal_main_tab(cx).into_any_element(),
            DbModalTab::Ssh => self.render_db_modal_ssh_tab(cx).into_any_element(),
            DbModalTab::Ssl => self.render_db_modal_ssl_tab(cx).into_any_element(),
            DbModalTab::Advanced => self.render_db_modal_advanced_tab(cx).into_any_element(),
        };

        let test_banner = m.test_hint.as_ref().map(|(msg, ok)| {
            let color = if *ok { success() } else { danger() };
            div()
                .px(spx(10.0))
                .py(spx(7.0))
                .rounded(spx(6.0))
                .bg(gpui::Hsla::from(color).alpha(0.10))
                .border_1()
                .border_color(gpui::Hsla::from(color).alpha(0.32))
                .text_size(spx(11.5))
                .text_color(color)
                .child(msg.clone())
        });

        modal_backdrop("db-conn-modal-backdrop").child(
            modal_card(
                "db-connection-card",
                "db-connection-close",
                560.0,
                title,
                cx.listener(|this, _, window, cx| this.dismiss_connection_form(window, cx)),
            )
            .child(driver_bar)
            .child(tab_bar)
            .child(
                div()
                    .id("db-modal-body-scroll")
                    .flex()
                    .flex_col()
                    .max_h(spx(490.0))
                    .gap(spx(8.0))
                    .overflow_y_scroll()
                    .child(panel_body),
            )
            .when_some(test_banner, gpui::ParentElement::child)
            .child(self.render_db_modal_footer(cx)),
        )
    }

    fn render_db_modal_main_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let m = &self.db_ui.modal;
        let show_pw = m.show_password;
        let host_hint = if m.ssh_connection_id.is_some() {
            "SSH 内网地址"
        } else {
            ""
        };
        let db_opt_label = match m.engine {
            DbEngine::Oracle => "服务名 / 描述符",
            DbEngine::Mysql | DbEngine::Postgres => "数据库",
        };
        let db_opt_hint = match m.engine {
            DbEngine::Postgres => "可选，默认 postgres",
            DbEngine::Oracle => "可选，Service Name 或 Easy Connect",
            DbEngine::Mysql => "可选",
        };
        let url_preview = self.db_modal_url_preview();

        div()
            .flex()
            .flex_col()
            .gap(spx(8.0))
            .child(
                modal_section("服务器")
                    .child(
                        div()
                            .flex()
                            .gap(spx(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(stacked_field(
                                        "主机",
                                        host_hint,
                                        self.input_view(InputId::DbModalHost),
                                    )),
                            )
                            .child(
                                div()
                                    .w(spx(110.0))
                                    .flex_shrink_0()
                                    .child(stacked_field(
                                        "端口",
                                        "",
                                        self.input_view(InputId::DbModalPort),
                                    )),
                            ),
                    )
                    .child(stacked_field(
                        db_opt_label,
                        db_opt_hint,
                        self.input_view(InputId::DbModalDatabase),
                    ))
                    .child(stacked_field(
                        "分组",
                        "可选",
                        self.input_view(InputId::DbModalGroup),
                    )),
            )
            .child(
                modal_section("身份验证")
                    .child(stacked_field(
                        "用户名",
                        "",
                        self.input_view(InputId::DbModalUser),
                    ))
                    .child(stacked_field(
                        "密码",
                        "",
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.input_view(InputId::DbModalPassword)),
                            )
                            .child(
                                div()
                                    .id("db-modal-pw-toggle")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(spx(metrics::CONTROL))
                                    .px(spx(12.0))
                                    .flex_shrink_0()
                                    .rounded(spx(metrics::RADIUS))
                                    .bg(bg_primary())
                                    .border_1()
                                    .border_color(border_subtle())
                                    .hover(|s| s.bg(bg_hover()))
                                    .cursor_pointer()
                                    .text_size(spx(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.db_ui.modal.show_password =
                                            !this.db_ui.modal.show_password;
                                        let masked = !this.db_ui.modal.show_password;
                                        this.set_input_masked(
                                            InputId::DbModalPassword,
                                            masked,
                                            cx,
                                        );
                                        cx.notify();
                                    }))
                                    .child(if show_pw { "隐藏" } else { "显示" }),
                            ),
                    )),
            )
            .child(url_preview_box(url_preview))
    }

    fn render_db_modal_ssh_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected_id = self.db_ui.modal.ssh_connection_id.clone();
        let host = if self.db_ui.modal.host.trim().is_empty() {
            "…"
        } else {
            self.db_ui.modal.host.trim()
        };
        let port = if self.db_ui.modal.port.trim().is_empty() {
            self.db_ui.modal.engine.default_port().to_string()
        } else {
            self.db_ui.modal.port.trim().to_owned()
        };

        let mut list = div().flex().flex_col().gap(spx(5.0));
        let is_direct = selected_id.is_none();
        list = list.child(
            div()
                .id("db-ssh-opt-direct")
                .flex()
                .items_center()
                .gap(spx(8.0))
                .px(spx(10.0))
                .py(spx(8.0))
                .rounded(spx(6.0))
                .bg(if is_direct {
                    bg_active_pill()
                } else {
                    bg_primary()
                })
                .border_1()
                .border_color(if is_direct {
                    accent()
                } else {
                    border_subtle()
                })
                .cursor_pointer()
                .hover(|s| s.bg(bg_hover()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.db_ui.modal.ssh_connection_id = None;
                    cx.notify();
                }))
                .child(radio_dot(is_direct))
                .child(
                    div()
                        .text_size(spx(12.0))
                        .text_color(text_primary())
                        .child("不使用 SSH 隧道（直连）"),
                ),
        );

        let mut selected_ssh_name = None;
        for (i, conn) in self.connections.iter().enumerate() {
            let cid = conn.profile.id.clone();
            let active = selected_id.as_deref() == Some(cid.as_str());
            if active {
                selected_ssh_name = Some(conn.profile.name.clone());
            }
            let summary = format!(
                "{} · {}@{}:{}",
                conn.profile.name,
                conn.profile.username,
                conn.profile.host,
                conn.profile.port
            );
            list = list.child(
                div()
                    .id(("db-ssh-opt", i))
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .px(spx(10.0))
                    .py(spx(8.0))
                    .rounded(spx(6.0))
                    .bg(if active {
                        bg_active_pill()
                    } else {
                        bg_primary()
                    })
                    .border_1()
                    .border_color(if active { accent() } else { border_subtle() })
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.db_ui.modal.ssh_connection_id = Some(cid.clone());
                        cx.notify();
                    }))
                    .child(radio_dot(active))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.5))
                            .text_color(text_primary())
                            .child(summary),
                    ),
            );
        }

        modal_section("SSH 隧道")
            .child(
                div()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("通过已连接的 SSH 会话转发端口以访问内网数据库；使用前请先在 SSH 模块连接对应主机。"),
            )
            .child(list)
            .when_some(selected_ssh_name, |d, name| {
                d.child(
                    div()
                        .text_size(spx(11.5))
                        .text_color(success())
                        .child(format!("将经由 {name} 转发至 {host}:{port}")),
                )
            })
            .when(self.connections.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(spx(11.5))
                        .text_color(text_secondary())
                        .child("当前尚无已保存的 SSH 主机连接。"),
                )
            })
    }

    fn render_db_modal_ssl_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let enabled = self.db_ui.modal.ssl;
        modal_section("SSL / TLS 加密").child(
            div()
                .id("db-ssl-toggle")
                .flex()
                .items_start()
                .gap(spx(10.0))
                .p(spx(10.0))
                .rounded(spx(6.0))
                .bg(bg_primary())
                .border_1()
                .border_color(if enabled { accent() } else { border_subtle() })
                .cursor_pointer()
                .hover(|s| s.bg(bg_hover()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.db_ui.modal.ssl = !this.db_ui.modal.ssl;
                    cx.notify();
                }))
                .child(
                    div()
                        .mt(px(2.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(15.0))
                        .flex_shrink_0()
                        .rounded(spx(4.0))
                        .bg(if enabled {
                            gpui::Hsla::from(accent())
                        } else {
                            gpui::Hsla::from(bg_secondary())
                        })
                        .border_1()
                        .border_color(if enabled { accent() } else { border_color() })
                        .when(enabled, |d| {
                            d.child(
                                svg()
                                    .path("icons/check.svg")
                                    .size(spx(11.0))
                                    .text_color(accent_text()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(3.0))
                        .child(
                            div()
                                .text_size(spx(12.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child("启用 SSL/TLS 加密连接"),
                        )
                        .child(
                            div()
                                .text_size(spx(11.5))
                                .text_color(text_secondary())
                                .child("启用后强制使用 SSL（Required）；关闭时保持默认偏好（Preferred），服务端支持则自动协商加密。"),
                        ),
                ),
        )
    }

    fn render_db_modal_advanced_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hint = self.db_ui.modal.url_import_hint.clone();
        let url_preview = self.db_modal_url_preview();

        div()
            .flex()
            .flex_col()
            .gap(spx(12.0))
            .child(
                modal_section("从连接 URL 导入")
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .text_color(text_secondary())
                            .child("粘贴 mysql:// 或 postgres:// 连接串，自动解析并填入主机、端口、账号、库名与 SSL 配置。"),
                    )
                    .child(self.input_view(InputId::DbModalUrlImport))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(8.0))
                            .child(
                                Button::new("db-url-import-btn", "解析并填入")
                                    .variant(ButtonVariant::Secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_db_modal_url_import(cx);
                                    })),
                            )
                            .when_some(hint, |d, (msg, ok)| {
                                d.child(
                                    div()
                                        .text_size(spx(11.5))
                                        .text_color(if ok { success() } else { danger() })
                                        .child(msg),
                                )
                            }),
                    ),
            )
            .child(url_preview_box(url_preview))
    }

    fn db_modal_url_preview(&self) -> String {
        let m = &self.db_ui.modal;
        let scheme = match m.engine {
            DbEngine::Mysql => "mysql",
            DbEngine::Postgres => "postgres",
            DbEngine::Oracle => "oracle",
        };
        let user = if m.username.trim().is_empty() {
            ""
        } else {
            m.username.trim()
        };
        let host = if m.host.trim().is_empty() {
            "localhost"
        } else {
            m.host.trim()
        };
        let port = if m.port.trim().is_empty() {
            m.engine.default_port().to_string()
        } else {
            m.port.trim().to_owned()
        };
        let db = m.database.trim();
        let auth = if user.is_empty() {
            String::new()
        } else {
            format!("{user}@")
        };
        let path = if db.is_empty() {
            String::new()
        } else {
            format!("/{db}")
        };
        let via = m
            .ssh_connection_id
            .as_deref()
            .and_then(|cid| self.connections.iter().find(|c| c.profile.id == cid))
            .map(|c| format!("  (via SSH {})", c.profile.name))
            .unwrap_or_default();
        format!("{scheme}://{auth}{host}:{port}{path}{via}")
    }

    pub(crate) fn apply_db_modal_url_import(&mut self, cx: &mut Context<Self>) {
        let raw = self.db_ui.modal.url_import.trim().to_owned();
        if raw.is_empty() {
            self.db_ui.modal.url_import_hint =
                Some(("请先粘贴数据库连接 URL".to_owned(), false));
            cx.notify();
            return;
        }
        let Some((scheme, rest)) = raw.split_once("://") else {
            self.db_ui.modal.url_import_hint = Some((
                "URL 格式无效，需要包含 mysql://、postgres:// 或 oracle://".to_owned(),
                false,
            ));
            cx.notify();
            return;
        };
        let engine = match scheme.to_ascii_lowercase().as_str() {
            "mysql" | "mariadb" => DbEngine::Mysql,
            "postgres" | "postgresql" | "pg" => DbEngine::Postgres,
            "oracle" | "oracledb" => DbEngine::Oracle,
            _ => {
                self.db_ui.modal.url_import_hint =
                    Some((format!("暂不支持的协议：{scheme}"), false));
                cx.notify();
                return;
            }
        };
        let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (authority, path) = before_query.split_once('/').unwrap_or((before_query, ""));
        let (userinfo, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
        if !userinfo.is_empty() {
            let (u, p) = userinfo.split_once(':').unwrap_or((userinfo, ""));
            if !u.is_empty() {
                self.db_ui.modal.username = u.to_owned();
            }
            if !p.is_empty() {
                self.db_ui.modal.password = p.to_owned();
            }
        }
        let (host, port) = if let Some((h, p)) = hostport.rsplit_once(':') {
            (h, Some(p))
        } else {
            (hostport, None)
        };
        if self.db_ui.modal.editing_id.is_none() {
            self.db_ui.modal.engine = engine;
        }
        if !host.trim().is_empty() {
            self.db_ui.modal.host = host.trim().to_owned();
        }
        self.db_ui.modal.port = port
            .filter(|p| !p.trim().is_empty())
            .map_or_else(|| engine.default_port().to_string(), |p| p.trim().to_owned());
        if !path.trim().is_empty() {
            self.db_ui.modal.database = path.trim().to_owned();
        }
        if query
            .to_ascii_lowercase()
            .split('&')
            .any(|kv| kv == "ssl=true" || kv == "sslmode=require" || kv == "sslmode=verify-full")
        {
            self.db_ui.modal.ssl = true;
        }
        self.db_ui.modal.url_import_hint = Some(("已解析并填入连接信息".to_owned(), true));
        self.sync_db_modal_inputs(cx);
        cx.notify();
    }

    fn render_db_modal_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let testing = self.db_ui.modal.testing;
        let test_label = if testing { "测试中…" } else { "测试连接" };
        modal_footer()
            .child(
                Button::new("db-modal-test", test_label)
                    .icon("icons/connection-test.svg")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let m = &mut this.db_ui.modal;
                        m.testing = true;
                        m.test_hint = None;
                        let cfg = DbConnectionConfig {
                            id: m.editing_id.clone().unwrap_or_default(),
                            name: m.name.clone(),
                            engine: m.engine,
                            host: m.host.trim().to_owned(),
                            port: m.port.trim().parse().ok(),
                            username: m.username.trim().to_owned(),
                            password: m.password.clone(),
                            database: (!m.database.trim().is_empty())
                                .then(|| m.database.trim().to_owned()),
                            default_query_database: None,
                            group: (!m.group.trim().is_empty()).then(|| m.group.trim().to_owned()),
                            ssl: Some(m.ssl),
                            ssh_connection_id: m.ssh_connection_id.clone(),
                            updated_at: None,
                        };
                        "正在测试数据库连接…".clone_into(&mut this.status_line);
                        this.backend.test_db_connection(cfg);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(spx(metrics::GAP))
                    .child(
                        Button::new("db-modal-cancel", "取消")
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_connection_form(window, cx);
                            })),
                    )
                    .child(
                        Button::new("db-modal-save", "确定")
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.commit_db_connection_modal();
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(super) fn render_db_create_database_modal(
        &self,
        m: &DbCreateDbModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let title = format!("在 {} 新建数据库 ({})", m.connection_name, engine_label(m.engine));
        modal_backdrop("db-create-db-backdrop").child(
            modal_card(
                "db-create-db-card",
                "db-create-db-close",
                400.0,
                title,
                cx.listener(|this, _, _, cx| {
                    this.db_ui.create_db_modal = None;
                    cx.notify();
                }),
            )
            .child(form_field("数据库名称", self.input_view(InputId::DbCreateDbName)))
            .child(
                modal_footer().child(div()).child(
                    div()
                        .flex()
                        .gap(spx(8.0))
                        .child(
                            Button::new("db-cdb-cancel", "取消")
                                .variant(ButtonVariant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.db_ui.create_db_modal = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("db-cdb-ok", "创建")
                                .variant(ButtonVariant::Primary)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_create_database();
                                    cx.notify();
                                })),
                        ),
                ),
            ),
        )
    }

    pub(super) fn render_db_dangerous_sql_modal(
        &self,
        m: &DbDangerousSqlModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let sql_preview: String = m.sql.chars().take(240).collect();
        let sql_exec = m.sql.clone();
        let is_explain = m.is_explain;
        modal_backdrop("db-danger-backdrop").child(
            modal_card(
                "db-danger-card",
                "db-danger-close",
                460.0,
                "确认执行高危 SQL",
                cx.listener(|this, _, _, cx| {
                    this.db_ui.dangerous_sql_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(danger())
                    .child("检测到 DROP / TRUNCATE / ALTER 或无 WHERE 的 DELETE/UPDATE 语句，是否继续执行？"),
            )
            .child(
                div()
                    .p(spx(8.0))
                    .rounded(spx(6.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_subtle())
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.5))
                    .text_color(text_primary())
                    .child(sql_preview),
            )
            .child(
                modal_footer().child(div()).child(
                    div()
                        .flex()
                        .gap(spx(8.0))
                        .child(
                            Button::new("db-danger-cancel", "取消")
                                .variant(ButtonVariant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.db_ui.dangerous_sql_modal = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("db-danger-ok", "确认执行")
                                .variant(ButtonVariant::Danger)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.db_ui.dangerous_sql_modal = None;
                                    this.execute_sql_dispatch(sql_exec.clone(), is_explain);
                                    cx.notify();
                                })),
                        ),
                ),
            ),
        )
    }

    pub(super) fn render_db_drop_confirm_modal(
        &self,
        m: &DbConfirmDropModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let cid = m.connection_id.clone();
        let label = m.label.clone();
        let target = m.target.clone();
        modal_backdrop("db-drop-backdrop").child(
            modal_card(
                "db-drop-card",
                "db-drop-close",
                420.0,
                format!("确认删除 {label}"),
                cx.listener(|this, _, _, cx| {
                    this.db_ui.drop_confirm_modal = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(danger())
                    .child(m.detail.clone()),
            )
            .child(
                modal_footer().child(div()).child(
                    div()
                        .flex()
                        .gap(spx(8.0))
                        .child(
                            Button::new("db-drop-cancel", "取消")
                                .variant(ButtonVariant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.db_ui.drop_confirm_modal = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("db-drop-confirm", "确认删除")
                                .variant(ButtonVariant::Danger)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.db_ui.drop_confirm_modal = None;
                                    if let Some(live) = this.db_ui.live_sessions.get(&cid) {
                                        let drop_target = match &target {
                                            DropTargetKind::Database { database } => {
                                                DbDropTarget::Database {
                                                    database: database.clone(),
                                                }
                                            }
                                            DropTargetKind::Table { database, table } => {
                                                DbDropTarget::Table {
                                                    database: database.clone(),
                                                    table: table.clone(),
                                                    schema: None,
                                                }
                                            }
                                        };
                                        this.backend.drop_db_object(
                                            cid.clone(),
                                            live.session.session_id.clone(),
                                            drop_target,
                                            label.clone(),
                                        );
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
            ),
        )
    }

    pub(super) fn render_db_conn_switcher_menu(
        &self,
        viewport: Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut card = menu_container("db-conn-switcher-card", 240.0, viewport)
            .child(menu_header("切换在线连接"));
        for (i, (cid, live)) in self.db_ui.live_sessions.iter().enumerate() {
            let cid_sel = cid.clone();
            let label = format!(
                "{} · {}",
                live.session.connection_name,
                engine_label(live.session.engine)
            );
            card = card.child(menu_item(
                ("db-sw-item", i),
                "icons/database.svg",
                label,
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.focused_connection_id = Some(cid_sel.clone());
                    this.db_ui.show_conn_switcher = false;
                    cx.notify();
                }),
            ));
        }
        context_menu(
            "db-conn-switcher-backdrop",
            Point::new(px(140.0), px(72.0)),
            card,
            cx.listener(|this, _, _, cx| {
                this.db_ui.show_conn_switcher = false;
                cx.notify();
            }),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_db_nav_context_menu(
        &self,
        menu: &DbNavContextMenu,
        viewport: Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (pos, card) = match menu {
            DbNavContextMenu::Connection { pos, conn } => {
                let online = self.db_ui.live_sessions.contains_key(&conn.id);
                let cid = conn.id.clone();
                let cid_ref = conn.id.clone();
                let cid_disc = conn.id.clone();
                let cid_del = conn.id.clone();
                let cid_cdb = conn.id.clone();
                let cname = conn.name.clone();
                let eng = conn.engine;
                let host_str = format!("{}:{}", conn.host, conn.resolved_port());
                let cfg_edit = conn.clone();
                let cid_dup = conn.id.clone();

                let mut c = menu_container("db-ctx-conn", 220.0, viewport)
                    .child(menu_header(conn.name.clone()));
                if online {
                    c = c
                        .child(menu_item(
                            "db-mc-newq",
                            "icons/file-code.svg",
                            "新建 SQL 查询",
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.db_ui.nav_menu = None;
                                this.open_db_query_tab(Some(cid.clone()), None, None, cx);
                                cx.notify();
                            }),
                        ))
                        .child(menu_item(
                            "db-mc-createdb",
                            "icons/plus.svg",
                            "新建数据库",
                            false,
                            cx.listener(move |this, _, window, cx| {
                                this.db_ui.nav_menu = None;
                                this.db_ui.create_db_modal = Some(DbCreateDbModal {
                                    connection_id: cid_cdb.clone(),
                                    connection_name: cname.clone(),
                                    engine: eng,
                                    name: String::new(),
                                });
                                this.set_input_value(InputId::DbCreateDbName, "", cx);
                                this.focus_input(InputId::DbCreateDbName, window, cx);
                                cx.notify();
                            }),
                        ))
                        .child(menu_item(
                            "db-mc-refdb",
                            "icons/refresh.svg",
                            "刷新数据库列表",
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.db_ui.nav_menu = None;
                                if let Some(live) = this.db_ui.live_sessions.get(&cid_ref) {
                                    this.backend.refresh_db_databases(
                                        cid_ref.clone(),
                                        live.session.session_id.clone(),
                                    );
                                }
                                cx.notify();
                            }),
                        ))
                        .child(menu_item(
                            "db-mc-disc",
                            "icons/unplug.svg",
                            "断开连接",
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.db_ui.nav_menu = None;
                                this.disconnect_db_connection(&cid_disc);
                                cx.notify();
                            }),
                        ));
                } else {
                    c = c.child(menu_item(
                        "db-mc-conn",
                        "icons/plug.svg",
                        "连接",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.connect_db_by_id(cid.clone());
                            cx.notify();
                        }),
                    ));
                }
                c = c
                    .child(menu_divider())
                    .child(menu_item(
                        "db-mc-edit",
                        "icons/edit.svg",
                        "编辑连接",
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_edit_db_connection_modal(&cfg_edit, window, cx);
                        }),
                    ))
                    .child(menu_item(
                        "db-mc-dup",
                        "icons/copy.svg",
                        "复制连接配置",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            match this.backend.duplicate_db_connection(&cid_dup) {
                                Ok(_) => {
                                    this.db_ui.connections = this.backend.list_db_connections();
                                    "已复制数据库连接配置".clone_into(&mut this.status_line);
                                }
                                Err(err) => {
                                    this.status_line = format!("复制数据库连接失败: {err}");
                                }
                            }
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mc-copyhost",
                        "icons/server.svg",
                        "复制主机地址",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(host_str.clone()));
                            "已复制主机地址".clone_into(&mut this.status_line);
                            cx.notify();
                        }),
                    ))
                    .child(menu_divider())
                    .child(menu_item(
                        "db-mc-del",
                        "icons/trash.svg",
                        "删除连接",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            if this.backend.delete_db_connection(&cid_del).is_ok() {
                                this.db_ui.connections = this.backend.list_db_connections();
                                this.disconnect_db_connection(&cid_del);
                                "已删除数据库连接".clone_into(&mut this.status_line);
                            }
                            cx.notify();
                        }),
                    ));
                (*pos, c)
            }
            DbNavContextMenu::Database {
                pos,
                connection_id,
                database,
            } => {
                let engine = self.db_ui.dialect_of(connection_id);
                let protected = is_system_database(engine, database);
                let is_def =
                    self.db_ui.default_query_db_of(connection_id).as_deref() == Some(database.as_str());
                let cid_q = connection_id.clone();
                let cid_imp = connection_id.clone();
                let cid_reload = connection_id.clone();
                let cid_default = connection_id.clone();
                let cid_drop = connection_id.clone();
                let db_q = database.clone();
                let db_imp = database.clone();
                let db_reload = database.clone();
                let db_default = database.clone();
                let db_copy = database.clone();
                let db_drop = database.clone();
                let db_ct = database.clone();
                let cid_ct = connection_id.clone();

                let mut c = menu_container("db-ctx-db", 224.0, viewport)
                    .child(menu_header(database.clone()))
                    .child(menu_item(
                        "db-md-newq",
                        "icons/file-code.svg",
                        "在此库新建查询",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_query_tab(Some(cid_q.clone()), Some(db_q.clone()), None, cx);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-md-ct",
                        "icons/plus.svg",
                        "新建表 SQL 模板",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            let tpl = "CREATE TABLE new_table (\n  id BIGINT PRIMARY KEY AUTO_INCREMENT,\n  name VARCHAR(128) NOT NULL\n);".to_owned();
                            this.open_db_query_tab(Some(cid_ct.clone()), Some(db_ct.clone()), Some(tpl), cx);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-md-imp",
                        "icons/upload.svg",
                        "导入 SQL 脚本",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.prompt_import_sql_script(cid_imp.clone(), Some(db_imp.clone()), cx);
                        }),
                    ))
                    .child(menu_divider())
                    .child(menu_item(
                        "db-md-def",
                        if is_def { "icons/pin-fill.svg" } else { "icons/pin.svg" },
                        if is_def { "取消默认查询库" } else { "设为默认查询库" },
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            if let Some(mut cfg) = this
                                .db_ui
                                .connections
                                .iter()
                                .find(|c| c.id == cid_default)
                                .cloned()
                            {
                                cfg.default_query_database = (!is_def).then(|| db_default.clone());
                                if this.backend.save_db_connection(&cfg).is_ok() {
                                    this.db_ui.connections = this.backend.list_db_connections();
                                    this.status_line = if is_def {
                                        "已取消默认查询库".to_owned()
                                    } else {
                                        format!("已将 {db_default} 设为默认查询库")
                                    };
                                }
                            }
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-md-ref",
                        "icons/refresh.svg",
                        "刷新表列表",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            if let Some(live) = this.db_ui.live_sessions.get_mut(&cid_reload) {
                                live.loading_dbs.insert(db_reload.clone());
                                let sid = live.session.session_id.clone();
                                this.backend.load_db_tables(cid_reload.clone(), sid, db_reload.clone());
                            }
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-md-copy",
                        "icons/copy.svg",
                        "复制库名",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(db_copy.clone()));
                            "已复制库名".clone_into(&mut this.status_line);
                            cx.notify();
                        }),
                    ));
                if !protected {
                    c = c.child(menu_divider()).child(menu_item(
                        "db-md-drop",
                        "icons/trash.svg",
                        "删除数据库",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.db_ui.drop_confirm_modal = Some(DbConfirmDropModal {
                                connection_id: cid_drop.clone(),
                                label: format!("数据库 {db_drop}"),
                                detail: format!("此操作不可撤销，将永久删除数据库 {db_drop} 及其全部数据！"),
                                target: DropTargetKind::Database {
                                    database: db_drop.clone(),
                                },
                            });
                            cx.notify();
                        }),
                    ));
                }
                (*pos, c)
            }
            DbNavContextMenu::Table {
                pos,
                connection_id,
                database,
                table,
            } => {
                let engine = self.db_ui.dialect_of(connection_id);
                let qualified = qualify_table(engine, database, &table.name);
                let sel_sql = match engine {
                    DbEngine::Oracle => {
                        format!("SELECT * FROM {qualified} FETCH FIRST 100 ROWS ONLY;")
                    }
                    DbEngine::Mysql | DbEngine::Postgres => {
                        format!("SELECT * FROM {qualified} LIMIT 100;")
                    }
                };
                let cnt_sql = format!("SELECT COUNT(*) AS total FROM {qualified};");
                let desc_sql = match engine {
                    DbEngine::Mysql => format!("DESCRIBE {qualified};"),
                    DbEngine::Postgres => {
                        let (s, t) = split_pg_table(&table.name);
                        let qs = lc_db::sql_util::quote_sql_literal_for(engine, s);
                        let qt = lc_db::sql_util::quote_sql_literal_for(engine, t);
                        format!("SELECT column_name, data_type, is_nullable FROM information_schema.columns WHERE table_schema = {qs} AND table_name = {qt};")
                    }
                    DbEngine::Oracle => {
                        let (s, t) = lc_db::sql_util::split_oracle_table(database, &table.name);
                        let qs = lc_db::sql_util::quote_sql_literal_for(engine, s);
                        let qt = lc_db::sql_util::quote_sql_literal_for(engine, t);
                        format!("SELECT column_name, data_type, nullable FROM all_tab_columns WHERE owner = {qs} AND table_name = {qt} ORDER BY column_id;")
                    }
                };
                let cid_d = connection_id.clone();
                let cid_s = connection_id.clone();
                let cid_e = connection_id.clone();
                let cid_sel = connection_id.clone();
                let cid_cnt = connection_id.clone();
                let cid_desc = connection_id.clone();
                let cid_drop = connection_id.clone();
                let db_d = database.clone();
                let db_s = database.clone();
                let db_e = database.clone();
                let db_sel = database.clone();
                let db_cnt = database.clone();
                let db_desc = database.clone();
                let db_drop = database.clone();
                let tbl_d = table.name.clone();
                let tbl_s = table.name.clone();
                let tbl_e = table.name.clone();
                let tbl_c = table.name.clone();
                let tbl_drop = table.name.clone();
                let qual_c = qualified.clone();
                let sel_c = sel_sql.clone();

                let c = menu_container("db-ctx-tbl", 224.0, viewport)
                    .child(menu_header(format!("{database} · {}", table.name)))
                    .child(menu_item(
                        "db-mt-data",
                        "icons/table.svg",
                        "浏览数据",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_table_tab(
                                cid_d.clone(),
                                db_d.clone(),
                                tbl_d.clone(),
                                DbTablePanel::Data,
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-struct",
                        "icons/columns.svg",
                        "查看表结构与索引",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_table_tab(
                                cid_s.clone(),
                                db_s.clone(),
                                tbl_s.clone(),
                                DbTablePanel::Structure,
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-exp",
                        "icons/download.svg",
                        "导出全表 CSV",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.prompt_export_table_csv(
                                cid_e.clone(),
                                db_e.clone(),
                                tbl_e.clone(),
                                lc_db::DbBrowseOptions::default(),
                                cx,
                            );
                        }),
                    ))
                    .child(menu_divider())
                    .child(menu_item(
                        "db-mt-sel",
                        "icons/file-code.svg",
                        "新查询: SELECT * LIMIT 100",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_query_tab(
                                Some(cid_sel.clone()),
                                Some(db_sel.clone()),
                                Some(sel_sql.clone()),
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-cnt",
                        "icons/activity.svg",
                        "新查询: COUNT(*)",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_query_tab(
                                Some(cid_cnt.clone()),
                                Some(db_cnt.clone()),
                                Some(cnt_sql.clone()),
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-desc",
                        "icons/file-text.svg",
                        "新查询: DESCRIBE 列",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.open_db_query_tab(
                                Some(cid_desc.clone()),
                                Some(db_desc.clone()),
                                Some(desc_sql.clone()),
                                cx,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(menu_divider())
                    .child(menu_item(
                        "db-mt-cpname",
                        "icons/copy.svg",
                        "复制表名",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(tbl_c.clone()));
                            "已复制表名".clone_into(&mut this.status_line);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-cpqual",
                        "icons/copy.svg",
                        "复制限定表名",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(qual_c.clone()));
                            "已复制限定表名".clone_into(&mut this.status_line);
                            cx.notify();
                        }),
                    ))
                    .child(menu_item(
                        "db-mt-cpsel",
                        "icons/copy.svg",
                        "复制 SELECT 语句",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(sel_c.clone()));
                            "已复制 SELECT 语句".clone_into(&mut this.status_line);
                            cx.notify();
                        }),
                    ))
                    .child(menu_divider())
                    .child(menu_item(
                        "db-mt-drop",
                        "icons/trash.svg",
                        "删除表",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_menu = None;
                            this.db_ui.drop_confirm_modal = Some(DbConfirmDropModal {
                                connection_id: cid_drop.clone(),
                                label: format!("表 {db_drop}.{tbl_drop}"),
                                detail: format!("此操作不可撤销，将永久删除表 {db_drop}.{tbl_drop} 及其全部数据！"),
                                target: DropTargetKind::Table {
                                    database: db_drop.clone(),
                                    table: tbl_drop.clone(),
                                },
                            });
                            cx.notify();
                        }),
                    ));
                (*pos, c)
            }
        };

        context_menu(
            "db-nav-ctx-backdrop",
            pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.db_ui.nav_menu = None;
                cx.notify();
            }),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_db_cell_context_menu(
        &self,
        menu: &DbCellContextMenu,
        viewport: Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let is_null = menu.value.is_null();
        let val_str = super::format_cell_value(Some(&menu.value));
        let val_copy = val_str.clone();
        let col_eq = menu.column.clone();
        let col_ne = menu.column.clone();
        let col_is_null = menu.column.clone();
        let col_not_null = menu.column.clone();
        let tid_eq = menu.tab_id.clone();
        let tid_ne = menu.tab_id.clone();
        let tid_is_null = menu.tab_id.clone();
        let tid_not_null = menu.tab_id.clone();
        let veq = val_str.clone();
        let vne = val_str.clone();

        let card = menu_container("db-cell-ctx-card", 220.0, viewport)
            .child(menu_header(format!("{} = {}", menu.column, truncate_str(&val_str, 24))))
            .child(menu_item(
                "db-cc-copy",
                "icons/copy.svg",
                "复制单元格值",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.cell_menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(val_copy.clone()));
                    "已复制单元格值".clone_into(&mut this.status_line);
                    cx.notify();
                }),
            ))
            .child(menu_divider())
            .child(menu_item(
                "db-cc-eq",
                "icons/search.svg",
                if is_null { "筛选: IS NULL" } else { "筛选: 等于此值 (=)" },
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.cell_menu = None;
                    let filter = if is_null {
                        DbColumnFilter {
                            column: col_eq.clone(),
                            op: "is_null".to_owned(),
                            value: None,
                        }
                    } else {
                        DbColumnFilter {
                            column: col_eq.clone(),
                            op: "eq".to_owned(),
                            value: Some(veq.clone()),
                        }
                    };
                    apply_quick_filter(this, &tid_eq, filter);
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "db-cc-ne",
                "icons/search.svg",
                if is_null { "筛选: IS NOT NULL" } else { "筛选: 不等于此值 (!=)" },
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.cell_menu = None;
                    let filter = if is_null {
                        DbColumnFilter {
                            column: col_ne.clone(),
                            op: "is_not_null".to_owned(),
                            value: None,
                        }
                    } else {
                        DbColumnFilter {
                            column: col_ne.clone(),
                            op: "ne".to_owned(),
                            value: Some(vne.clone()),
                        }
                    };
                    apply_quick_filter(this, &tid_ne, filter);
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "db-cc-isnull",
                "icons/search.svg",
                "筛选: IS NULL",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.cell_menu = None;
                    apply_quick_filter(
                        this,
                        &tid_is_null,
                        DbColumnFilter {
                            column: col_is_null.clone(),
                            op: "is_null".to_owned(),
                            value: None,
                        },
                    );
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "db-cc-isnotnull",
                "icons/search.svg",
                "筛选: IS NOT NULL",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.cell_menu = None;
                    apply_quick_filter(
                        this,
                        &tid_not_null,
                        DbColumnFilter {
                            column: col_not_null.clone(),
                            op: "is_not_null".to_owned(),
                            value: None,
                        },
                    );
                    cx.notify();
                }),
            ));

        context_menu(
            "db-cell-ctx-backdrop",
            menu.pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.db_ui.cell_menu = None;
                cx.notify();
            }),
        )
    }
}

fn apply_quick_filter(app: &mut LiteConnectGpuiApp, tab_id: &str, filter: DbColumnFilter) {
    if let Some(super::DbTab::Data(d)) = app.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id) {
        d.column_filters.push(filter);
        d.page = 1;
    }
    app.reload_db_data_tab(tab_id);
}

fn qualify_table(engine: DbEngine, database: &str, table: &str) -> String {
    match engine {
        DbEngine::Mysql => format!("{}.{}", quote_mysql_ident(database), quote_mysql_ident(table)),
        DbEngine::Postgres => {
            let (schema, tbl) = split_pg_table(table);
            format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(tbl))
        }
        DbEngine::Oracle => {
            let (owner, tbl) = lc_db::sql_util::split_oracle_table(database, table);
            format!("{}.{}", lc_db::sql_util::quote_oracle_ident(owner), lc_db::sql_util::quote_oracle_ident(tbl))
        }
    }
}

fn stacked_field(
    label: &'static str,
    hint: &'static str,
    control: impl IntoElement,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(spx(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(spx(6.0))
                .child(
                    div()
                        .text_size(spx(11.5))
                        .text_color(text_secondary())
                        .child(label),
                )
                .when(!hint.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(spx(10.5))
                            .text_color(icon_muted())
                            .child(hint),
                    )
                }),
        )
        .child(control)
}

fn modal_section(title: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(spx(8.0))
        .p(spx(10.0))
        .rounded(spx(8.0))
        .bg(bg_panel())
        .border_1()
        .border_color(border_subtle())
        .child(
            div()
                .text_size(spx(11.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(text_primary())
                .child(title),
        )
}

fn url_preview_box(url: String) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(spx(8.0))
        .px(spx(12.0))
        .py(spx(6.0))
        .rounded(spx(7.0))
        .bg(bg_panel())
        .border_1()
        .border_color(border_subtle())
        .child(
            div()
                .flex_shrink_0()
                .text_size(spx(10.5))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(text_secondary())
                .child("URL"),
        )
        .child(
            div()
                .flex_1()
                .truncate()
                .font_family(metrics::mono_font())
                .text_size(spx(11.5))
                .text_color(text_primary())
                .child(url),
        )
}

fn radio_dot(selected: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(spx(14.0))
        .flex_shrink_0()
        .rounded(spx(99.0))
        .border_1()
        .border_color(if selected { accent() } else { border_color() })
        .when(selected, |d| {
            d.child(div().size(spx(7.0)).rounded(spx(99.0)).bg(accent()))
        })
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let prefix: String = s.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}
