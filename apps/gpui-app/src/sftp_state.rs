//! App-wide SFTP panel state (per-session browsing state lives on `OpenSession`).
//!
//! First step of splitting `LiteConnectGpuiApp` by feature (ARCHITECTURE.md, batch 2):
//! the SFTP fields are grouped here and reached as `app.sftp.*`. A later step turns
//! this into its own GPUI entity that handles SFTP events itself.
use crate::app::{PendingSftpOutDrag, SftpConflictModal, SftpEditorModal, SftpInlineOp};
use crate::views_sftp::{
    SftpContextTarget, SftpDirSyncModal, SftpPropertiesModal, SftpSidebarTab, TransferDirFilter,
    TransferRecord, TransferStatusFilter,
};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

// UI flags for independent panels and popovers, not a state machine.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct SftpState {
    pub(crate) scroll: gpui::ScrollHandle,
    pub(crate) out_drag: Option<PendingSftpOutDrag>,
    pub(crate) tab: SftpSidebarTab,
    pub(crate) transfer_dir: TransferDirFilter,
    pub(crate) transfer_status: TransferStatusFilter,
    pub(crate) transfers: Vec<TransferRecord>,
    pub(crate) transfers_unseen: usize,
    pub(crate) transfers_unseen_error: bool,
    pub(crate) search_open: bool,
    pub(crate) filter_query: String,
    pub(crate) path_editing: bool,
    pub(crate) path_draft: String,
    pub(crate) bookmarks_open: bool,
    pub(crate) more_menu_open: bool,
    pub(crate) pending_center_dir: Option<String>,
    pub(crate) pending_center_row: Rc<Cell<Option<usize>>>,
    pub(crate) global_bookmarks: Vec<String>,
    pub(crate) dir_sync_modal: Option<SftpDirSyncModal>,
    pub(crate) conflict_modal: Option<SftpConflictModal>,
    /// Conflicts that arrived while `conflict_modal` was already showing
    /// (e.g. multi-select download); shown one by one.
    pub(crate) conflict_queue: VecDeque<SftpConflictModal>,
    pub(crate) context_menu: Option<SftpContextTarget>,
    pub(crate) props_modal: Option<SftpPropertiesModal>,
    pub(crate) mkdir_open: bool,
    pub(crate) mkdir_name: String,
    pub(crate) inline_op: Option<SftpInlineOp>,
    pub(crate) editor: Option<SftpEditorModal>,
    /// Bookmark display names per scope (connection id or global), loaded when the
    /// bookmark menu opens.
    pub(crate) bookmark_names: HashMap<String, HashMap<String, String>>,
    /// Bookmark being renamed: (scope, path).
    pub(crate) bookmark_rename: Option<(String, String)>,
    pub(crate) bookmark_rename_draft: String,
}

impl SftpState {
    pub(crate) fn new(global_bookmarks: Vec<String>) -> Self {
        Self {
            scroll: gpui::ScrollHandle::new(),
            out_drag: None,
            tab: SftpSidebarTab::Files,
            transfer_dir: TransferDirFilter::Download,
            transfer_status: TransferStatusFilter::All,
            transfers: Vec::new(),
            transfers_unseen: 0,
            transfers_unseen_error: false,
            search_open: false,
            filter_query: String::new(),
            path_editing: false,
            path_draft: String::new(),
            bookmarks_open: false,
            more_menu_open: false,
            pending_center_dir: None,
            pending_center_row: Rc::new(Cell::new(None)),
            global_bookmarks,
            dir_sync_modal: None,
            conflict_modal: None,
            conflict_queue: VecDeque::new(),
            context_menu: None,
            props_modal: None,
            mkdir_open: false,
            mkdir_name: String::new(),
            inline_op: None,
            editor: None,
            bookmark_names: HashMap::new(),
            bookmark_rename: None,
            bookmark_rename_draft: String::new(),
        }
    }

    /// Close the current download-conflict prompt and show the next queued one.
    pub(crate) fn advance_conflict(&mut self) {
        self.conflict_modal = self.conflict_queue.pop_front();
    }
}
