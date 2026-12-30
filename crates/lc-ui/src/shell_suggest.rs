//! Terminal command suggestions: pure logic, no GPUI.
//!
//! Port of Electron's
//! - `src/utils/terminal/shellCommandSuggest.ts` (ranking and applying suggestions),
//! - `src/utils/terminal/shellCommandFlags.ts` (flag catalog, zh-CN descriptions inlined),
//! - `src/utils/terminal/shellHistoryEligibility.ts` (failed-output / prompt heuristics),
//! - the line model of `src/composables/terminal/useCommandBuffer.ts` and
//!   `useTerminalUserInput.ts` ([`CommandBuffer`]),
//! - the history sniff state machine of `useTerminalShellSuggest.ts` ([`HistorySniffer`]).
//!
//! JS regexes are translated by [`js_regex`]: `\b` becomes an ASCII word boundary,
//! `\w` / `\d` become ASCII classes, so they behave like JS without the `u` flag.
//! String lengths that JS measures in UTF-16 units are measured in `char`s here.

use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Regex helpers
// ---------------------------------------------------------------------------

/// Translate the JS escapes whose meaning differs in the `regex` crate.
/// `\w` → `[0-9A-Za-z_]` (a nested class is valid inside `[...]` too),
/// `\d` → `[0-9]`, `\b` → ASCII word boundary.
fn js_regex(pattern: &str) -> Regex {
    let translated = pattern
        .replace(r"\w", "[0-9A-Za-z_]")
        .replace(r"\d", "[0-9]")
        .replace(r"\b", r"(?-u:\b)");
    static_regex(&translated)
}

#[allow(
    clippy::expect_used,
    reason = "only called with compile-time constant patterns; every pattern is compiled in tests"
)]
fn static_regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static regex must compile")
}

/// `&&`, `||`, `;` or `|` pipeline separators.
static SEGMENT_SEPARATOR: LazyLock<Regex> = LazyLock::new(|| static_regex(r"(?:&&|\|\||[;|])"));
/// `/^(.*(?:&&|\|\||[;|])\s*)?(.*)$/s`
static LINE_SEGMENTS: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"(?s)^(.*(?:&&|\|\||[;|])\s*)?(.*)$"));
/// `/^cd(?:\s([\s\S]*))?$/i`
static CD_QUERY: LazyLock<Regex> = LazyLock::new(|| static_regex(r"(?is)^cd(?:\s(.*))?$"));
/// `/(?:^|[;&|]\s*)cd(?:\s|$)/`
static CD_COMMAND: LazyLock<Regex> = LazyLock::new(|| static_regex(r"(?:^|[;&|]\s*)cd(?:\s|$)"));

