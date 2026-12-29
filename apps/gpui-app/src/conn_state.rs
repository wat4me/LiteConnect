//! Connection-list and connection-editor state, reached as `app.conn.*` (ARCHITECTURE.md, batch 2).
use crate::app::{ConnTestBadge, ConnectionModal};
use crate::views_connections::{ConnContextMenu, ConnSortMode};
use std::collections::HashMap;

// Independent UI flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct ConnState {
    pub(crate) tools_menu_open: bool,
    pub(crate) tag_dropdown_open: bool,
    pub(crate) sort_dropdown_open: bool,
    pub(crate) sort_mode: ConnSortMode,
    pub(crate) color_filter: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) scroll: gpui::ScrollHandle,
    pub(crate) compact: bool,
    pub(crate) selected_ids: Vec<String>,
    pub(crate) last_selected_id: Option<String>,
    pub(crate) context_menu: Option<ConnContextMenu>,
    pub(crate) drag: Option<crate::ui::ConnDragState>,
    pub(crate) test_badges: HashMap<String, ConnTestBadge>,
    pub(crate) modal: ConnectionModal,
}
