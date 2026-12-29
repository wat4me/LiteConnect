//! Native OS drag-out support for virtual/streamed files (e.g. remote SFTP files).
//!
//! On Windows, this crate implements OLE `DoDragDrop` with `CFSTR_FILEDESCRIPTORW`,
//! `CFSTR_FILECONTENTS` (`IStream`), and `IDataObjectAsyncCapability` so files and
//! recursive folders stream directly from SFTP into Windows Explorer / Desktop with
//! zero temporary files and native progress UI.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "windows")]
mod windows_ole;

static DRAGGING_OUT: AtomicBool = AtomicBool::new(false);

/// A single virtual file or directory entry exposed to the OS drag-and-drop target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualFileEntry {
    /// Relative path from the drop root, using `/` or `\` separators
    /// (e.g. `"report.pdf"`, `"logs"`, `"logs/2026/app.log"`).
    pub relative_path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Optional last-modified timestamp in milliseconds since the Unix epoch.
    pub modified_ms: Option<u64>,
}

/// Result of a native external drag-out session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragOutcome {
    /// Drop completed (target accepted a copy, or async copy started on a shell worker thread).
    Copied,
    /// User cancelled the drag (e.g. pressed Escape or released over an invalid target).
    Cancelled,
    /// Native virtual file drag-out is not implemented on this platform.
    Unsupported,
}

/// Callback provider backing a virtual file drag-out session.
///
/// Implementations must be `Send + Sync + 'static` because Windows Explorer's async
/// drag-and-drop (`IDataObjectAsyncCapability`) calls [`entries`](Self::entries) and
/// [`open_stream`](Self::open_stream) on a background Shell COM worker thread.
pub trait VirtualFileProvider: Send + Sync + 'static {
    /// Returns the parent-first ordered list of virtual entries to expose.
    ///
    /// Called lazily on first `CFSTR_FILEDESCRIPTORW` / `CFSTR_FILECONTENTS` request and
    /// cached by the data object for the lifetime of the drag session.
    fn entries(&self) -> Result<Vec<VirtualFileEntry>, String>;

    /// Opens a blocking sequential byte reader for the file entry at `index` (into the
    /// slice returned by [`entries`](Self::entries)).
    ///
    /// Dropping the returned reader early signals cancellation (for example when the user
    /// cancels Windows Explorer's copy dialog).
    fn open_stream(&self, index: usize) -> Result<Box<dyn Read + Send>, String>;

    /// Called when an asynchronous Shell drop finishes (optional hook).
    fn on_async_finished(&self, _succeeded: bool) {}
}

/// Returns `true` while this process is inside an active native drag-out modal loop.
///
/// Drop-in handlers (`IDropTarget` / GPUI `ExternalPaths`) can check this flag to ignore
/// accidental self-drops.
pub fn is_dragging_out() -> bool {
    DRAGGING_OUT.load(Ordering::SeqCst)
}

/// Returns `true` if the current platform supports native virtual file drag-out.
pub const fn is_supported() -> bool {
    cfg!(target_os = "windows")
}

/// Starts a native OS virtual file drag-out session on the calling UI thread.
///
/// On Windows, the calling thread must already have OLE initialized (`OleInitialize`),
/// which GPUI's Windows platform backend does automatically on the main thread.
pub fn start_virtual_file_drag(
    provider: Arc<dyn VirtualFileProvider>,
) -> Result<DragOutcome, String> {
    struct DragFlagGuard;
    impl Drop for DragFlagGuard {
        fn drop(&mut self) {
            DRAGGING_OUT.store(false, Ordering::SeqCst);
        }
    }

    if DRAGGING_OUT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(DragOutcome::Cancelled);
    }

    let _guard = DragFlagGuard;

    #[cfg(target_os = "windows")]
    {
        windows_ole::start_drag(provider)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = provider;
        Ok(DragOutcome::Unsupported)
    }
}

/// Sanitizes a relative path (`/` or `\` separated) into a safe Windows-style relative path
/// suitable for `FILEDESCRIPTORW::cFileName`.
///
/// - Normalizes `/` to `\`
/// - Strips leading/trailing separators and rejects `.` / `..` traversal components
/// - Replaces Windows-forbidden filename characters (`< > : " | ? *` and control chars) with `_`
/// - Avoids trailing dots/spaces on individual path segments
pub fn sanitize_windows_relative_path(raw: &str) -> Option<String> {
    let mut segments = Vec::new();
    for part in raw.split(['/', '\\']) {
        let trimmed = part.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            continue;
        }
        let mut clean = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') || ch.is_control() {
                clean.push('_');
            } else {
                clean.push(ch);
            }
        }
        let clean = clean.trim_end_matches(['.', ' ']).to_owned();
        if clean.is_empty() {
            continue;
        }
        segments.push(clean);
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("\\"))
    }
}

/// Converts milliseconds since the Unix epoch (1970-01-01) into Windows `FILETIME` ticks
/// (100-nanosecond intervals since 1601-01-01), returned as `(low_date_time, high_date_time)`.
pub fn unix_ms_to_filetime_parts(unix_ms: u64) -> (u32, u32) {
    // 11,644,473,600 seconds between 1601-01-01 and 1970-01-01 -> in 100ns ticks:
    const EPOCH_DIFF_TICKS: u64 = 116_444_736_000_000_000;
    let ticks = unix_ms
        .saturating_mul(10_000)
        .saturating_add(EPOCH_DIFF_TICKS);
    let low = (ticks & 0xFFFF_FFFF) as u32;
    let high = (ticks >> 32) as u32;
    (low, high)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_relative_path_normalizes_and_strips_traversal() {
        assert_eq!(
            sanitize_windows_relative_path("/logs/2026/app:1?.log"),
            Some("logs\\2026\\app_1_.log".to_owned())
        );
        assert_eq!(
            sanitize_windows_relative_path("../secret/./a.txt"),
            Some("secret\\a.txt".to_owned())
        );
        assert_eq!(sanitize_windows_relative_path(".."), None);
        assert_eq!(sanitize_windows_relative_path("///"), None);
    }

    #[test]
    fn unix_ms_to_filetime_matches_known_epoch() {
        // 1970-01-01T00:00:00Z -> 116444736000000000 = 0x019DB1DE_D53E8000
        let (low, high) = unix_ms_to_filetime_parts(0);
        assert_eq!(high, 0x019D_B1DE);
        assert_eq!(low, 0xD53E_8000);
    }
}
