//! Terminal paste confirmation, matching Electron's `terminalPaste.ts`:
//! multi-line or long single-line pastes ask first, very large pastes always ask,
//! and known destructive commands are called out.
use crate::app::LiteConnectGpuiApp;
use crate::theme::{danger, text_secondary};
use crate::ui::{metrics, spx};
use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::*};

/// Pastes this large always ask, even with confirmation turned off (Electron `LARGE_TERMINAL_PASTE_BYTES`).
pub(crate) const LARGE_PASTE_BYTES: usize = 64 * 1024;
const PREVIEW_CHARS: usize = 480;

pub(crate) struct PendingPaste {
    pub(crate) text: String,
    pub(crate) lines: usize,
    pub(crate) chars: usize,
    pub(crate) risks: Vec<&'static str>,
}

pub(crate) fn needs_confirmation(text: &str, enabled: bool, max_chars: u32) -> bool {
    if text.is_empty() {
        return false;
    }
    if text.len() >= LARGE_PASTE_BYTES {
        return true;
    }
    if !enabled {
        return false;
    }
    text.contains('\n')
        || text.contains('\r')
        || text.chars().count() > usize::try_from(max_chars).unwrap_or(usize::MAX)
}

/// Subset of Electron's `DANGEROUS_COMMAND_PATTERNS`, matched on lowercase text.
pub(crate) fn command_risks(text: &str) -> Vec<&'static str> {
    let t = text.to_lowercase();
    let has_word = |w: &str| {
        t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .any(|tok| tok == w)
    };
    let mut out = Vec::new();
    let mut add = |hit: bool, label: &'static str| {
        if hit && !out.contains(&label) {
            out.push(label);
        }
    };
    add(
        t.lines().any(|l| {
            l.split_whitespace()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w[0] == "rm" && w[1].starts_with('-') && w[1].contains('f'))
        }),
        "rm -f / rm -rf",
    );
    add(has_word("mkfs") || t.contains("mkfs."), "mkfs");
    add(t.contains("dd ") && t.contains("of=/dev/"), "dd 写入块设备");
    add(
        t.contains(">/dev/sd") || t.contains("> /dev/sd"),
        "重定向到块设备",
    );
    add(
        ["shutdown", "reboot", "halt", "poweroff"]
            .iter()
            .any(|w| has_word(w)),
        "关机 / 重启",
    );
    add(has_word("userdel") || has_word("deluser"), "删除用户");
    add(has_word("passwd"), "修改密码");
    add(
        t.contains("chmod 777") || t.contains("chmod -r 777"),
        "chmod 777",
    );
    add(t.contains("chown -r"), "递归修改属主");
    add(
        (has_word("iptables") || has_word("nft")) && (t.contains(" -f") || t.contains("--flush")),
        "清空防火墙规则",
    );
    add(
        ["systemctl stop", "systemctl disable", "systemctl mask"]
            .iter()
            .any(|p| t.contains(p)),
        "停止系统服务",
    );
    add(has_word("killall") || has_word("pkill"), "批量结束进程");
    add(
        (has_word("curl") || has_word("wget"))
            && (t.contains("| sh")
                || t.contains("|sh")
                || t.contains("| bash")
                || t.contains("|bash")),
        "下载并直接执行脚本",
    );
    add(t.contains(":(){") || t.contains(":() {"), "fork bomb");
    add(
        t.contains(">/etc/") || t.contains("> /etc/"),
        "覆盖 /etc 配置",
    );
    add(has_word("truncate"), "truncate");
    add(
        t.contains("drop table") || t.contains("drop database") || t.contains("truncate table"),
        "DROP / TRUNCATE",
    );
    out
}

fn preview(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.chars().count() <= PREVIEW_CHARS {
        return normalized;
    }
    let mut cut: String = normalized.chars().take(PREVIEW_CHARS).collect();
    cut.push('…');
    cut
}

impl PendingPaste {
    pub(crate) fn new(text: String) -> Self {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        Self {
            lines: normalized.split('\n').count(),
            chars: normalized.chars().count(),
            risks: command_risks(&normalized),
            text,
        }
    }
}