fn first_chars(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

fn last_chars(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    s.char_indices().nth(count - n).map_or("", |(i, _)| &s[i..])
}

fn leading_whitespace(s: &str) -> &str {
    &s[..s.len() - s.trim_start().len()]
}

/// JS `text.split(/\s+/)[0]` on an already trimmed string.
fn first_token(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

// ---------------------------------------------------------------------------
// Flag catalog (shellCommandFlags.ts)
// ---------------------------------------------------------------------------

/// One flag or subcommand hint, e.g. `-a`, `aux`, `ps -a`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellFlag {
    pub flag: &'static str,
    /// zh-CN text of Electron's `shellSuggest.flag.<cmd>.<id>`.
    pub desc: &'static str,
}

const fn f(flag: &'static str, desc: &'static str) -> ShellFlag {
    ShellFlag { flag, desc }
}

const LS: &[ShellFlag] = &[
    f("-a", "不隐藏任何以 . 开始的项目"),
    f("-A", "列出几乎所有项目（不含 . 与 ..）"),
    f("-l", "使用较长格式列出信息"),
    f("-h", "与 -l 一起时以易读方式显示大小"),
    f("-t", "按修改时间排序，新的在前"),
    f("-r", "逆序排列"),
    f("-S", "按文件大小排序"),
    f("-R", "递归列出子目录"),
    f("-1", "每行只输出一个文件"),
    f("-lah", "长格式 · 含隐藏 · 易读大小"),
    f("-lt", "长格式并按时间排序"),
];
const PS: &[ShellFlag] = &[
    f("aux", "显示所有用户进程（BSD 风格）"),
    f("-ef", "完整格式显示全部进程"),
    f("-u", "按用户筛选"),
    f("-p", "按 PID 筛选"),
    f("-C", "按命令名筛选"),
];
const RM: &[ShellFlag] = &[
    f("-r", "递归删除目录"),
    f("-f", "强制删除，不提示"),
    f("-rf", "递归强制删除（危险）"),
    f("-i", "删除前逐个确认"),
    f("-v", "显示删除过程"),
];
const CP: &[ShellFlag] = &[
    f("-a", "归档模式（等价 -dR --preserve=all）"),
    f("-r", "递归复制目录"),
    f("-i", "覆盖前询问"),
    f("-v", "显示复制过程"),
    f("-n", "不覆盖已存在文件"),
];
const MV: &[ShellFlag] = &[
    f("-i", "覆盖前询问"),
    f("-f", "强制覆盖"),
    f("-v", "显示移动过程"),
    f("-n", "不覆盖已存在文件"),
];
const MKDIR: &[ShellFlag] = &[
    f("-p", "按需创建上级目录"),
    f("-v", "显示创建过程"),
    f("-m", "设置目录权限模式"),
];
const CHMOD: &[ShellFlag] = &[
    f("-R", "递归修改权限"),
    f("-v", "显示变更过程"),
    f("755", "rwxr-xr-x（常用可执行）"),
    f("644", "rw-r--r--（常用文件）"),
];
const CHOWN: &[ShellFlag] = &[f("-R", "递归修改所有者"), f("-v", "显示变更过程")];
const GREP: &[ShellFlag] = &[
    f("-i", "忽略大小写"),
    f("-n", "显示行号"),
    f("-r", "递归搜索目录"),
    f("-R", "递归（含符号链接）"),
    f("-v", "反选：不匹配的行"),
    f("-E", "扩展正则"),
    f("-l", "只输出匹配的文件名"),
];
const FIND: &[ShellFlag] = &[
    f("-name", "按文件名模式匹配"),
    f("-type", "按类型（f/d/l…）"),
    f("-mtime", "按修改天数"),
    f("-size", "按文件大小"),
    f("-exec", "对结果执行命令"),
];
const TAIL: &[ShellFlag] = &[
    f("-f", "跟踪文件追加输出"),
    f("-n", "显示末尾 N 行"),
    f("-F", "跟踪并在轮转后重开"),
];
const HEAD: &[ShellFlag] = &[f("-n", "显示开头 N 行")];
const DF: &[ShellFlag] = &[
    f("-h", "人类可读容量单位"),
    f("-T", "显示文件系统类型"),
    f("-i", "显示 inode 使用"),
];
const DU: &[ShellFlag] = &[
    f("-h", "人类可读大小"),
    f("-s", "只显示总计"),
    f("-sh", "总计且人类可读"),
    f("-a", "同时显示文件"),
];
const FREE: &[ShellFlag] = &[
    f("-h", "人类可读内存单位"),
    f("-m", "以 MB 显示"),
    f("-g", "以 GB 显示"),
];
const TAR: &[ShellFlag] = &[
    f("-czf", "创建 gzip 压缩包"),
    f("-xzf", "解压 gzip 包"),
    f("-tzf", "列出 gzip 包内容"),
    f("-xvf", "解压并显示过程"),
];
const SYSTEMCTL: &[ShellFlag] = &[
    f("status", "查看服务状态"),
    f("start", "启动服务"),
    f("stop", "停止服务"),
    f("restart", "重启服务"),
    f("enable", "开机自启"),
    f("disable", "取消开机自启"),
    f("list-units", "列出单元"),
];
const JOURNALCTL: &[ShellFlag] = &[
    f("-u", "按单元/服务过滤"),
    f("-f", "跟踪新日志"),
    f("-n", "最近 N 条"),
    f("-xe", "详细错误上下文"),
];
const DOCKER: &[ShellFlag] = &[
    f("ps", "列出运行中容器"),
    f("ps -a", "列出全部容器"),
    f("images", "列出镜像"),
    f("logs", "查看容器日志"),
    // Not in Electron: a bare `docker logs` can print the container's whole history.
    f("logs --tail 200", "只看最近 200 行"),
    f("logs -f --tail 100", "最近 100 行并持续跟踪"),
    f("logs --since 10m", "最近 10 分钟的日志"),
    f("exec -it", "进入容器交互 shell"),
    f("start", "启动容器"),
    f("stop", "停止容器"),
    f("restart", "重启容器"),
    f("rm", "删除容器"),
    f("rmi", "删除镜像"),
];
const SS: &[ShellFlag] = &[
    f("-lntp", "监听 TCP 端口与进程"),
    f("-tulpn", "TCP/UDP 监听与进程"),
    f("-s", "套接字汇总统计"),
];
const IP: &[ShellFlag] = &[
    f("a", "显示所有地址"),
    f("r", "显示路由表"),
    f("link", "网卡链路信息"),
    f("addr", "地址配置"),
];
const KILL: &[ShellFlag] = &[
    f("-9", "SIGKILL 强制结束"),
    f("-15", "SIGTERM 正常结束"),
    f("-l", "列出信号名"),
];
const UNAME: &[ShellFlag] = &[
    f("-a", "全部系统信息"),
    f("-r", "内核发行号"),
    f("-m", "硬件架构"),
];
const CURL: &[ShellFlag] = &[
    f("-I", "只取响应头"),
    f("-L", "跟随重定向"),
    f("-O", "按远程文件名保存"),
    f("-v", "详细输出"),
    f("-X", "指定 HTTP 方法"),
];
const GIT: &[ShellFlag] = &[
    f("status", "工作区状态"),
    f("log", "提交历史"),
    f("diff", "差异对比"),
    f("pull", "拉取远程"),
    f("push", "推送到远程"),
    f("clone", "克隆仓库"),
    f("commit", "提交变更"),
    f("checkout", "切换分支/还原"),
    f("branch", "分支管理"),
];
const CAT: &[ShellFlag] = &[f("-n", "显示行号"), f("-A", "显示不可见字符")];
const SORT: &[ShellFlag] = &[
    f("-n", "按数值排序"),
    f("-r", "逆序"),
    f("-u", "去重"),
    f("-k", "按键/列排序"),
];
const WGET: &[ShellFlag] = &[
    f("-c", "断点续传"),
    f("-O", "指定输出文件名"),
    f("-q", "安静模式"),
];

/// `getFlagsForCommand`: flags for a command name (case-insensitive), in display order.
pub fn flags_for_command(cmd: &str) -> &'static [ShellFlag] {
    match cmd.to_lowercase().as_str() {
        "ls" => LS,
        "ps" => PS,
        "rm" => RM,
        "cp" => CP,
        "mv" => MV,
        "mkdir" => MKDIR,
        "chmod" => CHMOD,
        "chown" => CHOWN,
        "grep" => GREP,
        "find" => FIND,
        "tail" => TAIL,
        "head" => HEAD,
        "df" => DF,
        "du" => DU,
        "free" => FREE,
        "tar" => TAR,
        "systemctl" => SYSTEMCTL,
        "journalctl" => JOURNALCTL,
        "docker" => DOCKER,
        "ss" => SS,
        "ip" => IP,
        "kill" => KILL,
        "uname" => UNAME,
        "curl" => CURL,
        "git" => GIT,
        "cat" => CAT,
        "sort" => SORT,
        "wget" => WGET,
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// Suggestions (shellCommandSuggest.ts)
// ---------------------------------------------------------------------------

/// Latest matching history entries.
pub const HISTORY_SUGGEST_LIMIT: usize = 5;
/// Flag rows always reserved (floor), independent of history.
pub const SYSTEM_SUGGEST_LIMIT: usize = 3;
/// Bookmarked directories offered while typing `cd`.
pub const CD_BOOKMARK_LIMIT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellSuggestSource {
    History,
    Flag,
    Bookmark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSuggestItem {
    /// `h:<cmd>`, `f:<cmd>:<flag>` or `b:<path>`.
    pub id: String,
    pub source: ShellSuggestSource,
    /// Full segment written into the terminal line.
    pub command: String,
    /// Primary label (history: full command; flag: the flag only; bookmark: path).
    pub title: String,
    /// Flag description or bookmark name.
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellHistoryEntry {
    pub command: String,
    /// Epoch milliseconds.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdBookmarkHint {
    pub name: String,
    pub path: String,
}

/// Last pipeline segment of the input line (after `|`, `;`, `&&`, `||`), without leading whitespace.
pub fn extract_suggest_prefix(input: &str) -> &str {
    let line = input.trim_start();
    if line.is_empty() {
        return "";
    }
    SEGMENT_SEPARATOR
        .split(line)
        .last()
        .unwrap_or("")
        .trim_start()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSuggestSegment<'a> {
    /// Segment without leading whitespace.
    pub raw: &'a str,
    pub tokens: Vec<&'a str>,
    /// The user finished a token with a trailing space.
    pub ends_with_space: bool,
}

/// Tokenize the current pipeline segment.
pub fn parse_suggest_segment(segment: &str) -> ParsedSuggestSegment<'_> {
    let raw = segment.trim_start();
    if raw.is_empty() {
        return ParsedSuggestSegment {
            raw: "",
            tokens: Vec::new(),
            ends_with_space: false,
        };
    }
    let ends_with_space = raw.chars().next_back().is_some_and(char::is_whitespace);
    ParsedSuggestSegment {
        raw,
        tokens: raw.split_whitespace().collect(),
        ends_with_space,
    }
}

/// Flag mode starts as soon as a known command is fully typed.
pub fn is_flag_suggest_mode(segment: &str) -> bool {
    parse_suggest_segment(segment)
        .tokens
        .first()
        .is_some_and(|cmd| !flags_for_command(cmd).is_empty())
}

/// `cmd` must be trimmed; `q` trimmed and lowercase.
fn score_history(cmd: &str, q: &str) -> usize {
    let c = cmd.to_lowercase();
    if c == q {
        return 300;
    }
    if c.starts_with(q) {
        return 200 + 40usize.saturating_sub(c.chars().count() - q.chars().count());
    }
    if first_token(&c).starts_with(q) {
        return 150;
    }
    if c.contains(q) {
        return 80;
    }
    0
}

/// Bare command typing (`docker`, not `docker ` / `docker p`): match history by its first token.
pub fn history_matches_bare_command(cmd: &str, q: &str) -> bool {
    let c = cmd.trim().to_lowercase();
    let query = q.trim().to_lowercase();
    if c.is_empty() || query.is_empty() {
        return false;
    }
    first_token(&c).starts_with(&query)
}

fn score_flag(flag: &str, q: &str) -> usize {
    if q.is_empty() {
        return 50;
    }
    let fl = flag.to_lowercase();
    let qq = q.to_lowercase();
    if fl == qq {
        return 100;
    }
    if fl.starts_with(&qq) {
        return 90 + 20usize.saturating_sub(fl.chars().count() - qq.chars().count());
    }
    if fl.contains(&qq) {
        return 40;
    }
    0
}

/// Full segment after accepting a flag.
/// Subcommands replace all args after the command; dash options are appended
/// or replace the incomplete last token.
pub fn apply_flag_to_segment(segment: &str, flag: &str) -> String {
    let parsed = parse_suggest_segment(segment);
    let Some(cmd) = parsed.tokens.first() else {
        return flag.to_owned();
    };
    let ws = leading_whitespace(segment);
    let is_dash_opt = flag.starts_with('-') && !flag.contains(' ');
    if !is_dash_opt || parsed.tokens.len() == 1 {
        return format!("{ws}{cmd} {flag}");
    }
    if parsed.ends_with_space {
        return format!("{ws}{} {flag}", parsed.tokens.join(" "));
    }
    let head = parsed.tokens[..parsed.tokens.len() - 1].join(" ");
    format!("{ws}{head} {flag}")
}

fn build_history_items(
    query: &str,
    history: &[ShellHistoryEntry],
    limit: usize,
    bare_command: bool,
) -> Vec<ShellSuggestItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let query_command = first_token(&q);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut scored: Vec<(ShellSuggestItem, usize, i64)> = Vec::new();
    for h in history {
        let cmd = h.command.trim();
        if cmd.is_empty() || seen.contains(cmd) {
            continue;
        }
        let lower = cmd.to_lowercase();
        // Exact same line as typed: nothing to complete.
        if lower == q {
            continue;
        }
        if bare_command {
            if !history_matches_bare_command(cmd, &q) {
                continue;
            }
        } else if first_token(&lower) != query_command {
            continue;
        }
        let score = score_history(cmd, &q);
        if score == 0 {
            continue;
        }
        seen.insert(cmd);
        scored.push((
            ShellSuggestItem {
                id: format!("h:{cmd}"),
                source: ShellSuggestSource::History,
                command: cmd.to_owned(),
                title: cmd.to_owned(),
                subtitle: None,
            },
            score,
            h.at,
        ));
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    scored
        .into_iter()
        .take(limit)
        .map(|(item, _, _)| item)
        .collect()
}

/// Whether a catalog flag should appear for the args typed after the command.
/// Exact complete matches and sibling subcommands are hidden.
pub fn flag_matches_typed_args(flag: &str, typed_args: &str, ends_with_space: bool) -> bool {
    let fl = flag.to_lowercase();
    let typed = typed_args.to_lowercase();
    if typed.is_empty() {
        return true;
    }
    if ends_with_space {
        return fl.starts_with(&format!("{typed} "));
    }
    if fl == typed {
        return false;
    }
    fl.starts_with(&typed)
}

fn build_flag_items(segment: &str, limit: usize) -> Vec<ShellSuggestItem> {
    let parsed = parse_suggest_segment(segment);
    let tokens = &parsed.tokens;
    let Some(first) = tokens.first() else {
        return Vec::new();
    };
    let cmd = first.to_lowercase();
    let flags = flags_for_command(&cmd);
    if flags.is_empty() {
        return Vec::new();
    }
    let typed_args = tokens[1..].join(" ");
    // Completed dash tokens (the in-progress last token excluded).
    let completed: &[&str] = if parsed.ends_with_space {
        &tokens[1..]
    } else if tokens.len() >= 2 {
        &tokens[1..tokens.len() - 1]
    } else {
        &[]
    };
    let completed_dash: HashSet<String> = completed
        .iter()
        .filter(|t| t.starts_with('-'))
        .map(|t| t.to_lowercase())
        .collect();
    let partial = if parsed.ends_with_space || tokens.len() < 2 {
        ""
    } else {
        tokens[tokens.len() - 1]
    };

    let mut scored: Vec<(ShellSuggestItem, usize)> = Vec::new();
    for fl in flags {
        if !flag_matches_typed_args(fl.flag, &typed_args, parsed.ends_with_space) {
            continue;
        }
        if fl.flag.starts_with('-')
            && !fl.flag.contains(' ')
            && completed_dash.contains(&fl.flag.to_lowercase())
        {
            continue;
        }
        let q = if partial.is_empty() {
            typed_args.as_str()
        } else {
            partial
        };
        scored.push((
            ShellSuggestItem {
                id: format!("f:{cmd}:{}", fl.flag),
                source: ShellSuggestSource::Flag,
                command: apply_flag_to_segment(segment, fl.flag),
                title: fl.flag.to_owned(),
                subtitle: Some(fl.desc.to_owned()),
            },
            score_flag(fl.flag, q),
        ));
    }
    scored.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| locale_compare(&a.0.title, &b.0.title))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(item, _)| item)
        .collect()
}

/// Approximation of JS `localeCompare` for flag titles: case-insensitive first,
/// then lowercase before uppercase (so `-1`, `-a`, `-A`, `-h` like ICU, not ASCII `-A` < `-a`).
fn locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| {
        a.chars()
            .zip(b.chars())
            .map(|(x, y)| x.is_uppercase().cmp(&y.is_uppercase()))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len()))
    })
}

