use lc_protocol::{SessionId, TransferOptions};
use lc_ssh::{NoopTransferSink, SessionRegistry, SftpClient};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_READ_LIMIT_LINES: usize = 200;
pub const MAX_READ_LIMIT_LINES: usize = 500;
pub const DEFAULT_READ_MAX_BYTES: u64 = 51_200;
pub const MAX_READ_MAX_BYTES: u64 = 262_144;
pub const MAX_WRITE_BYTES: usize = 262_144;
pub const MAX_LIST_DIR_ENTRIES: usize = 400;
pub const MAX_GREP_CONTEXT_LINES: usize = 10;
pub const MAX_GREP_TAIL_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_GREP_TAIL_FILES: usize = 20;
pub const MAX_STDIN_BYTES: usize = 64 * 1024;
pub const MIN_SCHEDULE_DELAY_MS: u64 = 10_000;
pub const MAX_SCHEDULE_DELAY_MS: u64 = 86_400_000;

pub fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Blocks catastrophic commands (e.g. `rm -rf /`, fork bomb) in all modes.
pub fn check_catastrophic_command(cmd: &str) -> Option<&'static str> {
    let trimmed = cmd.trim();
    if trimmed.contains(":(){") && trimmed.contains(":|:&") {
        return Some("fork bomb is forbidden");
    }
    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = normalized.to_ascii_lowercase();
    if lower.contains("rm -rf / ")
        || lower.ends_with("rm -rf /")
        || lower.contains("rm -fr / ")
        || lower.ends_with("rm -fr /")
        || lower.contains("rm -rf /*")
        || lower.contains("rm -fr /*")
        || lower.contains("--no-preserve-root")
    {
        return Some("catastrophic root deletion is forbidden");
    }
    None
}

pub fn validate_remote_path(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("INVALID_ARGUMENTS: path is required".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("INVALID_ARGUMENTS: path must not contain NUL bytes".to_owned());
    }
    if trimmed.split('/').any(|seg| seg == "..") {
        return Err("INVALID_ARGUMENTS: remote path must not contain '..' segments".to_owned());
    }
    Ok(trimmed)
}

pub fn validate_local_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("INVALID_ARGUMENTS: localPath is required".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("INVALID_ARGUMENTS: localPath must not contain NUL bytes".to_owned());
    }
    let path = PathBuf::from(trimmed);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("INVALID_ARGUMENTS: localPath must not contain '..' traversal".to_owned());
    }
    Ok(path)
}

/// Resolves the local destination path for `download_file`.
/// If `explicit_local` is omitted/empty, picks the OS Downloads folder and auto-renames on conflict.
pub fn resolve_download_local_path(
    remote_path: &str,
    explicit_local: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(raw) = explicit_local.map(str::trim).filter(|s| !s.is_empty()) {
        return validate_local_path(raw);
    }
    let base_dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = remote_path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("download.bin");
    let safe_name: String = file_name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0' => '_',
            other => other,
        })
        .collect();
    Ok(dedupe_local_path(&base_dir.join(safe_name)))
}

fn dedupe_local_path(candidate: &Path) -> PathBuf {
    if !candidate.exists() {
        return candidate.to_path_buf();
    }
    let parent = candidate.parent().unwrap_or_else(|| Path::new("."));
    let stem = candidate
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = candidate.extension().and_then(|s| s.to_str());
    for n in 1..=999_u32 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let next = parent.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    candidate.to_path_buf()
}

#[derive(Debug, Clone)]
pub struct ReadFileWindowResult {
    pub text: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
    pub truncated: bool,
}

/// Formats a UTF-8 file buffer into a line-numbered window (1-based `start_line`, capped by `limit`).
pub fn format_read_file_window(
    content: &str,
    start_line: usize,
    limit: usize,
    line_numbers: bool,
    bytes_truncated: bool,
) -> ReadFileWindowResult {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start = start_line.max(1);
    let start_idx = start.saturating_sub(1);
    let cap = limit.clamp(1, MAX_READ_LIMIT_LINES);
    let slice: Vec<&str> = lines.into_iter().skip(start_idx).take(cap).collect();
    let shown = slice.len();
    let end_line = if shown == 0 {
        start_idx
    } else {
        start_idx + shown
    };
    let truncated = bytes_truncated || end_line < total_lines;
    let body = if line_numbers {
        slice
            .into_iter()
            .enumerate()
            .map(|(i, line)| format!("{}\t{line}", start_idx + i + 1))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        slice.join("\n")
    };
    ReadFileWindowResult {
        text: body,
        start_line: start,
        end_line,
        total_lines,
        truncated,
    }
}

