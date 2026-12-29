//! Docker panel scroll and search state, reached as `app.docker.*` (ARCHITECTURE.md, batch 2).

pub(crate) struct DockerUiState {
    pub(crate) list_scroll: gpui::ScrollHandle,
    pub(crate) logs_scroll: gpui::UniformListScrollHandle,
    pub(crate) overview_scroll: gpui::ScrollHandle,
    pub(crate) inspect_scroll: gpui::ScrollHandle,
    pub(crate) search_query: String,
}
