use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MAX_OSC_BUF_LEN: usize = 4096;
const MAX_LINE_BUF_LEN: usize = 4096;
const MAX_PROMPT_LINE_LEN: usize = 512;
const MAX_PROMPT_TAIL_LEN: usize = 1024;
const PWD_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PWD_DRAIN_DURATION: Duration = Duration::from_millis(40);
static PWD_PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct PwdProbe {
    start_marker: String,
    end_marker: String,
    buffer: String,
    started: bool,
    expires_at: Instant,
    suppress_only: bool,
}

/// Tracks a terminal session's current working directory from PTY output
/// (OSC 7, OSC 0/2 titles, classic shell prompts), user-typed `cd` commands,
/// and optional hidden interactive `pwd` probes.
#[derive(Debug, Clone, Default)]
pub struct TerminalPwdTracker {
    home_path: Option<String>,
    pwd: Option<String>,
    previous_pwd: Option<String>,
    shell_reports_pwd: bool,
    osc_buf: String,
    prompt_tail: String,
    line_buf: String,
    probe: Option<PwdProbe>,
    drain_until: Option<Instant>,
}

impl TerminalPwdTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn init_home(&mut self, home: &str) {
        let trimmed = home.trim();
        if !is_absolute_posix(trimmed) {
            return;
        }
        let normalized = normalize_posix_path(trimmed);
        if self.home_path.is_none() {
            self.home_path = Some(normalized.clone());
        }
        if self.pwd.is_none() {
            self.pwd = Some(normalized.clone());
            self.previous_pwd = Some(normalized);
        }
    }

    pub fn home_path(&self) -> Option<&str> {
        self.home_path.as_deref()
    }

    pub fn start_pwd_probe(&mut self) -> String {
        let seq = PWD_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
        let token = format!("{seq:x}");
        let start_marker = format!("__LITECONNECT_PWD_{token}_START__");
        let end_marker = format!("__LITECONNECT_PWD_{token}_END__");
        self.probe = Some(PwdProbe {
            start_marker,
            end_marker,
            buffer: String::new(),
            started: false,
            expires_at: Instant::now() + PWD_PROBE_TIMEOUT,
            suppress_only: false,
        });
        self.drain_until = None;
        self.line_buf.clear();
        format!(
            "\x15_lssh_a=__LITECONNECT_; _lssh_b=PWD_{token}_; printf '\\n%s%sSTART__\\n' \"$_lssh_a\" \"$_lssh_b\"; pwd; printf '\\n%s%sEND__\\n' \"$_lssh_a\" \"$_lssh_b\"; unset _lssh_a _lssh_b\r"
        )
    }

    /// Filters PTY output through any active hidden `pwd` probe state machine.
    /// Returns `(visible_bytes_for_terminal, detected_pwd)`.
    pub fn filter_pty_output(&mut self, bytes: &[u8]) -> (Vec<u8>, Option<String>) {
        if let Some(until) = self.drain_until {
            if Instant::now() < until {
                return (Vec::new(), None);
            }
            self.drain_until = None;
        }

        let Some(mut probe) = self.probe.take() else {
            return (bytes.to_vec(), None);
        };

        if Instant::now() >= probe.expires_at {
            if !probe.suppress_only {
                probe.suppress_only = true;
                probe.expires_at = Instant::now() + PWD_PROBE_TIMEOUT;
                // Keep suppressing late probe output if we already started seeing it,
                // otherwise release timeout cleanly.
                if probe.started {
                    self.probe = Some(probe);
                }
            }
            return (bytes.to_vec(), None);
        }

        let chunk = String::from_utf8_lossy(bytes);
        probe.buffer.push_str(&chunk);

        if !probe.started {
            if let Some(start_idx) = probe.buffer.find(&probe.start_marker) {
                probe.started = true;
                let after_start = start_idx + probe.start_marker.len();
                probe.buffer.drain(..after_start);
            } else {
                let hold = marker_prefix_holdback(&probe.buffer, &probe.start_marker);
                if hold > 0 {
                    let cut = probe.buffer.len() - hold;
                    probe.buffer.drain(..cut);
                } else {
                    probe.buffer.clear();
                }
                self.probe = Some(probe);
                return (Vec::new(), None);
            }
        }

        if let Some(end_idx) = probe.buffer.find(&probe.end_marker) {
            let inner = probe.buffer[..end_idx].to_owned();
            let after = probe.buffer[end_idx + probe.end_marker.len()..].to_owned();
            self.drain_until = Some(Instant::now() + PWD_DRAIN_DURATION);
            let extracted = if probe.suppress_only {
                None
            } else {
                extract_pwd_from_probe_output(&inner)
            };
            if let Some(ref pwd) = extracted {
                let _ = self.apply_pwd(pwd.clone());
            }
            return (after.into_bytes(), extracted);
        }

        self.probe = Some(probe);
        (Vec::new(), None)
    }

    pub fn current_pwd(&self) -> Option<&str> {
        self.pwd.as_deref()
    }

    pub fn set_verified_pwd(&mut self, path: &str) {
        let trimmed = path.trim();
        if !is_absolute_posix(trimmed) {
            return;
        }
        let normalized = normalize_posix_path(trimmed);
        let _ = self.apply_pwd(normalized);
    }

    /// Processes a chunk of PTY output bytes and returns `Some(new_pwd)` if
    /// the tracked working directory changed.
    pub fn feed_pty_output(&mut self, bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() {
            return None;
        }
        let chunk = String::from_utf8_lossy(bytes);
        let combined: Cow<'_, str> = if self.osc_buf.is_empty() {
            Cow::Borrowed(chunk.as_ref())
        } else {
            let mut merged = std::mem::take(&mut self.osc_buf);
            merged.push_str(&chunk);
            Cow::Owned(merged)
        };

        let mut changed_pwd: Option<String> = None;
        let mut saw_osc_pwd = false;

        let (osc_events, trailing_incomplete) = extract_osc_sequences(&combined);
        if let Some(incomplete) = trailing_incomplete
            && incomplete.len() <= MAX_OSC_BUF_LEN
        {
            incomplete.clone_into(&mut self.osc_buf);
        }

        for payload in osc_events {
            if let Some(uri) = payload.strip_prefix("7;") {
                if let Some(decoded) = parse_osc7_uri(uri) {
                    self.shell_reports_pwd = true;
                    saw_osc_pwd = true;
                    if self.apply_pwd(decoded.clone()) {
                        changed_pwd = Some(decoded);
                    }
                }
            } else if !self.shell_reports_pwd
                && let Some(title) = payload
                    .strip_prefix("0;")
                    .or_else(|| payload.strip_prefix("2;"))
                && let Some(path) = self.parse_osc_title_path(title)
            {
                saw_osc_pwd = true;
                if self.apply_pwd(path.clone()) {
                    changed_pwd = Some(path);
                }
            }
        }

        if !self.shell_reports_pwd && !saw_osc_pwd {
            let stripped = strip_ansi_sequences(&chunk);
            self.prompt_tail.push_str(&stripped);
            if self.prompt_tail.len() > MAX_PROMPT_TAIL_LEN {
                let mut cut = self.prompt_tail.len() - MAX_PROMPT_TAIL_LEN;
                while cut < self.prompt_tail.len() && !self.prompt_tail.is_char_boundary(cut) {
                    cut += 1;
                }
                self.prompt_tail.drain(..cut);
            }
            let tail_snapshot = self.prompt_tail.clone();
            if let Some(path) = self.parse_prompt_pwd(&tail_snapshot)
                && self.apply_pwd(path.clone())
            {
                changed_pwd = Some(path);
            }
        }

        changed_pwd
    }

    /// Feeds raw user keyboard/paste input bytes. On Enter (`\r` or `\n`),
    /// returns a candidate absolute POSIX path if the command line contains a
    /// `cd` segment, without mutating `pwd` until verified externally.
    pub fn feed_user_input(&mut self, bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars().peekable();
        let mut candidate: Option<String> = None;

        while let Some(ch) = chars.next() {
            match ch {
                '\x1b' => skip_input_escape_sequence(&mut chars),
                '\x08' | '\x7f' => {
                    self.line_buf.pop();
                }
                '\x03' | '\x15' => {
                    self.line_buf.clear();
                }
                '\r' | '\n' => {
                    let line = std::mem::take(&mut self.line_buf);
                    if let Some(resolved) = self.resolve_cd_command(&line) {
                        candidate = Some(resolved);
                    }
                }
                c if !c.is_control() && self.line_buf.len() + c.len_utf8() <= MAX_LINE_BUF_LEN => {
                    self.line_buf.push(c);
                }
                _ => {}
            }
        }

        candidate
    }

    fn apply_pwd(&mut self, normalized: String) -> bool {
        if self.pwd.as_deref() == Some(normalized.as_str()) {
            if self.previous_pwd.is_none() {
                self.previous_pwd = Some(normalized);
            }
            return false;
        }
        self.previous_pwd = self.pwd.clone().or_else(|| Some(normalized.clone()));
        self.pwd = Some(normalized);
        true
    }

    fn expand_home_or_abs(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed == "~" {
            return self.home_path.clone();
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            let home = self.home_path.as_deref()?;
            let joined = format!("{home}/{rest}");
            if is_absolute_posix(&joined) {
                return Some(normalize_posix_path(&joined));
            }
            return None;
        }
        if trimmed.starts_with('/') && !trimmed.starts_with("//") && is_absolute_posix(trimmed) {
            return Some(normalize_posix_path(trimmed));
        }
        None
    }

    fn parse_osc_title_path(&self, title: &str) -> Option<String> {
        let trimmed = title.trim();
        for (idx, ch) in trimmed.char_indices() {
            if ch != ':' {
                continue;
            }
            let rhs = trimmed[idx + 1..].trim_start();
            if rhs.is_empty() || rhs.starts_with("//") {
                continue;
            }
            if let Some(resolved) = self.expand_home_or_abs(rhs) {
                return Some(resolved);
            }
        }
        None
    }

    fn parse_prompt_pwd(&self, stripped: &str) -> Option<String> {
        let last_line = stripped
            .split(['\n', '\r'])
            .map(str::trim_end)
            .rfind(|line| !line.trim().is_empty())?;
        if last_line.len() > MAX_PROMPT_LINE_LEN {
            return None;
        }

        let body = last_line
            .strip_suffix('$')
            .or_else(|| last_line.strip_suffix('#'))
            .or_else(|| last_line.strip_suffix('%'))?
            .trim_end();

        for (at_idx, ch) in body.char_indices() {
            if ch != '@' {
                continue;
            }
            let before_at = &body[..at_idx];
            let user_start = before_at
                .char_indices()
                .rfind(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
                .map_or(0, |(pos, ch)| pos + ch.len_utf8());
            let user = &before_at[user_start..];
            if user.is_empty() {
                continue;
            }
            let bracketed = user_start > 0 && before_at[..user_start].ends_with('[');

            let after_at = &body[at_idx + 1..];
            let (host, raw_path) = if let Some((h, p)) = after_at.split_once(':') {
                (h, p)
            } else if let Some((h, p)) = after_at.split_once(' ') {
                let p_trim = p.trim_start();
                if p_trim.starts_with('/')
                    || p_trim == "~"
                    || p_trim.starts_with("~/")
                    || (bracketed && (p_trim.starts_with("~]") || p_trim.starts_with("~/")))
                {
                    (h, p_trim)
                } else {
                    continue;
                }
            } else {
                continue;
            };
            if host.is_empty()
                || !host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
            {
                continue;
            }

            let path_part = if bracketed {
                raw_path.strip_suffix(']').unwrap_or(raw_path)
            } else {
                raw_path
            };
            if path_part.contains("# ") || path_part.contains("$ ") || path_part.contains("% ") {
                continue;
            }
            if let Some(resolved) = self.expand_home_or_abs(path_part) {
                return Some(resolved);
            }
        }

        None
    }

    fn resolve_cd_command(&self, raw_command: &str) -> Option<String> {
        let targets = extract_cd_targets(raw_command);
        if targets.is_empty() {
            return None;
        }

        let mut sim_pwd = self.pwd.clone();
        let mut sim_prev = self.previous_pwd.clone();
        let mut resolved_any: Option<String> = None;

        for target in targets {
            let next = resolve_cd_target(
                self.home_path.as_deref(),
                sim_pwd.as_deref(),
                sim_prev.as_deref(),
                &target,
            );
            if let Some(path) = next {
                sim_prev = sim_pwd.or_else(|| Some(path.clone()));
                sim_pwd = Some(path.clone());
                resolved_any = Some(path);
            }
        }

        resolved_any
    }
}