pub async fn read_remote_file_window(
    sftp: &SftpClient,
    path: &str,
    start_line: Option<usize>,
    limit: Option<usize>,
    max_bytes: Option<u64>,
    line_numbers: bool,
) -> Result<ReadFileWindowResult, String> {
    let valid_path = validate_remote_path(path)?;
    let cap_bytes = max_bytes
        .unwrap_or(DEFAULT_READ_MAX_BYTES)
        .clamp(1, MAX_READ_MAX_BYTES);
    // Read one extra byte so we can accurately detect byte truncation.
    let bytes = sftp
        .read_file_bytes(valid_path, cap_bytes.saturating_add(1))
        .await
        .map_err(|err| format!("READ_ERROR: {err}"))?;
    let bytes_truncated = u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap_bytes;
    let slice_len = usize::try_from(cap_bytes)
        .unwrap_or(bytes.len())
        .min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[..slice_len]);
    let start = start_line.unwrap_or(1).max(1);
    let lim = limit.unwrap_or(DEFAULT_READ_LIMIT_LINES);
    Ok(format_read_file_window(
        &text,
        start,
        lim,
        line_numbers,
        bytes_truncated,
    ))
}

pub async fn write_remote_file(
    sftp: &SftpClient,
    path: &str,
    content: &str,
) -> Result<usize, String> {
    let valid_path = validate_remote_path(path)?;
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "INVALID_ARGUMENTS: content exceeds max {MAX_WRITE_BYTES} bytes (use upload_file for larger files)"
        ));
    }
    sftp.write_file_bytes(valid_path, content.as_bytes())
        .await
        .map_err(|err| format!("WRITE_ERROR: {err}"))?;
    Ok(content.len())
}

pub async fn edit_remote_file(
    sftp: &SftpClient,
    path: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
) -> Result<(usize, usize, usize), String> {
    let valid_path = validate_remote_path(path)?;
    if old_string.is_empty() {
        return Err("INVALID_ARGUMENTS: oldString must not be empty".to_owned());
    }
    if old_string == new_string {
        return Err("INVALID_ARGUMENTS: newString must differ from oldString".to_owned());
    }
    let existing = sftp
        .read_text_file(valid_path)
        .await
        .map_err(|err| format!("EDIT_READ_ERROR: {err}"))?;
    if existing.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "FILE_TOO_LARGE: {valid_path} exceeds {MAX_WRITE_BYTES} bytes"
        ));
    }
    let count = existing.matches(old_string).count();
    if count == 0 {
        return Err(format!(
            "EDIT_NOT_FOUND: oldString not found in {valid_path}"
        ));
    }
    if count > 1 && !replace_all {
        return Err(format!(
            "EDIT_AMBIGUOUS: oldString matched {count} times in {valid_path}; include surrounding lines or set replaceAll=true"
        ));
    }
    let updated = if replace_all {
        existing.replace(old_string, new_string)
    } else {
        existing.replacen(old_string, new_string, 1)
    };
    sftp.write_text_file(valid_path, &updated)
        .await
        .map_err(|err| format!("EDIT_WRITE_ERROR: {err}"))?;
    let replacements = if replace_all { count } else { 1 };
    Ok((replacements, existing.len(), updated.len()))
}