/// Quote a remote path so it is one shell word. Safe paths stay bare.
pub fn shell_quote_path(path: &str) -> String {
    let safe = !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:@+=,~-".contains(c));
    if safe {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

pub fn cd_bookmark_command(path: &str) -> String {
    format!("cd {}", shell_quote_path(path))
}

/// Path typed after `cd`, or `None` when the segment is not a `cd` command.
/// `cd` and `cd ` both yield an empty prefix.
pub fn cd_path_query(segment: &str) -> Option<String> {
    let raw = segment.trim_start();
    let caps = CD_QUERY.captures(raw)?;
    let arg = caps.get(1).map_or("", |m| m.as_str()).trim();
    let arg = arg.strip_prefix(['\'', '"']).unwrap_or(arg);
    let arg = arg.strip_suffix(['\'', '"']).unwrap_or(arg);
    Some(arg.to_owned())
}

pub fn build_cd_bookmark_suggestions(
    segment: &str,
    bookmarks: &[CdBookmarkHint],
    limit: usize,
) -> Vec<ShellSuggestItem> {
    let Some(typed) = cd_path_query(segment) else {
        return Vec::new();
    };
    let typed_line = segment.trim_start();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for item in bookmarks {
        let path = item.path.as_str();
        if path.is_empty() || seen.contains(path) {
            continue;
        }
        if !typed.is_empty() && !path.starts_with(&typed) {
            continue;
        }
        let quoted = shell_quote_path(path);
        if typed == path || typed == quoted {
            continue;
        }
        let command = format!("cd {quoted}");
        if typed_line == command {
            continue;
        }
        seen.insert(path);
        let name = match item.name.trim() {
            "" => path,
            n => n,
        };
        out.push(ShellSuggestItem {
            id: format!("b:{path}"),
            source: ShellSuggestSource::Bookmark,
            command,
            title: path.to_owned(),
            subtitle: (name != path).then(|| name.to_owned()),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// History (up to 5) plus parameter hints (up to 3); `cd` also offers bookmarks
/// (connection bookmarks first, then global; the same path keeps the earlier row).
pub fn build_shell_suggestions(
    query: &str,
    history: &[ShellHistoryEntry],
    bookmarks: &[CdBookmarkHint],
) -> Vec<ShellSuggestItem> {
    let raw = extract_suggest_prefix(query);
    let q = raw.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    if is_flag_suggest_mode(raw) {
        let mut out = build_history_items(raw, history, HISTORY_SUGGEST_LIMIT, false);
        for item in build_flag_items(raw, SYSTEM_SUGGEST_LIMIT) {
            let flag_count = out
                .iter()
                .filter(|x| x.source == ShellSuggestSource::Flag)
                .count();
            if flag_count >= SYSTEM_SUGGEST_LIMIT {
                break;
            }
            if out.iter().any(|x| x.command == item.command) {
                continue;
            }
            out.push(item);
        }
        return out;
    }
    let parsed = parse_suggest_segment(raw);
    let bare_command = parsed.tokens.len() == 1 && !parsed.ends_with_space;
    let hist = build_history_items(&q, history, HISTORY_SUGGEST_LIMIT, bare_command);
    let mut out = build_cd_bookmark_suggestions(raw, bookmarks, CD_BOOKMARK_LIMIT);
    if out.is_empty() {
        return hist;
    }
    let seen: HashSet<String> = out.iter().map(|i| i.command.clone()).collect();
    out.extend(hist.into_iter().filter(|i| !seen.contains(&i.command)));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestDirection {
    Down,
    Up,
}

/// Move the keyboard highlight. From the neutral state (`None`) the first Down
/// selects the first item and the first Up the last one; afterwards it wraps.
pub fn next_shell_suggest_index(
    current: Option<usize>,
    item_count: usize,
    direction: SuggestDirection,
) -> Option<usize> {
    if item_count == 0 {
        return None;
    }
    match (current, direction) {
        (Some(i), SuggestDirection::Down) if i < item_count => Some((i + 1) % item_count),
        (Some(i), SuggestDirection::Up) if i < item_count => {
            Some((i + item_count - 1) % item_count)
        }
        (_, SuggestDirection::Down) => Some(0),
        (_, SuggestDirection::Up) => Some(item_count - 1),
    }
}

/// Full line after accepting a suggestion (pipeline prefix and leading whitespace kept).
pub fn apply_suggestion_to_line(full_line: &str, suggestion_command: &str) -> String {
    let Some(caps) = LINE_SEGMENTS.captures(full_line) else {
        return suggestion_command.to_owned();
    };
    let prefix = caps.get(1).map_or("", |m| m.as_str());
    let segment = caps.get(2).map_or("", |m| m.as_str());
    format!(
        "{prefix}{}{suggestion_command}",
        leading_whitespace(segment)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionSuffix {
    /// Number of DEL (`\x7f`) bytes to send first (chars of the segment).
    pub clear_count: usize,
    /// Text to type after clearing.
    pub write: String,
}

/// What to send to the PTY to turn `current_segment` into `suggestion_command`.
pub fn suggest_completion_suffix(
    current_segment: &str,
    suggestion_command: &str,
) -> CompletionSuffix {
    let seg = current_segment.trim_start();
    match suggestion_command.strip_prefix(seg) {
        Some(rest) => CompletionSuffix {
            clear_count: 0,
            write: rest.to_owned(),
        },
        None => CompletionSuffix {
            clear_count: seg.chars().count(),
            write: suggestion_command.to_owned(),
        },
    }
}

/// The submitted command changes directory (`cd`, also after `;`, `&`, `|`).
pub fn is_cd_command(command: &str) -> bool {
    CD_COMMAND.is_match(command)
}

/// Lines of an unbracketed paste chunk that are `cd` commands (Electron emits
/// a host-cd event for each, 50 ms after writing).
pub fn cd_commands_in_paste(data: &str) -> Vec<String> {
    static CSI_LETTER: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\x1b\[[0-9;]*[a-zA-Z]"));
    let plain = plain_input_chunk(data);
    let plain = CSI_LETTER.replace_all(&plain, "");
    plain
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).trim())
        .filter(|line| is_cd_command(line))
        .map(str::to_owned)
        .collect()
}

fn plain_input_chunk(data: &str) -> String {
    let without_paste_marks = data.replace("\x1b[200~", "").replace("\x1b[201~", "");
    CSI.replace_all(&without_paste_marks, "").into_owned()
}

// ---------------------------------------------------------------------------
// History eligibility (shellHistoryEligibility.ts)
// ---------------------------------------------------------------------------

static CSI: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\x1b\[[0-?]*[ -/]*[@-~]"));
static OSC: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\x1b\][^\x07]*(?:\x07|\x1b\\)"));
static CHARSET: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\x1b[()][0-9A-Za-z]"));

/// Errors print at once; only the start of the output is inspected.
const OUTPUT_HEAD_CHARS: usize = 4000;

/// Strip OSC, CSI and charset designations.
pub fn strip_ansi_for_history(text: &str) -> String {
    let s = OSC.replace_all(text, "");
    let s = CSI.replace_all(&s, "");
    CHARSET.replace_all(&s, "").into_owned()
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Output produced after Enter, without the echoed command line.
pub fn command_output_after_echo(raw: &str, command: &str) -> String {
    let text = normalize_newlines(&strip_ansi_for_history(raw));
    let cmd = command.trim();
    let Some(newline) = text.find('\n') else {
        return if !command.is_empty() && text.contains(cmd) {
            String::new()
        } else {
            text
        };
    };
    let first = &text[..newline];
    let echoed = first.trim().is_empty()
        || (!command.is_empty() && (cmd.contains(first.trim()) || first.contains(cmd)));
    if echoed {
        text[newline + 1..].to_owned()
    } else {
        text
    }
}

/// Line-anchored messages printed when the invocation itself is wrong.
static FAILURE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // Unknown command
        r"(?i):\s*command not found\b",
        r"(?i)\bcommand not found:\s*\S+",
        r"(?im)^\s*(?:-?\w*sh|fish):[^\n]*(?:未找到命令|找不到命令|命令未找到)",
        r"(?im)^[^\n]*:\s*not found\s*$",
        r"(?i)\bUnknown command[:\s]",
        r"(?i)\bno such command\b",
        r"(?i)\bis not (?:a|an) [\w.-]+ command\b",
        r"(?i)\bis not a valid command\b",
        r"(?i)\berror:\s*unknown (?:command|subcommand)\b",
        r"(?i)\bunknown (?:command|subcommand)\b",
        // Wrong paths and permissions
        r"(?im)^[^\n]*:\s*No such file or directory\s*$",
        r"(?im)^[^\n]*:\s*(?:没有那个文件或目录|没有该文件或目录)\s*$",
        r"(?im)^[^\n]*:\s*Not a directory\s*$",
        r"(?im)^[^\n]*:\s*(?:不是目录)\s*$",
        r"(?im)^[^\n]*:\s*Permission denied\s*$",
        r"(?im)^[^\n]*:\s*(?:权限不够|拒绝访问)\s*$",
        r"(?im)^[^\n]*:\s*Is a directory\s*$",
        r"(?i)\bcannot access\b[^\n]*:\s*No such file",
        r"(?i)\bUnit \S+ (?:could not be found|not found)\b",
        r"(?i)\bUnable to locate package\b",
        // Shell syntax
        r"(?i)\bsyntax error\b",
        r":\s*(?:语法错误)",
        r"(?i)\bevent not found\b",
        r"(?i)\bunexpected EOF while looking for matching\b",
        r"(?i)\bbad substitution\b",
        // Option parsing and usage text
        r"(?i)\bunrecognized (?:option|argument|command)\b",
        r"(?i)\b(?:invalid|illegal|unknown) (?:option|flag|argument)\b",
        r"(?i)\bmissing (?:file )?operand\b",
        r"(?i)\boption requires an argument\b",
        r"(?i)\brequires at least \d+ arguments?\b",
        r"(?im)^\s*usage:\s",
        r"(?m)^\s*用法[:：]",
        r"(?i)\bTry '[^']+ --help' for more information\b",
        r#"请尝试执行\s*["“][^"”]+--help["”]"#,
        r"(?:无效的|未识别的|不可识别的|未知的)选项",
        r"缺少(?:了)?(?:文件)?操作对象",
        // git / kubectl / docker style
        r"(?i)\bis not a git command\b",
        r"(?i)\bis not a kubectl\b",
        r"(?i)\bunknown shorthand flag\b",
    ]
    .iter()
    .map(|p| js_regex(p))
    .collect()
});

/// Output looks like a failed / invalid command invocation (typos like `docker p`).
pub fn looks_like_failed_shell_output(raw: &str) -> bool {
    let text = normalize_newlines(&strip_ansi_for_history(raw));
    let s = first_chars(&text, OUTPUT_HEAD_CHARS);
    if s.trim().is_empty() {
        return false;
    }
    FAILURE_PATTERNS.iter().any(|p| p.is_match(s))
}

/// Character ending a shell prompt (`$`, `#`, `%`, `>`, `❯`, `➜`, `λ`, `»`).
pub fn prompt_terminator(prompt: &str) -> Option<char> {
    prompt
        .trim_end()
        .chars()
        .next_back()
        .filter(|c| "$#%>❯➜λ»".contains(*c))
}

/// The shell printed its prompt again (same terminator, followed by whitespace).
pub fn ends_with_shell_prompt(output: &str, terminator: Option<char>) -> bool {
    let Some(term) = terminator else {
        return false;
    };
    let text = normalize_newlines(&strip_ansi_for_history(output));
    let last_line = text.rfind('\n').map_or(text.as_str(), |i| &text[i + 1..]);
    let trimmed = last_line.trim_end();
    trimmed.chars().count() > 1 && trimmed.ends_with(term) && last_line.len() > trimmed.len()
}

// ---------------------------------------------------------------------------
// Prompt / submitted line analysis (useCommandBuffer.ts)
// ---------------------------------------------------------------------------

static PROMPT_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| static_regex(r"[$#%❯➜λ»>] "));
static NOT_A_SHELL_PROMPT: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // psql "db=# "
        r"=[#>]\s*$",
        // continuation, python, mysql, redis…
        r"^\s*(?:>{1,3}|\.\.\.|\w*>|\w+\s*\[[^\]]*\]>|[\w-]+(?:\s[\w.:-]+)?>)\s*$",
        // (gdb), (Pdb)
        r"^\s*\(\w+\)\s*$",
    ]
    .iter()
    .map(|p| js_regex(p))
    .collect()
});
static LEADING_SYMBOL_PROMPT: LazyLock<Regex> = LazyLock::new(|| static_regex(r"^\s*[➜❯λ]\s"));
static WINDOWS_PROMPT: LazyLock<Regex> =
    LazyLock::new(|| static_regex(r"^(?:PS )?[A-Za-z]:\\[^\n]*>\s*$"));
static PASTED_NOTICE: LazyLock<Regex> = LazyLock::new(|| static_regex(r"\[Pasted[^\]]*\]\s*"));

/// Remove shell notices such as `[Pasted text #1]` from a screen line.
pub fn strip_shell_notifications(line: &str) -> String {
    PASTED_NOTICE.replace_all(line, "").into_owned()
}

/// The text in front of a command looks like an interactive shell prompt, not a
/// password request, REPL, pager or continuation prompt.
pub fn is_shell_prompt_like(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    let prompt = if trimmed.len() < prefix.len() {
        format!("{trimmed} ")
    } else {
        prefix.to_owned()
    };
    if prompt.trim().is_empty() {
        return false;
    }
    let Some(term) = prompt_terminator(&prompt) else {
        // oh-my-zsh style themes lead with the symbol: "➜  repo git:(main) ".
        return LEADING_SYMBOL_PROMPT.is_match(&prompt);
    };
    if NOT_A_SHELL_PROMPT.iter().any(|p| p.is_match(&prompt)) {
        return false;
    }
    // `>` ends Windows prompts ("PS C:\work> "), but also many REPLs.
    if term == '>' {
        return WINDOWS_PROMPT.is_match(&prompt);
    }
    true
}

/// Split "prompt + command" using the remembered prompt, else the first prompt separator.
pub fn split_prompt_line(line: &str, prompt_snapshot: Option<&str>) -> (String, String) {
    if line.trim().is_empty() {
        return (String::new(), String::new());
    }
    if let Some(snap) = prompt_snapshot.filter(|s| !s.is_empty())
        && let Some(rest) = line.strip_prefix(snap)
    {
        return (snap.to_owned(), rest.trim().to_owned());
    }
    // The first separator ends the prompt; later ones belong to the command (`echo a > b`).
    for m in PROMPT_SEPARATORS.find_iter(line) {
        let prompt = &line[..m.end()];
        if is_shell_prompt_like(prompt) {
            return (prompt.to_owned(), line[m.end()..].trim().to_owned());
        }
    }
    (String::new(), line.trim().to_owned())
}

/// Locate the typed text on the submitted line; the shell echo is the source of truth.
fn locate_typed_command(
    line: &str,
    typed: &str,
    prompt_snapshot: Option<&str>,
) -> Option<(String, String)> {
    let trimmed = typed.trim();
    if trimmed.is_empty() || line.is_empty() {
        return None;
    }
    if let Some(snap) = prompt_snapshot.filter(|s| !s.is_empty())
        && let Some(rest) = line.strip_prefix(snap)
        && rest.trim().starts_with(first_token(trimmed))
    {
        return Some((snap.to_owned(), rest.trim().to_owned()));
    }
    let index = line.rfind(trimmed)?;
    Some((line[..index].to_owned(), line[index..].trim().to_owned()))
}

/// State captured when a line was submitted, for [`resolve_submitted_command`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubmitSnapshot {
    /// The tracked line at Enter time.
    pub typed: String,
    /// The tracked line was unreliable (see [`CommandBuffer::dirty`]).
    pub dirty: bool,
    /// Prompt text in front of the cursor when typing of this line began.
    pub prompt_snapshot: Option<String>,
}

/// How a submitted line may be used for local command history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmittedCommand {
    /// `None` when Enter was pressed without a command.
    pub command: Option<String>,
    /// Typed at a shell prompt on the normal screen and echoed back: safe to learn from.
    pub history_eligible: bool,
    /// Prompt end character used to recognise the shell returning.
    pub prompt_terminator: Option<char>,
}

