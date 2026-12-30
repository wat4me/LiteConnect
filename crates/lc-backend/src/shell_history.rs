//! Per-connection shell command history.
//!
//! Port of Electron's `electron/store/shellCommandHistoryStore.ts`,
//! `shared/shellHistoryPrivacy.ts` and `shared/shellHistoryQuality.ts`.
//!
//! Records live in the `shell-command-history` collection keyed by
//! `connectionId` with Electron's shape `{ connectionId, items: [{ command, at }] }`,
//! so history imported from the Electron database stays readable.
//!
//! Every call reads the collection, applies the same load-time filters Electron
//! applies, and writes synchronously (Electron debounced its writes by 400 ms).
//! The JS regexes are implemented as hand-written matchers because `lc-backend`
//! does not depend on the `regex` crate; each matcher names the regex it mirrors.

use lc_protocol::LcResult;
use lc_store::{AppDatabase, Collections};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PER_CONNECTION: usize = 200;
const MAX_COMMAND_CHARS: usize = 2000;
const MAX_CONNECTIONS: usize = 80;
const MAX_EXCLUDE_PATTERNS: usize = 30;
const MAX_EXCLUDE_PATTERN_CHARS: usize = 160;

/// One remembered command. JSON shape: `{ "command": string, "at": epoch-millis }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellHistoryItem {
    pub command: String,
    pub at: i64,
}

impl ShellHistoryItem {
    /// Electron-compatible JSON (`{ command, at }`).
    pub fn to_json(&self) -> Value {
        json!({ "command": self.command, "at": self.at })
    }
}

/// Connection id → items, in collection order (mirrors JS object insertion order).
type HistoryMap = Vec<(String, Vec<ShellHistoryItem>)>;

// ---------------------------------------------------------------------------
// Store operations
// ---------------------------------------------------------------------------

/// History of one connection, newest first. Load-time filters are applied.
pub(crate) fn list(db: &AppDatabase, connection_id: &str) -> Vec<ShellHistoryItem> {
    if connection_id.is_empty() {
        return Vec::new();
    }
    match load(db) {
        Ok(map) => entry_items(&map, connection_id),
        Err(err) => {
            tracing::warn!(error = %err, "[ShellCommandHistory] load failed");
            Vec::new()
        }
    }
}

/// Records `command` as the newest entry for `connection_id` and returns the new list.
/// Rejected commands (private, sensitive, excluded, implausible) leave history unchanged.
pub(crate) fn push(
    db: &AppDatabase,
    connection_id: &str,
    command: &str,
    exclude_patterns: &[String],
) -> LcResult<Vec<ShellHistoryItem>> {
    if connection_id.is_empty() {
        return Ok(Vec::new());
    }
    let mut map = load(db)?;
    let raw = replace_newlines(command);
    if !should_store_command(&raw, exclude_patterns) || !is_plausible_command(&raw) {
        return Ok(entry_items(&map, connection_id));
    }
    let cmd = truncate_utf16(js_trim(&raw), MAX_COMMAND_CHARS);
    if cmd.is_empty() {
        return Ok(entry_items(&map, connection_id));
    }

    let mut next = Vec::with_capacity(MAX_PER_CONNECTION);
    next.push(ShellHistoryItem {
        command: cmd.clone(),
        at: now_ms(),
    });
    next.extend(
        entry_items(&map, connection_id)
            .into_iter()
            .filter(|item| item.command != cmd),
    );
    next.truncate(MAX_PER_CONNECTION);
    set_entry(&mut map, connection_id, next.clone());

    // Bound total connections stored: drop the ones with the oldest latest entry.
    if map.len() > MAX_CONNECTIONS {
        let mut scored: Vec<(usize, i64)> = map
            .iter()
            .enumerate()
            .map(|(index, (_, items))| (index, items.first().map_or(0, |item| item.at)))
            .collect();
        scored.sort_by_key(|&(_, latest)| latest);
        let drop: HashSet<usize> = scored
            .iter()
            .take(map.len() - MAX_CONNECTIONS)
            .map(|&(index, _)| index)
            .collect();
        let mut index = 0usize;
        map.retain(|_| {
            let keep = !drop.contains(&index);
            index += 1;
            keep
        });
    }

    save(db, &map)?;
    Ok(next)
}

/// Removes one entry (e.g. a wrong line dismissed from suggestions) and returns the rest.
pub(crate) fn remove(
    db: &AppDatabase,
    connection_id: &str,
    command: &str,
) -> LcResult<Vec<ShellHistoryItem>> {
    let mut map = load(db)?;
    let Some(pos) = map.iter().position(|(id, _)| id == connection_id) else {
        return Ok(Vec::new());
    };
    let target = js_trim(command);
    let items = &mut map[pos].1;
    let prev_len = items.len();
    items.retain(|item| item.command != target);
    let next = items.clone();
    if next.len() != prev_len {
        if next.is_empty() {
            map.remove(pos);
        }
        save(db, &map)?;
    }
    Ok(next)
}

/// Clears one connection's history, or everything when `connection_id` is `None`.
/// Like Electron (`if (connectionId)`), an empty id also clears everything.
pub(crate) fn clear(db: &AppDatabase, connection_id: Option<&str>) -> LcResult<()> {
    match connection_id.filter(|id| !id.is_empty()) {
        Some(id) => {
            let mut map = load(db)?;
            map.retain(|(key, _)| key != id);
            save(db, &map)
        }
        None => save(db, &Vec::new()),
    }
}