pub async fn list_remote_dir_formatted(sftp: &SftpClient, path: &str) -> Result<String, String> {
    let valid_path = validate_remote_path(path)?;
    let entries = sftp
        .list_dir(valid_path)
        .await
        .map_err(|err| format!("LIST_ERROR: {err}"))?;
    let total = entries.len();
    let mut lines: Vec<String> = entries
        .into_iter()
        .take(MAX_LIST_DIR_ENTRIES)
        .map(|e| {
            let kind = if e.is_dir { "d" } else { "-" };
            format!("{kind} {:>10} {}", e.size, e.name)
        })
        .collect();
    if total > MAX_LIST_DIR_ENTRIES {
        lines.push(format!(
            "... ({} more entries omitted)",
            total - MAX_LIST_DIR_ENTRIES
        ));
    }
    Ok(lines.join("\n"))
}

#[derive(Debug, Clone)]
pub struct GrepOptions {
    pub path: String,
    pub pattern: String,
    pub include: Option<String>,
    pub case_insensitive: bool,
    pub context_lines: usize,
    pub tail_bytes: Option<usize>,
    pub max_results: usize,
}

fn sanitize_include_glob(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 64
        || !s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '_' | '.'
                        | '*'
                        | '?'
                        | '{'
                        | '}'
                        | '['
                        | ']'
                        | '!'
                        | ','
                        | '@'
                        | '+'
                        | '='
                        | '/'
                        | '-'
                )
        })
    {
        return Err(
            "INVALID_ARGUMENTS: include/glob must be a simple glob such as *.log".to_owned(),
        );
    }
    Ok(Some(s.to_owned()))
}

/// Builds the remote shell command for `grep` (supporting `rg` fallback to `grep`,
/// `-C` context lines, and `tailBytes` with absolute line-number reconstruction).
pub fn build_grep_command(opts: &GrepOptions) -> Result<String, String> {
    let path = validate_remote_path(&opts.path)?;
    if opts.pattern.is_empty()
        || opts.pattern.contains('\0')
        || opts.pattern.contains('\n')
        || opts.pattern.contains('\r')
    {
        return Err("INVALID_ARGUMENTS: pattern must be a non-empty single line".to_owned());
    }
    let include = sanitize_include_glob(opts.include.as_deref())?;
    let ctx = opts.context_lines.min(MAX_GREP_CONTEXT_LINES);
    let max_lines = opts.max_results.clamp(1, 500);
    let flag_i = if opts.case_insensitive { " -i" } else { "" };
    let flag_c = if ctx > 0 {
        format!(" -C {ctx}")
    } else {
        String::new()
    };
    let q_pat = shell_single_quote(&opts.pattern);
    let q_path = shell_single_quote(path);

    if let Some(tail_raw) = opts.tail_bytes.filter(|&b| b > 0) {
        let bytes = tail_raw.min(MAX_GREP_TAIL_BYTES);
        let basename_glob = include
            .as_deref()
            .map(|g| g.rsplit('/').next().unwrap_or(g));
        let find_name = basename_glob
            .map(|g| format!(" -name {}", shell_single_quote(g)))
            .unwrap_or_default();
        let awk = "/^--$/ { print \"--\"; next } \
            { i = index($1, \"-\"); \
              if (i > 0) { $1 = f \":\" (substr($1, 1, i - 1) + o) \"-\" substr($1, i + 1) } \
              else if ($1 ~ /^[0-9]+$/) { $1 = f \":\" ($1 + o) } \
              else { $1 = f \":\" $1 } } 1";
        let q_awk = shell_single_quote(awk);
        return Ok(format!(
            "if [ -f {q_path} ]; then files={q_path}; else files=$(find {q_path} -type f{find_name} 2>/dev/null | head -n {MAX_GREP_TAIL_FILES}); fi; \
             printf '%s\\n' \"$files\" | while IFS= read -r f; do \
               [ -z \"$f\" ] && continue; \
               t=$(tail -c {bytes} \"$f\" 2>/dev/null); [ -z \"$t\" ] && continue; \
               tot=$(grep -c '' \"$f\" 2>/dev/null || echo 0); \
               win=$(printf '%s' \"$t\" | grep -c '' 2>/dev/null || echo 0); \
               off=$((tot - win)); [ \"$off\" -lt 0 ] && off=0; \
               printf '%s' \"$t\" | grep -nE{flag_i}{flag_c} -- {q_pat} 2>/dev/null | awk -F: -v OFS=: -v f=\"$f\" -v o=\"$off\" {q_awk}; \
             done | head -n {max_lines}"
        ));
    }

    let rg_glob = include
        .as_deref()
        .map(|g| format!(" --glob {}", shell_single_quote(g)))
        .unwrap_or_default();
    let grep_inc = include
        .as_deref()
        .map(|g| format!(" --include={}", shell_single_quote(g)))
        .unwrap_or_default();
    Ok(format!(
        "if command -v rg >/dev/null 2>&1; then \
           rg --no-heading --line-number --color=never{flag_i}{flag_c}{rg_glob} -- {q_pat} {q_path} 2>/dev/null | head -n {max_lines}; \
         else \
           grep -rnE{flag_i}{flag_c}{grep_inc} -- {q_pat} {q_path} 2>/dev/null | head -n {max_lines}; \
         fi"
    ))
}