fn is_absolute_posix(path: &str) -> bool {
    path.starts_with('/') && !path.chars().any(|c| matches!(c, '\0' | '\r' | '\n'))
}

fn normalize_posix_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
            continue;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn extract_osc_sequences(input: &str) -> (Vec<&str>, Option<&str>) {
    let mut payloads = Vec::new();
    let mut rest = input;

    while let Some(start) = rest.find("\x1b]") {
        let after_intro = &rest[start + 2..];
        let term = find_osc_terminator(after_intro);
        let next_osc = after_intro.find("\x1b]");

        match (term, next_osc) {
            (Some((end_idx, _)), Some(nested_idx)) if nested_idx < end_idx => {
                // Aborted OSC sequence followed by a new OSC sequence.
                rest = &after_intro[nested_idx..];
            }
            (Some((end_idx, term_len)), _) => {
                payloads.push(&after_intro[..end_idx]);
                rest = &after_intro[end_idx + term_len..];
            }
            (None, Some(nested_idx)) => {
                rest = &after_intro[nested_idx..];
            }
            (None, None) => {
                return (payloads, Some(&rest[start..]));
            }
        }
    }

    if rest.ends_with('\x1b') {
        (payloads, Some("\x1b"))
    } else {
        (payloads, None)
    }
}

