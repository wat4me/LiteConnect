#![allow(dead_code, unused_imports)]

mod badge;
mod button;
mod dock;
mod dropdown;
mod input;
mod menu;
pub mod metrics;
mod modal;
mod scrollbar;
mod split;
mod toast;
mod tooltip;

pub use metrics::spx;

pub use badge::{badge_pill, divider_h, empty_state, form_field, section_card, text_input_display};
pub use button::{
    Button, ButtonVariant, IconButton, IconSize, SegmentedOption, icon_btn, icon_btn_tip, pill_btn,
    segmented_control,
};
pub use dock::{
    ConnDragState, ToolContextMenu, ToolDragState, ToolPlacement, WorkspaceDockLayout,
    WorkspaceEdge, WorkspaceTool, WorkspaceToolUi,
};
pub use dropdown::{
    Dropdown, DropdownOption, DropdownPlacement, DropdownTriggerStyle, close_open_dropdown,
    is_any_dropdown_open, is_dropdown_open,
};
pub use input::{TextInput, TextInputEvent};
pub use menu::{context_menu, menu_backdrop, menu_container, menu_divider, menu_header, menu_item};
pub use modal::{modal_backdrop, modal_card, modal_footer, modal_surface};
pub use scrollbar::{
    SCROLLBAR_THICKNESS, ScrollAxes, ScrollContainer, ScrollMetrics, Scrollbar, ScrollbarAxis,
    ScrollbarSource, horizontal_scrollbar, list_vertical_scrollbar, terminal_scrollbar,
    vertical_scrollbar,
};
pub use split::{
    ResizeDrag, SplitDropTarget, SplitMode, SplitSide, TabSplitDrag, compute_split_ratio,
    render_split_drop_overlay, render_tab_drag_pill, resolve_split_drop_target,
};
pub use toast::{ToastItem, ToastTone, infer_toast_tone, render_toast_stack};
pub use tooltip::make_tooltip;
