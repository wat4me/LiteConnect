//! Terminal command suggestions (Electron `useTerminalShellSuggest` + `TerminalCommandSuggest.vue`).
//!
//! The pure logic lives in `lc_ui::shell_suggest`; this module keeps per-session
//! state, feeds it from terminal input and output, learns history through the
//! backend, and draws the popup at the cursor.
use crate::app::LiteConnectGpuiApp;
use crate::shell_suggest::{
    CdBookmarkHint, CommandBuffer, HistorySniffer, ShellHistoryEntry, ShellSuggestItem,
    ShellSuggestSource, SuggestDirection, apply_suggestion_to_line, build_shell_suggestions,
    extract_suggest_prefix, is_cancel_input, next_shell_suggest_index, resolve_submitted_command,
    suggest_completion_suffix,
};
use crate::theme::{accent, bg_hover, bg_panel, border_color, text_primary, text_secondary};
use crate::ui::{metrics, spx};
use bytes::Bytes;
use gpui::{Context, FontWeight, Hsla, IntoElement, ParentElement, Styled, div, prelude::*};
use std::time::Instant;

/// Per-session suggestion state.
#[derive(Default)]
pub(crate) struct SessionSuggest {
    buffer: CommandBuffer,
    sniffer: HistorySniffer,
    history: Vec<ShellHistoryEntry>,
    history_loaded: bool,
    pub(crate) items: Vec<ShellSuggestItem>,
    pub(crate) active: Option<usize>,
}

impl LiteConnectGpuiApp {
    fn suggest_enabled(&self) -> bool {
        self.prefs.terminal_command_suggest
    }

    fn ensure_suggest_history(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if sess.suggest.history_loaded {
            return;
        }
        sess.suggest.history_loaded = true;
        sess.suggest.history = to_entries(self.backend.list_shell_history(&sess.connection_id));
    }

    fn suggest_bookmarks(&self, idx: usize) -> Vec<CdBookmarkHint> {
        let Some(sess) = self.sessions.get(idx) else {
            return Vec::new();
        };
        let name_of = |scope: &str, path: &str| {
            self.sftp
                .bookmark_names
                .get(scope)
                .and_then(|m| m.get(path))
                .cloned()
                .unwrap_or_default()
        };
        let global = crate::backend::user_data::GLOBAL_BOOKMARK_SCOPE;
        sess.sftp_bookmarks
            .iter()
            .map(|p| CdBookmarkHint {
                name: name_of(&sess.connection_id, p),
                path: p.clone(),
            })
            .chain(self.sftp.global_bookmarks.iter().map(|p| CdBookmarkHint {
                name: name_of(global, p),
                path: p.clone(),
            }))
            .collect()
    }

    /// Recomputes the popup items for one session.
    pub(crate) fn refresh_suggest(&mut self, idx: usize) {
        let enabled = self.suggest_enabled();
        let bookmarks = if enabled {
            self.suggest_bookmarks(idx)
        } else {
            Vec::new()
        };
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let s = &mut sess.suggest;
        let items = if !enabled
            || sess.disconnected
            || sess.docker_selected
            || s.buffer.dirty()
            || !s.buffer.suggestions_allowed()
            || s.buffer.line().trim().is_empty()
            || sess.terminal.alternate_screen()
        {
            Vec::new()
        } else {
            build_shell_suggestions(s.buffer.line(), &s.history, &bookmarks)
        };
        // A new list never carries the keyboard highlight of the previous one.
        let same_ids =
            items.len() == s.items.len() && items.iter().zip(&s.items).all(|(a, b)| a.id == b.id);
        if !same_ids {
            s.active = None;
        }
        s.buffer.set_suggest_visible(!items.is_empty());
        s.items = items;
    }

    /// Called with every chunk the user sends to a session's shell, before it is written.
    pub(crate) fn suggest_on_input(&mut self, idx: usize, bytes: &[u8]) {
        if !self.suggest_enabled() {
            return;
        }
        self.ensure_suggest_history(idx);
        let now = Instant::now();
        let mut learned = Vec::new();
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let term = &sess.terminal;
        let s = &mut sess.suggest;
        let alt = term.alternate_screen();
        if s.buffer.wants_prompt_snapshot() && !is_cancel_input(bytes) {
            let prompt = if alt {
                String::new()
            } else {
                term.cursor_line_texts().0
            };
            s.buffer.note_prompt(&prompt);
        }
        if s.buffer.pending_tab_completion().is_some() && bytes != b"\t" {
            let line = term.cursor_line_texts().1;
            s.buffer.sync_pending_tab_completion(&line);
        }
        if let Some(cmd) = s.sniffer.poll(now) {
            learned.push(cmd);
        }
        if s.buffer.feed_input(bytes).is_some() {
            let line = term.cursor_line_texts().1;
            let snapshot = s.buffer.last_submit().cloned().unwrap_or_default();
            let submitted = resolve_submitted_command(&snapshot, &line, &line, alt);
            s.buffer.set_suggest_dismissed(false);
            if let Some(cmd) = submitted.command.filter(|_| submitted.history_eligible)
                && let Some(prev) = s.sniffer.start(&cmd, submitted.prompt_terminator, now)
            {
                learned.push(prev);
            }
        }
        for cmd in learned {
            self.learn_shell_command(idx, &cmd);
        }
        self.refresh_suggest(idx);
    }

