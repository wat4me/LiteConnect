//! ANSI-aware keyword highlighter for terminal output, ported from Electron's
//! `src/utils/terminal/terminalHighlighter.ts`.
//!
//! - Never rewrites inside escape sequences.
//! - Leaves text that already has an explicit color alone unless a rule asks to override.
//! - Callers pass `skip` for full-screen apps (alternate screen) so TUIs are untouched.
use lc_protocol::terminal_highlight::{HighlightColor, TerminalHighlightRule};
use regex::{Regex, RegexBuilder};
use std::sync::{Arc, LazyLock};

/// Chunks larger than this are passed through (Electron `MAX_HIGHLIGHT_CHUNK_CHARS`).
const MAX_CHUNK_BYTES: usize = 64 * 1024;

#[allow(clippy::expect_used)]
static ANSI_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    // CSI, OSC (BEL or ST terminated), or a two-byte ESC sequence.
    Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]")
        .expect("static ANSI regex")
});

struct CompiledRule {
    regex: Regex,
    open_seq: String,
    override_color: bool,
    color: HighlightColor,
    bold: bool,
    background: bool,
}

/// A highlighted range of plain text, for views that style text directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: std::ops::Range<usize>,
    pub color: HighlightColor,
    pub bold: bool,
    pub background: bool,
}

/// Enabled rules compiled once and shared by every terminal.
#[derive(Default)]
pub struct HighlightRules {
    rules: Vec<CompiledRule>,
}

impl HighlightRules {
    /// Compiles enabled rules; invalid patterns are skipped like in Electron.
    pub fn compile(rules: &[TerminalHighlightRule]) -> Self {
        let rules = rules
            .iter()
            .filter(|r| r.enabled)
            .filter_map(|r| {
                let raw = r.pattern.trim();
                if raw.is_empty() {
                    return None;
                }
                let source = if r.is_regex {
                    raw.to_owned()
                } else {
                    regex::escape(raw)
                };
                let regex = RegexBuilder::new(&source)
                    .case_insensitive(!r.case_sensitive)
                    .size_limit(1 << 20)
                    .build()
                    .ok()?;
                let mut parts = Vec::new();
                if r.bold {
                    parts.push("1");
                }
                parts.push(if r.background {
                    r.color.bg_sgr()
                } else {
                    r.color.fg_sgr()
                });
                Some(CompiledRule {
                    regex,
                    open_seq: format!("\x1b[{}m", parts.join(";")),
                    override_color: r.override_color,
                    color: r.color,
                    bold: r.bold,
                    background: r.background,
                })
            })
            .collect();
        Self { rules }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Non-overlapping matches in plain text (no ANSI), earlier rules first on ties.
    pub fn spans(&self, text: &str) -> Vec<HighlightSpan> {
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();
        for (priority, rule) in self.rules.iter().enumerate() {
            for m in rule.regex.find_iter(text) {
                if m.start() < m.end() {
                    spans.push((m.start(), m.end(), priority));
                }
            }
        }
        spans.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)).then(b.1.cmp(&a.1)));
        let mut out = Vec::new();
        let mut cursor = 0;
        for (start, end, priority) in spans {
            if start < cursor {
                continue;
            }
            let r = &self.rules[priority];
            out.push(HighlightSpan {
                range: start..end,
                color: r.color,
                bold: r.bold,
                background: r.background,
            });
            cursor = end;
        }
        out
    }
}

/// Theme color of a rule color (the terminal's ANSI palette entry).
pub fn color_hsla(color: HighlightColor) -> gpui::Hsla {
    let idx = match color {
        HighlightColor::Red => 1,
        HighlightColor::Green => 2,
        HighlightColor::Yellow => 3,
        HighlightColor::Blue => 4,
        HighlightColor::Magenta => 5,
        HighlightColor::Cyan => 6,
    };
    crate::theme::vt_color_to_hsla(vt100::Color::Idx(idx), crate::theme::text_primary().into())
}

/// Checks a user pattern the way the settings UI needs: `None` when usable.
pub fn validate_pattern(pattern: &str, is_regex: bool) -> Option<String> {
    let t = pattern.trim();
    if t.is_empty() {
        return Some("规则内容不能为空".to_owned());
    }
    if t.chars().count() > lc_protocol::terminal_highlight::MAX_PATTERN_LEN {
        return Some("规则内容过长".to_owned());
    }
    if is_regex && let Err(err) = Regex::new(t) {
        return Some(format!("正则无效：{err}"));
    }
    None
}

/// Per-terminal stream state: current SGR colors plus any bytes held back because
/// a UTF-8 character was split across reads.
#[derive(Default)]
pub struct Highlighter {
    rules: Arc<HighlightRules>,
    fg: Option<String>,
    bg: Option<String>,
    bold: bool,
    pending: Vec<u8>,
}

impl Highlighter {
    pub fn set_rules(&mut self, rules: Arc<HighlightRules>) {
        self.rules = rules;
    }