pub async fn grep_remote_files(
    ssh: &SessionRegistry,
    session_id: SessionId,
    opts: &GrepOptions,
) -> Result<String, String> {
    let cmd = build_grep_command(opts)?;
    let out = ssh
        .exec_command(session_id, &cmd, Duration::from_secs(30))
        .await
        .map_err(|err| format!("GREP_ERROR: {err}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if stdout.trim().is_empty() {
        Ok("(no matches)".to_owned())
    } else {
        Ok(stdout)
    }
}

pub async fn download_remote_file(
    sftp: &SftpClient,
    remote_path: &str,
    explicit_local: Option<&str>,
    cancel: CancellationToken,
) -> Result<(PathBuf, u64), String> {
    let valid_remote = validate_remote_path(remote_path)?;
    let dest = resolve_download_local_path(valid_remote, explicit_local)?;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let dest_str = dest.to_string_lossy().into_owned();
    let summary = sftp
        .pipelined_download(
            &uuid::Uuid::new_v4().to_string(),
            valid_remote,
            &dest_str,
            TransferOptions::default(),
            cancel,
            Arc::new(NoopTransferSink),
        )
        .await
        .map_err(|err| format!("DOWNLOAD_ERROR: {err}"))?;
    Ok((dest, summary.total_bytes))
}

pub async fn upload_remote_file(
    sftp: &SftpClient,
    local_path: &str,
    remote_path: &str,
    cancel: CancellationToken,
) -> Result<u64, String> {
    let valid_local = validate_local_path(local_path)?;
    let valid_remote = validate_remote_path(remote_path)?;
    let local_str = valid_local.to_string_lossy().into_owned();
    let summary = sftp
        .pipelined_upload(
            &uuid::Uuid::new_v4().to_string(),
            &local_str,
            valid_remote,
            TransferOptions::default(),
            cancel,
            Arc::new(NoopTransferSink),
        )
        .await
        .map_err(|err| format!("UPLOAD_ERROR: {err}"))?;
    Ok(summary.total_bytes)
}

/// Parses `startAfterMs` or `startAt` (ISO-8601 UTC/offset or `YYYY-MM-DD HH:MM` UTC/offset)
/// into a target unix timestamp in milliseconds.
pub fn parse_schedule_due_ms(
    start_after_ms: Option<u64>,
    start_at: Option<&str>,
) -> Result<Option<i64>, String> {
    let now_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0);
    if let Some(delay) = start_after_ms {
        if !(MIN_SCHEDULE_DELAY_MS..=MAX_SCHEDULE_DELAY_MS).contains(&delay) {
            return Err(format!(
                "INVALID_ARGUMENTS: startAfterMs must be between {MIN_SCHEDULE_DELAY_MS} and {MAX_SCHEDULE_DELAY_MS}"
            ));
        }
        return Ok(Some(
            now_ms.saturating_add(i64::try_from(delay).unwrap_or(0)),
        ));
    }
    if let Some(raw) = start_at.map(str::trim).filter(|s| !s.is_empty()) {
        let target_ms = parse_iso8601_to_unix_ms(raw).ok_or_else(|| {
            "INVALID_ARGUMENTS: startAt must be ISO-8601 with offset (e.g. 2026-12-28T15:30:00+08:00) or use startAfterMs".to_owned()
        })?;
        let delta = target_ms.saturating_sub(now_ms);
        let min_i64 = i64::try_from(MIN_SCHEDULE_DELAY_MS).unwrap_or(10_000);
        let max_i64 = i64::try_from(MAX_SCHEDULE_DELAY_MS).unwrap_or(86_400_000);
        if delta < min_i64 || delta > max_i64 {
            return Err(
                "INVALID_ARGUMENTS: startAt must be between 10s and 24h in the future".to_owned(),
            );
        }
        return Ok(Some(target_ms));
    }
    Ok(None)
}

