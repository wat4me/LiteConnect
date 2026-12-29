//! Click-outside handling for edit states.
//!
//! A window-level capture listener sees every left mouse-down before any element
//! handler runs (including handlers that stop propagation). When the pointer lands
//! outside the active edit area, the edit state is committed or cancelled the same
//! way Electron's `@blur` handlers did, and a focused text input loses focus.

use crate::app::{LiteConnectGpuiApp, SftpInlineOp};
use crate::inputs::InputId;
use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, IntoElement, MouseButton, MouseDownEvent, Pixels,
    Point, Styled, Window, canvas,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Containers that hold an input plus its own buttons. Clicks inside them must not
/// end the edit, otherwise "确定" would act on an already-cancelled state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum EditZone {
    SftpInlineOp,
    SftpMkdir,
    GroupNew,
}

pub(crate) type EditZones = Rc<RefCell<HashMap<EditZone, Bounds<Pixels>>>>;

impl LiteConnectGpuiApp {
    /// Absolute overlay that records the bounds of its (relative) parent as `zone`.
    pub(crate) fn edit_zone_probe(&self, zone: EditZone) -> AnyElement {
        let zones = self.edit_zones.clone();
        canvas(
            move |bounds, _, _| {
                zones.borrow_mut().insert(zone, bounds);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// Invisible element that registers the window-level capture listener for this frame.
    pub(crate) fn outside_click_listener(&self, cx: &mut Context<Self>) -> AnyElement {
        self.edit_zones.borrow_mut().clear();
        let weak = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let weak = weak.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                        return;
                    }
                    let pos = ev.position;
                    let _ = weak.update(cx, |app, cx| app.dismiss_edits_outside(pos, window, cx));
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    fn input_contains(&self, id: InputId, pos: Point<Pixels>, cx: &Context<Self>) -> bool {
        self.inputs
            .get(&id)
            .is_some_and(|e| e.read(cx).contains_point(pos))
    }

    fn zone_contains(&self, zone: EditZone, pos: Point<Pixels>) -> bool {
        self.edit_zones
            .borrow()
            .get(&zone)
            .is_some_and(|b| b.contains(&pos))
    }

    fn dismiss_edits_outside(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;

        if self.sftp.path_editing && !self.input_contains(InputId::SftpPath, pos, cx) {
            // Electron SftpPathBar: blur submits the typed path.
            self.submit_sftp_path_draft();
            changed = true;
        }
        if matches!(self.sftp.inline_op, Some(SftpInlineOp::Rename { .. }))
            && !self.zone_contains(EditZone::SftpInlineOp, pos)
        {
            self.sftp.inline_op = None;
            changed = true;
        }
        if self.sftp.mkdir_open && !self.zone_contains(EditZone::SftpMkdir, pos) {
            self.sftp.mkdir_open = false;
            self.sftp.mkdir_name.clear();
            self.set_input_value(InputId::SftpMkdir, "", cx);
            changed = true;
        }
        if self.sftp.bookmark_rename.is_some()
            && !self.input_contains(InputId::SftpBookmarkRename, pos, cx)
        {
            self.commit_sftp_bookmark_rename();
            changed = true;
        }
        if self.group_panel.rename_id.is_some()
            && !self.input_contains(InputId::GroupRename, pos, cx)
        {
            // Electron GroupPanel: blur finishes the rename.
            self.submit_group_rename();
            changed = true;
        }
        if self.new_group_open && !self.zone_contains(EditZone::GroupNew, pos) {
            self.new_group_open = false;
            changed = true;
        }
        if self.db_ui.renaming_tab_id.is_some()
            && !self.input_contains(InputId::DbTabRename, pos, cx)
        {
            self.commit_rename_db_tab();
            changed = true;
        }
        if self
            .db_ui
            .active_data_tab_mut()
            .is_some_and(|d| d.editing_cell.is_some())
            && !self.input_contains(InputId::DbCellEdit, pos, cx)
        {
            self.commit_db_cell_edit();
            changed = true;
        }

        let focused_outside = self.inputs.values().any(|e| {
            let input = e.read(cx);
            input.is_focused(window) && !input.contains_point(pos)
        });
        if focused_outside || changed {
            self.blur_inputs(window, cx);
        }
        if changed {
            cx.notify();
        }
    }

    /// Leave SFTP path editing, navigating when the draft names a different directory.
    pub(crate) fn submit_sftp_path_draft(&mut self) {
        self.sftp.path_editing = false;
        let target = self.sftp.path_draft.trim().to_owned();
        let Some(idx) = self.active_session_idx else {
            return;
        };
        let Some(sess) = self.sessions.get(idx) else {
            return;
        };
        if target.is_empty() || target == sess.sftp_dir {
            return;
        }
        let sid = sess.session_id.clone();
        self.backend.load_sftp_path_chain(sid, target);
    }
}