    pub fn reset(&mut self) {
        self.fg = None;
        self.bg = None;
        self.bold = false;
    }

    /// Returns the bytes to feed to the terminal parser.
    pub fn transform(&mut self, bytes: &[u8], skip: bool) -> Vec<u8> {
        if self.rules.is_empty() && self.pending.is_empty() {
            // Still track SGR state cheaply so a later enable starts from correct colors.
            if bytes.len() <= MAX_CHUNK_BYTES && bytes.contains(&0x1b) {
                self.track_sgr(&String::from_utf8_lossy(bytes));
            }
            return bytes.to_vec();
        }
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);
        // Hold back an incomplete trailing UTF-8 character for the next read.
        let mut out = Vec::with_capacity(data.len() + 32);
        let mut rest: &[u8] = &data;
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.extend_from_slice(self.transform_str(text, skip).as_bytes());
                    break;
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    // valid_up_to is a char boundary, so this slice is valid UTF-8.
                    let text = std::str::from_utf8(&rest[..valid]).unwrap_or_default();
                    out.extend_from_slice(self.transform_str(text, skip).as_bytes());
                    if let Some(n) = err.error_len() {
                        out.extend_from_slice(&rest[valid..valid + n]);
                        rest = &rest[valid + n..];
                    } else {
                        self.pending = rest[valid..].to_vec();
                        break;
                    }
                }
            }
        }
        out
    }

    fn transform_str(&mut self, data: &str, skip: bool) -> String {
        if data.is_empty() {
            return String::new();
        }
        if self.rules.is_empty() || skip || data.len() > MAX_CHUNK_BYTES {
            if data.len() <= MAX_CHUNK_BYTES && data.contains('\x1b') {
                self.track_sgr(data);
            } else if skip {
                self.reset();
            }
            return data.to_owned();
        }
        if !data.contains('\x1b') {
            return self.highlight_plain(data);
        }
        let mut out = String::with_capacity(data.len() + 32);
        let mut last = 0;
        for m in ANSI_TOKEN.find_iter(data) {
            if m.start() > last {
                out.push_str(&self.highlight_plain(&data[last..m.start()]));
            }
            out.push_str(m.as_str());
            self.apply_sgr(m.as_str());
            last = m.end();
        }
        if last < data.len() {
            let tail = &data[last..];
            // An escape sequence split across reads: pass it through untouched.
            if tail.contains('\x1b') {
                out.push_str(tail);
            } else {
                out.push_str(&self.highlight_plain(tail));
            }
        }
        out
    }

    fn track_sgr(&mut self, data: &str) {
        for m in ANSI_TOKEN.find_iter(data) {
            self.apply_sgr(m.as_str());
        }
    }

    fn apply_sgr(&mut self, seq: &str) {
        let Some(body) = seq.strip_prefix("\x1b[").and_then(|s| s.strip_suffix('m')) else {
            return;
        };
        if body.is_empty() || body == "0" {
            self.reset();
            return;
        }
        let params: Vec<&str> = body.split(';').collect();
        let num = |i: usize| -> Option<u32> {
            params.get(i).map(|p| {
                if p.is_empty() {
                    Some(0)
                } else {
                    p.parse().ok()
                }
            })?
        };
        let mut i = 0;
        while i < params.len() {
            let Some(code) = num(i) else {
                i += 1;
                continue;
            };
            match code {
                0 => self.reset(),
                1 => self.bold = true,
                22 => self.bold = false,
                30..=37 | 90..=97 => self.fg = Some(code.to_string()),
                39 => self.fg = None,
                40..=47 | 100..=107 => self.bg = Some(code.to_string()),
                49 => self.bg = None,
                38 | 48 => {
                    let ext = match (num(i + 1), params.get(i + 2)) {
                        (Some(5), Some(n)) => {
                            let s = format!("{code};5;{n}");
                            i += 2;
                            s
                        }
                        (Some(2), Some(_)) if params.len() > i + 4 => {
                            let s = format!(
                                "{code};2;{};{};{}",
                                params[i + 2],
                                params[i + 3],
                                params[i + 4]
                            );
                            i += 4;
                            s
                        }
                        _ => code.to_string(),
                    };
                    if code == 38 {
                        self.fg = Some(ext);
                    } else {
                        self.bg = Some(ext);
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn restore_seq(&self) -> String {
        let mut parts = vec![
            self.fg.clone().unwrap_or_else(|| "39".to_owned()),
            self.bg.clone().unwrap_or_else(|| "49".to_owned()),
        ];
        if !self.bold {
            parts.push("22".to_owned());
        }
        format!("\x1b[{}m", parts.join(";"))
    }

    fn highlight_plain(&self, text: &str) -> String {
        if text.is_empty() || self.rules.is_empty() {
            return text.to_owned();
        }
        let colored = self.fg.is_some() || self.bg.is_some();
        // (start, end, priority) — earlier rules win when two start at the same offset.
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();
        for (priority, rule) in self.rules.rules.iter().enumerate() {
            if colored && !rule.override_color {
                continue;
            }
            for m in rule.regex.find_iter(text) {
                if m.start() < m.end() {
                    spans.push((m.start(), m.end(), priority));
                }
            }
        }
        if spans.is_empty() {
            return text.to_owned();
        }
        spans.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.cmp(&b.2)).then(b.1.cmp(&a.1)));
        let close = self.restore_seq();
        let mut out = String::with_capacity(text.len() + spans.len() * 16);
        let mut cursor = 0;
        for (start, end, priority) in spans {
            if start < cursor {
                continue;
            }
            out.push_str(&text[cursor..start]);
            out.push_str(&self.rules.rules[priority].open_seq);
            out.push_str(&text[start..end]);
            out.push_str(&close);
            cursor = end;
        }
        out.push_str(&text[cursor..]);
        out
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use lc_protocol::terminal_highlight::default_rules;

    fn hl(rules: &[TerminalHighlightRule]) -> Highlighter {
        let mut h = Highlighter::default();
        h.set_rules(Arc::new(HighlightRules::compile(rules)));
        h
    }

    fn run(h: &mut Highlighter, s: &str) -> String {
        String::from_utf8(h.transform(s.as_bytes(), false)).expect("utf8")
    }

    #[test]
    fn highlights_builtin_keywords_and_restores_default_colors() {
        let mut h = hl(&default_rules());
        assert_eq!(
            run(&mut h, "build failed"),
            "build \x1b[1;31mfailed\x1b[39;49;22m"
        );
        assert_eq!(
            run(&mut h, "to 10.0.0.1:22 ok"),
            "to \x1b[36m10.0.0.1:22\x1b[39;49;22m \x1b[32mok\x1b[39;49;22m"
        );
    }

    #[test]
    fn leaves_already_colored_text_and_escape_sequences_alone() {
        let mut h = hl(&default_rules());
        let input = "\x1b[31mERROR here\x1b[0m then ERROR";
        assert_eq!(
            run(&mut h, input),
            "\x1b[31mERROR here\x1b[0m then \x1b[1;31mERROR\x1b[39;49;22m"
        );
        // Text inside an OSC title is never rewritten.
        let osc = "\x1b]0;ERROR title\x07";
        assert_eq!(run(&mut h, osc), osc);
    }

    #[test]
    fn colored_state_carries_across_chunks_and_skip() {
        let mut h = hl(&default_rules());
        assert_eq!(run(&mut h, "\x1b[32m"), "\x1b[32m");
        assert_eq!(run(&mut h, "ERROR"), "ERROR");
        assert_eq!(run(&mut h, "\x1b[0m"), "\x1b[0m");
        let out = String::from_utf8(h.transform(b"ERROR", true)).expect("utf8");
        assert_eq!(out, "ERROR", "skip leaves full-screen output alone");
    }

    #[test]
    fn literal_rules_are_escaped_and_case_sensitivity_is_honored() {
        let rule = TerminalHighlightRule {
            id: "u".into(),
            name: "dot".into(),
            pattern: "a.b".into(),
            is_regex: false,
            case_sensitive: true,
            color: HighlightColor::Blue,
            bold: false,
            background: true,
            override_color: false,
            enabled: true,
            builtin: false,
        };
        let mut h = hl(&[rule]);
        assert_eq!(
            run(&mut h, "axb A.B a.b"),
            "axb A.B \x1b[44;97ma.b\x1b[39;49;22m"
        );
    }

    #[test]
    fn split_utf8_is_held_until_complete() {
        let mut h = hl(&default_rules());
        let bytes = "错误 ERROR".as_bytes();
        let first = h.transform(&bytes[..2], false);
        assert_eq!(first.len(), 0);
        let second = String::from_utf8(h.transform(&bytes[2..], false)).expect("utf8");
        assert_eq!(second, "错误 \x1b[1;31mERROR\x1b[39;49;22m");
    }

    #[test]
    fn spans_follow_rule_priority_without_overlap() {
        let rules = HighlightRules::compile(&default_rules());
        let spans = rules.spans("ERROR at 10.0.0.1:80 ok");
        let got: Vec<_> = spans.iter().map(|s| (s.range.clone(), s.color)).collect();
        assert_eq!(
            got,
            vec![
                (0..5, HighlightColor::Red),
                (9..20, HighlightColor::Cyan),
                (21..23, HighlightColor::Green),
            ]
        );
    }

    #[test]
    fn invalid_regex_is_skipped_and_reported() {
        let mut bad = default_rules()[0].clone();
        bad.pattern = "(".into();
        assert!(HighlightRules::compile(&[bad]).is_empty());
        assert!(validate_pattern("(", true).is_some());
        assert!(validate_pattern("(", false).is_none());
        assert!(validate_pattern("  ", false).is_some());
    }
}