/// Lightweight RFC3339/ISO-8601 parser (`YYYY-MM-DD[T ]HH:MM[:SS][Z|+HH:MM|-HH:MM]`) without extra crates.
fn parse_iso8601_to_unix_ms(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 16 {
        return None;
    }
    let year: i64 = raw.get(0..4)?.parse().ok()?;
    if bytes.get(4) != Some(&b'-') {
        return None;
    }
    let month: i64 = raw.get(5..7)?.parse().ok()?;
    if bytes.get(7) != Some(&b'-') {
        return None;
    }
    let day: i64 = raw.get(8..10)?.parse().ok()?;
    let sep = *bytes.get(10)?;
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    let hour: i64 = raw.get(11..13)?.parse().ok()?;
    if bytes.get(13) != Some(&b':') {
        return None;
    }
    let minute: i64 = raw.get(14..16)?.parse().ok()?;
    let mut rest = raw.get(16..)?;
    let second: i64 = if let Some(after_colon) = rest.strip_prefix(':') {
        let sec: i64 = after_colon.get(0..2)?.parse().ok()?;
        rest = after_colon.get(2..)?;
        if let Some(after_dot) = rest.strip_prefix('.') {
            let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
            rest = after_dot.get(digits..)?;
        }
        sec
    } else {
        0
    };
    let tz_offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let tz_h: i64 = rest.get(1..3)?.parse().ok()?;
        if rest.as_bytes().get(3) != Some(&b':') {
            return None;
        }
        let tz_m: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        return None;
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    // Howard Hinnant civil-to-days algorithm (UTC days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let unix_secs = days * 86_400 + hour * 3600 + minute * 60 + second - tz_offset_secs;
    Some(unix_secs.saturating_mul(1000))
}

pub fn format_job_summary_json(job: &crate::jobs::McpJobSummary) -> Value {
    serde_json::to_value(job).unwrap_or_else(|_| json!({ "jobId": job.job_id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_file_window_numbers_and_slices_lines() {
        let sample = "a\nb\nc\nd\ne";
        let res = format_read_file_window(sample, 2, 2, true, false);
        assert_eq!(res.text, "2\tb\n3\tc");
        assert_eq!(res.start_line, 2);
        assert_eq!(res.end_line, 3);
        assert_eq!(res.total_lines, 5);
        assert!(res.truncated);
    }

    #[test]
    fn grep_command_supports_tail_bytes_and_context() {
        let cmd = build_grep_command(&GrepOptions {
            path: "/var/log/app.log".to_owned(),
            pattern: "ERROR".to_owned(),
            include: Some("*.log".to_owned()),
            case_insensitive: true,
            context_lines: 2,
            tail_bytes: Some(65_536),
            max_results: 50,
        });
        assert!(cmd.is_ok());
        if let Ok(c) = cmd {
            assert!(c.contains("tail -c 65536"));
            assert!(c.contains("-i"));
            assert!(c.contains("-C 2"));
            assert!(c.contains("awk"));
        }
    }

    #[test]
    fn resolve_download_path_uses_default_downloads_when_omitted() {
        let p = resolve_download_local_path("/var/log/nginx/access.log", None);
        assert!(p.is_ok());
        if let Ok(path) = p {
            assert!(path.to_string_lossy().contains("access.log"));
        }
    }

    #[test]
    fn parse_iso8601_handles_offset() {
        let ms = parse_iso8601_to_unix_ms("1970-01-01T08:00:00+08:00");
        assert_eq!(ms, Some(0));
    }
}