/// Port of `submitBufferedCommand`.
///
/// - `captured_line`: logical screen line at the cursor captured when Enter was
///   pressed, before writing it (`capturedSubmitLine`).
/// - `visible_line`: the same line read again when resolving (Electron resolves
///   20 ms after Enter); used as a fallback.
/// - `alternate_screen`: the terminal is on the alternate screen (vim, less…).
pub fn resolve_submitted_command(
    snapshot: &SubmitSnapshot,
    captured_line: &str,
    visible_line: &str,
    alternate_screen: bool,
) -> SubmittedCommand {
    let submit_line = strip_shell_notifications(captured_line);
    let visible = strip_shell_notifications(visible_line);
    let typed = snapshot.typed.as_str();
    let snap = snapshot.prompt_snapshot.as_deref();
    let had_user_input = snapshot.dirty || !typed.trim().is_empty();

    let mut cmd = String::new();
    let mut prompt = String::new();
    let mut echoed = false;
    if had_user_input {
        if snapshot.dirty {
            // Tab completion, shell history recall or line editing: trust the screen.
            let source = if submit_line.is_empty() {
                &visible
            } else {
                &submit_line
            };
            let (p, c) = split_prompt_line(source, snap);
            echoed = !c.is_empty() && !submit_line.is_empty();
            cmd = c;
            prompt = p;
        } else if let Some((p, c)) = locate_typed_command(&submit_line, typed, snap)
            .or_else(|| locate_typed_command(&visible, typed, snap))
        {
            cmd = c;
            prompt = p;
            echoed = true;
        } else {
            // Not echoed: password or hidden input.
            typed.trim().clone_into(&mut cmd);
        }
    }
    let command = (!cmd.is_empty()).then_some(cmd);
    let history_eligible = command.is_some()
        && echoed
        && !alternate_screen
        // Leading space: conventional private-history marker.
        && !typed.starts_with(char::is_whitespace)
        && is_shell_prompt_like(&prompt);
    SubmittedCommand {
        command,
        history_eligible,
        prompt_terminator: prompt_terminator(&prompt),
    }
}

// ---------------------------------------------------------------------------
// CommandBuffer (useCommandBuffer.ts + useTerminalUserInput.ts)
// ---------------------------------------------------------------------------

/// `\x03` (Ctrl+C) or `\x15` (Ctrl+U): resets the line without reading the screen.
pub fn is_cancel_input(bytes: &[u8]) -> bool {
    bytes == b"\x03" || bytes == b"\x15"
}

fn is_locally_echoable(data: &str) -> bool {
    !data.is_empty()
        && !data.starts_with('\x1b')
        && data.chars().all(|c| c >= '\u{20}' && c != '\u{7f}')
}

const BRACKET_PASTE_START: &str = "\x1b[200~";
const BRACKET_PASTE_END: &str = "\x1b[201~";

/// Mirror of the line the user is typing at the shell, built from the bytes sent to the PTY.
/// Also holds the popup's "dismissed" flag, which Electron's input handler toggles.
#[derive(Debug, Default, Clone)]
pub struct CommandBuffer {
    line: String,
    dirty: bool,
    suggest_dismissed: bool,
    suggest_visible: bool,
    prompt_snapshot: Option<String>,
    tab_completion_input: Option<String>,
    paste_depth: usize,
    last_submit: Option<SubmitSnapshot>,
}