fn find_osc_terminator(s: &str) -> Option<(usize, usize)> {
    let bel = s.find('\x07').map(|idx| (idx, 1));
    let st = s.find("\x1b\\").map(|idx| (idx, 2));
    match (bel, st) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn parse_osc7_uri(uri: &str) -> Option<String> {
    let rest = uri
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("file://"))
        .and_then(|_| uri.get(7..))?;
    let slash_idx = rest.find('/')?;
    let encoded_path = &rest[slash_idx..];
    let decoded = percent_decode(encoded_path);
    if is_absolute_posix(&decoded) {
        Some(normalize_posix_path(&decoded))
    } else {
        None
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn strip_ansi_sequences(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: ESC [ params intermediates final(0x40..=0x7e)
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: ESC ] ... (BEL | ST)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' | b')' | b'*' | b'+' => {
                    i = (i + 2).min(bytes.len());
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] < 0x20 && !matches!(bytes[i], b'\n' | b'\r' | b'\t') {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

fn skip_input_escape_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let Some(next) = chars.next() else {
        return;
    };
    if next == '[' {
        for c in chars.by_ref() {
            if c.is_ascii() && (0x40..=0x7e).contains(&(c as u32)) {
                break;
            }
        }
    } else if next == 'O' {
        let _ = chars.next();
    }
}

fn marker_prefix_holdback(text: &str, marker: &str) -> usize {
    let max = text.len().min(marker.len().saturating_sub(1));
    for n in (1..=max).rev() {
        if text.is_char_boundary(text.len() - n) && marker.starts_with(&text[text.len() - n..]) {
            return n;
        }
    }
    0
}

fn extract_pwd_from_probe_output(output: &str) -> Option<String> {
    let stripped = strip_ansi_sequences(output).replace('\r', "\n");
    for line in stripped.lines().rev() {
        let trimmed = line.trim();
        if is_absolute_posix(trimmed) {
            return Some(normalize_posix_path(trimmed));
        }
    }
    None
}

fn resolve_cd_target(
    home_path: Option<&str>,
    current_pwd: Option<&str>,
    previous_pwd: Option<&str>,
    arg: &str,
) -> Option<String> {
    if arg.starts_with('/') {
        return is_absolute_posix(arg).then(|| normalize_posix_path(arg));
    }
    if arg.is_empty() || arg == "~" {
        return home_path.filter(|h| !h.is_empty()).map(str::to_owned);
    }
    if arg == "-" {
        return previous_pwd.filter(|p| !p.is_empty()).map(str::to_owned);
    }
    if let Some(rest) = arg.strip_prefix("~/") {
        let home = home_path.filter(|h| !h.is_empty())?;
        let joined = format!("{home}/{rest}");
        return is_absolute_posix(&joined).then(|| normalize_posix_path(&joined));
    }
    // Other tilde forms (e.g. `~otheruser`) require remote shell expansion.
    if arg.starts_with('~') {
        return None;
    }
    let pwd = current_pwd.filter(|p| !p.is_empty())?;
    let joined = format!("{pwd}/{arg}");
    is_absolute_posix(&joined).then(|| normalize_posix_path(&joined))
}

fn extract_cd_targets(raw_command: &str) -> Vec<String> {
    split_command_segments(raw_command)
        .into_iter()
        .filter_map(|segment| parse_cd_target(&segment))
        .collect()
}

fn parse_cd_target(segment: &str) -> Option<String> {
    let tokens = tokenize_shell_words(segment);
    if tokens.first().map(String::as_str) != Some("cd") {
        return None;
    }
    let mut target_index = 1;
    while let Some(token) = tokens.get(target_index) {
        if token == "--" {
            target_index += 1;
            break;
        }
        if token == "-" || !token.starts_with('-') {
            break;
        }
        target_index += 1;
    }
    Some(tokens.get(target_index).cloned().unwrap_or_default())
}

fn split_command_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = command.chars().peekable();

    while let Some(ch) = chars.next() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            current.push(ch);
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            current.push(ch);
            quote = Some(ch);
            continue;
        }
        let next = chars.peek().copied();
        if ch == ';' || (ch == '&' && next == Some('&')) || (ch == '|' && next == Some('|')) {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                segments.push(trimmed.to_owned());
            }
            current.clear();
            if ch != ';' {
                let _ = chars.next();
            }
            continue;
        }
        current.push(ch);
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        segments.push(trimmed.to_owned());
    }
    segments
}

