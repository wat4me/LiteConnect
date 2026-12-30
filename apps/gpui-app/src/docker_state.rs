//! Docker panel scroll and search state, reached as `app.docker.*` (ARCHITECTURE.md, batch 2).
use std::cell::Cell;

/// Which log lines the Docker logs tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DockerLogLevel {
    #[default]
    All,
    /// Warnings and errors.
    Warn,
    Error,
}

/// Severity read from a log line (ERROR/FATAL/PANIC…, WARN/WARNING).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LineLevel {
    Other,
    Warn,
    Error,
}

/// Finds level words as whole ASCII words, case-insensitive (`[ERROR]`, `level=error`, `E0` is not one).
pub(crate) fn line_level(line: &str) -> LineLevel {
    const ERR: &[&str] = &[
        "ERROR",
        "ERR",
        "FATAL",
        "CRITICAL",
        "CRIT",
        "PANIC",
        "EXCEPTION",
        "SEVERE",
    ];
    const WARN: &[&str] = &["WARN", "WARNING"];
    let mut level = LineLevel::Other;
    for word in line
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| (3..=9).contains(&w.len()))
    {
        let upper = word.to_ascii_uppercase();
        if ERR.contains(&upper.as_str()) {
            return LineLevel::Error;
        }
        if WARN.contains(&upper.as_str()) {
            level = LineLevel::Warn;
        }
    }
    level
}

pub(crate) struct DockerUiState {
    pub(crate) list_scroll: gpui::ScrollHandle,
    pub(crate) logs_scroll: gpui::UniformListScrollHandle,
    pub(crate) overview_scroll: gpui::ScrollHandle,
    pub(crate) inspect_scroll: gpui::ScrollHandle,
    pub(crate) search_query: String,
    /// Case-insensitive substring filter of the logs tab.
    pub(crate) log_filter: String,
    pub(crate) log_level: DockerLogLevel,
    /// Visible line count when the view last sat at the bottom; lines after it are "new".
    pub(crate) logs_seen: Cell<usize>,
    /// The view is pinned to the newest line (auto-scroll); scrolling up unpins it.
    pub(crate) logs_pinned: Cell<bool>,
}

#[cfg(test)]
mod tests {
    use super::{LineLevel, line_level};

    #[test]
    fn detects_levels_as_whole_words() {
        assert_eq!(line_level("2024 [ERROR] boom"), LineLevel::Error);
        assert_eq!(line_level("level=error msg=x"), LineLevel::Error);
        assert_eq!(line_level("WARNING: disk"), LineLevel::Warn);
        assert_eq!(line_level("warn then FATAL"), LineLevel::Error);
        assert_eq!(line_level("terror errors warned"), LineLevel::Other);
        assert_eq!(line_level("GET /errorpage 200"), LineLevel::Other);
    }
}
