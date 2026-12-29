//! Connection-group panel state, reached as `app.group_panel.*` (ARCHITECTURE.md, batch 2).
use crate::app::GroupFilter;
use crate::views_connections::GroupContextMenu;

pub(crate) struct GroupPanelState {
    pub(crate) filter: GroupFilter,
    pub(crate) search_query: String,
    pub(crate) rename_id: Option<String>,
    pub(crate) rename_draft: String,
    pub(crate) context_menu: Option<GroupContextMenu>,
    pub(crate) panel_scroll: gpui::ScrollHandle,
}
