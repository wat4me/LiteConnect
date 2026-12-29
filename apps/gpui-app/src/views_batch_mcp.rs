use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use crate::ui::metrics;
use crate::ui::spx;
use gpui::{ClipboardItem, Context, SharedString, div, prelude::*, px, rgb, svg};

#[derive(Debug, Clone)]
pub struct BatchExecOutput {
    pub host_title: String,
    pub exit_code: Option<u32>,
    pub output: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpClientTab {
    ClaudeCode,
    Codex,
    Cursor,
    GeminiCli,
    Copilot,
    OpenCode,
    Generic,
}

const MCP_CLIENTS: &[(McpClientTab, &str, &str)] = &[
    (McpClientTab::ClaudeCode, "Claude Code", ".mcp.json"),
    (McpClientTab::Codex, "Codex", "~/.codex/config.toml"),
    (McpClientTab::Cursor, "Cursor", "~/.cursor/mcp.json"),
    (
        McpClientTab::GeminiCli,
        "Gemini CLI",
        "~/.gemini/settings.json",
    ),
    (
        McpClientTab::Copilot,
        "GitHub Copilot",
        "~/.copilot/mcp-config.json",
    ),
    (McpClientTab::OpenCode, "OpenCode", "opencode.json"),
    (McpClientTab::Generic, "通用 JSON", ""),
];

fn build_mcp_snippet(tab: McpClientTab, url: &str, token: &str) -> String {
    let endpoint = if url.is_empty() {
        "http://127.0.0.1:18921/mcp"
    } else {
        url
    };
    let bearer = if token.is_empty() {
        "<YOUR_TOKEN>"
    } else {
        token
    };
    match tab {
        McpClientTab::ClaudeCode | McpClientTab::Cursor | McpClientTab::Generic => format!(
            "{{\n  \"mcpServers\": {{\n    \"liteconnect\": {{\n      \"type\": \"http\",\n      \"url\": \"{endpoint}\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {bearer}\"\n      }}\n    }}\n  }}\n}}"
        ),
        McpClientTab::Codex => format!(
            "[mcp_servers.liteconnect]\nurl = \"{endpoint}\"\nbearer_token_env_var = \"LITECONNECT_MCP_TOKEN\"\n# export LITECONNECT_MCP_TOKEN=\"{bearer}\""
        ),
        McpClientTab::GeminiCli => format!(
            "{{\n  \"mcpServers\": {{\n    \"liteconnect\": {{\n      \"httpUrl\": \"{endpoint}\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {bearer}\"\n      }}\n    }}\n  }}\n}}"
        ),
        McpClientTab::Copilot => format!(
            "{{\n  \"servers\": {{\n    \"liteconnect\": {{\n      \"type\": \"http\",\n      \"url\": \"{endpoint}\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {bearer}\"\n      }}\n    }}\n  }}\n}}"
        ),
        McpClientTab::OpenCode => format!(
            "{{\n  \"mcp\": {{\n    \"liteconnect\": {{\n      \"type\": \"remote\",\n      \"url\": \"{endpoint}\",\n      \"headers\": {{\n        \"Authorization\": \"Bearer {bearer}\"\n      }}\n    }}\n  }}\n}}"
        ),
    }
}

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_batch_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut target_list = div().flex().flex_wrap().gap(spx(5.0));
        for (i, sess) in self.sessions.iter().enumerate() {
            let sid = sess.session_id.clone();
            let checked = self.batch_selected_ids.contains(&sid);
            let label = format!("{} #{}", sess.title, sess.tab_number);
            target_list = target_list.child(
                div()
                    .id(("batch-target", i))
                    .px(spx(8.0))
                    .py(spx(3.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .text_size(spx(11.0))
                    .bg(if checked { accent() } else { bg_tertiary() })
                    .text_color(if checked {
                        accent_text()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pos) = this.batch_selected_ids.iter().position(|id| id == &sid)
                        {
                            this.batch_selected_ids.remove(pos);
                        } else {
                            this.batch_selected_ids.push(sid.clone());
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut results_scroll = div()
            .id("batch-results-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(spx(6.0))
            .overflow_y_scroll();

        if self.batch_results.is_empty() {
            results_scroll = results_scroll.child(
                div()
                    .pt(spx(12.0))
                    .text_size(spx(metrics::CAPTION))
                    .text_color(text_secondary())
                    .child("勾选目标会话并输入命令，点击「批量执行」即可并发运行并汇总输出。"),
            );
        } else {
            for res in &self.batch_results {
                let code_txt = res
                    .exit_code
                    .map_or_else(|| "异常".to_owned(), |c| format!("exit {c}"));
                results_scroll = results_scroll.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .p(spx(8.0))
                        .rounded(spx(7.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(if res.ok { border_subtle() } else { danger() })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(spx(metrics::CAPTION))
                                        .text_color(text_primary())
                                        .child(res.host_title.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(10.5))
                                        .text_color(if res.ok { success() } else { danger() })
                                        .child(code_txt),
                                ),
                        )
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(11.0))
                                .text_color(text_secondary())
                                .child(if res.output.trim().is_empty() {
                                    "(无输出)".to_owned()
                                } else {
                                    res.output.clone()
                                }),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(spx(metrics::GAP))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(spx(6.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .child(
                                svg()
                                    .path("icons/batch-command.svg")
                                    .size(spx(14.0))
                                    .text_color(accent()),
                            )
                            .child(
                                div()
                                    .text_size(spx(metrics::BODY))
                                    .text_color(text_primary())
                                    .child("批量命令"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(spx(4.0))
                            .child(
                                div()
                                    .id("batch-select-all")
                                    .px(spx(6.0))
                                    .py(px(2.0))
                                    .rounded(spx(4.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.batch_selected_ids = this
                                            .sessions
                                            .iter()
                                            .map(|s| s.session_id.clone())
                                            .collect();
                                        cx.notify();
                                    }))
                                    .child("全选"),
                            )
                            .child(
                                div()
                                    .id("batch-clear-res")
                                    .px(spx(6.0))
                                    .py(px(2.0))
                                    .rounded(spx(4.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.batch_results.clear();
                                        cx.notify();
                                    }))
                                    .child("清空"),
                            ),
                    ),
            )
            .child(target_list)
            .child(self.input_view(InputId::BatchCommand))
            .child(
                div()
                    .id("batch-run-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(spx(6.0))
                    .rounded(spx(metrics::RADIUS))
                    .bg(accent())
                    .hover(|s| s.bg(accent_hover()))
                    .cursor_pointer()
                    .text_size(spx(12.0))
                    .text_color(accent_text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_batch_command();
                        cx.notify();
                    }))
                    .child(format!("批量执行 ({} 台)", self.batch_selected_ids.len())),
            )
            .child(results_scroll)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_sync_input_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.sync_input_enabled;
        let selected_count = self.sync_target_ids.len();
        let total = self.sessions.len();

        let mut target_chips = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(spx(5.0))
            .pt(spx(5.0));
        for (i, sess) in self.sessions.iter().enumerate() {
            let sid = sess.session_id.clone();
            let checked = self.sync_target_ids.contains(&sid);
            target_chips = target_chips.child(
                div()
                    .id(("sync-chip", i))
                    .px(spx(7.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .text_size(spx(11.0))
                    .bg(if checked { accent() } else { bg_tertiary() })
                    .text_color(if checked {
                        accent_text()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pos) = this.sync_target_ids.iter().position(|id| id == &sid) {
                            this.sync_target_ids.remove(pos);
                            if this.sync_target_ids.len() < 2 {
                                this.sync_input_enabled = false;
                            }
                        } else {
                            this.sync_target_ids.push(sid.clone());
                        }
                        cx.notify();
                    }))
                    .child(format!("{} #{}", sess.title, sess.tab_number)),
            );
        }

        div()
            .flex()
            .flex_col()
            .w_full()
            .px(spx(12.0))
            .py(spx(6.0))
            .bg(if active { rgb(0x0033_241d) } else { bg_panel() })
            .border_b_1()
            .border_color(if active { accent() } else { border_subtle() })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(metrics::GAP))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(7.0))
                            .when(active, |d| {
                                d.child(div().size(spx(7.0)).rounded_full().bg(danger()))
                            })
                            .child(
                                div()
                                    .text_size(spx(12.0))
                                    .text_color(text_primary())
                                    .child("同步输入"),
                            )
                            .child(
                                div()
                                    .px(spx(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(bg_tertiary())
                                    .font_family(metrics::mono_font())
                                    .text_size(spx(10.5))
                                    .text_color(if active { accent() } else { text_secondary() })
                                    .child(format!("{selected_count}/{total}")),
                            )
                            .child(
                                div()
                                    .text_size(spx(11.0))
                                    .text_color(if active { warning() } else { text_secondary() })
                                    .child(if active {
                                        "键盘输入正在实时广播到已选终端"
                                    } else {
                                        "勾选至少 2 个终端后点击「开始同步」"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .child(
                                div()
                                    .id("sync-all-btn")
                                    .px(spx(7.0))
                                    .py(px(2.0))
                                    .rounded(spx(4.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_target_ids = this
                                            .sessions
                                            .iter()
                                            .map(|s| s.session_id.clone())
                                            .collect();
                                        cx.notify();
                                    }))
                                    .child("全选"),
                            )
                            .child(
                                div()
                                    .id("sync-toggle-run")
                                    .px(spx(9.0))
                                    .py(px(2.0))
                                    .rounded(spx(4.0))
                                    .cursor_pointer()
                                    .text_size(spx(11.0))
                                    .bg(if active { rgb(0x0046_2929) } else { accent() })
                                    .text_color(if active { danger() } else { accent_text() })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.sync_input_enabled {
                                            this.sync_input_enabled = false;
                                        } else {
                                            if this.sync_target_ids.len() < 2
                                                && this.sessions.len() >= 2
                                            {
                                                this.sync_target_ids = this
                                                    .sessions
                                                    .iter()
                                                    .map(|s| s.session_id.clone())
                                                    .collect();
                                            }
                                            if this.sync_target_ids.len() >= 2 {
                                                this.sync_input_enabled = true;
                                            } else {
                                                "至少需要 2 个活跃终端才能同步输入"
                                                    .clone_into(&mut this.status_line);
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child(if active {
                                        "停止同步"
                                    } else {
                                        "开始同步"
                                    }),
                            )
                            .child(
                                div()
                                    .id("sync-close-bar")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(20.0))
                                    .rounded(spx(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_input_open = false;
                                        this.sync_input_enabled = false;
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(spx(11.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    ),
            )
            .when(self.sync_input_open, |d| d.child(target_chips))
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_mcp_view_full(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.mcp_status.running;

        let active_client = self.mcp_client_tab;
        let (_, _, client_path) = MCP_CLIENTS
            .iter()
            .find(|(id, _, _)| *id == active_client)
            .copied()
            .unwrap_or((McpClientTab::ClaudeCode, "Claude Code", ".mcp.json"));
        let snippet =
            build_mcp_snippet(active_client, &self.mcp_status.url, &self.mcp_status.token);
        let snippet_copy = snippet.clone();
        let url_copy = self.mcp_status.url.clone();
        let token_copy = self.mcp_status.token.clone();

        let mut client_tabs = div().flex().flex_wrap().gap(spx(5.0));
        for &(cid, label, _) in MCP_CLIENTS {
            let sel = cid == active_client;
            client_tabs = client_tabs.child(
                div()
                    .id(SharedString::from(format!("mcp-cli-{label}")))
                    .px(spx(9.0))
                    .py(spx(4.0))
                    .rounded(spx(metrics::RADIUS))
                    .cursor_pointer()
                    .text_size(spx(metrics::CAPTION))
                    .bg(if sel { bg_active_pill() } else { bg_tertiary() })
                    .border_1()
                    .border_color(if sel { border_color() } else { border_subtle() })
                    .text_color(if sel {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp_client_tab = cid;
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        div()
            .id("mcp-page-scroll")
            .flex()
            .flex_col()
            .size_full()
            .p(spx(24.0))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(spx(840.0))
                    .mx_auto()
                    .gap(spx(14.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(10.0))
                                    .child(
                                        div()
                                            .text_size(spx(18.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(text_primary())
                                            .child("MCP 服务"),
                                    )
                                    .child(
                                        crate::ui::badge_pill(
                                            if running {
                                                format!("运行中 · :{}", self.mcp_status.port)
                                            } else {
                                                "未启动".to_owned()
                                            },
                                            if running { success() } else { text_secondary() },
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(spx(metrics::BODY))
                                    .text_color(text_secondary())
                                    .child("开启本地 HTTP 服务后，外部 AI 客户端可通过鉴权令牌访问当前 SSH 会话与工具。"),
                            ),
                    )
                    // Card 1: Service control + Endpoint/Token copy
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(10.0))
                            .w_full()
                            .p(spx(16.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(10.0))
                            .child(
                                div()
                                    .text_size(spx(12.0))
                                    .text_color(text_secondary())
                                    .child("监听端口"),
                            )
                            .child(div().w(spx(84.0)).child(self.input_view(InputId::McpPort)))
                            .child(
                                div()
                                    .id("mcp-toggle-btn")
                                    .px(spx(14.0))
                                    .py(spx(6.0))
                                    .rounded(spx(7.0))
                                    .bg(if running {
                                        rgb(0x0046_2929)
                                    } else {
                                        accent()
                                    })
                                    .cursor_pointer()
                                    .text_size(spx(metrics::BODY))
                                    .text_color(if running { danger() } else { accent_text() })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let port = this
                                            .mcp_port_draft
                                            .trim()
                                            .parse::<u16>()
                                            .unwrap_or(18_921);
                                        this.backend.toggle_mcp(!running, port);
                                        cx.notify();
                                    }))
                                    .child(if running {
                                        "停止 MCP 服务"
                                    } else {
                                        "启动 MCP 服务"
                                    }),
                            )
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .text_size(spx(12.0))
                                        .text_color(success())
                                        .child("● 运行中"),
                                )
                            }),
                    )
                    .when(running, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spx(metrics::GAP))
                                .px(spx(10.0))
                                .py(spx(6.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(bg_secondary())
                                .child(
                                    div()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(metrics::CAPTION))
                                        .text_color(accent())
                                        .child(format!("Endpoint: {}", self.mcp_status.url)),
                                )
                                .child(
                                    div()
                                        .id("mcp-copy-url")
                                        .flex()
                                        .items_center()
                                        .gap(spx(4.0))
                                        .px(spx(8.0))
                                        .py(spx(3.0))
                                        .rounded(spx(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(spx(11.0))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                url_copy.clone(),
                                            ));
                                            "已复制 Endpoint".clone_into(&mut this.status_line);
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/copy.svg")
                                                .size(spx(11.0))
                                                .text_color(icon_muted()),
                                        )
                                        .child("复制"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spx(metrics::GAP))
                                .px(spx(10.0))
                                .py(spx(6.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(bg_secondary())
                                .child(
                                    div()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(metrics::CAPTION))
                                        .text_color(text_secondary())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(format!("Bearer Token: {}", self.mcp_status.token)),
                                )
                                .child(
                                    div()
                                        .id("mcp-copy-token")
                                        .flex()
                                        .items_center()
                                        .gap(spx(4.0))
                                        .px(spx(8.0))
                                        .py(spx(3.0))
                                        .rounded(spx(5.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(spx(11.0))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                token_copy.clone(),
                                            ));
                                            "已复制 Bearer Token"
                                                .clone_into(&mut this.status_line);
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/copy.svg")
                                                .size(spx(11.0))
                                                .text_color(icon_muted()),
                                        )
                                        .child("复制"),
                                ),
                        )
                    }),
            )
            // Card 2: Client configuration snippets (all 7 original clients from McpView.vue)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(10.0))
                    .w_full()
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
                                    .flex()
                                    .items_center()
                                    .gap(spx(metrics::GAP))
                                    .child(
                                        div()
                                            .text_size(spx(13.5))
                                            .text_color(text_primary())
                                            .child("客户端接入配置"),
                                    )
                                    .when(!client_path.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .font_family(metrics::mono_font())
                                                .text_size(spx(11.0))
                                                .text_color(text_secondary())
                                                .child(client_path),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("mcp-copy-snippet")
                                    .flex()
                                    .items_center()
                                    .gap(spx(4.0))
                                    .px(spx(10.0))
                                    .py(spx(4.0))
                                    .rounded(spx(metrics::RADIUS))
                                    .bg(accent())
                                    .hover(|s| s.bg(accent_hover()))
                                    .cursor_pointer()
                                    .text_size(spx(metrics::CAPTION))
                                    .text_color(accent_text())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            snippet_copy.clone(),
                                        ));
                                        "已复制客户端配置".clone_into(&mut this.status_line);
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/copy.svg")
                                            .size(spx(11.5))
                                            .text_color(accent_text()),
                                    )
                                    .child("复制配置"),
                            ),
                    )
                    .child(client_tabs)
                    .child(
                        div()
                            .p(spx(metrics::INSET))
                            .rounded(spx(8.0))
                            .bg(bg_secondary())
                            .border_1()
                            .border_color(border_subtle())
                            .font_family(metrics::mono_font())
                            .text_size(spx(metrics::CAPTION))
                            .text_color(text_primary())
                            .child(snippet),
                    ),
            )
            // Card 3: Command risk classification summary
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .w_full()
                    .p(spx(14.0))
                    .rounded(spx(10.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child("命令安全策略"),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::CAPTION))
                            .text_color(text_secondary())
                            .child("只读查询命令（如 ls、cat、ps、systemctl status）自动放行；含删除、磁盘写入、管道执行或提权的高危命令（如 rm -rf、dd、curl | sh、chmod -R）将被默认拦截保护。"),
                    ),
            ),
            )
    }
}