/// Mirrors Electron's `setExcludePatterns`: deletes stored items that match the
/// user's exclude globs (connections left empty are dropped). Returns whether
/// anything was removed. Call it when the exclude-pattern setting changes.
pub(crate) fn prune_excluded(db: &AppDatabase, exclude_patterns: &[String]) -> LcResult<bool> {
    let patterns = normalize_patterns(exclude_patterns.iter().map(String::as_str));
    if patterns.is_empty() {
        // Built-in rules were already applied by `load`; nothing else can match.
        return Ok(false);
    }
    let mut map = load(db)?;
    let mut changed = false;
    map.retain_mut(|(_, items)| {
        let before = items.len();
        items.retain(|item| should_store_command(&item.command, &patterns));
        if items.len() == before {
            return true;
        }
        changed = true;
        !items.is_empty()
    });
    if changed {
        save(db, &map)?;
    }
    Ok(changed)
}

fn load(db: &AppDatabase) -> LcResult<HistoryMap> {
    let records = db.get_collection::<Value>(Collections::SHELL_COMMAND_HISTORY)?;
    let mut map = HistoryMap::new();
    for record in records {
        let Some(connection_id) = record.get("connectionId").and_then(Value::as_str) else {
            continue;
        };
        let Some(items) = record.get("items").and_then(Value::as_array) else {
            continue;
        };
        let items = items
            .iter()
            .filter_map(load_item)
            .take(MAX_PER_CONNECTION)
            .collect();
        set_entry(&mut map, connection_id, items);
    }
    Ok(map)
}

fn load_item(item: &Value) -> Option<ShellHistoryItem> {
    let command = item.get("command")?.as_str()?;
    if js_trim(command).is_empty()
        || !should_store_command(command, &[])
        || !is_plausible_command(command)
    {
        return None;
    }
    let at = item
        .get("at")
        .and_then(json_number_as_i64)
        .unwrap_or_else(now_ms);
    Some(ShellHistoryItem {
        command: truncate_utf16(js_trim(command), MAX_COMMAND_CHARS),
        at,
    })
}

// Reason: JS stores `Date.now()` as a double; truncating a fractional or
// out-of-range timestamp to i64 (saturating) is the intended behaviour.
#[allow(clippy::cast_possible_truncation)]
fn json_number_as_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
}

fn save(db: &AppDatabase, map: &HistoryMap) -> LcResult<()> {
    let records: Vec<(String, Value)> = map
        .iter()
        .map(|(id, items)| {
            let items: Vec<Value> = items.iter().map(ShellHistoryItem::to_json).collect();
            (id.clone(), json!({ "connectionId": id, "items": items }))
        })
        .collect();
    db.replace_collection(Collections::SHELL_COMMAND_HISTORY, &records)
}

fn entry_items(map: &HistoryMap, connection_id: &str) -> Vec<ShellHistoryItem> {
    map.iter()
        .find(|(id, _)| id == connection_id)
        .map(|(_, items)| items.clone())
        .unwrap_or_default()
}

