//! Terminal keyword highlight rules, stored in `settings.terminalHighlightRules` in the
//! same shape as Electron's `shared/terminalHighlight.ts`.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_RULES: usize = 50;
pub const MAX_PATTERN_LEN: usize = 200;
pub const MAX_NAME_LEN: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HighlightColor {
    Red,
    Yellow,
    Green,
    Cyan,
    Blue,
    Magenta,
}

impl HighlightColor {
    pub const ALL: [Self; 6] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Cyan,
        Self::Blue,
        Self::Magenta,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Cyan => "cyan",
            Self::Blue => "blue",
            Self::Magenta => "magenta",
        }
    }

    /// ANSI foreground SGR parameter.
    pub fn fg_sgr(self) -> &'static str {
        match self {
            Self::Red => "31",
            Self::Green => "32",
            Self::Yellow => "33",
            Self::Blue => "34",
            Self::Magenta => "35",
            Self::Cyan => "36",
        }
    }

    /// Background plus a contrasting foreground, so chips stay legible on any theme.
    pub fn bg_sgr(self) -> &'static str {
        match self {
            Self::Red => "41;97",
            Self::Green => "42;30",
            Self::Yellow => "43;30",
            Self::Blue => "44;97",
            Self::Magenta => "45;97",
            Self::Cyan => "46;30",
        }
    }
}

// Mirrors Electron's rule record; the flags are independent options.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalHighlightRule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    pub is_regex: bool,
    pub case_sensitive: bool,
    pub color: HighlightColor,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub background: bool,
    /// Highlight even inside text that already carries an ANSI color.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub override_color: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub builtin: bool,
}

fn builtin(
    id: &str,
    name: &str,
    pattern: &str,
    color: HighlightColor,
    bold: bool,
    enabled: bool,
) -> TerminalHighlightRule {
    TerminalHighlightRule {
        id: id.to_owned(),
        name: name.to_owned(),
        pattern: pattern.to_owned(),
        is_regex: true,
        case_sensitive: false,
        color,
        bold,
        background: false,
        override_color: false,
        enabled,
        builtin: true,
    }
}

/// Electron `DEFAULT_TERMINAL_HIGHLIGHT_RULES`.
pub fn default_rules() -> Vec<TerminalHighlightRule> {
    vec![
        builtin(
            "builtin-error",
            "ERROR / FATAL",
            r"\b(?:ERROR|FATAL|CRITICAL|PANIC|EXCEPTION|FAILED|FAIL)\b",
            HighlightColor::Red,
            true,
            true,
        ),
        builtin(
            "builtin-warn",
            "WARN",
            r"\b(?:WARN|WARNING|DEPRECATED)\b",
            HighlightColor::Yellow,
            true,
            true,
        ),
        builtin(
            "builtin-success",
            "SUCCESS / OK",
            r"\b(?:SUCCESS|SUCCEEDED|PASSED|OK|ACTIVE|RUNNING|HEALTHY)\b",
            HighlightColor::Green,
            false,
            true,
        ),
        builtin(
            "builtin-ip",
            "IPv4",
            r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b",
            HighlightColor::Cyan,
            false,
            true,
        ),
        builtin(
            "builtin-http-error",
            "HTTP 4xx / 5xx",
            r"\b(?:40[0-9]|429|50[0-9])\b",
            HighlightColor::Magenta,
            true,
            false,
        ),
    ]
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Electron `sanitizeTerminalHighlightRules`, minus regex validation (the terminal
/// engine skips patterns it cannot compile). Not an array -> the default rules.
pub fn sanitize_rules(raw: &Value) -> Vec<TerminalHighlightRule> {
    let Some(items) = raw.as_array() else {
        return default_rules();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let Some(rec) = item.as_object() else {
            continue;
        };
        if out.len() >= MAX_RULES {
            break;
        }
        let str_of = |k: &str| rec.get(k).and_then(Value::as_str).map(str::trim);
        let bool_of = |k: &str| rec.get(k).and_then(Value::as_bool).unwrap_or(false);
        let raw_id = str_of("id").filter(|s| !s.is_empty()).map_or_else(
            || format!("rule-{}", out.len() + 1),
            |s| truncate_chars(s, 64),
        );
        let id = if seen.contains(&raw_id) {
            format!("{raw_id}-{}", out.len() + 1)
        } else {
            raw_id
        };
        let pattern = truncate_chars(str_of("pattern").unwrap_or_default(), MAX_PATTERN_LEN);
        if pattern.is_empty() {
            continue;
        }
        seen.insert(id.clone());
        let name = str_of("name").filter(|s| !s.is_empty()).map_or_else(
            || truncate_chars(&pattern, MAX_NAME_LEN),
            |s| truncate_chars(s, MAX_NAME_LEN),
        );
        out.push(TerminalHighlightRule {
            id,
            name,
            pattern,
            is_regex: bool_of("isRegex"),
            case_sensitive: bool_of("caseSensitive"),
            color: str_of("color")
                .and_then(HighlightColor::parse)
                .unwrap_or(HighlightColor::Yellow),
            bold: bool_of("bold"),
            background: bool_of("background"),
            override_color: bool_of("overrideColor"),
            enabled: rec.get("enabled").and_then(Value::as_bool) != Some(false),
            builtin: bool_of("builtin"),
        });
    }
    out
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn non_array_falls_back_to_defaults() {
        assert_eq!(sanitize_rules(&json!(null)), default_rules());
        assert_eq!(sanitize_rules(&json!({})).len(), 5);
    }

    #[test]
    fn sanitize_matches_electron_rules() {
        let rules = sanitize_rules(&json!([
            { "id": "a", "pattern": "  deploy  ", "color": "blue" },
            { "id": "a", "pattern": "x", "color": "nope", "enabled": false },
            { "id": "b", "pattern": "   " },
            "junk"
        ]));
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].pattern, "deploy");
        assert_eq!(rules[0].name, "deploy");
        assert_eq!(rules[0].color, HighlightColor::Blue);
        assert!(rules[0].enabled);
        assert_eq!(rules[1].id, "a-2");
        assert_eq!(rules[1].color, HighlightColor::Yellow);
        assert!(!rules[1].enabled);
    }

    #[test]
    fn round_trips_electron_json() {
        let v = serde_json::to_value(default_rules()).expect("ser");
        assert_eq!(v[0]["isRegex"], true);
        assert_eq!(v[0]["builtin"], true);
        assert!(v[0].get("overrideColor").is_none());
        assert_eq!(sanitize_rules(&v), default_rules());
    }
}
