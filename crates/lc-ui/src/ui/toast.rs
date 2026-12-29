use crate::theme::{
    accent, bg_hover, bg_primary, danger, icon_muted, success, text_primary, warning,
};
use crate::ui::metrics;
use crate::ui::metrics::spx;
use gpui::{AnyElement, App, Hsla, MouseButton, Window, div, prelude::*, px, svg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Success,
    Info,
    Warning,
    Error,
}

impl ToastTone {
    pub const fn auto_dismiss_ms(self) -> u64 {
        match self {
            Self::Success | Self::Info => 2_600,
            Self::Warning => 3_500,
            Self::Error => 4_500,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub id: u64,
    pub tone: ToastTone,
    pub message: String,
}

/// Infers whether a `status_line` update should surface as a floating toast, and its tone.
pub fn infer_toast_tone(message: &str) -> Option<ToastTone> {
    let trimmed = message.trim();
    if trimmed.is_empty()
        || trimmed == "就绪"
        || trimmed.starts_with("正在")
        || trimmed.starts_with("已打开")
        || trimmed.starts_with("已切换至")
    {
        return None;
    }

    if ["失败", "错误", "无效", "无法", "拒绝", "异常"]
        .iter()
        .any(|kw| trimmed.contains(kw))
    {
        return Some(ToastTone::Error);
    }

    if [
        "请先",
        "请填写",
        "请输入",
        "请至少",
        "只读",
        "禁止",
        "暂不支持",
        "尚未",
        "未找到",
        "暂无",
        "已取消",
        "已停止",
        "已断开",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
    {
        return Some(ToastTone::Warning);
    }

    if trimmed.starts_with('已')
        || ["成功", "完成", "已启动", "已刷新"]
            .iter()
            .any(|kw| trimmed.contains(kw))
    {
        return Some(ToastTone::Success);
    }

    Some(ToastTone::Info)
}

/// Renders a bottom-right stack of non-blocking floating toast tips.
pub fn render_toast_stack(
    toasts: &[ToastItem],
    on_dismiss: impl Fn(u64, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    if toasts.is_empty() {
        return div().into_any_element();
    }

    let mut stack = div()
        .absolute()
        .bottom(px(34.0))
        .right(px(16.0))
        .flex()
        .flex_col()
        .items_end()
        .gap(spx(6.0));

    for item in toasts {
        let color = match item.tone {
            ToastTone::Success => success(),
            ToastTone::Info => accent(),
            ToastTone::Warning => warning(),
            ToastTone::Error => danger(),
        };
        let icon = match item.tone {
            ToastTone::Success => "icons/check.svg",
            ToastTone::Error => "icons/close.svg",
            ToastTone::Warning | ToastTone::Info => "icons/activity.svg",
        };
        let id = item.id;
        let dismiss_card = on_dismiss.clone();
        let dismiss_btn = on_dismiss.clone();

        stack = stack.child(
            div()
                .id(("global-toast", id))
                .flex()
                .items_center()
                .gap(spx(8.0))
                .max_w(spx(460.0))
                .px(spx(12.0))
                .py(spx(8.0))
                .rounded(spx(metrics::PANEL_RADIUS))
                .bg(bg_primary())
                .border_1()
                .border_color(Hsla::from(color).alpha(0.38))
                .shadow_lg()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    dismiss_card(id, window, cx);
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(18.0))
                        .flex_shrink_0()
                        .rounded(spx(99.0))
                        .bg(Hsla::from(color).alpha(0.14))
                        .child(svg().path(icon).size(spx(11.0)).text_color(color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(spx(12.0))
                        .text_color(text_primary())
                        .child(item.message.clone()),
                )
                .child(
                    div()
                        .id(("global-toast-close", id))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(18.0))
                        .flex_shrink_0()
                        .rounded(spx(4.0))
                        .hover(|s| s.bg(bg_hover()))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            dismiss_btn(id, window, cx);
                        })
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(spx(10.0))
                                .text_color(icon_muted()),
                        ),
                ),
        );
    }

    stack.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_idle_and_progress_messages() {
        assert_eq!(infer_toast_tone(""), None);
        assert_eq!(infer_toast_tone("   "), None);
        assert_eq!(infer_toast_tone("就绪"), None);
        assert_eq!(infer_toast_tone("正在连接数据库…"), None);
        assert_eq!(infer_toast_tone("正在执行 SQL..."), None);
        assert_eq!(infer_toast_tone("已打开独立 AI 会话工作台"), None);
        assert_eq!(infer_toast_tone("已打开数据库管理"), None);
        assert_eq!(infer_toast_tone("已切换至设置"), None);
    }

    #[test]
    fn classifies_success_warning_error_and_info() {
        assert_eq!(
            infer_toast_tone("已保存数据库连接 prod"),
            Some(ToastTone::Success)
        );
        assert_eq!(
            infer_toast_tone("连接成功 · 8.0.32 (12 ms)"),
            Some(ToastTone::Success)
        );
        assert_eq!(
            infer_toast_tone("数据库列表已刷新"),
            Some(ToastTone::Success)
        );

        assert_eq!(
            infer_toast_tone("请先连接一个数据库"),
            Some(ToastTone::Warning)
        );
        assert_eq!(
            infer_toast_tone("只读模式下禁止执行写操作 SQL"),
            Some(ToastTone::Warning)
        );
        assert_eq!(
            infer_toast_tone("已断开数据库连接 prod"),
            Some(ToastTone::Warning)
        );
        assert_eq!(
            infer_toast_tone("已取消执行 SQL 脚本"),
            Some(ToastTone::Warning)
        );

        assert_eq!(
            infer_toast_tone("数据库连接失败: timeout"),
            Some(ToastTone::Error)
        );
        assert_eq!(
            infer_toast_tone("SQL 错误: syntax error"),
            Some(ToastTone::Error)
        );
        assert_eq!(
            infer_toast_tone("无效的数据库连接 JSON 格式"),
            Some(ToastTone::Error)
        );

        assert_eq!(infer_toast_tone("提示：刷新后生效"), Some(ToastTone::Info));
    }
}