    /// Called with remote output after pwd-probe filtering.
    pub(crate) fn suggest_on_output(&mut self, idx: usize, bytes: &[u8]) {
        if !self.suggest_enabled() {
            return;
        }
        let now = Instant::now();
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let s = &mut sess.suggest;
        s.sniffer.feed_output(&String::from_utf8_lossy(bytes), now);
        if s.buffer.pending_tab_completion().is_some() {
            let line = sess.terminal.cursor_line_texts().1;
            s.buffer.sync_pending_tab_completion(&line);
        }
        let learned = s.sniffer.poll(now);
        if let Some(cmd) = learned {
            self.learn_shell_command(idx, &cmd);
        }
        self.refresh_suggest(idx);
    }

    fn learn_shell_command(&mut self, idx: usize, command: &str) {
        let Some(sess) = self.sessions.get(idx) else {
            return;
        };
        let list = self.backend.push_shell_history(
            &sess.connection_id,
            command,
            &self.prefs.history_exclude_patterns,
        );
        if let Some(sess) = self.sessions.get_mut(idx) {
            sess.suggest.history = to_entries(list);
        }
    }

    /// Commits sniffed commands whose deadline passed and schedules the next check.
    pub(crate) fn schedule_history_poll(&mut self, cx: &mut Context<Self>) {
        if !self.suggest_enabled() {
            return;
        }
        let now = Instant::now();
        let mut due = Vec::new();
        let mut next: Option<Instant> = None;
        for (i, sess) in self.sessions.iter_mut().enumerate() {
            if let Some(cmd) = sess.suggest.sniffer.poll(now) {
                due.push((i, cmd));
            }
            if let Some(d) = sess.suggest.sniffer.deadline() {
                next = Some(next.map_or(d, |n| n.min(d)));
            }
        }
        for (i, cmd) in due {
            self.learn_shell_command(i, &cmd);
        }
        let Some(at) = next else {
            return;
        };
        if self.history_poll_at.is_some_and(|t| t <= at) {
            return;
        }
        self.history_poll_at = Some(at);
        let wait = at.saturating_duration_since(now);
        self.history_poll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |app, cx| {
                app.history_poll_at = None;
                app.schedule_history_poll(cx);
            });
        }));
    }

    /// Turns suggestions on or off from settings.
    pub(crate) fn set_command_suggest(&mut self, enabled: bool) {
        self.prefs.terminal_command_suggest = enabled;
        self.backend.save_preferences(&self.prefs);
        for i in 0..self.sessions.len() {
            let s = &mut self.sessions[i].suggest;
            s.sniffer.cancel();
            s.buffer.set_suggest_dismissed(false);
            s.history_loaded = false;
            s.items.clear();
            s.active = None;
        }
    }

    pub(crate) fn clear_all_shell_history(&mut self) {
        self.backend.clear_shell_history(None);
        for sess in &mut self.sessions {
            sess.suggest.history.clear();
            sess.suggest.items.clear();
            sess.suggest.active = None;
        }
    }

    /// Popup keys. Returns true when the key was consumed.
    pub(crate) fn suggest_handle_key(&mut self, idx: usize, ks: &gpui::Keystroke) -> bool {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return false;
        };
        if sess.suggest.items.is_empty() || !sess.terminal.cursor_in_view() {
            return false;
        }
        let m = ks.modifiers;
        let plain = !m.control && !m.alt && !m.platform && !m.shift;
        let s = &mut sess.suggest;
        match ks.key.as_str() {
            "escape" if plain => {
                s.buffer.hide_suggest();
                s.items.clear();
                s.active = None;
                true
            }
            "down" | "up" if plain => {
                let dir = if ks.key == "down" {
                    SuggestDirection::Down
                } else {
                    SuggestDirection::Up
                };
                s.active = next_shell_suggest_index(s.active, s.items.len(), dir);
                true
            }
            "delete" if m.shift && !m.control && !m.alt => {
                let Some(item) = s.active.and_then(|i| s.items.get(i)).cloned() else {
                    return false;
                };
                if item.source != ShellSuggestSource::History {
                    return false;
                }
                s.history.retain(|h| h.command != item.command);
                let cid = sess.connection_id.clone();
                let list = self.backend.remove_shell_history(&cid, &item.command);
                if let Some(sess) = self.sessions.get_mut(idx) {
                    sess.suggest.history = to_entries(list);
                }
                self.refresh_suggest(idx);
                true
            }
            "enter" if plain => {
                let Some(item) = s.active.and_then(|i| s.items.get(i)).cloned() else {
                    return false;
                };
                self.apply_suggest_item(idx, &item);
                true
            }
            _ => false,
        }
    }

    /// Rewrites the current segment with the item: DELs for what differs, then the rest.
    /// No Enter is sent, so the user reviews the line before running it.
    pub(crate) fn apply_suggest_item(&mut self, idx: usize, item: &ShellSuggestItem) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let full = sess.suggest.buffer.line().to_owned();
        let segment = extract_suggest_prefix(&full).to_owned();
        let suffix = suggest_completion_suffix(&segment, &item.command);
        let mut payload = "\x7f".repeat(suffix.clear_count);
        payload.push_str(&suffix.write);
        sess.suggest
            .buffer
            .set_line(&apply_suggestion_to_line(&full, &item.command));
        sess.suggest.buffer.hide_suggest();
        sess.suggest.items.clear();
        sess.suggest.active = None;
        if payload.is_empty() || sess.disconnected {
            return;
        }
        let _ = sess.pwd_tracker.feed_user_input(payload.as_bytes());
        sess.terminal.reset_scroll();
        self.backend
            .write_ssh(sess.session_id.clone(), Bytes::from(payload.into_bytes()));
    }

    /// Popup anchored under (or above) the cursor of a terminal pane.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_suggest_popup(
        &self,
        idx: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let sess = self.sessions.get(idx)?;
        if sess.suggest.items.is_empty() || !sess.terminal.cursor_in_view() {
            return None;
        }
        let cursor = sess.terminal.cursor_bounds();
        let items = &sess.suggest.items;
        // Electron: below the cursor line, flipped above when it does not fit below.
        let row_h = 22.0 * self.prefs.ui_scale;
        #[allow(clippy::cast_precision_loss)]
        let est_h = items.len() as f32 * row_h + 10.0;
        let line_h = f32::from(cursor.size.height);
        let below = f32::from(sess.terminal.rows_below_cursor()) * line_h;
        let above = f32::from(sess.terminal.cursor_row()) * line_h;
        let place_above = below < est_h + 8.0 && above > below;
        let gap = gpui::px(4.0);
        let (anchor, corner) = if place_above {
            (
                gpui::point(cursor.origin.x, cursor.origin.y - gap),
                gpui::Anchor::BottomLeft,
            )
        } else {
            (
                gpui::point(cursor.origin.x, cursor.origin.y + cursor.size.height + gap),
                gpui::Anchor::TopLeft,
            )
        };
        let active = sess.suggest.active;
        let mut list = div()
            .id(("cmd-suggest", idx))
            .flex()
            .flex_col()
            .min_w(spx(160.0))
            .max_w(spx(420.0))
            .p(spx(3.0))
            .rounded(spx(6.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_color())
            .shadow_md()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, item) in items.iter().enumerate() {
            let selected = active == Some(i);
            let (badge, tip) = match item.source {
                ShellSuggestSource::History => ("icons/history.svg", "历史命令 · Shift+Del 删除"),
                ShellSuggestSource::Flag => ("icons/terminal.svg", "常用参数"),
                ShellSuggestSource::Bookmark => ("icons/star.svg", "目录书签"),
            };
            let item_click = item.clone();
            list = list.child(
                div()
                    .id(("cmd-suggest-item", i))
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .px(spx(6.0))
                    .py(spx(2.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .when(selected, |d| d.bg(Hsla::from(accent()).alpha(0.18)))
                    .when(!selected, |d| d.hover(|s| s.bg(bg_hover())))
                    .tooltip(crate::ui::make_tooltip(tip))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_suggest_item(idx, &item_click);
                        cx.notify();
                    }))
                    .child(
                        gpui::svg()
                            .path(badge)
                            .size(spx(10.5))
                            .flex_shrink_0()
                            .text_color(text_secondary()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(spx(300.0))
                            .truncate()
                            .font_family(metrics::mono_font())
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(item.title.clone()),
                    )
                    .when_some(item.subtitle.clone(), |d, sub| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(spx(10.5))
                                .text_color(text_secondary())
                                .child(sub),
                        )
                    }),
            );
        }
        Some(
            gpui::deferred(
                gpui::anchored()
                    .anchor(corner)
                    .position(anchor)
                    .snap_to_window_with_margin(gpui::px(8.0))
                    .child(list),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

fn to_entries(
    items: Vec<crate::backend::shell_history::ShellHistoryItem>,
) -> Vec<ShellHistoryEntry> {
    items
        .into_iter()
        .map(|h| ShellHistoryEntry {
            command: h.command,
            at: h.at,
        })
        .collect()
}