impl CommandBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tracked line (Electron `commandBuffer`).
    pub fn line(&self) -> &str {
        &self.line
    }

    /// The tracked line no longer mirrors the shell line: Tab completion, an
    /// escape sequence (arrow keys, Home/End, history recall), a bracketed paste
    /// or a paste containing a newline. Suggestions are hidden while dirty.
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Replace the line after a suggestion was applied or a pending input restored;
    /// clears `dirty`. Does not touch the dismissed flag (call [`Self::hide_suggest`]).
    pub fn set_line(&mut self, line: &str) {
        line.clone_into(&mut self.line);
        self.dirty = false;
    }

    /// `resetCommandBuffer`: empty line, not dirty, prompt snapshot forgotten.
    pub fn clear(&mut self) {
        self.line.clear();
        self.dirty = false;
        self.prompt_snapshot = None;
    }

    /// Popup closed by the user (Esc, Enter, Tab, paste, Ctrl+C…). Callers also
    /// reset the highlighted index.
    pub fn hide_suggest(&mut self) {
        self.suggest_dismissed = true;
    }

    pub fn set_suggest_dismissed(&mut self, dismissed: bool) {
        self.suggest_dismissed = dismissed;
    }

    pub fn suggest_dismissed(&self) -> bool {
        self.suggest_dismissed
    }

    /// Tell the buffer whether the popup is on screen. While visible, an escape
    /// sequence that reaches the PTY (e.g. Left arrow) does not wipe the line,
    /// matching Electron.
    pub fn set_suggest_visible(&mut self, visible: bool) {
        self.suggest_visible = visible;
    }

    /// Suggestions may be computed: not dismissed, not dirty, non-blank line.
    pub fn suggestions_allowed(&self) -> bool {
        !self.suggest_dismissed && !self.dirty && !self.line.trim().is_empty()
    }

    /// Inside a bracketed paste that has not ended yet.
    pub fn is_pasting(&self) -> bool {
        self.paste_depth > 0
    }

    /// `notePromptBeforeInput` needs the screen: true before the first key of a new line.
    pub fn wants_prompt_snapshot(&self) -> bool {
        self.prompt_snapshot.is_none() && self.line.is_empty() && !self.dirty
    }

    /// Remember the prompt (screen text from the start of the cursor's logical line
    /// up to the cursor; `""` on the alternate screen). Ignored unless
    /// [`Self::wants_prompt_snapshot`].
    pub fn note_prompt(&mut self, prompt: &str) {
        if self.wants_prompt_snapshot() {
            self.prompt_snapshot = Some(strip_shell_notifications(prompt));
        }
    }

    pub fn prompt_snapshot(&self) -> Option<&str> {
        self.prompt_snapshot.as_deref()
    }

    /// Line at the time Tab was pressed, while a remote completion is pending.
    pub fn pending_tab_completion(&self) -> Option<&str> {
        self.tab_completion_input.as_deref()
    }

    /// Split a screen line into prompt and command using the remembered prompt.
    pub fn extract_command_from_line(&self, line: &str) -> String {
        split_prompt_line(
            &strip_shell_notifications(line),
            self.prompt_snapshot.as_deref(),
        )
        .1
    }

    /// `syncAfterTabCompletion`: adopt the screen line if it extends the tracked line.
    pub fn sync_after_tab_completion(
        &mut self,
        original_input: &str,
        visible_line: &str,
        require_change: bool,
    ) -> bool {
        if original_input.is_empty() || !self.line.starts_with(original_input) {
            return false;
        }
        let command = self.extract_command_from_line(visible_line);
        if !command.starts_with(&self.line) || (require_change && command == self.line) {
            return false;
        }
        self.line = command;
        self.dirty = false;
        true
    }

    /// `syncPendingTabCompletion`: call after output is rendered while a Tab
    /// completion is pending, and before feeding non-Tab input. Re-opens the popup on success.
    pub fn sync_pending_tab_completion(&mut self, visible_line: &str) -> bool {
        let Some(original) = self.tab_completion_input.clone() else {
            return false;
        };
        let synced = self.sync_after_tab_completion(&original, visible_line, true);
        if synced {
            self.suggest_dismissed = false;
        }
        synced
    }

    /// Snapshot of the last submitted line, for [`resolve_submitted_command`].
    pub fn last_submit(&self) -> Option<&SubmitSnapshot> {
        self.last_submit.as_ref()
    }

    fn update_paste_state(&mut self, data: &str) {
        let mut rest = data;
        loop {
            let start = rest.find(BRACKET_PASTE_START);
            let end = rest.find(BRACKET_PASTE_END);
            match (start, end) {
                (_, Some(e)) if start.is_none_or(|s| e < s) => {
                    self.paste_depth = self.paste_depth.saturating_sub(1);
                    rest = &rest[e + BRACKET_PASTE_END.len()..];
                }
                (Some(s), _) => {
                    self.paste_depth += 1;
                    rest = &rest[s + BRACKET_PASTE_START.len()..];
                }
                _ => break,
            }
        }
    }

    fn submit(&mut self) -> String {
        let typed = std::mem::take(&mut self.line);
        self.last_submit = Some(SubmitSnapshot {
            typed: typed.clone(),
            dirty: self.dirty,
            prompt_snapshot: self.prompt_snapshot.take(),
        });
        self.clear();
        // TerminalTab's onCommandSubmitted re-enables the popup for the next line.
        self.suggest_dismissed = false;
        typed
    }

    /// Feed one input chunk exactly as sent to the PTY (one xterm `onData` call:
    /// a key, an escape sequence or a paste). Returns the tracked line when the
    /// chunk submits it (`\r` / `\n`, or an unbracketed paste containing a newline);
    /// the full submit state is in [`Self::last_submit`].
    ///
    /// Callers (see Electron `useTerminalUserInput`):
    /// - before non-cancel input, call [`Self::note_prompt`] if [`Self::wants_prompt_snapshot`];
    /// - before non-Tab input with a pending Tab completion, call
    ///   [`Self::sync_pending_tab_completion`] with the current screen line;
    /// - do not feed keys the popup consumed (Up/Down/Esc/Enter/Shift+Delete).
    pub fn feed_input(&mut self, bytes: &[u8]) -> Option<String> {
        let data = String::from_utf8_lossy(bytes);
        let data: &str = &data;
        self.update_paste_state(data);
        if is_cancel_input(bytes) {
            // Interrupting output does not require reading the current terminal line.
            self.tab_completion_input = None;
            self.clear();
            self.hide_suggest();
            return None;
        }
        let is_tab = data == "\t";
        if !is_tab {
            self.tab_completion_input = None;
        }
        if data == "\r" || data == "\n" {
            self.hide_suggest();
            return Some(self.submit());
        }
        if data == "\x7f" || data == "\x08" {
            self.suggest_dismissed = false;
            self.line.pop();
        } else if data == "\x17" {
            // Ctrl+W: `replace(/\S+\s*$/, '')`.
            self.suggest_dismissed = false;
            let trimmed = self.line.trim_end();
            if !trimmed.is_empty() {
                let cut = trimmed
                    .char_indices()
                    .rev()
                    .find(|(_, c)| c.is_whitespace())
                    .map_or(0, |(i, c)| i + c.len_utf8());
                self.line.truncate(cut);
            }
        } else if is_tab {
            self.hide_suggest();
            self.tab_completion_input = (!self.line.is_empty()).then(|| self.line.clone());
            self.dirty = true;
        } else if is_locally_echoable(data) && !self.is_pasting() {
            self.suggest_dismissed = false;
            self.line.push_str(data);
        } else if data.starts_with(BRACKET_PASTE_START) {
            // Pasted newlines are editing text, not submissions: wait for a real Enter.
            self.hide_suggest();
            self.line.clear();
            self.dirty = true;
        } else if data.starts_with('\x1b') {
            // While the popup is visible Esc only closes it (handled by the key handler).
            if !self.suggest_visible {
                self.line.clear();
                self.dirty = true;
            }
        } else if data.contains(['\r', '\n']) {
            self.hide_suggest();
            self.dirty = true;
            return Some(self.submit());
        }
        None
    }
}

// ---------------------------------------------------------------------------
// HistorySniffer (useTerminalShellSuggest.ts)
// ---------------------------------------------------------------------------

/// Allow slow SSH echoes to arrive before committing a command to history.
pub const HISTORY_INITIAL_WAIT_MS: u64 = 6000;
pub const HISTORY_OUTPUT_QUIET_MS: u64 = 1000;
/// The prompt is back; wait briefly in case a late stderr line follows.
pub const HISTORY_PROMPT_SETTLE_MS: u64 = 250;
pub const HISTORY_HEAD_CHARS: usize = 6000;
pub const HISTORY_TAIL_CHARS: usize = 400;

/// Observes one submitted command's output and learns it only if the start of the
/// output does not report a wrong invocation. Finishing is detected by the prompt
/// returning, or by output going quiet. Timer-free: call [`Self::poll`] periodically.
#[derive(Debug, Default, Clone)]
pub struct HistorySniffer {
    command: Option<String>,
    terminator: Option<char>,
    /// Start of the output (failure messages).
    head: String,
    /// End of the output (returning prompt).
    tail: String,
    deadline: Option<Instant>,
}