fn tokenize_shell_words(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in segment.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::TerminalPwdTracker;

    #[test]
    fn tracks_osc7_with_percent_encoding_and_split_chunks() {
        let mut tracker = TerminalPwdTracker::new();
        assert_eq!(
            tracker
                .feed_pty_output(b"\x1b]7;file://ecs-01/var/log/my%20app\x07")
                .as_deref(),
            Some("/var/log/my app")
        );
        assert_eq!(tracker.current_pwd(), Some("/var/log/my app"));

        // Repeating the same directory reports no change.
        assert!(
            tracker
                .feed_pty_output(b"\x1b]7;file://ecs-01/var/log/my%20app\x07")
                .is_none()
        );

        // Split across chunks with ST (\x1b\\) terminator.
        assert!(
            tracker
                .feed_pty_output(b"\x1b]7;file://ecs-01/etc/")
                .is_none()
        );
        assert_eq!(
            tracker.feed_pty_output(b"nginx\x1b\\").as_deref(),
            Some("/etc/nginx")
        );
        assert_eq!(tracker.current_pwd(), Some("/etc/nginx"));
    }

    #[test]
    fn tracks_osc0_and_osc2_window_titles() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/home/ubuntu");

        assert_eq!(
            tracker
                .feed_pty_output(b"\x1b]0;root@host: /var/www\x07")
                .as_deref(),
            Some("/var/www")
        );
        assert_eq!(tracker.current_pwd(), Some("/var/www"));

        assert_eq!(
            tracker
                .feed_pty_output(b"\x1b]2;ubuntu@host:~/app/src\x1b\\")
                .as_deref(),
            Some("/home/ubuntu/app/src")
        );
        assert_eq!(tracker.current_pwd(), Some("/home/ubuntu/app/src"));
    }

    #[test]
    fn tracks_classic_bash_prompt_fallback() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/home/user");

        assert_eq!(
            tracker
                .feed_pty_output(b"\x1b[01;32mroot@box\x1b[00m:\x1b[01;34m/etc/nginx\x1b[00m# ")
                .as_deref(),
            Some("/etc/nginx")
        );
        assert_eq!(tracker.current_pwd(), Some("/etc/nginx"));

        assert_eq!(
            tracker
                .feed_pty_output(b"some output\r\nuser@box:~/work$ ")
                .as_deref(),
            Some("/home/user/work")
        );
        assert_eq!(tracker.current_pwd(), Some("/home/user/work"));
    }

    #[test]
    fn tracks_user_cd_input_and_backspace_editing() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/home/ubuntu");

        assert_eq!(
            tracker.feed_user_input(b"cd /var/log\r").as_deref(),
            Some("/var/log")
        );
        // Must not blindly overwrite pwd before SFTP verifies it.
        assert_eq!(tracker.current_pwd(), Some("/home/ubuntu"));

        tracker.set_verified_pwd("/var/log");
        assert_eq!(tracker.current_pwd(), Some("/var/log"));

        assert_eq!(tracker.feed_user_input(b"cd ..\r").as_deref(), Some("/var"));
        tracker.set_verified_pwd("/var");

        assert_eq!(
            tracker.feed_user_input(b"cd ~\r").as_deref(),
            Some("/home/ubuntu")
        );
        tracker.set_verified_pwd("/home/ubuntu");

        assert_eq!(tracker.feed_user_input(b"cd -\r").as_deref(), Some("/var"));
        tracker.set_verified_pwd("/var");

        assert_eq!(
            tracker.feed_user_input(b"cd sub/dir\r").as_deref(),
            Some("/var/sub/dir")
        );

        // Backspace editing: "cd /tmpx" + DEL + "/app\r" -> "/tmp/app"
        assert_eq!(
            tracker.feed_user_input(b"cd /tmpx\x7f/app\r").as_deref(),
            Some("/tmp/app")
        );

        // Ctrl+U clears line before typing real command.
        assert_eq!(
            tracker
                .feed_user_input(b"cd /wrong\x15cd \"/opt/my app\"\r")
                .as_deref(),
            Some("/opt/my app")
        );

        // Chained commands with && and ;
        assert_eq!(
            tracker
                .feed_user_input(b"ls -la && cd /etc; cd nginx\r")
                .as_deref(),
            Some("/etc/nginx")
        );
    }

    #[test]
    fn init_home_does_not_overwrite_existing_home() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/home/ubuntu");
        tracker.init_home("/var/log");
        assert_eq!(tracker.home_path(), Some("/home/ubuntu"));
        assert_eq!(
            tracker.feed_user_input(b"cd ~\r").as_deref(),
            Some("/home/ubuntu")
        );
    }

    #[test]
    fn tracks_split_chunk_and_bracketed_space_prompts() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/home/ops");

        assert!(tracker.feed_pty_output(b"[root@ecs-01 ").is_none());
        assert_eq!(
            tracker.feed_pty_output(b"/opt/app]# ").as_deref(),
            Some("/opt/app")
        );

        assert!(tracker.feed_pty_output(b"ops@host:").is_none());
        assert_eq!(
            tracker.feed_pty_output(b"~/logs$ ").as_deref(),
            Some("/home/ops/logs")
        );
    }

    #[test]
    fn filters_hidden_pwd_probe_and_extracts_path() {
        let mut tracker = TerminalPwdTracker::new();
        let cmd = tracker.start_pwd_probe();
        assert!(cmd.contains("pwd;"));
        let token = cmd
            .split("PWD_")
            .nth(1)
            .and_then(|s| s.split('_').next())
            .unwrap_or("");
        let start = format!("__LITECONNECT_PWD_{token}_START__");
        let end = format!("__LITECONNECT_PWD_{token}_END__");

        let (vis1, pwd1) = tracker.filter_pty_output(format!("echo {start}").as_bytes());
        assert_eq!(vis1, [] as [u8; 0]);
        assert!(pwd1.is_none());

        let (vis2, pwd2) = tracker.filter_pty_output(b"\r\n/srv/www/app\r\n");
        assert_eq!(vis2, [] as [u8; 0]);
        assert!(pwd2.is_none());

        let (vis3, pwd3) = tracker.filter_pty_output(format!("{end}\r\nroot@host:/# ").as_bytes());
        assert_eq!(pwd3.as_deref(), Some("/srv/www/app"));
        assert_eq!(tracker.current_pwd(), Some("/srv/www/app"));
        assert_eq!(String::from_utf8_lossy(&vis3), "\r\nroot@host:/# ");
    }

    #[test]
    fn handles_non_ascii_prompts_and_multibyte_osc7_without_panicking() {
        let mut tracker = TerminalPwdTracker::new();
        tracker.init_home("/root");
        // Non-ASCII prefix before user@host must advance by ch.len_utf8(), not 1 byte.
        assert_eq!(
            tracker
                .feed_pty_output("❯root@box:/etc# ".as_bytes())
                .as_deref(),
            Some("/etc")
        );
        assert_eq!(
            tracker
                .feed_pty_output("┌──(root@kali)-[/tmp]$ ".as_bytes())
                .as_deref(),
            None
        );
        // Multi-byte UTF-8 straddling byte 7 of OSC 7 payload must not panic.
        assert!(
            tracker
                .feed_pty_output("\x1b]7;中文路径/test\x07".as_bytes())
                .is_none()
        );
        // Valid OSC 7 still parses properly.
        assert_eq!(
            tracker
                .feed_pty_output(b"\x1b]7;file://host/var/log\x07")
                .as_deref(),
            Some("/var/log")
        );
    }
}
