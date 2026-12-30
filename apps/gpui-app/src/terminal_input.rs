//! The shell owns its line buffer. Only the current IME preedit is editable locally.
use super::{AppMode, GpuiTerminal, LiteConnectGpuiApp};
use bytes::Bytes;
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};
use std::ops::Range;

impl LiteConnectGpuiApp {
    pub(super) fn terminal_input_enabled(&self) -> bool {
        self.app_mode == AppMode::Ssh
            && !self.home_active
            && !self.show_settings
            && !self.jump_open
            && !self.show_shortcuts
            && !self.show_resources_popup
            && !self.conn.modal.open
            && !self.db_ui.modal.open
            && self.quick_connect.is_none()
            && self.sftp.editor.is_none()
            && self.pending_host_key.is_none()
            && self.sftp.context_menu.is_none()
            && self.sftp.props_modal.is_none()
            && self.sftp.dir_sync_modal.is_none()
            && self.sftp.conflict_modal.is_none()
            && self.paste_confirm.is_none()
            && !self.ai.show_config
            && self.pending_ai_approval_modal().is_none()
            && self.import_report.is_none()
            && self.reimport != crate::data_migration::ReimportState::Confirming
            && self.tab_context_menu.is_none()
            && self.tool_context_menu.is_none()
            && self.term.context_menu.is_none()
            && !self.ai.knowledge_open
            && self.active_session_idx.is_some()
    }

    fn ime_terminal(&mut self) -> Option<&mut GpuiTerminal> {
        if !self.terminal_input_enabled() {
            return None;
        }
        let i = self.focused_idx()?;
        let session = self.sessions.get_mut(i)?;
        if session.disconnected {
            return None;
        }
        if session.docker_selected {
            return session.docker_exec.as_mut().map(|e| &mut e.terminal);
        }
        Some(&mut session.terminal)
    }

    /// Pastes into the focused terminal, asking first when the text is multi-line,
    /// long, or very large (see `paste_guard`).
    pub(super) fn paste_terminal(&mut self, text: &str, cx: &mut gpui::Context<Self>) {
        if crate::paste_guard::needs_confirmation(
            &text,
            self.prefs.terminal_paste_confirm,
            self.prefs.terminal_paste_confirm_max_chars,
        ) {
            // Shown in an editable box; the user can fix the text before pasting.
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            self.set_input_value(crate::inputs::InputId::PasteConfirm, normalized.clone(), cx);
            self.paste_confirm = Some(crate::paste_guard::PendingPaste::new(normalized));
            return;
        }
        self.send_paste(text);
    }

    pub(crate) fn send_paste(&mut self, text: &str) {
        let bracketed = self
            .focused_idx()
            .and_then(|i| self.sessions.get(i))
            .is_some_and(|s| {
                if s.docker_selected {
                    s.docker_exec
                        .as_ref()
                        .is_some_and(|e| e.terminal.bracketed_paste())
                } else {
                    s.terminal.bracketed_paste()
                }
            });
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let payload = if bracketed {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text
        };
        self.send_bytes_to_focused_terminal(Bytes::from(payload));
    }
}

impl EntityInputHandler for LiteConnectGpuiApp {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text: Vec<_> = self.ime_terminal()?.composition.encode_utf16().collect();
        let slice = text.get(range.clone())?;
        *adjusted = Some(range);
        Some(String::from_utf16_lossy(slice))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let index = self.ime_terminal()?.composition_cursor;
        Some(UTF16Selection {
            range: index..index,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let session = self.sessions.get(self.focused_idx()?)?;
        let term = if session.docker_selected {
            &session.docker_exec.as_ref()?.terminal
        } else {
            &session.terminal
        };
        let len = term.composition.encode_utf16().count();
        (len > 0).then_some(0..len)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(term) = self.ime_terminal() {
            term.composition.clear();
            term.composition_cursor = 0;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_handle.is_focused(window) || self.ime_terminal().is_none() {
            return;
        }
        self.unmark_text(window, cx);
        if !text.is_empty() {
            self.send_bytes_to_focused_terminal(Bytes::copy_from_slice(text.as_bytes()));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(term) = self.ime_terminal() {
            if !text.is_empty() {
                term.reset_scroll();
            }
            let len = text.encode_utf16().count();
            term.composition_cursor = selection.map_or(len, |r| r.end.min(len));
            text.clone_into(&mut term.composition);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.ime_terminal()?.cursor_bounds())
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.ime_terminal()?.composition_cursor)
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.ime_terminal()?.composition.encode_utf16().count())
    }
}
