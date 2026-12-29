//! AI provider settings dialog: list providers, add/edit/delete, switch the active one.
//! Mirrors the Electron "models and API" page; data lives in `settings.ai.providers`.
use crate::app::LiteConnectGpuiApp;
use crate::backend::ai_providers::{AiProviderConfig, default_base_url};
use crate::inputs::InputId;
use crate::theme::{
    accent, bg_panel, bg_tertiary, border_subtle, danger, text_primary, text_secondary,
};
use crate::ui::{Button, ButtonVariant, metrics, spx};
use gpui::{Context, FontWeight, SharedString, Window, div, prelude::*, px};
use lc_ai::AiProtocol;

/// Provider being added or edited in the dialog.
#[derive(Debug, Clone)]
pub(crate) struct AiProviderDraft {
    pub(crate) is_new: bool,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) protocol: AiProtocol,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) models: Vec<String>,
    pub(crate) new_model: String,
    /// Models returned by "fetch models" that are not in the list yet.
    pub(crate) discovered: Vec<String>,
}

impl AiProviderDraft {
    fn to_config(&self) -> AiProviderConfig {
        AiProviderConfig {
            id: self.id.clone(),
            name: self.name.trim().to_owned(),
            protocol: self.protocol,
            base_url: if self.base_url.trim().is_empty() {
                default_base_url(self.protocol).to_owned()
            } else {
                self.base_url.trim().to_owned()
            },
            api_key: self.api_key.trim().to_owned(),
            models: self.models.clone(),
        }
    }

    fn profile(&self) -> crate::backend::AiProviderProfile {
        let cfg = self.to_config();
        crate::backend::AiProviderProfile {
            protocol: cfg.protocol,
            base_url: cfg.base_url,
            api_key: cfg.api_key,
            model: self.models.first().cloned().unwrap_or_default(),
        }
    }

    pub(crate) fn add_model(&mut self, id: &str) -> bool {
        let id = id.trim();
        if id.is_empty() || self.models.iter().any(|m| m == id) {
            return false;
        }
        self.models.push(id.to_owned());
        self.discovered.retain(|m| m != id);
        true
    }
}

const fn protocol_label(p: AiProtocol) -> &'static str {
    match p {
        AiProtocol::OpenAiChat => "OpenAI 兼容（Chat Completions）",
        AiProtocol::OpenAiResponses => "OpenAI Responses",
        AiProtocol::Anthropic => "Anthropic Messages（Claude）",
    }
}

impl LiteConnectGpuiApp {
    /// Reloads providers and the active profile after a change.
    pub(crate) fn reload_ai_providers(&mut self) {
        let (providers, active) = self.backend.load_ai_providers();
        self.ai.providers = providers;
        self.ai.active_provider_id = active;
        self.ai.provider_groups = self.backend.load_ai_provider_groups();
        self.ai.discovered_models = self.backend.load_ai_configured_models();
    }

    fn begin_provider_edit(&mut self, existing: Option<AiProviderConfig>, cx: &mut Context<Self>) {
        let draft = match existing {
            Some(p) => AiProviderDraft {
                is_new: false,
                id: p.id,
                name: p.name,
                protocol: p.protocol,
                base_url: p.base_url,
                api_key: p.api_key,
                models: p.models,
                new_model: String::new(),
                discovered: Vec::new(),
            },
            None => AiProviderDraft {
                is_new: true,
                id: format!(
                    "provider-{}",
                    &uuid::Uuid::new_v4().simple().to_string()[..8]
                ),
                name: String::new(),
                protocol: AiProtocol::OpenAiChat,
                base_url: default_base_url(AiProtocol::OpenAiChat).to_owned(),
                api_key: String::new(),
                models: Vec::new(),
                new_model: String::new(),
                discovered: Vec::new(),
            },
        };
        self.set_input_value(InputId::AiProviderName, draft.name.clone(), cx);
        self.set_input_value(InputId::AiBaseUrl, draft.base_url.clone(), cx);
        self.set_input_value(InputId::AiApiKey, draft.api_key.clone(), cx);
        self.set_input_value(InputId::AiNewModel, "", cx);
        self.ai.reveal_key = false;
        self.set_input_masked(InputId::AiApiKey, true, cx);
        self.ai.provider_draft = Some(draft);
    }

    pub(crate) fn add_draft_model_from_input(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.ai.provider_draft.as_mut() {
            let id = d.new_model.clone();
            if d.add_model(&id) {
                d.new_model.clear();
                self.set_input_value(InputId::AiNewModel, "", cx);
            }
        }
    }