impl HistorySniffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// A command is being observed.
    pub fn is_pending(&self) -> bool {
        self.command.is_some()
    }

    /// When [`Self::poll`] will next commit, for scheduling a wake-up.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// `scheduleHistorySniff`. A new command at the prompt means the previous one
    /// finished: it is committed and returned if it did not fail.
    pub fn start(
        &mut self,
        command: &str,
        terminator: Option<char>,
        now: Instant,
    ) -> Option<String> {
        let previous = if self.command.is_some() {
            self.commit()
        } else {
            None
        };
        self.command = Some(command.to_owned());
        self.terminator = terminator;
        self.deadline = Some(now + Duration::from_millis(HISTORY_INITIAL_WAIT_MS));
        previous
    }

    /// `feedHistorySniff`: remote output (after pwd-query filtering) as text.
    pub fn feed_output(&mut self, chunk: &str, now: Instant) {
        let Some(command) = self.command.as_deref() else {
            return;
        };
        if chunk.is_empty() {
            return;
        }
        if self.head.chars().count() < HISTORY_HEAD_CHARS {
            self.head.push_str(chunk);
            let keep = first_chars(&self.head, HISTORY_HEAD_CHARS).len();
            self.head.truncate(keep);
        }
        self.tail.push_str(chunk);
        let start = self.tail.len() - last_chars(&self.tail, HISTORY_TAIL_CHARS).len();
        self.tail.drain(..start);
        if looks_like_failed_shell_output(&command_output_after_echo(&self.head, command)) {
            self.cancel();
        } else if ends_with_shell_prompt(&self.tail, self.terminator) {
            self.deadline = Some(now + Duration::from_millis(HISTORY_PROMPT_SETTLE_MS));
        } else {
            self.deadline = Some(now + Duration::from_millis(HISTORY_OUTPUT_QUIET_MS));
        }
    }

    /// Returns the command to push to history once its deadline passed.
    pub fn poll(&mut self, now: Instant) -> Option<String> {
        match self.deadline {
            Some(deadline) if now >= deadline => self.commit(),
            _ => None,
        }
    }

    /// `cancelHistorySniff` (Electron also calls it when suggestions are disabled).
    pub fn cancel(&mut self) {
        self.command = None;
        self.head.clear();
        self.tail.clear();
        self.deadline = None;
    }

    fn commit(&mut self) -> Option<String> {
        let command = self.command.take();
        let failed = command.as_deref().is_none_or(|cmd| {
            looks_like_failed_shell_output(&command_output_after_echo(&self.head, cmd))
        });
        self.cancel();
        command.filter(|_| !failed)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    const NO_ITEMS: Vec<ShellSuggestItem> = Vec::new();

    fn hist(entries: &[(&str, i64)]) -> Vec<ShellHistoryEntry> {
        entries
            .iter()
            .map(|(command, at)| ShellHistoryEntry {
                command: (*command).to_owned(),
                at: *at,
            })
            .collect()
    }

    fn bm(name: &str, path: &str) -> CdBookmarkHint {
        CdBookmarkHint {
            name: name.to_owned(),
            path: path.to_owned(),
        }
    }

    fn commands(items: &[ShellSuggestItem]) -> Vec<&str> {
        items.iter().map(|i| i.command.as_str()).collect()
    }

    fn of_source(items: &[ShellSuggestItem], source: ShellSuggestSource) -> Vec<&ShellSuggestItem> {
        items.iter().filter(|i| i.source == source).collect()
    }

    #[test]
    fn all_static_patterns_compile() {
        assert_eq!(FAILURE_PATTERNS.len(), 39);
        assert_eq!(NOT_A_SHELL_PROMPT.len(), 3);
        for re in [
            &*SEGMENT_SEPARATOR,
            &*LINE_SEGMENTS,
            &*CD_QUERY,
            &*CD_COMMAND,
            &*CSI,
            &*OSC,
            &*CHARSET,
            &*PROMPT_SEPARATORS,
            &*LEADING_SYMBOL_PROMPT,
            &*WINDOWS_PROMPT,
            &*PASTED_NOTICE,
        ] {
            assert!(re.captures_len() >= 1);
        }
    }

    #[test]
    fn next_index_from_neutral_and_wrapping() {
        assert_eq!(
            next_shell_suggest_index(None, 3, SuggestDirection::Down),
            Some(0)
        );
        assert_eq!(
            next_shell_suggest_index(None, 3, SuggestDirection::Up),
            Some(2)
        );
        assert_eq!(
            next_shell_suggest_index(Some(2), 3, SuggestDirection::Down),
            Some(0)
        );
        assert_eq!(
            next_shell_suggest_index(Some(0), 3, SuggestDirection::Up),
            Some(2)
        );
        assert_eq!(
            next_shell_suggest_index(Some(7), 3, SuggestDirection::Down),
            Some(0)
        );
        assert_eq!(
            next_shell_suggest_index(None, 0, SuggestDirection::Down),
            None
        );
    }

    #[test]
    fn extract_prefix_uses_last_segment() {
        assert_eq!(extract_suggest_prefix("ls | gr"), "gr");
        assert_eq!(extract_suggest_prefix("echo a && ps"), "ps");
        assert_eq!(extract_suggest_prefix("a || b; c"), "c");
        assert_eq!(extract_suggest_prefix("   "), "");
    }

    #[test]
    fn flag_mode_and_parsing() {
        assert!(is_flag_suggest_mode("ls "));
        assert!(is_flag_suggest_mode("ls"));
        assert!(is_flag_suggest_mode("ls -"));
        assert!(is_flag_suggest_mode("docker"));
        assert!(!is_flag_suggest_mode("dock"));
        assert!(!is_flag_suggest_mode("xyz "));
        assert_eq!(
            parse_suggest_segment("ls -a"),
            ParsedSuggestSegment {
                raw: "ls -a",
                tokens: vec!["ls", "-a"],
                ends_with_space: false,
            }
        );
    }

    fn sample_history() -> Vec<ShellHistoryEntry> {
        hist(&[
            ("ps aux | grep nginx", 300),
            ("ps -ef", 200),
            ("rm -rf /tmp/cache", 100),
        ])
    }

    #[test]
    fn bare_exact_command_offers_history() {
        let items = build_shell_suggestions("ps", &sample_history(), &[]);
        assert!(
            items
                .iter()
                .any(|x| x.source == ShellSuggestSource::History && x.command == "ps -ef")
        );
        let items = build_shell_suggestions("rm", &sample_history(), &[]);
        assert!(
            items.iter().any(
                |x| x.source == ShellSuggestSource::History && x.command == "rm -rf /tmp/cache"
            )
        );
    }

    #[test]
    fn no_static_command_names() {
        assert_eq!(build_shell_suggestions("net", &[], &[]), NO_ITEMS);
        assert_eq!(
            build_shell_suggestions("  ", &sample_history(), &[]),
            NO_ITEMS
        );
    }

    #[test]
    fn docker_presets_without_history() {
        let items = build_shell_suggestions("docker", &[], &[]);
        let flags = of_source(&items, ShellSuggestSource::Flag);
        assert!(flags.iter().any(|i| i.command == "docker logs"));
        assert!(flags.iter().any(|i| i.command == "docker images"));
        assert!(flags.iter().all(|i| i.subtitle.is_some()));
    }

    #[test]
    fn partial_bare_name_matches_history_first_token() {
        let h = hist(&[("docker ps", 10), ("docker compose up", 9)]);
        let items = build_shell_suggestions("doc", &h, &[]);
        assert!(
            of_source(&items, ShellSuggestSource::History)
                .iter()
                .any(|x| x.command.starts_with("docker"))
        );
        let items = build_shell_suggestions("docker p", &h, &[]);
        assert!(
            items
                .iter()
                .any(|x| x.source == ShellSuggestSource::History && x.command == "docker ps")
        );
    }

    #[test]
    fn other_commands_with_matching_paths_are_not_suggested() {
        let h = hist(&[
            ("docker ps", 3),
            ("vim /home/buildfile/dockerfile", 2),
            ("cat /home/buildfile/dockerfile", 1),
        ]);
        for query in ["docker", "docker "] {
            let items = build_shell_suggestions(query, &h, &[]);
            let hist_cmds: Vec<&str> = of_source(&items, ShellSuggestSource::History)
                .iter()
                .map(|i| i.command.as_str())
                .collect();
            assert_eq!(hist_cmds, vec!["docker ps"]);
        }
    }

    #[test]
    fn keeps_up_to_five_history() {
        let many: Vec<ShellHistoryEntry> = (0..12)
            .map(|i| ShellHistoryEntry {
                command: format!("ls hist-{i}"),
                at: 1000 - i,
            })
            .collect();
        let items = build_shell_suggestions("ls h", &many, &[]);
        let h = of_source(&items, ShellSuggestSource::History);
        assert_eq!(h.len(), 5);
        assert_eq!(items.len(), 5);
        assert_eq!(h[0].command, "ls hist-0");
    }

    #[test]
    fn flag_mode_title_and_command() {
        let items = build_shell_suggestions("ls ", &[], &[]);
        let flags = of_source(&items, ShellSuggestSource::Flag);
        let a = flags.iter().find(|x| x.title == "-a").expect("-a offered");
        assert_eq!(a.command, "ls -a");
        assert_eq!(a.subtitle.as_deref(), Some("不隐藏任何以 . 开始的项目"));
        assert_eq!(a.id, "f:ls:-a");
        // Same tie order as JS localeCompare.
        let mut titles = LS.iter().map(|f| f.flag).collect::<Vec<_>>();
        titles.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(
            titles,
            [
                "-1", "-a", "-A", "-h", "-l", "-lah", "-lt", "-r", "-R", "-S", "-t"
            ]
        );
    }

    #[test]
    fn flag_mode_filters_partial_flag() {
        let items = build_shell_suggestions("ls -l", &[], &[]);
        let titles: Vec<&str> = of_source(&items, ShellSuggestSource::Flag)
            .iter()
            .map(|x| x.title.as_str())
            .collect();
        assert!(!titles.contains(&"-l"));
        assert!(titles.contains(&"-lah"));
        assert!(titles.contains(&"-lt"));
        assert!(!titles.contains(&"-a"));
    }

    #[test]
    fn docker_ps_hides_siblings() {
        let items = build_shell_suggestions("docker ps", &[], &[]);
        let titles: Vec<&str> = of_source(&items, ShellSuggestSource::Flag)
            .iter()
            .map(|x| x.title.as_str())
            .collect();
        assert!(!titles.contains(&"exec -it"));
        assert!(!titles.contains(&"images"));
        assert!(titles.iter().all(|t| t.starts_with("ps")));

        let items = build_shell_suggestions("docker ps ", &[], &[]);
        let titles: Vec<&str> = of_source(&items, ShellSuggestSource::Flag)
            .iter()
            .map(|x| x.title.as_str())
            .collect();
        assert!(!titles.contains(&"exec -it"));
        assert!(!titles.contains(&"ps"));
        assert!(titles.contains(&"ps -a"));
    }

    fn bookmarks() -> Vec<CdBookmarkHint> {
        vec![
            bm("站点", "/home/v5-automation-servers"),
            bm("日志", "/var/log"),
            bm("同样", "/var/log"),
            bm("文档", "/home/文档"),
        ]
    }

    #[test]
    fn cd_offers_bookmarks() {
        let items = build_cd_bookmark_suggestions("cd", &bookmarks(), CD_BOOKMARK_LIMIT);
        assert_eq!(
            commands(&items),
            vec![
                "cd /home/v5-automation-servers",
                "cd /var/log",
                "cd '/home/文档'"
            ]
        );
        assert_eq!(items[0].source, ShellSuggestSource::Bookmark);
        assert_eq!(items[0].title, "/home/v5-automation-servers");
        assert_eq!(items[0].subtitle.as_deref(), Some("站点"));
        assert_eq!(cd_bookmark_command("/home/文档"), "cd '/home/文档'");
        assert_eq!(shell_quote_path("it's"), r"'it'\''s'");
    }

    #[test]
    fn cd_prefix_filter_and_finished_path() {
        let b = bookmarks();
        assert_eq!(
            commands(&build_cd_bookmark_suggestions(
                "cd /var",
                &b,
                CD_BOOKMARK_LIMIT
            )),
            vec!["cd /var/log"]
        );
        assert_eq!(
            build_cd_bookmark_suggestions("cd /var/log", &b, CD_BOOKMARK_LIMIT),
            NO_ITEMS
        );
        let items = build_cd_bookmark_suggestions("cd \"/home/v5", &b, CD_BOOKMARK_LIMIT);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "/home/v5-automation-servers");
        assert_eq!(cd_path_query("cdx"), None);
        assert_eq!(cd_path_query("CD 'x'").as_deref(), Some("x"));
    }

    #[test]
    fn cd_bookmark_without_name_has_no_subtitle() {
        let items = build_cd_bookmark_suggestions("cd", &[bm("", "/home/user")], CD_BOOKMARK_LIMIT);
        assert_eq!(items[0].title, "/home/user");
        assert_eq!(items[0].subtitle, None);
    }

    #[test]
    fn cd_bookmarks_merge_with_history() {
        let b = bookmarks();
        assert_eq!(
            build_cd_bookmark_suggestions("ls", &b, CD_BOOKMARK_LIMIT),
            NO_ITEMS
        );
        let h = hist(&[
            ("cd /home/v5-automation-servers", 3),
            ("cd /home/other", 2),
            ("cd /tmp", 1),
        ]);
        let items = build_shell_suggestions("cd /home", &h, &b);
        assert_eq!(items[0].source, ShellSuggestSource::Bookmark);
        assert_eq!(items[0].title, "/home/v5-automation-servers");
        assert_eq!(items[0].subtitle.as_deref(), Some("站点"));
        assert_eq!(
            items
                .iter()
                .filter(|i| i.command == "cd /home/v5-automation-servers")
                .count(),
            1
        );
        assert!(
            items
                .iter()
                .any(|i| i.source == ShellSuggestSource::History && i.command == "cd /home/other")
        );
        assert!(!items.iter().any(|i| i.command == "cd /tmp"));
        assert!(
            build_shell_suggestions("ps", &[], &b)
                .iter()
                .all(|i| i.source == ShellSuggestSource::Flag)
        );
    }

    #[test]
    fn flag_matches_typed_args_rules() {
        assert!(!flag_matches_typed_args("ps", "ps", false));
        assert!(flag_matches_typed_args("ps -a", "ps", false));
        assert!(!flag_matches_typed_args("exec -it", "ps", false));
        assert!(flag_matches_typed_args("ps -a", "ps", true));
        assert!(!flag_matches_typed_args("exec -it", "ps", true));
    }

    #[test]
    fn apply_flag_rules() {
        assert_eq!(apply_flag_to_segment("ls ", "-a"), "ls -a");
        assert_eq!(apply_flag_to_segment("ls -", "-a"), "ls -a");
        assert_eq!(apply_flag_to_segment("ls -l", "-lah"), "ls -lah");
        assert_eq!(apply_flag_to_segment("docker ps", "ps -a"), "docker ps -a");
        assert_eq!(apply_flag_to_segment("docker ps ", "ps -a"), "docker ps -a");
        assert_eq!(apply_flag_to_segment("docker p", "ps"), "docker ps");
        assert_eq!(apply_flag_to_segment("  ls -a ", "-l"), "  ls -a -l");
    }

    #[test]
    fn completion_suffix() {
        assert_eq!(
            suggest_completion_suffix("ps", "ps aux"),
            CompletionSuffix {
                clear_count: 0,
                write: " aux".into()
            }
        );
        assert_eq!(
            suggest_completion_suffix("ps a", "rm -rf x"),
            CompletionSuffix {
                clear_count: 4,
                write: "rm -rf x".into()
            }
        );
        assert_eq!(
            suggest_completion_suffix("ls ", "ls -a"),
            CompletionSuffix {
                clear_count: 0,
                write: "-a".into()
            }
        );
        assert_eq!(
            suggest_completion_suffix("cd /文", "cd /tmp").clear_count,
            5
        );
        assert_eq!(
            suggest_completion_suffix("cd /d", "cd /danger").write,
            "anger"
        );
    }

    #[test]
    fn apply_to_line_keeps_pipeline() {
        assert_eq!(
            apply_suggestion_to_line("cat a | gr", "grep foo"),
            "cat a | grep foo"
        );
        assert_eq!(
            apply_suggestion_to_line("a && b |  c", "cx"),
            "a && b |  cx"
        );
        assert_eq!(apply_suggestion_to_line("  ps", "ps aux"), "  ps aux");
    }

    // --- shellHistoryEligibility ---

    #[test]
    fn detects_failures() {
        assert!(looks_like_failed_shell_output(
            "docker: 'p' is not a docker command.\nSee 'docker --help'"
        ));
        assert!(looks_like_failed_shell_output(
            "bash: foobarbaz: command not found"
        ));
        assert!(looks_like_failed_shell_output(
            "-bash: xyz: command not found"
        ));
        assert!(looks_like_failed_shell_output(
            "bash: odkcer: 未找到命令..."
        ));
        assert!(looks_like_failed_shell_output("-bash: odkcer: 找不到命令"));
        let raw = "\x1b[31mdocker: 'p' is not a docker command.\x1b[0m";
        assert!(strip_ansi_for_history(raw).contains("is not a docker command"));
        assert!(looks_like_failed_shell_output(raw));
        for output in [
            "bash: cd: /nope: No such file or directory",
            "ls: cannot access 'x': No such file or directory",
            "cat: /etc/shadow: Permission denied",
            "sh: 1: foo: not found",
            "-bash: syntax error near unexpected token `)'",
            "cp: missing file operand\nTry 'cp --help' for more information.",
            "usage: git [-v | --version] [-h | --help]",
            "Unit nginxx.service could not be found.",
            "E: Unable to locate package htopp",
            "ls：无法访问 'x': 没有那个文件或目录",
            "ls: 无效的选项 -- 'y'",
            "Error: unknown shorthand flag: 'z' in -z",
        ] {
            assert!(looks_like_failed_shell_output(output), "{output:?}");
        }
    }

    #[test]
    fn ignores_echo_and_long_output() {
        let raw = "grep \"command not found\" app.log\r\n2026-11-06 ok\r\n";
        assert!(!looks_like_failed_shell_output(&command_output_after_echo(
            raw,
            "grep \"command not found\" app.log"
        )));
        let long = format!("{}cat: x: No such file or directory", "line\n".repeat(2000));
        assert!(!looks_like_failed_shell_output(&long));
    }

    #[test]
    fn prompt_return_detection() {
        assert!(ends_with_shell_prompt(
            "total 3\r\nops@edge:/srv$ ",
            Some('$')
        ));
        assert!(!ends_with_shell_prompt("downloading 40%", Some('$')));
        assert!(!ends_with_shell_prompt("price is 5$", Some('$')));
        assert!(!ends_with_shell_prompt("x$ ", None));
        assert_eq!(prompt_terminator("[root@host ~]# "), Some('#'));
        assert_eq!(prompt_terminator("password: "), None);
    }

    #[test]
    fn normal_output_is_not_failure() {
        assert!(!looks_like_failed_shell_output(
            "CONTAINER ID   IMAGE\nabc123         nginx"
        ));
        assert!(!looks_like_failed_shell_output("[root@localhost ~]# "));
        assert!(!looks_like_failed_shell_output(
            "total 12\ndrwxr-xr-x 2 root root"
        ));
        assert!(!looks_like_failed_shell_output(
            "这是说明文字：未找到命令时请检查拼写"
        ));
    }

    // --- CommandBuffer / submitted line ---

    /// Type `typed` after `prompt`, press Enter with the screen showing `screen`.
    fn submit(prompt: &str, typed: &str, screen: &str, alternate: bool) -> SubmittedCommand {
        let mut buf = CommandBuffer::new();
        buf.note_prompt(if alternate { "" } else { prompt });
        buf.feed_input(typed.as_bytes());
        assert_eq!(buf.feed_input(b"\r").as_deref(), Some(typed));
        let snap = buf.last_submit().expect("submitted").clone();
        resolve_submitted_command(&snap, screen, screen, alternate)
    }

    fn submit_echoed(prompt: &str, typed: &str) -> SubmittedCommand {
        submit(prompt, typed, &format!("{prompt}{typed}"), false)
    }

    #[test]
    fn keeps_redirections() {
        let out = submit_echoed("ops@edge:~$ ", "echo hi > out.txt");
        assert_eq!(out.command.as_deref(), Some("echo hi > out.txt"));
        assert!(out.history_eligible);
        assert_eq!(out.prompt_terminator, Some('$'));
    }

    #[test]
    fn reads_long_wrapped_command() {
        let prompt = "ops@edge:~$ ";
        // The caller joins wrapped rows of the logical line.
        let screen = format!("{prompt}docker logs --ta{}", "il 200 web");
        let out = submit(prompt, "docker logs --tail 200 web", &screen, false);
        assert_eq!(out.command.as_deref(), Some("docker logs --tail 200 web"));
        assert!(out.history_eligible);
    }

    #[test]
    fn never_learns_unechoed_input() {
        let p = "[sudo] password for ops: ";
        assert!(!submit(p, "hunter2", p, false).history_eligible);
    }

    #[test]
    fn ignores_non_shell_prompts() {
        for (prompt, typed) in [
            ("mysql> ", "select 1;"),
            ("postgres=# ", "select 1;"),
            (">>> ", "print(1)"),
            ("> ", "done"),
            ("redis 127.0.0.1:6379> ", "keys *"),
        ] {
            assert!(!submit_echoed(prompt, typed).history_eligible, "{prompt:?}");
        }
    }

    #[test]
    fn ignores_alternate_screen_and_private_commands() {
        assert!(!submit("ops@edge:~$ ", ":wq", "ops@edge:~$ :wq", true).history_eligible);
        assert!(!submit_echoed("ops@edge:~$ ", " export TOKEN=x").history_eligible);
    }

    #[test]
    fn accepts_common_prompts() {
        for prompt in [
            "[root@host ~]# ",
            "user@mac ~ % ",
            "➜  repo git:(main) ",
            "PS C:\\work> ",
        ] {
            assert!(submit_echoed(prompt, "ls").history_eligible, "{prompt:?}");
        }
    }

    #[test]
    fn tab_completion_resync() {
        let mut buf = CommandBuffer::new();
        buf.feed_input(b"cd /");
        buf.feed_input(b"\t");
        assert!(buf.dirty());
        assert_eq!(buf.pending_tab_completion(), Some("cd /"));
        assert!(!buf.sync_pending_tab_completion("root@host:~# cd /"));
        assert!(buf.sync_pending_tab_completion("root@host:~# cd /home"));
        assert_eq!(buf.line(), "cd /home");
        assert!(!buf.dirty());
        assert!(buf.sync_pending_tab_completion("root@host:~# cd /home/user"));
        assert_eq!(buf.line(), "cd /home/user");
    }

    #[test]
    fn tab_completion_ignores_unrelated_output() {
        let mut buf = CommandBuffer::new();
        buf.feed_input(b"cd /");
        buf.feed_input(b"\t");
        assert!(!buf.sync_after_tab_completion("cd /", "root@host:~# unrelated", false));
        assert_eq!(buf.line(), "cd /");
        assert!(buf.dirty());
    }

    #[test]
    fn empty_enter_is_not_a_command() {
        let mut buf = CommandBuffer::new();
        assert_eq!(buf.feed_input(b"\r").as_deref(), Some(""));
        let snap = buf.last_submit().expect("submitted").clone();
        let line = "Connecting to 10.2.178.163...";
        let out = resolve_submitted_command(&snap, line, line, false);
        assert_eq!(out.command, None);
        assert!(!out.history_eligible);
    }

    #[test]
    fn recalled_history_uses_screen() {
        let mut buf = CommandBuffer::new();
        buf.feed_input(b"\x1b[A");
        assert!(buf.dirty());
        assert_eq!(buf.line(), "");
        buf.feed_input(b"\r");
        let snap = buf.last_submit().expect("submitted").clone();
        assert!(snap.dirty);
        let line = "user@host:~$ ls -la";
        let out = resolve_submitted_command(&snap, line, line, false);
        assert_eq!(out.command.as_deref(), Some("ls -la"));
        assert!(out.history_eligible);
        assert!(!buf.dirty());
    }

    #[test]
    fn line_editing_keys() {
        let mut buf = CommandBuffer::new();
        buf.feed_input("ls 文件".as_bytes());
        buf.feed_input(b"\x7f");
        assert_eq!(buf.line(), "ls 文");
        buf.feed_input(b" -l  ");
        buf.feed_input(b"\x17");
        assert_eq!(buf.line(), "ls 文 ");
        buf.feed_input(b"\x01"); // other control keys are ignored
        assert_eq!(buf.line(), "ls 文 ");
        assert!(buf.suggestions_allowed());
        buf.feed_input(b"\x03");
        assert_eq!(buf.line(), "");
        assert!(buf.suggest_dismissed());
        buf.feed_input(b"x");
        assert!(!buf.suggest_dismissed());
        buf.feed_input(b"\x15");
        assert_eq!(buf.line(), "");
    }

    #[test]
    fn cancel_clears_pending_tab() {
        for cancel in [b"\x03", b"\x15"] {
            let mut buf = CommandBuffer::new();
            buf.feed_input(b"draft");
            buf.feed_input(b"\t");
            assert!(buf.pending_tab_completion().is_some());
            buf.feed_input(cancel);
            assert!(buf.pending_tab_completion().is_none());
            assert_eq!(buf.line(), "");
            assert!(!buf.dirty());
        }
    }

    #[test]
    fn escape_respects_visible_popup() {
        let mut buf = CommandBuffer::new();
        buf.feed_input(b"ls");
        buf.set_suggest_visible(true);
        buf.feed_input(b"\x1b[D");
        assert_eq!(buf.line(), "ls");
        assert!(!buf.dirty());
        buf.set_suggest_visible(false);
        buf.feed_input(b"\x1b[D");
        assert_eq!(buf.line(), "");
        assert!(buf.dirty());
    }

    #[test]
    fn unbracketed_paste_with_newline_submits() {
        let mut buf = CommandBuffer::new();
        assert!(buf.feed_input(b"cd /tmp\n").is_some());
        assert!(buf.last_submit().expect("submitted").dirty);
        assert_eq!(cd_commands_in_paste("cd /tmp\n"), vec!["cd /tmp"]);
        assert!(is_cd_command("make && cd build"));
        assert!(!is_cd_command("abcd x"));
    }

    #[test]
    fn bracketed_paste_waits_for_enter() {
        let mut buf = CommandBuffer::new();
        assert_eq!(
            buf.feed_input(b"\x1b[200~cd /tmp\recho hello\r\x1b[201~"),
            None
        );
        assert!(buf.dirty());
        assert!(!buf.is_pasting());
        assert!(buf.feed_input(b"\r").is_some());

        // A paste split across chunks: text in the middle is not tracked.
        let mut buf = CommandBuffer::new();
        buf.feed_input(b"\x1b[200~");
        assert!(buf.is_pasting());
        buf.feed_input(b"abc");
        assert_eq!(buf.line(), "");
        buf.feed_input(b"\x1b[201~");
        assert!(!buf.is_pasting());
    }

    #[test]
    fn prompt_snapshot_only_before_first_key() {
        let mut buf = CommandBuffer::new();
        assert!(buf.wants_prompt_snapshot());
        buf.note_prompt("ops@edge:~$ [Pasted text #1] ");
        assert_eq!(buf.prompt_snapshot(), Some("ops@edge:~$ "));
        buf.feed_input(b"l");
        assert!(!buf.wants_prompt_snapshot());
        buf.set_line("ls -a");
        assert_eq!(buf.line(), "ls -a");
        buf.clear();
        assert!(buf.wants_prompt_snapshot());
    }

    // --- HistorySniffer ---

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    #[test]
    fn sniff_rejects_late_localized_error() {
        let t0 = Instant::now();
        let mut s = HistorySniffer::new();
        assert_eq!(s.start("odkcer ps -a", None, t0), None);
        s.feed_output("odkcer ps -a\r\n", ms(t0, 1500));
        assert_eq!(s.poll(ms(t0, 2200)), None);
        s.feed_output("bash: odkcer: 未找到命令...\r\n", ms(t0, 2200));
        assert_eq!(s.poll(ms(t0, 9200)), None);
        assert!(!s.is_pending());

        assert_eq!(s.start("docker ps -a", None, ms(t0, 9200)), None);
        s.feed_output("CONTAINER ID   IMAGE\r\n", ms(t0, 10_700));
        assert_eq!(s.poll(ms(t0, 11_699)), None);
        assert_eq!(s.poll(ms(t0, 11_700)).as_deref(), Some("docker ps -a"));
        assert!(!s.is_pending());
    }

    #[test]
    fn sniff_drops_wrong_path_and_learns_on_prompt() {
        let t0 = Instant::now();
        let mut s = HistorySniffer::new();
        s.start("cd /nope", Some('$'), t0);
        s.feed_output(
            "\r\n-bash: cd: /nope: No such file or directory\r\nops@edge:~$ ",
            t0,
        );
        assert_eq!(s.poll(ms(t0, 7000)), None);

        let t1 = ms(t0, 7000);
        s.start("ls -la", Some('$'), t1);
        s.feed_output("\r\ntotal 3\r\nops@edge:~$ ", t1);
        assert_eq!(s.poll(ms(t1, 249)), None);
        assert_eq!(s.poll(ms(t1, 250)).as_deref(), Some("ls -la"));
    }

    #[test]
    fn sniff_commits_previous_on_next_command() {
        let t0 = Instant::now();
        let mut s = HistorySniffer::new();
        s.start("uptime", Some('$'), t0);
        s.feed_output("\r\n 10:00 up 3 days\r\n", t0);
        assert_eq!(s.start("df -h", Some('$'), t0).as_deref(), Some("uptime"));
        assert!(s.is_pending());
        s.cancel();
        assert_eq!(s.poll(ms(t0, 60_000)), None);
    }

    #[test]
    fn sniff_initial_wait_and_buffer_limits() {
        let t0 = Instant::now();
        let mut s = HistorySniffer::new();
        s.start("make", Some('$'), t0);
        assert_eq!(s.deadline(), Some(ms(t0, HISTORY_INITIAL_WAIT_MS)));
        let big = "长".repeat(HISTORY_HEAD_CHARS + 50);
        s.feed_output(&big, t0);
        assert_eq!(s.head.chars().count(), HISTORY_HEAD_CHARS);
        assert_eq!(s.tail.chars().count(), HISTORY_TAIL_CHARS);
        assert_eq!(s.deadline(), Some(ms(t0, HISTORY_OUTPUT_QUIET_MS)));
        assert_eq!(
            s.poll(ms(t0, HISTORY_OUTPUT_QUIET_MS)).as_deref(),
            Some("make")
        );
    }
}
