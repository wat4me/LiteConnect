//! Paces remote output into the terminal so large outputs scroll in over a few
//! frames instead of appearing all at once (Electron got this from xterm.js, which
//! parses writes in per-frame slices; see `useRenderBatch.ts`).
//!
//! Small replies (typing echo, prompts) are fed immediately. Larger bursts queue
//! per session and drain each frame by a share of the backlog, so the visible
//! rate scales with the amount of output and no burst takes more than about a
//! second. Sessions that are not on screen are fed in one go.
use crate::app::LiteConnectGpuiApp;
use bytes::BytesMut;

/// Bursts up to this size skip the queue when nothing is waiting (Electron
/// `INTERACTIVE_REPLY_CHARS`).
const INTERACTIVE_BYTES: usize = 4 * 1024;
/// Per-frame feed for a visible terminal: a sixth of the backlog, within these bounds.
const MIN_FRAME_BYTES: usize = 8 * 1024;
const MAX_FRAME_BYTES: usize = 512 * 1024;
/// When frames stop (window hidden), the queue is fed directly past this size so
/// memory stays bounded.
const MAX_QUEUED_BYTES: usize = 2 * 1024 * 1024;
/// After Ctrl+C, output still in flight (SSH window, PTY buffer) is fed without
/// pacing for this long, so the screen stops scrolling right away.
const INTERRUPT_FAST_FEED: std::time::Duration = std::time::Duration::from_millis(1500);

/// Bytes of the next frame's slice: a share of the backlog, cut after a newline
/// when one falls in the second half so keywords and lines are not split.
fn frame_slice_len(pending: &[u8]) -> usize {
    let len = pending.len();
    let budget = (len / 6).clamp(MIN_FRAME_BYTES, MAX_FRAME_BYTES);
    if budget >= len {
        return len;
    }
    match pending[..budget].iter().rposition(|b| *b == b'\n') {
        Some(nl) if nl >= budget / 2 => nl + 1,
        _ => budget,
    }
}

impl LiteConnectGpuiApp {
    fn session_on_screen(&self, idx: usize) -> bool {
        !self.home_active
            && !self.show_settings
            && (self.active_session_idx == Some(idx) || self.split.secondary_idx == Some(idx))
    }

    /// Queues output for session `idx`, or feeds it now when it is a small reply.
    pub(crate) fn enqueue_terminal_output(&mut self, idx: usize, bytes: &[u8]) {
        let on_screen = self.session_on_screen(idx);
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        let fast = sess
            .output_fast_until
            .is_some_and(|t| std::time::Instant::now() < t);
        let direct = !on_screen
            || fast
            || (sess.pending_output.is_empty() && bytes.len() <= INTERACTIVE_BYTES);
        if direct {
            sess.terminal.feed_bytes(bytes);
            self.suggest_on_output(idx, bytes);
            return;
        }
        sess.pending_output.extend_from_slice(bytes);
        if sess.pending_output.len() > MAX_QUEUED_BYTES {
            self.flush_terminal_output(idx);
        }
    }

    /// Feeds everything queued for `idx`, e.g. before a local status line is printed.
    pub(crate) fn flush_terminal_output(&mut self, idx: usize) {
        let Some(sess) = self.sessions.get_mut(idx) else {
            return;
        };
        if sess.pending_output.is_empty() {
            return;
        }
        let chunk = std::mem::replace(&mut sess.pending_output, BytesMut::new());
        sess.terminal.feed_bytes(&chunk);
        self.suggest_on_output(idx, &chunk);
    }

    /// Ctrl+C was sent: show everything already received now and stop pacing for a
    /// moment, so output ends at once instead of draining over the next second.
    pub(crate) fn on_terminal_interrupt(&mut self, idx: usize) {
        if let Some(sess) = self.sessions.get_mut(idx) {
            sess.output_fast_until = Some(std::time::Instant::now() + INTERRUPT_FAST_FEED);
        }
        self.flush_terminal_output(idx);
    }

    /// Called once per frame from `render`; asks for another frame while output waits.
    pub(crate) fn pump_terminal_output(&mut self, window: &gpui::Window) {
        let mut more = false;
        for idx in 0..self.sessions.len() {
            if self.sessions[idx].pending_output.is_empty() {
                continue;
            }
            if !self.session_on_screen(idx) {
                self.flush_terminal_output(idx);
                continue;
            }
            let sess = &mut self.sessions[idx];
            let n = frame_slice_len(&sess.pending_output);
            let chunk = sess.pending_output.split_to(n);
            sess.terminal.feed_bytes(&chunk);
            more |= !sess.pending_output.is_empty();
            self.suggest_on_output(idx, &chunk);
        }
        if more {
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FRAME_BYTES, MIN_FRAME_BYTES, frame_slice_len};

    #[test]
    fn small_backlog_drains_in_one_frame() {
        assert_eq!(frame_slice_len(&[b'a'; 5000]), 5000);
        assert_eq!(frame_slice_len(&[b'a'; MIN_FRAME_BYTES]), MIN_FRAME_BYTES);
    }

    #[test]
    fn large_backlog_drains_by_share_and_cuts_after_newline() {
        let mut data = vec![b'x'; 600 * 1024];
        assert_eq!(frame_slice_len(&data), 100 * 1024);
        data[90 * 1024] = b'\n';
        assert_eq!(frame_slice_len(&data), 90 * 1024 + 1);
        let huge = vec![b'x'; 10 * 1024 * 1024];
        assert_eq!(frame_slice_len(&huge), MAX_FRAME_BYTES);
    }

    #[test]
    fn newline_too_early_is_ignored() {
        let mut data = vec![b'x'; 120 * 1024];
        data[10] = b'\n';
        assert_eq!(frame_slice_len(&data), 20 * 1024);
    }
}
