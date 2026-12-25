use crate::app::{ActiveInputField, COLOR_TAG_SWATCHES, LiteConnectGpuiApp, SftpEditorModal};
use crate::backend::PendingHostKey;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, text_primary, text_secondary, warning,
};
use gpui::{Context, SharedString, div, prelude::*, px, rgb, svg};
use lc_protocol::SshConnectRequest;

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sftp_editor_modal(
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
    pub(crate) fn render_connection_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        for (ci, &(tag_id, tag_label, hex)) in COLOR_TAG_SWATCHES.iter().enumerate() {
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
                                    .tooltip(crate::ui::make_tooltip(tag_label))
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
    pub(crate) fn render_host_key_modal(
        pending: &PendingHostKey,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
