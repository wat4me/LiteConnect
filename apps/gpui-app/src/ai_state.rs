//! App-wide AI assistant and workspace state, reached as `app.ai.*` (ARCHITECTURE.md, batch 2).
use crate::app::{AiTaskFloatDrag, AiTaskFloatEdge, AiTextSelection};
use crate::backend::{AiKnowledgeDoc, AiKnowledgeMode, AiProviderProfile, AiToolPermission};
use crate::views_ai::{AiChatBubble, AiThreadSummary};
use lc_protocol::SessionId;
use std::collections::HashMap;

// Independent UI flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct AiState {
    /// Provider being added or edited in the AI settings dialog.
    pub(crate) provider_draft: Option<crate::ai_settings::AiProviderDraft>,
    pub(crate) providers: Vec<crate::backend::ai_providers::AiProviderConfig>,
    pub(crate) active_provider_id: Option<String>,
    /// Text of the selectable blocks rendered this frame, keyed by `(group, order)`.
    pub(crate) sel_registry: std::cell::RefCell<HashMap<(u64, u64), gpui::SharedString>>,
    pub(crate) profile: AiProviderProfile,
    pub(crate) show_config: bool,
    pub(crate) reveal_key: bool,
    pub(crate) confirm_exec_key: Option<String>,
    pub(crate) threads: Vec<AiThreadSummary>,
    pub(crate) active_scope_id: String,
    pub(crate) active_thread_id: String,
    pub(crate) show_archived: bool,
    pub(crate) show_threads: bool,
    pub(crate) show_model_picker: bool,
    pub(crate) discovered_models: Vec<String>,
    pub(crate) provider_groups: Vec<crate::backend::AiProviderGroup>,
    pub(crate) messages: Vec<AiChatBubble>,
    pub(crate) prompt: String,
    pub(crate) active_request_id: Option<String>,
    pub(crate) active_target_cids: std::collections::HashSet<String>,
    pub(crate) active_target_sids: std::collections::HashSet<SessionId>,
    pub(crate) bg_jobs: Vec<lc_mcp::McpJobSummary>,
    pub(crate) task_expanded_jobs: std::collections::HashSet<String>,
    pub(crate) task_job_details: HashMap<String, lc_mcp::McpJobDetail>,
    pub(crate) task_panel_open: bool,
    pub(crate) task_float_x_ratio: f32,
    pub(crate) task_float_y_ratio: f32,
    pub(crate) task_float_tucked: Option<AiTaskFloatEdge>,
    pub(crate) task_float_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub(crate) task_float_drag: Option<AiTaskFloatDrag>,
    pub(crate) text_selection: Option<AiTextSelection>,
    pub(crate) bg_wake_count: u8,
    pub(crate) workspace_open: bool,
    pub(crate) workspace_active: bool,
    pub(crate) workspace_hosts: Vec<String>,
    pub(crate) host_picker_open: bool,
    pub(crate) connected_hosts: HashMap<String, bool>,
    pub(crate) tool_permission: AiToolPermission,
    pub(crate) knowledge_open: bool,
    pub(crate) knowledge_host_id: Option<String>,
    pub(crate) knowledge_mode: AiKnowledgeMode,
    pub(crate) knowledge_docs: Vec<AiKnowledgeDoc>,
    pub(crate) knowledge_total_count: usize,
    pub(crate) knowledge_selected_id: Option<String>,
    pub(crate) knowledge_title_draft: String,
    pub(crate) knowledge_content_draft: String,
    pub(crate) knowledge_always_include: bool,
    pub(crate) knowledge_editing: bool,
    pub(crate) knowledge_history_open: bool,
    pub(crate) knowledge_preview_scroll: gpui::ScrollHandle,
    pub(crate) knowledge_list_scroll: gpui::ScrollHandle,
    pub(crate) usage_popover_msg: Option<usize>,
    pub(crate) history_limit: usize,
    pub(crate) threads_scroll: gpui::ScrollHandle,
    pub(crate) ws_list: gpui::ListState,
    pub(crate) drawer_list: gpui::ListState,
}