fn set_entry(map: &mut HistoryMap, connection_id: &str, items: Vec<ShellHistoryItem>) {
    if let Some(slot) = map.iter_mut().find(|(id, _)| id == connection_id) {
        slot.1 = items;
    } else {
        map.push((connection_id.to_string(), items));
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

// ---------------------------------------------------------------------------
// Privacy (shared/shellHistoryPrivacy.ts)
// ---------------------------------------------------------------------------

/// `normalizeShellHistoryExcludePatterns`: trimmed, de-duplicated, non-empty strings
/// (max 30 patterns, 160 UTF-16 units each). Non-arrays yield an empty list.
pub fn normalize_exclude_patterns(value: &Value) -> Vec<String> {
    value.as_array().map_or_else(Vec::new, |items| {
        normalize_patterns(items.iter().filter_map(Value::as_str))
    })
}

fn normalize_patterns<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for item in items {
        let pattern = truncate_utf16(js_trim(item), MAX_EXCLUDE_PATTERN_CHARS);
        if pattern.is_empty() || result.contains(&pattern) {
            continue;
        }
        result.push(pattern);
        if result.len() >= MAX_EXCLUDE_PATTERNS {
            break;
        }
    }
    result
}

/// `shouldStoreShellCommand`: false for blank, space-prefixed (private), stale
/// "Connecting to …" status lines, credential-bearing, or user-excluded commands.
/// `custom_patterns` are case-insensitive globs (`*`, `?`).
pub fn should_store_command(command: &str, custom_patterns: &[String]) -> bool {
    let raw = replace_newlines(command);
    let normalized = js_trim(&raw);
    if normalized.is_empty() {
        return false;
    }
    // Shell convention: a leading space means private history.
    if raw.chars().next().is_some_and(is_js_space) {
        return false;
    }
    // Older builds could capture this local terminal status line after an empty Enter.
    if is_connecting_status(normalized) {
        return false;
    }
    if contains_sensitive_value(normalized) {
        return false;
    }
    !normalize_patterns(custom_patterns.iter().map(String::as_str))
        .iter()
        .any(|pattern| glob_matches(normalized, pattern))
}

/// `/^Connecting to .+\.\.\.$/`
fn is_connecting_status(text: &str) -> bool {
    const PREFIX: &str = "Connecting to ";
    const SUFFIX: &str = "...";
    if text.len() < PREFIX.len() + 1 + SUFFIX.len()
        || !text.starts_with(PREFIX)
        || !text.ends_with(SUFFIX)
    {
        return false;
    }
    let middle = &text[PREFIX.len()..text.len() - SUFFIX.len()];
    !middle.is_empty() && !middle.chars().any(is_line_terminator)
}

/// `globMatches`: `^pattern$` with `*` → `.*`, `?` → `.`, flags `iu`.
fn glob_matches(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    // prev[j] / cur[j]: t[..i] matches p[..j].
    let mut prev = vec![false; p.len() + 1];
    prev[0] = true;
    for j in 1..=p.len() {
        prev[j] = prev[j - 1] && p[j - 1] == '*';
    }
    for &tc in &t {
        let mut cur = vec![false; p.len() + 1];
        for j in 1..=p.len() {
            let pc = p[j - 1];
            cur[j] = match pc {
                '*' => cur[j - 1] || (!is_line_terminator(tc) && prev[j]),
                '?' => !is_line_terminator(tc) && prev[j - 1],
                _ => prev[j - 1] && chars_eq_ignore_case(tc, pc),
            };
        }
        prev = cur;
    }
    prev[p.len()]
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// `isShellReference`: `$NAME`, `${NAME}`, `$(…)` or `%NAME%`, optionally quoted.
fn is_shell_reference(value: &str) -> bool {
    let v = js_trim(value);
    let v = v.strip_prefix(['\'', '"']).unwrap_or(v);
    let v = v.strip_suffix(['\'', '"']).unwrap_or(v);
    let c: Vec<char> = v.chars().collect();
    is_dollar_variable(&c) || is_command_substitution(v) || is_percent_variable(&c)
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// `/^\$\{?[A-Za-z_][A-Za-z0-9_]*\}?$/`
fn is_dollar_variable(c: &[char]) -> bool {
    if c.first() != Some(&'$') {
        return false;
    }
    let mut i = 1;
    if c.get(i) == Some(&'{') {
        i += 1;
    }
    if !c.get(i).is_some_and(|&ch| is_ident_start(ch)) {
        return false;
    }
    i += 1 + run_len(c, i + 1, is_word);
    if c.get(i) == Some(&'}') {
        i += 1;
    }
    i == c.len()
}

/// `/^\$\(.+\)$/`
fn is_command_substitution(v: &str) -> bool {
    v.len() >= 4
        && v.starts_with("$(")
        && v.ends_with(')')
        && !v[2..v.len() - 1].chars().any(is_line_terminator)
}

/// `/^%[A-Za-z_][A-Za-z0-9_]*%$/`
fn is_percent_variable(c: &[char]) -> bool {
    c.len() >= 3
        && c[0] == '%'
        && c[c.len() - 1] == '%'
        && is_ident_start(c[1])
        && c[2..c.len() - 1].iter().all(|&ch| is_word(ch))
}

/// Keyword alternatives of `SENSITIVE_NAME`, in JS alternation order.
const SENSITIVE_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "pass",
    "passwd",
    "secret",
    "api_key",
    "api-key",
    "apikey",
    "access_key",
    "access-key",
    "accesskey",
    "token",
    "private_key",
    "private-key",
    "privatekey",
    "client_secret",
    "client-secret",
    "clientsecret",
];

/// End positions of `SENSITIVE_NAME` matched case-insensitively at `start`:
/// `(?:[a-z][a-z0-9]*[_-])*` followed by a keyword. Greedy order (most prefix
/// segments first), like the JS regex engine.
fn sensitive_name_ends(t: &[char], start: usize) -> Vec<usize> {
    let mut keyword_starts = vec![start];
    let mut p = start;
    loop {
        if !t.get(p).is_some_and(char::is_ascii_alphabetic) {
            break;
        }
        let q = p + 1 + run_len(t, p + 1, |c| c.is_ascii_alphanumeric());
        if !t.get(q).is_some_and(|&c| c == '_' || c == '-') {
            break;
        }
        p = q + 1;
        keyword_starts.push(p);
    }
    keyword_starts
        .iter()
        .rev()
        .flat_map(|&k| {
            SENSITIVE_KEYWORDS
                .iter()
                .filter_map(move |kw| lit_at(t, k, kw, true))
        })
        .collect()
}

/// `containsSensitiveShellValue`: conservative credential detector. It checks
/// values, not the mere presence of words such as "token".
fn contains_sensitive_value(command: &str) -> bool {
    if command.is_empty() {
        return false;
    }
    let t: Vec<char> = command.chars().collect();
    has_known_token(&t)
        || has_private_key_header(command)
        || has_url_credentials(&t)
        || first_authorization_value(&t).is_some_and(|v| !is_shell_reference(&v))
        || first_sensitive_header_value(&t).is_some_and(|v| !is_shell_reference(&v))
        || has_user_password_option(&t)
        || sensitive_assignment_values(&t)
            .iter()
            .any(|v| !is_shell_reference(v))
        || sensitive_option_values(&t)
            .iter()
            .any(|v| !is_shell_reference(v))
        || has_compact_password(&t, "mysql", &["", "admin", "dump"], false)
        || has_compact_password(&t, "sshpass", &[""], true)
}

/// `\bPREFIX[class]{min,}\b` (or exactly `{min}` when `exact`).
struct TokenRule {
    prefixes: &'static [&'static str],
    class: fn(char) -> bool,
    min: usize,
    exact: bool,
}

fn upper_or_digit(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit()
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn word_or_dash(c: char) -> bool {
    is_word(c) || c == '-'
}

fn alnum_or_dash(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

const TOKEN_RULES: &[TokenRule] = &[
    // \bAKIA[0-9A-Z]{16}\b, \bASIA[0-9A-Z]{16}\b
    TokenRule {
        prefixes: &["AKIA", "ASIA"],
        class: upper_or_digit,
        min: 16,
        exact: true,
    },
    // \bgh[pousr]_[A-Za-z0-9]{20,}\b
    TokenRule {
        prefixes: &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"],
        class: alnum,
        min: 20,
        exact: false,
    },
    // \bgithub_pat_[A-Za-z0-9_]{20,}\b
    TokenRule {
        prefixes: &["github_pat_"],
        class: is_word,
        min: 20,
        exact: false,
    },
    // \bglpat-[A-Za-z0-9_-]{16,}\b
    TokenRule {
        prefixes: &["glpat-"],
        class: word_or_dash,
        min: 16,
        exact: false,
    },
    // \bxox[baprs]-[A-Za-z0-9-]{10,}\b
    TokenRule {
        prefixes: &["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"],
        class: alnum_or_dash,
        min: 10,
        exact: false,
    },
    // \bsk_(?:live|test)_[A-Za-z0-9]{16,}\b
    TokenRule {
        prefixes: &["sk_live_", "sk_test_"],
        class: alnum,
        min: 16,
        exact: false,
    },
    // \bsk-(?:(?:proj|svcacct)-)?[A-Za-z0-9_-]{20,}\b
    TokenRule {
        prefixes: &["sk-proj-", "sk-svcacct-", "sk-"],
        class: word_or_dash,
        min: 20,
        exact: false,
    },
    // \bnpm_[A-Za-z0-9]{20,}\b
    TokenRule {
        prefixes: &["npm_"],
        class: alnum,
        min: 20,
        exact: false,
    },
    // \bAIza[0-9A-Za-z_-]{30,}\b
    TokenRule {
        prefixes: &["AIza"],
        class: word_or_dash,
        min: 30,
        exact: false,
    },
];

fn has_known_token(t: &[char]) -> bool {
    (0..t.len()).any(|i| {
        if i > 0 && is_word(t[i - 1]) {
            return false;
        }
        TOKEN_RULES.iter().any(|rule| {
            rule.prefixes.iter().any(|prefix| {
                let Some(p) = lit_at(t, i, prefix, false) else {
                    return false;
                };
                let run = run_len(t, p, rule.class);
                if rule.exact {
                    run >= rule.min && at_word_boundary(t, p + rule.min)
                } else {
                    (rule.min..=run).any(|len| at_word_boundary(t, p + len))
                }
            })
        }) || is_jwt_at(t, i)
    })
}

/// `\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b`
fn is_jwt_at(t: &[char], i: usize) -> bool {
    let Some(mut p) = lit_at(t, i, "eyJ", false) else {
        return false;
    };
    for _ in 0..2 {
        let run = run_len(t, p, word_or_dash);
        if run < 8 || t.get(p + run) != Some(&'.') {
            return false;
        }
        p += run + 1;
    }
    let run = run_len(t, p, word_or_dash);
    (8..=run).any(|len| at_word_boundary(t, p + len))
}

/// `/-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----/`
fn has_private_key_header(text: &str) -> bool {
    [
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----",
        "-----BEGIN EC PRIVATE KEY-----",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
    ]
    .iter()
    .any(|header| text.contains(header))
}

/// `/\b[a-z][a-z0-9+.-]*:\/\/[^\s/@:]+:[^\s/@]+@/i`, e.g. `postgres://user:pw@host`.
fn has_url_credentials(t: &[char]) -> bool {
    let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-');
    (0..t.len()).any(|p| {
        if lit_at(t, p, "://", false).is_none() {
            return false;
        }
        let mut s = p;
        let mut scheme_ok = false;
        while s > 0 && scheme_char(t[s - 1]) {
            s -= 1;
            if t[s].is_ascii_alphabetic() && (s == 0 || !is_word(t[s - 1])) {
                scheme_ok = true;
            }
        }
        if !scheme_ok {
            return false;
        }
        let user_start = p + 3;
        let user = run_len(t, user_start, |c| {
            !is_js_space(c) && !matches!(c, '/' | '@' | ':')
        });
        let colon = user_start + user;
        if user == 0 || t.get(colon) != Some(&':') {
            return false;
        }
        let pass = run_len(t, colon + 1, |c| !is_js_space(c) && !matches!(c, '/' | '@'));
        pass > 0 && t.get(colon + 1 + pass) == Some(&'@')
    })
}

/// `[^\s'";|]`
fn is_header_value_char(c: char) -> bool {
    !is_js_space(c) && !matches!(c, '\'' | '"' | ';' | '|')
}

/// `[^\s;&|]`
fn is_assignment_value_char(c: char) -> bool {
    !is_js_space(c) && !matches!(c, ';' | '&' | '|')
}

fn capture(t: &[char], start: usize, class: fn(char) -> bool) -> Option<String> {
    let len = run_len(t, start, class);
    (len > 0).then(|| t[start..start + len].iter().collect())
}

/// First capture of `/\bauthorization\s*:\s*(?:bearer|basic)\s+([^\s'";|]+)/i`.
fn first_authorization_value(t: &[char]) -> Option<String> {
    (0..t.len()).find_map(|i| {
        if i > 0 && is_word(t[i - 1]) {
            return None;
        }
        let p = skip_ws(t, lit_at(t, i, "authorization", true)?);
        if t.get(p) != Some(&':') {
            return None;
        }
        let p = skip_ws(t, p + 1);
        let after = lit_at(t, p, "bearer", true).or_else(|| lit_at(t, p, "basic", true))?;
        let value_start = skip_ws(t, after);
        if value_start == after {
            return None;
        }
        capture(t, value_start, is_header_value_char)
    })
}

/// First capture of `\bSENSITIVE_NAME\s*:\s*([^\s'";|]+)` (flag `i`).
fn first_sensitive_header_value(t: &[char]) -> Option<String> {
    (0..t.len()).find_map(|s| {
        if s > 0 && is_word(t[s - 1]) {
            return None;
        }
        sensitive_name_ends(t, s).into_iter().find_map(|end| {
            let p = skip_ws(t, end);
            if t.get(p) != Some(&':') {
                return None;
            }
            capture(t, skip_ws(t, p + 1), is_header_value_char)
        })
    })
}

/// `/(?:^|\s)(?:-u|--user)\s+(?:['"])?[^\s:'"]+:[^\s'"]+/i`
fn has_user_password_option(t: &[char]) -> bool {
    option_starts(t).any(|st| {
        let Some(after) = lit_at(t, st, "-u", true).or_else(|| lit_at(t, st, "--user", true))
        else {
            return false;
        };
        let mut p = skip_ws(t, after);
        if p == after {
            return false;
        }
        if matches!(t.get(p), Some('\'' | '"')) {
            p += 1;
        }
        let user = run_len(t, p, |c| !is_js_space(c) && !matches!(c, ':' | '\'' | '"'));
        user > 0
            && t.get(p + user) == Some(&':')
            && run_len(t, p + user + 1, |c| {
                !is_js_space(c) && !matches!(c, '\'' | '"')
            }) > 0
    })
}

/// Positions matched right after `(?:^|\s)`.
fn option_starts(t: &[char]) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain((0..t.len()).filter(|&i| is_js_space(t[i])).map(|i| i + 1))
}

/// Captures of `(?:^|[\s;&|])(?:export\s+)?SENSITIVE_NAME\s*=\s*([^\s;&|]+)` (flags `ig`).
fn sensitive_assignment_values(t: &[char]) -> Vec<String> {
    let starts = std::iter::once(0).chain(
        (0..t.len())
            .filter(|&i| !is_assignment_value_char(t[i]))
            .map(|i| i + 1),
    );
    starts
        .filter_map(|st| {
            let mut name_starts = Vec::with_capacity(2);
            if let Some(after) = lit_at(t, st, "export", true) {
                let p = skip_ws(t, after);
                if p > after {
                    name_starts.push(p);
                }
            }
            name_starts.push(st);
            name_starts.into_iter().find_map(|ns| {
                sensitive_name_ends(t, ns).into_iter().find_map(|end| {
                    let p = skip_ws(t, end);
                    if t.get(p) != Some(&'=') {
                        return None;
                    }
                    capture(t, skip_ws(t, p + 1), is_assignment_value_char)
                })
            })
        })
        .collect()
}

/// Captures of `(?:^|\s)--?SENSITIVE_NAME(?:\s+|=)([^\s;&|]+)` (flags `ig`).
fn sensitive_option_values(t: &[char]) -> Vec<String> {
    option_starts(t)
        .filter_map(|st| {
            ["--", "-"].iter().find_map(|dashes| {
                let ns = lit_at(t, st, dashes, false)?;
                sensitive_name_ends(t, ns).into_iter().find_map(|end| {
                    let value_start = match t.get(end) {
                        Some(&c) if is_js_space(c) => skip_ws(t, end),
                        Some('=') => end + 1,
                        _ => return None,
                    };
                    capture(t, value_start, is_assignment_value_char)
                })
            })
        })
        .collect()
}

/// `/\bmysql(?:admin|dump)?\b[^\r\n;&|]*\s-p[^\s;&|]+/i` and
/// `/\bsshpass\b[^\r\n;&|]*\s-p\s*[^\s;&|]+/i` (`space_after_flag`).
fn has_compact_password(
    t: &[char],
    program: &str,
    suffixes: &[&str],
    space_after_flag: bool,
) -> bool {
    (0..t.len()).any(|s| {
        if s > 0 && is_word(t[s - 1]) {
            return false;
        }
        let Some(base) = lit_at(t, s, program, true) else {
            return false;
        };
        suffixes.iter().any(|suffix| {
            let Some(end) = lit_at(t, base, suffix, true) else {
                return false;
            };
            if !at_word_boundary(t, end) {
                return false;
            }
            let region = run_len(t, end, |c| !matches!(c, '\r' | '\n' | ';' | '&' | '|'));
            (end..=end + region).any(|w| {
                if !t.get(w).is_some_and(|&c| is_js_space(c)) {
                    return false;
                }
                let Some(after_flag) = lit_at(t, w + 1, "-p", true) else {
                    return false;
                };
                let value_start = if space_after_flag {
                    skip_ws(t, after_flag)
                } else {
                    after_flag
                };
                t.get(value_start)
                    .is_some_and(|&c| is_assignment_value_char(c))
            })
        })
    })
}

// ---------------------------------------------------------------------------
// Quality (shared/shellHistoryQuality.ts)
// ---------------------------------------------------------------------------

/// `isPlausibleShellCommand`: structural check that drops prompt-prefixed lines,
/// pipeline/continuation fragments, control characters and unbalanced quotes.
pub fn is_plausible_command(command: &str) -> bool {
    let text = js_trim(command);
    if text.is_empty() {
        return false;
    }
    if text
        .chars()
        .any(|c| matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'))
    {
        return false;
    }
    // A fragment of a pipeline, list or redirection (e.g. captured after "> ").
    if text.starts_with(['|', '&', ';', ')', '}', '>', '<', '=']) {
        return false;
    }
    // Incomplete: the shell would have waited for a continuation line.
    if text.ends_with(['|', '\\']) || text.ends_with("&&") {
        return false;
    }
    let t: Vec<char> = text.chars().collect();
    if has_user_host_prompt(&t) || has_bracket_prompt(&t) {
        return false;
    }
    quotes_balanced(&t)
}

/// `/^[^\s@]+@[^\s:]+[:\s][^\s]*[$#%]\s/` ("ops@host:~$ ls").
fn has_user_host_prompt(t: &[char]) -> bool {
    let user = run_len(t, 0, |c| !is_js_space(c) && c != '@');
    if user == 0 || t.get(user) != Some(&'@') {
        return false;
    }
    let host_start = user + 1;
    let host = run_len(t, host_start, |c| !is_js_space(c) && c != ':');
    let sep = host_start + host;
    if host == 0 || !t.get(sep).is_some_and(|&c| c == ':' || is_js_space(c)) {
        return false;
    }
    let rest = sep + 1;
    let end = rest + run_len(t, rest, |c| !is_js_space(c));
    end > rest
        && matches!(t[end - 1], '$' | '#' | '%')
        && t.get(end).is_some_and(|&c| is_js_space(c))
}

/// `/^\[[^\]]+@[^\]]+\][$#%]\s/` ("[root@host ~]# ls").
fn has_bracket_prompt(t: &[char]) -> bool {
    if t.first() != Some(&'[') {
        return false;
    }
    let content_len = run_len(t, 1, |c| c != ']');
    let close = 1 + content_len;
    if t.get(close) != Some(&']') {
        return false;
    }
    let content = &t[1..close];
    let has_at = content.len() >= 3 && content[1..content.len() - 1].contains(&'@');
    has_at
        && matches!(t.get(close + 1), Some('$' | '#' | '%'))
        && t.get(close + 2).is_some_and(|&c| is_js_space(c))
}

/// `quotesBalanced`: unterminated quotes mean only part of a wrapped line was read.
fn quotes_balanced(t: &[char]) -> bool {
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < t.len() {
        let ch = t[i];
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            _ if ch == '\\' => i += 1,
            Some(_) => {
                if ch == '"' {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
            }
        }
        i += 1;
    }
    quote.is_none()
}

// ---------------------------------------------------------------------------
// JS-compatible text helpers
// ---------------------------------------------------------------------------

/// JS `\s` / `String.prototype.trim` whitespace (Unicode `White_Space` minus U+0085, plus U+FEFF).
fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// Characters JS `.` does not match.
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// JS `\w` (non-unicode mode).
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// JS `\b` at index `i` (end of text counts as a non-word character).
fn at_word_boundary(t: &[char], i: usize) -> bool {
    let before = i > 0 && t.get(i - 1).is_some_and(|&c| is_word(c));
    let after = t.get(i).is_some_and(|&c| is_word(c));
    before != after
}

/// `.replace(/\r?\n/g, ' ')`
fn replace_newlines(s: &str) -> String {
    s.replace("\r\n", " ").replace('\n', " ")
}

/// `.slice(0, max)` counted in UTF-16 units, without splitting a surrogate pair.
fn truncate_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    for (index, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            return s[..index].to_string();
        }
    }
    s.to_string()
}

/// Number of consecutive chars from `start` satisfying `class`.
fn run_len(t: &[char], start: usize, class: impl Fn(char) -> bool) -> usize {
    t.get(start..)
        .map_or(0, |rest| rest.iter().take_while(|&&c| class(c)).count())
}

fn skip_ws(t: &[char], start: usize) -> usize {
    start + run_len(t, start, is_js_space)
}

/// If `lit` occurs at `start` (ASCII case-insensitive when `ignore_case`), the index after it.
fn lit_at(t: &[char], start: usize, lit: &str, ignore_case: bool) -> Option<usize> {
    let mut p = start;
    for expected in lit.chars() {
        let actual = *t.get(p)?;
        let same = if ignore_case {
            actual.eq_ignore_ascii_case(&expected)
        } else {
            actual == expected
        };
        if !same {
            return None;
        }
        p += 1;
    }
    Some(p)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn db() -> AppDatabase {
        AppDatabase::open_in_memory().expect("open in-memory db")
    }

    fn commands(items: &[ShellHistoryItem]) -> Vec<&str> {
        items.iter().map(|item| item.command.as_str()).collect()
    }

    fn store(command: &str) -> bool {
        should_store_command(command, &[])
    }

    #[test]
    fn leading_space_and_blank_rejected() {
        assert!(!store(" ls -la"));
        assert!(!store("\tls"));
        assert!(!store("   "));
        assert!(!store(""));
        assert!(store("ls -la"));
        assert!(!store("Connecting to prod.example.com..."));
    }

    #[test]
    fn sensitive_values_rejected() {
        assert!(!store("aws configure set key AKIAABCDEFGHIJKLMNOP"));
        assert!(!store("mysql -u root -psecret db"));
        assert!(!store("mysqldump -uroot -phunter2 db > d.sql"));
        assert!(!store("sshpass -p hunter2 ssh host"));
        assert!(!store("export API_KEY=abc"));
        assert!(!store("DB_PASSWORD=abc ./run.sh"));
        assert!(!store("deploy --token abc123"));
        assert!(!store("deploy --client-secret=abc123"));
        assert!(!store("psql postgres://user:pass@db.local/app"));
        assert!(!store("curl -u admin:pw https://x"));
        assert!(!store("curl -H 'Authorization: Bearer abc.def'"));
        assert!(!store("curl -H 'X-Api-Key: abcdef'"));
        assert!(!store(
            "git clone https://ghp_abcdefghijklmnopqrstuvwxyz0123@github.com/x"
        ));
        assert!(!store("echo -----BEGIN OPENSSH PRIVATE KEY-----"));
    }

    #[test]
    fn shell_references_and_plain_words_allowed() {
        assert!(store("export TOKEN=$TOKEN"));
        assert!(store("export API_KEY=\"${API_KEY}\""));
        assert!(store("TOKEN=$(whoami) ./deploy.sh"));
        assert!(store("set PASSWORD=%PASSWORD%"));
        assert!(store("curl -H 'Authorization: Bearer $TOKEN'"));
        assert!(store("grep token config.yml"));
        assert!(store("mysql -u root -p db"));
        assert!(store("git clone https://github.com/x/y"));
        assert!(store("echo AKIAABCDEFGHIJKLMNOPQ")); // 17 chars: no word boundary
    }

    #[test]
    fn exclude_globs_match_case_insensitively() {
        let patterns = vec!["kubectl * secret*".to_string(), "rm -rf ?".to_string()];
        assert!(!should_store_command("kubectl get Secrets", &patterns));
        assert!(!should_store_command(
            "KUBECTL describe secret x",
            &patterns
        ));
        assert!(!should_store_command("rm -rf /", &patterns));
        assert!(should_store_command("rm -rf /tmp", &patterns));
        assert!(should_store_command("kubectl get pods", &patterns));
        // Regex metacharacters are literal.
        let literal = vec!["a.c (x)".to_string()];
        assert!(!should_store_command("A.C (X)", &literal));
        assert!(should_store_command("abc (x)", &literal));
    }

    #[test]
    fn normalize_patterns_trims_dedupes_and_limits() {
        let value = json!(["  ls* ", "ls*", "", 3, "x".repeat(200)]);
        let normalized = normalize_exclude_patterns(&value);
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0], "ls*");
        assert_eq!(normalized[1].len(), MAX_EXCLUDE_PATTERN_CHARS);
        assert_eq!(
            normalize_exclude_patterns(&json!("ls*")),
            Vec::<String>::new()
        );
        let many: Vec<String> = (0..50).map(|i| format!("p{i}")).collect();
        assert_eq!(
            normalize_exclude_patterns(&json!(many)).len(),
            MAX_EXCLUDE_PATTERNS
        );
    }

    #[test]
    fn plausibility_checks() {
        assert!(is_plausible_command("ls -la | grep foo"));
        assert!(is_plausible_command("echo \"it's fine\""));
        assert!(is_plausible_command("echo don\\'t"));
        assert!(!is_plausible_command("ops@host:~$ ls"));
        assert!(!is_plausible_command("root@srv /var/log# tail -f x"));
        assert!(!is_plausible_command("[root@host ~]# ls"));
        assert!(!is_plausible_command("cat file |"));
        assert!(!is_plausible_command("make && "));
        assert!(!is_plausible_command("echo a \\"));
        assert!(!is_plausible_command("echo 'unterminated"));
        assert!(!is_plausible_command("echo \"unterminated"));
        assert!(!is_plausible_command("| grep foo"));
        assert!(!is_plausible_command("> out.txt"));
        assert!(!is_plausible_command("ls\u{1b}[A"));
        assert!(!is_plausible_command("   "));
        assert!(is_plausible_command("git log --format=%h"));
        assert!(is_plausible_command("ssh user@host"));
    }

    #[test]
    fn push_dedupes_moves_to_front_and_limits() {
        let db = db();
        push(&db, "c1", "ls", &[]).expect("push");
        push(&db, "c1", "pwd", &[]).expect("push");
        let items = push(&db, "c1", "ls\n", &[]).expect("push");
        assert_eq!(commands(&items), ["ls", "pwd"]);
        assert_eq!(commands(&list(&db, "c1")), ["ls", "pwd"]);

        // Rejected commands leave history unchanged.
        let items = push(&db, "c1", " secret-cmd", &[]).expect("push");
        assert_eq!(commands(&items), ["ls", "pwd"]);
        let items = push(&db, "c1", "cat |", &[]).expect("push");
        assert_eq!(commands(&items), ["ls", "pwd"]);
        let items = push(&db, "c1", "kubectl get secret", &["kubectl*".to_string()]).expect("push");
        assert_eq!(commands(&items), ["ls", "pwd"]);
        assert_eq!(
            commands(&push(&db, "", "ls", &[]).expect("push")),
            Vec::<&str>::new()
        );

        for i in 0..205 {
            push(&db, "c2", &format!("echo {i}"), &[]).expect("push");
        }
        let items = list(&db, "c2");
        assert_eq!(items.len(), MAX_PER_CONNECTION);
        assert_eq!(items[0].command, "echo 204");
        assert_eq!(items[MAX_PER_CONNECTION - 1].command, "echo 5");
    }

    #[test]
    fn push_truncates_long_commands() {
        let db = db();
        let long = format!("echo {}", "a".repeat(3000));
        let items = push(&db, "c1", &long, &[]).expect("push");
        assert_eq!(items[0].command.len(), MAX_COMMAND_CHARS);
    }

    #[test]
    fn push_bounds_connection_count() {
        let db = db();
        let records: Vec<(String, Value)> = (0..MAX_CONNECTIONS)
            .map(|i| {
                let id = format!("conn-{i}");
                let at = 1000 + i64::try_from(i).expect("small index");
                let record =
                    json!({ "connectionId": id, "items": [{ "command": "ls", "at": at }] });
                (id, record)
            })
            .collect();
        db.replace_collection(Collections::SHELL_COMMAND_HISTORY, &records)
            .expect("seed");
        push(&db, "new-conn", "uptime", &[]).expect("push");
        let count = db
            .count_collection(Collections::SHELL_COMMAND_HISTORY)
            .expect("count");
        assert_eq!(count, u64::try_from(MAX_CONNECTIONS).expect("fits"));
        assert_eq!(commands(&list(&db, "conn-0")), Vec::<&str>::new());
        assert_eq!(commands(&list(&db, "conn-1")), ["ls"]);
        assert_eq!(commands(&list(&db, "new-conn")), ["uptime"]);
    }

    #[test]
    fn remove_and_clear() {
        let db = db();
        push(&db, "c1", "ls", &[]).expect("push");
        push(&db, "c1", "pwd", &[]).expect("push");
        push(&db, "c2", "uptime", &[]).expect("push");

        let items = remove(&db, "c1", " ls ").expect("remove");
        assert_eq!(commands(&items), ["pwd"]);
        assert_eq!(commands(&list(&db, "c1")), ["pwd"]);
        assert_eq!(
            commands(&remove(&db, "missing", "ls").expect("remove")),
            Vec::<&str>::new()
        );

        // Removing the last item drops the record.
        assert_eq!(
            commands(&remove(&db, "c1", "pwd").expect("remove")),
            Vec::<&str>::new()
        );
        assert!(
            db.get_document::<Value>(Collections::SHELL_COMMAND_HISTORY, "c1")
                .expect("get")
                .is_none()
        );

        push(&db, "c1", "ls", &[]).expect("push");
        clear(&db, Some("c1")).expect("clear");
        assert_eq!(commands(&list(&db, "c1")), Vec::<&str>::new());
        assert_eq!(commands(&list(&db, "c2")), ["uptime"]);

        push(&db, "c1", "ls", &[]).expect("push");
        clear(&db, None).expect("clear");
        assert_eq!(commands(&list(&db, "c1")), Vec::<&str>::new());
        assert_eq!(commands(&list(&db, "c2")), Vec::<&str>::new());
    }

    #[test]
    fn prune_excluded_removes_matching_items() {
        let db = db();
        push(&db, "c1", "ls", &[]).expect("push");
        push(&db, "c1", "kubectl get pods", &[]).expect("push");
        push(&db, "c2", "kubectl logs x", &[]).expect("push");
        assert!(!prune_excluded(&db, &[]).expect("prune"));
        assert!(prune_excluded(&db, &["kubectl *".to_string()]).expect("prune"));
        assert_eq!(commands(&list(&db, "c1")), ["ls"]);
        assert!(
            db.get_document::<Value>(Collections::SHELL_COMMAND_HISTORY, "c2")
                .expect("get")
                .is_none()
        );
    }

    #[test]
    fn electron_records_round_trip() {
        let db = db();
        let records = vec![
            (
                "conn-a".to_string(),
                json!({
                    "connectionId": "conn-a",
                    "items": [
                        { "command": "docker ps  ", "at": 1_700_000_000_000_i64 },
                        { "command": "mysql -psecret", "at": 1 },
                        { "command": "ops@host:~$ ls", "at": 2 },
                        { "command": "   ", "at": 3 },
                        { "command": 42, "at": 4 },
                        null,
                        { "command": "uptime", "at": 1_700_000_000_123.0 },
                        { "command": "whoami" }
                    ]
                }),
            ),
            ("broken".to_string(), json!({ "connectionId": "broken" })),
        ];
        db.replace_collection(Collections::SHELL_COMMAND_HISTORY, &records)
            .expect("seed");

        let items = list(&db, "conn-a");
        assert_eq!(commands(&items), ["docker ps", "uptime", "whoami"]);
        assert_eq!(items[0].at, 1_700_000_000_000);
        assert_eq!(items[1].at, 1_700_000_000_123);
        assert!(items[2].at > 0);
        assert_eq!(commands(&list(&db, "broken")), Vec::<&str>::new());

        push(&db, "conn-a", "df -h", &[]).expect("push");
        let raw: Value = db
            .get_document(Collections::SHELL_COMMAND_HISTORY, "conn-a")
            .expect("get")
            .expect("record exists");
        assert_eq!(raw["connectionId"], "conn-a");
        assert_eq!(raw["items"][0]["command"], "df -h");
        assert!(raw["items"][0]["at"].is_i64());
        assert_eq!(raw["items"][1]["command"], "docker ps");
        assert_eq!(raw["items"][1]["at"], 1_700_000_000_000_i64);
        assert_eq!(raw["items"].as_array().map(Vec::len), Some(4));
        // The malformed record is dropped on save, as Electron does.
        assert!(
            db.get_document::<Value>(Collections::SHELL_COMMAND_HISTORY, "broken")
                .expect("get")
                .is_none()
        );
    }
}
