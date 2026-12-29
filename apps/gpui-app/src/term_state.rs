//! Terminal search and context-menu state, reached as `app.term.*` (ARCHITECTURE.md, batch 2).

pub(crate) struct TermUiState {
    pub(crate) context_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    pub(crate) search_open: bool,
    pub(crate) search_query: String,
    pub(crate) search_hits: Vec<crate::terminal::SearchHit>,
    pub(crate) search_task: Option<gpui::Task<()>>,
    pub(crate) search_idx: usize,
}