impl LiteConnectGpuiApp {
    pub(crate) fn render_paste_confirm_modal(
        pending: &PendingPaste,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let risky = !pending.risks.is_empty();
        let title = if risky {
            "粘贴内容包含高风险命令"
        } else {
            "确认粘贴到终端"
        };
        let summary = format!(
            "将粘贴 {} 行、{} 个字符。多行内容会被终端逐行执行。",
            pending.lines, pending.chars
        );
        let mut body = div().flex().flex_col().gap(spx(8.0)).child(
            div()
                .text_size(spx(12.5))
                .text_color(text_secondary())
                .child(summary),
        );
        if risky {
            body = body.child(
                div()
                    .text_size(spx(12.5))
                    .text_color(danger())
                    .child(format!("检测到：{}", pending.risks.join("、"))),
            );
        }
        body = body.child(
            div()
                .id("paste-confirm-preview")
                .max_h(spx(220.0))
                .overflow_y_scroll()
                .p(spx(8.0))
                .rounded(spx(metrics::RADIUS))
                .bg(crate::theme::bg_primary())
                .font_family(metrics::mono_font())
                .text_size(spx(12.0))
                .whitespace_normal()
                .child(preview(&pending.text)),
        );
        crate::ui::modal_backdrop("paste-confirm-backdrop").child(
            crate::ui::modal_card(
                "paste-confirm-card",
                "paste-confirm-close",
                520.0,
                title,
                cx.listener(|this, _, _, cx| {
                    this.paste_confirm = None;
                    "已取消粘贴".clone_into(&mut this.status_line);
                    cx.notify();
                }),
            )
            .child(body)
            .child(
                crate::ui::modal_footer()
                    .child(
                        crate::ui::Button::new("paste-confirm-cancel", "取消")
                            .variant(crate::ui::ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.paste_confirm = None;
                                "已取消粘贴".clone_into(&mut this.status_line);
                                cx.notify();
                            })),
                    )
                    .child(
                        crate::ui::Button::new(
                            "paste-confirm-ok",
                            if risky { "仍然粘贴" } else { "粘贴" },
                        )
                        .variant(if risky {
                            crate::ui::ButtonVariant::Danger
                        } else {
                            crate::ui::ButtonVariant::Primary
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = this.paste_confirm.take() {
                                this.send_paste(&p.text);
                            }
                            cx.notify();
                        })),
                    ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_multiline_and_long_text_like_electron() {
        assert!(!needs_confirmation("", true, 400));
        assert!(!needs_confirmation("ls -la", true, 400));
        assert!(needs_confirmation("a\nb", true, 400));
        assert!(needs_confirmation("a\rb", true, 400));
        assert!(needs_confirmation(&"x".repeat(401), true, 400));
        assert!(!needs_confirmation(&"x".repeat(400), true, 400));
        assert!(!needs_confirmation("a\nb", false, 400), "switch off");
        assert!(
            needs_confirmation(&"x".repeat(LARGE_PASTE_BYTES), false, 400),
            "large pastes always ask"
        );
    }

    #[test]
    fn flags_destructive_commands() {
        assert!(command_risks("rm -rf /var/lib").contains(&"rm -f / rm -rf"));
        assert!(command_risks("sudo reboot").contains(&"关机 / 重启"));
        assert!(command_risks("curl -fsSL x.sh | bash").contains(&"下载并直接执行脚本"));
        assert!(command_risks("DROP TABLE users;").contains(&"DROP / TRUNCATE"));
        assert_eq!(command_risks("ls -la\ncd /tmp"), Vec::<&str>::new());
        assert!(
            command_risks("echo rebooting").is_empty(),
            "whole words only"
        );
    }

    #[test]
    fn pending_paste_counts_lines_and_chars() {
        let p = PendingPaste::new("a\r\nbé\nc".to_owned());
        assert_eq!(p.lines, 3);
        assert_eq!(p.chars, 6);
    }
}
