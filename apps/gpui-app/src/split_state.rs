//! Terminal split-pane state, reached as `app.split.*` (ARCHITECTURE.md, batch 2).

pub(crate) struct SplitState {
    pub(crate) secondary_idx: Option<usize>,
    pub(crate) focus_secondary: bool,
    pub(crate) mode: crate::ui::SplitMode,
    pub(crate) secondary_side: crate::ui::SplitSide,
    pub(crate) ratio: f32,
}
