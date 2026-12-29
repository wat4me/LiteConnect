use crate::app::{COLOR_TAG_SWATCHES, LiteConnectGpuiApp, SftpEditorModal};
use crate::backend::PendingHostKey;
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_text, bg_secondary, bg_tertiary, border_subtle, danger, text_primary,
    text_secondary, warning,
};
use crate::ui::metrics;
use crate::ui::spx;
use gpui::{Context, div, prelude::*, rgb, svg};
use lc_protocol::SshConnectRequest;

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_editor_modal(
        &self,
        ed: &SftpEditorModal,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sid = ed.session_id.clone();
        let path = ed.path.clone();
        let rev = ed.revision.clone();

        crate::ui::modal_backdrop("sftp-editor-backdrop").child(
            crate::ui::modal_surface("sftp-editor-card", 760.0)
                .h(spx(520.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(13.0))
                                .text_color(text_primary())
                                .child(format!("在线编辑 · {}", ed.path)),
                        )
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(10.5))
                                .text_color(text_secondary())
                                .child(format!(
                                    "SHA-256: {}",
                                    &ed.revision[..ed.revision.len().min(12)]
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .overflow_hidden()
                        .child(self.input_view(InputId::SftpEditor)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(spx(metrics::GAP))
                        .child(
                            crate::ui::Button::new("sftp-editor-close", "关闭").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.sftp.editor = None;
                                    this.blur_inputs(window, cx);
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            crate::ui::Button::new("sftp-editor-save", "安全保存")
                                .variant(crate::ui::ButtonVariant::Primary)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(cur) = &this.sftp.editor {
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
                                })),
                        ),
                ),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_connection_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let modal_title = if self.conn.modal.editing_id.is_some() {
            "编辑 SSH 连接"
        } else {
            "新建 SSH 连接"
        };
        crate::ui::modal_backdrop("ssh-connection-backdrop").child(
            crate::ui::modal_card(
                "ssh-connection-card",
                "ssh-connection-close",
                464.0,
                modal_title,
                cx.listener(|this, _, window, cx| this.dismiss_connection_form(window, cx)),
            )
            .child(crate::ui::form_field(
                "名称",
                self.input_view(InputId::ModalName),
            ))
            .child(crate::ui::form_field(
                "主机",
                self.input_view(InputId::ModalHost),
            ))
            .child(crate::ui::form_field(
                "端口",
                self.input_view(InputId::ModalPort),
            ))
            .child(crate::ui::form_field(
                "用户名",
                self.input_view(InputId::ModalUsername),
            ))
            .child(crate::ui::form_field(
                "密码",
                self.input_view(InputId::ModalPassword),
            ))
            .child(crate::ui::form_field(
                "私钥",
                self.input_view(InputId::ModalPrivateKey),
            ))
            .child({
                let mut grp_row = div()
                    .id("modal-groups-scroll")
                    .max_h(spx(100.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(spx(5.0));
                let none_sel = self.conn.modal.group_id.is_none();
                grp_row = grp_row.child(
                    div()
                        .id("modal-grp-none")
                        .px(spx(8.0))
                        .py(spx(3.0))
                        .rounded(spx(5.0))
                        .cursor_pointer()
                        .text_size(spx(11.0))
                        .bg(if none_sel { accent() } else { bg_tertiary() })
                        .text_color(if none_sel {
                            accent_text()
                        } else {
                            text_secondary()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.conn.modal.group_id = None;
                            cx.notify();
                        }))
                        .child("未分组"),
                );
                for (gi, g) in self.groups.iter().enumerate() {
                    let gid = g.id.clone();
                    let is_sel = self.conn.modal.group_id.as_deref() == Some(g.id.as_str());
                    grp_row = grp_row.child(
                        div()
                            .id(("modal-grp", gi))
                            .px(spx(8.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .text_size(spx(11.0))
                            .bg(if is_sel { accent() } else { bg_tertiary() })
                            .text_color(if is_sel {
                                accent_text()
                            } else {
                                text_secondary()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.conn.modal.group_id = Some(gid.clone());
                                cx.notify();
                            }))
                            .child(g.name.clone()),
                    );
                }
                crate::ui::form_field("分组", grp_row)
            })
            .child({
                let mut swatch_row = div().flex().flex_wrap().items_center().gap(spx(7.0));
                for (ci, &(tag_id, tag_label, hex)) in COLOR_TAG_SWATCHES.iter().enumerate() {
                    let is_sel = self.conn.modal.color_tag == tag_id;
                    swatch_row = swatch_row.child(
                        div()
                            .id(("modal-tag-color", ci))
                            .size(spx(18.0))
                            .rounded_full()
                            .bg(rgb(hex))
                            .border_2()
                            .border_color(if is_sel {
                                text_primary()
                            } else {
                                border_subtle()
                            })
                            .cursor_pointer()
                            .tooltip(crate::ui::make_tooltip(tag_label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                tag_id.clone_into(&mut this.conn.modal.color_tag);
                                cx.notify();
                            })),
                    );
                }
                crate::ui::form_field("颜色标签", swatch_row)
            })
            .child({
                let x11_on = self.conn.modal.x11_forwarding;
                let x11_disp = self.conn.modal.x11_display;
                let mut x11_row = div().flex().flex_wrap().items_center().gap(spx(8.0)).child(
                    div()
                        .id("modal-x11-toggle")
                        .px(spx(10.0))
                        .py(spx(4.0))
                        .rounded(spx(99.0))
                        .border_1()
                        .border_color(if x11_on { accent() } else { border_subtle() })
                        .bg(if x11_on {
                            gpui::Hsla::from(accent()).alpha(0.16)
                        } else {
                            gpui::Hsla::from(bg_tertiary())
                        })
                        .cursor_pointer()
                        .text_size(spx(11.5))
                        .text_color(if x11_on { accent() } else { text_secondary() })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.conn.modal.x11_forwarding = !this.conn.modal.x11_forwarding;
                            cx.notify();
                        }))
                        .child(if x11_on { "已开启" } else { "未开启" }),
                );
                if x11_on {
                    let is_auto = self.conn.modal.x11_mode == lc_protocol::X11Mode::Auto;
                    for (mode, label) in [
                        (lc_protocol::X11Mode::Auto, "自动 (内置)"),
                        (lc_protocol::X11Mode::Custom, "手动"),
                    ] {
                        let sel = self.conn.modal.x11_mode == mode;
                        x11_row = x11_row.child(
                            div()
                                .id(gpui::SharedString::from(format!("modal-x11-mode-{label}")))
                                .px(spx(8.0))
                                .py(spx(3.0))
                                .rounded(spx(5.0))
                                .cursor_pointer()
                                .text_size(spx(11.0))
                                .bg(if sel { accent() } else { bg_tertiary() })
                                .text_color(if sel { accent_text() } else { text_secondary() })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.conn.modal.x11_mode = mode;
                                    cx.notify();
                                }))
                                .child(label),
                        );
                    }
                    if !is_auto {
                        for disp in [0u16, 10u16] {
                            let sel = x11_disp == disp;
                            x11_row = x11_row.child(
                                div()
                                    .id(("modal-x11-disp", usize::from(disp)))
                                    .px(spx(8.0))
                                    .py(spx(3.0))
                                    .rounded(spx(5.0))
                                    .cursor_pointer()
                                    .text_size(spx(11.0))
                                    .bg(if sel { accent() } else { bg_tertiary() })
                                    .text_color(if sel { accent_text() } else { text_secondary() })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conn.modal.x11_display = disp;
                                        cx.notify();
                                    }))
                                    .child(format!(":{disp}")),
                            );
                        }
                    }
                }
                crate::ui::form_field("X11 图形转发", x11_row)
            })
            .child(crate::ui::form_field(
                "备注",
                self.input_view(InputId::ModalNote),
            ))
            .child(
                crate::ui::modal_footer()
                    .child(
                        crate::ui::Button::new("modal-test-conn", "测试连接")
                            .icon("icons/connection-test.svg")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let host = this.conn.modal.host.trim().to_owned();
                                let user = this.conn.modal.username.trim().to_owned();
                                let port = this.conn.modal.port.trim().parse::<u16>().unwrap_or(22);
                                if host.is_empty() || user.is_empty() {
                                    "请先填写主机和用户名".clone_into(&mut this.status_line);
                                } else {
                                    let label = if this.conn.modal.name.trim().is_empty() {
                                        format!("{user}@{host}")
                                    } else {
                                        this.conn.modal.name.trim().to_owned()
                                    };
                                    let pk = this.conn.modal.private_key.trim();
                                    let req = SshConnectRequest {
                                        connection_id: this.conn.modal.editing_id.clone(),
                                        host,
                                        port,
                                        username: user,
                                        password: (!this.conn.modal.password.is_empty())
                                            .then(|| this.conn.modal.password.clone()),
                                        private_key: (!pk.is_empty()).then(|| pk.to_owned()),
                                        passphrase: None,
                                        cols: 80,
                                        rows: 24,
                                        keepalive_interval_secs: Some(0),
                                        connect_timeout_secs: Some(10),
                                        x11_forwarding: None,
                                        x11_mode: None,
                                        x11_host: None,
                                        x11_display: None,
                                        x11_executable: None,
                                        x11_auto_start: None,
                                    };
                                    "正在测试连接…".clone_into(&mut this.status_line);
                                    this.backend.test_connection_params(req, label);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(spx(metrics::GAP))
                            .child(
                                crate::ui::Button::new("modal-cancel", "取消")
                                    .variant(crate::ui::ButtonVariant::Ghost)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dismiss_connection_form(window, cx);
                                    })),
                            )
                            .child(
                                crate::ui::Button::new("modal-save", "保存")
                                    .variant(crate::ui::ButtonVariant::Primary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_new_connection();
                                        cx.notify();
                                    })),
                            ),
                    ),
            ),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_host_key_modal(
        pending: &PendingHostKey,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_mismatch = pending.existing_fingerprint.is_some();
        let pending_trust = pending.clone();

        crate::ui::modal_backdrop("host-key-backdrop").child(
            crate::ui::modal_surface("host-key-card", 480.0)
                .when(is_mismatch, |card| card.border_color(danger()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(metrics::GAP))
                        .child(
                            svg()
                                .path("icons/shield.svg")
                                .size(spx(18.0))
                                .text_color(if is_mismatch { danger() } else { accent() }),
                        )
                        .child(div().text_size(spx(15.0)).text_color(text_primary()).child(
                            if is_mismatch {
                                "警告：远程主机指纹已变更"
                            } else {
                                "首次连接：确认主机指纹"
                            },
                        )),
                )
                .child(
                    div()
                        .text_size(spx(metrics::BODY))
                        .text_color(text_secondary())
                        .child(format!("目标主机：{}:{}", pending.host, pending.port)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .p(spx(10.0))
                        .rounded(spx(7.0))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(border_subtle())
                        .font_family(metrics::mono_font())
                        .text_size(spx(metrics::CAPTION))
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
                        .gap(spx(metrics::GAP))
                        .pt(spx(6.0))
                        .child(crate::ui::Button::new("hk-reject", "拒绝连接").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.pending_host_key = None;
                                "已拒绝未信任主机指纹".clone_into(&mut this.status_line);
                                cx.notify();
                            }),
                        ))
                        .child(
                            crate::ui::Button::new("hk-trust", "信任并继续连接")
                                .variant(crate::ui::ButtonVariant::Primary)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pending_host_key = None;
                                    if let Err(err) = this.backend.trust_host_key(
                                        &pending_trust.host,
                                        pending_trust.port,
                                        &pending_trust.fingerprint,
                                    ) {
                                        this.status_line = format!("保存指纹失败: {err}");
                                    } else if let Some(cid) = &pending_trust.connection_id {
                                        this.backend.connect_for_pane(
                                            cid.clone(),
                                            120,
                                            36,
                                            pending_trust.pane.clone(),
                                        );
                                    } else if let Some(req) = &pending_trust.adhoc_request {
                                        this.backend.connect_adhoc(
                                            req.clone(),
                                            pending_trust.title.clone(),
                                        );
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }
}
