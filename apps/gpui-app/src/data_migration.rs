//! Electron data migration UI: the one-time "imported from Electron" dialog and the
//! Settings card that re-imports Electron data at the next start.
use crate::app::LiteConnectGpuiApp;
use crate::backend::DataImportReport;
use crate::theme::{bg_panel, bg_secondary, border_subtle, danger, text_primary, text_secondary};
use crate::ui::{Button, ButtonVariant, metrics, spx};
use gpui::{Context, FontWeight, IntoElement, ParentElement, Styled, div};

/// Settings card state: nothing asked, confirming, or scheduled for the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReimportState {
    #[default]
    Idle,
    Confirming,
    Scheduled,
}

fn stat_row(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .py(spx(3.0))
        .child(
            div()
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(label),
        )
        .child(
            div()
                .text_size(spx(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_primary())
                .child(value),
        )
}

impl LiteConnectGpuiApp {
    pub(crate) fn render_import_report_modal(
        report: &DataImportReport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dir = report.from.clone();
        let mut summary = div()
            .flex()
            .flex_col()
            .px(spx(12.0))
            .py(spx(8.0))
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .child(stat_row("SSH 连接", report.connections.to_string()))
            .child(stat_row("连接分组", report.groups.to_string()))
            .child(stat_row("数据库连接", report.db_connections.to_string()))
            .child(stat_row("命令片段", report.snippets.to_string()));
        if report.unreadable_secrets > 0 {
            summary = summary.child(
                div()
                    .pt(spx(6.0))
                    .text_size(spx(11.5))
                    .text_color(danger())
                    .child(format!(
                        "有 {} 个连接的已保存密码或密钥无法解密，连接时需要重新输入。",
                        report.unreadable_secrets
                    )),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(spx(10.0))
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(text_primary())
                    .child(format!(
                        "已从{}复制你的连接、设置、书签和 AI 记录，原数据没有改动。",
                        report.source.label()
                    )),
            )
            .child(summary)
            .child(
                div()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("两个版本的数据从此各自独立。之后在旧版里的改动不会同步过来，建议不再同时使用旧版。需要时可以在「设置 > 应用 > 数据迁移」里重新导入。"),
            );
        if let Some(backup) = &report.backup {
            body = body.child(
                div()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child(format!("导入前的数据已备份到：{}", backup.display())),
            );
        }
        crate::ui::modal_backdrop("import-report-backdrop").child(
            crate::ui::modal_card(
                "import-report-card",
                "import-report-close",
                460.0,
                "欢迎使用新版 LiteConnect",
                cx.listener(|this, _, _, cx| {
                    this.import_report = None;
                    cx.notify();
                }),
            )
            .child(body)
            .child(
                crate::ui::modal_footer()
                    .child(
                        Button::new("import-report-open-dir", "打开旧版数据目录")
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.open_with_system(&dir);
                            })),
                    )
                    .child(
                        Button::new("import-report-ok", "开始使用")
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_report = None;
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    pub(crate) fn render_reimport_confirm_modal(cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::modal_backdrop("reimport-backdrop").child(
            crate::ui::modal_card(
                "reimport-card",
                "reimport-close",
                440.0,
                "从 Electron 版重新导入",
                cx.listener(|this, _, _, cx| {
                    this.reimport = ReimportState::Idle;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0))
                    .text_size(spx(12.5))
                    .text_color(text_primary())
                    .child("下次启动时，用 Electron 版现在的数据替换新版的全部数据（连接、设置、书签、AI 记录等）。")
                    .child(
                        div()
                            .text_color(danger())
                            .child("新版里新增或修改过的内容会被覆盖。"),
                    )
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .text_color(text_secondary())
                            .child("替换前会先把当前数据备份到数据目录，Electron 版的数据不会被改动。"),
                    ),
            )
            .child(
                crate::ui::modal_footer()
                    .child(
                        Button::new("reimport-cancel", "取消")
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reimport = ReimportState::Idle;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("reimport-confirm", "下次启动时导入")
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                match this.backend.request_electron_reimport() {
                                    Ok(_) => {
                                        this.reimport = ReimportState::Scheduled;
                                        "已安排：重新打开 LiteConnect 时导入 Electron 版数据".clone_into(&mut this.status_line);
                                    }
                                    Err(err) => {
                                        this.reimport = ReimportState::Idle;
                                        this.status_line = format!("无法安排重新导入：{err}");
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    /// Settings > App card.
    pub(crate) fn render_data_migration_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.backend.electron_data_dir();
        let desc: String = match &source {
            Some(dir) => format!("Electron 版数据：{}", dir.display()),
            None => "这台电脑上没有找到 Electron 版的数据。".to_owned(),
        };
        let action = match (self.reimport, source.is_some()) {
            (ReimportState::Scheduled, _) => Button::new("reimport-quit", "退出应用")
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|_, _, _, cx| cx.quit()))
                .into_any_element(),
            (_, true) => Button::new("reimport-open", "重新导入…")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reimport = ReimportState::Confirming;
                    cx.notify();
                }))
                .into_any_element(),
            (_, false) => div().into_any_element(),
        };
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
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .child("数据迁移"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(16.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(spx(2.0))
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(spx(13.0)).text_color(text_primary()).child(
                                if self.reimport == ReimportState::Scheduled {
                                    "重新打开 LiteConnect 时会从 Electron 版重新导入"
                                } else {
                                    "从 Electron 版重新导入"
                                },
                            ))
                            .child(
                                div()
                                    .text_size(spx(metrics::CAPTION))
                                    .text_color(text_secondary())
                                    .child(desc),
                            ),
                    )
                    .child(div().flex_shrink_0().child(action)),
            )
    }
}