    fn save_provider_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.ai.provider_draft.clone() else {
            return;
        };
        match self.backend.save_ai_provider(&draft.to_config()) {
            Ok(profile) => {
                self.ai.profile = profile;
                self.reload_ai_providers();
                self.ai.provider_draft = None;
                self.blur_inputs(window, cx);
                self.status_line = format!("已保存供应商 {}", draft.name.trim());
            }
            Err(err) => self.status_line = format!("保存失败：{err}"),
        }
    }

    pub(crate) fn render_ai_settings_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.ai.provider_draft.as_ref();
        let title = match editing {
            Some(d) if d.is_new => "添加供应商",
            Some(_) => "编辑供应商",
            None => "AI 模型与接口",
        };
        let body = match editing {
            Some(d) => self.render_provider_editor(d, cx).into_any_element(),
            None => self.render_provider_list(cx).into_any_element(),
        };
        let footer = if editing.is_some() {
            crate::ui::modal_footer()
                .child(
                    Button::new("ai-prov-back", "返回列表")
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai.provider_draft = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("ai-prov-save", "保存")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_provider_draft(window, cx);
                            cx.notify();
                        })),
                )
        } else {
            crate::ui::modal_footer().child(div()).child(
                Button::new("ai-settings-close", "关闭")
                    .variant(ButtonVariant::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.show_config = false;
                        cx.notify();
                    })),
            )
        };
        crate::ui::modal_backdrop("ai-settings-backdrop").child(
            crate::ui::modal_card(
                "ai-settings-card",
                "ai-settings-x",
                640.0,
                title,
                cx.listener(|this, _, _, cx| {
                    this.ai.provider_draft = None;
                    this.ai.show_config = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("ai-settings-body")
                    .max_h(spx(560.0))
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(footer),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn render_provider_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(spx(8.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(spx(12.0))
                        .text_color(text_secondary())
                        .child("配置可用的模型服务。对话使用“当前”供应商的默认模型，可在输入框上方切换模型。"),
                )
                .child(
                    Button::new("ai-prov-add", "添加供应商")
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.begin_provider_edit(None, cx);
                            cx.notify();
                        })),
                ),
        );
        if self.ai.providers.is_empty() {
            return list.child(
                div()
                    .py(spx(28.0))
                    .flex()
                    .justify_center()
                    .text_size(spx(12.5))
                    .text_color(text_secondary())
                    .child("还没有供应商，点击“添加供应商”开始配置。"),
            );
        }
        for (i, p) in self.ai.providers.iter().enumerate() {
            let is_active = self.ai.active_provider_id.as_deref() == Some(p.id.as_str());
            let meta = if p.models.is_empty() {
                format!("{} · 未添加模型", protocol_label(p.protocol))
            } else {
                format!(
                    "{} · {} 个模型 · 默认 {}",
                    protocol_label(p.protocol),
                    p.models.len(),
                    p.models[0]
                )
            };
            let edit_cfg = p.clone();
            let target_id = p.id.clone();
            let id_delete = p.id.clone();
            let can_activate = !is_active && !p.models.is_empty();
            list = list.child(
                div()
                    .id(("ai-prov-row", i))
                    .flex()
                    .items_center()
                    .gap(spx(10.0))
                    .px(spx(12.0))
                    .py(spx(9.0))
                    .rounded(spx(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(if is_active { accent() } else { border_subtle() })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(6.0))
                                    .child(
                                        div()
                                            .text_size(spx(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(text_primary())
                                            .truncate()
                                            .child(p.name.clone()),
                                    )
                                    .when(is_active, |d| {
                                        d.child(crate::ui::badge_pill("当前", accent()))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .truncate()
                                    .child(meta),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .flex_shrink_0()
                            .when(can_activate, |d| {
                                d.child(
                                    Button::new(("ai-prov-activate", i), "设为当前")
                                        .variant(ButtonVariant::Secondary)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            match this.backend.set_active_ai_provider(&target_id) {
                                                Ok(profile) => {
                                                    this.ai.profile = profile;
                                                    this.reload_ai_providers();
                                                    "已切换 AI 供应商"
                                                        .clone_into(&mut this.status_line);
                                                }
                                                Err(err) => {
                                                    this.status_line = format!("切换失败：{err}");
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new(("ai-prov-edit", i), "编辑")
                                    .variant(ButtonVariant::Ghost)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.begin_provider_edit(Some(edit_cfg.clone()), cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("ai-prov-del", i), "删除")
                                    .variant(ButtonVariant::Danger)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        match this.backend.delete_ai_provider(&id_delete) {
                                            Ok(profile) => {
                                                this.ai.profile = profile;
                                                this.reload_ai_providers();
                                                "已删除供应商".clone_into(&mut this.status_line);
                                            }
                                            Err(err) => {
                                                this.status_line = format!("删除失败：{err}");
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        list
    }

    #[allow(clippy::too_many_lines)]
    fn render_provider_editor(
        &self,
        d: &AiProviderDraft,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut proto_row = div().flex().flex_wrap().gap(spx(6.0));
        for (i, proto) in [
            AiProtocol::OpenAiChat,
            AiProtocol::OpenAiResponses,
            AiProtocol::Anthropic,
        ]
        .into_iter()
        .enumerate()
        {
            let active = d.protocol == proto;
            proto_row = proto_row.child(
                Button::new(("ai-prov-proto", i), protocol_label(proto))
                    .variant(if active {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut new_url = None;
                        if let Some(d) = this.ai.provider_draft.as_mut() {
                            // Swap the default URL only if the user has not customised it.
                            let old_default = default_base_url(d.protocol);
                            if d.base_url.trim().is_empty() || d.base_url.trim() == old_default {
                                default_base_url(proto).clone_into(&mut d.base_url);
                                new_url = Some(d.base_url.clone());
                            }
                            d.protocol = proto;
                        }
                        if let Some(url) = new_url {
                            this.set_input_value(InputId::AiBaseUrl, url, cx);
                        }
                        cx.notify();
                    })),
            );
        }

        let mut models = div().flex().flex_wrap().gap(spx(6.0));
        if d.models.is_empty() {
            models = models.child(
                div()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("还没有模型。可手动输入模型 ID，或点击“拉取模型”。"),
            );
        }
        for (i, m) in d.models.iter().enumerate() {
            let is_default = i == 0;
            let m_default = m.clone();
            let m_remove = m.clone();
            models = models.child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(4.0))
                    .pl(spx(8.0))
                    .pr(spx(4.0))
                    .py(px(3.0))
                    .rounded(spx(6.0))
                    .bg(bg_tertiary())
                    .border_1()
                    .border_color(if is_default {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .child(
                        div()
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.5))
                            .text_color(text_primary())
                            .child(m.clone()),
                    )
                    .child(
                        div()
                            .id(("ai-prov-model-default", i))
                            .px(spx(4.0))
                            .text_size(spx(11.0))
                            .cursor_pointer()
                            .text_color(if is_default {
                                accent()
                            } else {
                                text_secondary()
                            })
                            .tooltip(crate::ui::make_tooltip(if is_default {
                                "默认模型"
                            } else {
                                "设为默认模型"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(d) = this.ai.provider_draft.as_mut()
                                    && let Some(pos) = d.models.iter().position(|x| *x == m_default)
                                {
                                    let v = d.models.remove(pos);
                                    d.models.insert(0, v);
                                }
                                cx.notify();
                            }))
                            .child(if is_default { "★" } else { "☆" }),
                    )
                    .child(
                        div()
                            .id(("ai-prov-model-del", i))
                            .px(spx(4.0))
                            .text_size(spx(11.0))
                            .cursor_pointer()
                            .text_color(text_secondary())
                            .hover(|s| s.text_color(danger()))
                            .tooltip(crate::ui::make_tooltip("移除模型"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(d) = this.ai.provider_draft.as_mut() {
                                    d.models.retain(|x| *x != m_remove);
                                }
                                cx.notify();
                            }))
                            .child("✕"),
                    ),
            );
        }

        let mut discovered = div().flex().flex_wrap().gap(spx(6.0));
        for (i, m) in d.discovered.iter().enumerate() {
            let m_add = m.clone();
            discovered = discovered.child(
                div()
                    .id(("ai-prov-disc", i))
                    .px(spx(8.0))
                    .py(px(3.0))
                    .rounded(spx(6.0))
                    .border_1()
                    .border_color(border_subtle())
                    .cursor_pointer()
                    .hover(|s| s.border_color(accent()))
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(d) = this.ai.provider_draft.as_mut() {
                            d.add_model(&m_add);
                        }
                        cx.notify();
                    }))
                    .child(format!("+ {m}")),
            );
        }

        let section = |label: &'static str| {
            div()
                .pt(spx(4.0))
                .text_size(spx(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_primary())
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .gap(spx(10.0))
            .child(crate::ui::form_field(
                "名称",
                self.input_view(InputId::AiProviderName),
            ))
            .child(section("接口协议"))
            .child(proto_row)
            .child(crate::ui::form_field(
                "Base URL",
                self.input_view(InputId::AiBaseUrl),
            ))
            .child(self.render_ai_api_key_field(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section("模型列表（★ 为默认模型）"))
                    .child(
                        div()
                            .flex()
                            .gap(spx(6.0))
                            .child(
                                Button::new("ai-prov-fetch", "拉取模型")
                                    .variant(ButtonVariant::Secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(d) = &this.ai.provider_draft {
                                            "正在拉取模型列表…".clone_into(&mut this.status_line);
                                            this.backend.discover_ai_models(d.profile());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ai-prov-test", "测试接口")
                                    .variant(ButtonVariant::Secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(d) = &this.ai.provider_draft {
                                            "正在测试接口连通性…".clone_into(&mut this.status_line);
                                            this.backend.test_ai_profile(d.profile());
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(models)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(div().flex_1().child(self.input_view(InputId::AiNewModel)))
                    .child(
                        Button::new("ai-prov-add-model", "添加模型")
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_draft_model_from_input(cx);
                                cx.notify();
                            })),
                    ),
            )
            .when(!d.discovered.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(spx(11.5))
                        .text_color(text_secondary())
                        .child(SharedString::from("拉取到的模型（点击添加）：")),
                )
                .child(discovered)
            })
    }
}
