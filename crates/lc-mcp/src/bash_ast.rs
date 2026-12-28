use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

/// Risk level aligned with `shared/mcp/classify.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BashRiskLevel {
    ReadOnly,
    Mutating,
    Destructive,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BashClassification {
    pub risk: BashRiskLevel,
    pub commands: Vec<String>,
    pub has_syntax_error: bool,
    pub has_dynamic_expansion: bool,
    pub reason: String,
}

const READ_ONLY_COMMANDS: &[&str] = &[
    "ls",
    "ll",
    "la",
    "cat",
    "head",
    "tail",
    "pwd",
    "whoami",
    "id",
    "uname",
    "uptime",
    "df",
    "du",
    "free",
    "ps",
    "top",
    "ss",
    "netstat",
    "printenv",
    "which",
    "type",
    "stat",
    "file",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "find",
    "journalctl",
    "systemctl",
    "docker",
    "kubectl",
];

const DESTRUCTIVE_COMMANDS: &[&str] = &[
    "rm", "rmdir", "mkfs", "dd", "shred", "wipefs", "fdisk", "parted", "reboot", "shutdown",
    "poweroff", "halt", "init", "kill", "killall", "pkill", "chmod", "chown", "truncate",
];

fn new_bash_parser() -> Option<Parser> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .ok()?;
    Some(parser)
}

/// Native Rust port of `parseLiteralAndChain` in `electron/mcp/bashParser.ts`.
///
/// Only accepts single plain commands and `&&` chains composed strictly of literal words,
/// numbers, and non-interpolated quotes. Rejects command substitutions, redirections, pipes,
/// variable expansions, and multi-line scripts so approval signatures remain fail-closed.
pub fn parse_literal_and_chain(source: &str) -> Option<Vec<Vec<String>>> {
    if source.contains('\n') || source.contains('\r') {
        return None;
    }
    let mut parser = new_bash_parser()?;
    let tree = parser.parse(source, None)?;
    let root = tree.root_node();
    if root.has_error() || root.child_count() != 1 {
        return None;
    }

    let bytes = source.as_bytes();
    let mut steps = Vec::new();
    let mut pending = vec![root.child(0)?];

    while let Some(node) = pending.pop() {
        if node.kind() == "list" && node.child_count() == 3 {
            let op = node.child(1)?;
            if op.kind() == "&&" {
                pending.push(node.child(2)?);
                pending.push(node.child(0)?);
                continue;
            }
            return None;
        }

        if node.kind() != "command" {
            return None;
        }
        let first = node.child(0)?;
        if first.kind() != "command_name" {
            return None;
        }
        let cmd_name = first.utf8_text(bytes).ok()?;
        if cmd_name.is_empty() || !cmd_name.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }

        let mut words = vec![cmd_name.to_owned()];
        for idx in 1..node.child_count() {
            let arg = node.child(idx)?;
            let text = arg.utf8_text(bytes).ok()?;
            if !is_safe_literal_arg(arg.kind(), text) {
                return None;
            }
            words.push(text.to_owned());
        }
        steps.push(words);
    }

    (!steps.is_empty()).then_some(steps)
}

fn is_safe_literal_arg(kind: &str, text: &str) -> bool {
    match kind {
        "word" | "number" => {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:/@%+=,-".contains(&b))
        }
        "raw_string" => {
            text.len() >= 2
                && text.starts_with('\'')
                && text.ends_with('\'')
                && !text[1..text.len() - 1].contains('\'')
        }
        "string" => {
            text.len() >= 2
                && text.starts_with('"')
                && text.ends_with('"')
                && !text[1..text.len() - 1]
                    .bytes()
                    .any(|b| matches!(b, b'"' | b'$' | b'`' | b'\\'))
        }
        _ => false,
    }
}

/// Classifies an arbitrary Bash command string using native `tree-sitter-bash` AST analysis.
/// Fails closed (`Unknown` or `Destructive`) whenever syntax errors, redirections, or dynamic
/// expansions (e.g. `$(...)`, backticks, `$VAR`) are detected.
pub fn classify_bash_command(source: &str) -> BashClassification {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return BashClassification {
            risk: BashRiskLevel::Unknown,
            commands: Vec::new(),
            has_syntax_error: false,
            has_dynamic_expansion: false,
            reason: "empty command".to_owned(),
        };
    }

    let Some(mut parser) = new_bash_parser() else {
        return BashClassification {
            risk: BashRiskLevel::Unknown,
            commands: Vec::new(),
            has_syntax_error: true,
            has_dynamic_expansion: false,
            reason: "bash grammar unavailable".to_owned(),
        };
    };

    let Some(tree) = parser.parse(trimmed, None) else {
        return BashClassification {
            risk: BashRiskLevel::Unknown,
            commands: Vec::new(),
            has_syntax_error: true,
            has_dynamic_expansion: false,
            reason: "failed to parse command".to_owned(),
        };
    };

    let root = tree.root_node();
    let bytes = trimmed.as_bytes();
    let mut visitor = AstScan::default();
    scan_node(root, bytes, &mut visitor);

    decide_risk(visitor, root.has_error())
}

fn decide_risk(visitor: AstScan, has_syntax_error: bool) -> BashClassification {
    let (risk, reason) = if has_syntax_error {
        (
            BashRiskLevel::Unknown,
            "syntax error in bash AST (fail-closed)",
        )
    } else if visitor
        .commands
        .iter()
        .any(|cmd| DESTRUCTIVE_COMMANDS.contains(&cmd.as_str()))
    {
        (BashRiskLevel::Destructive, "contains destructive command")
    } else if visitor.has_dynamic_expansion {
        (
            BashRiskLevel::Unknown,
            "contains command/variable expansion (fail-closed)",
        )
    } else if visitor.has_env_or_decl {
        (
            BashRiskLevel::Mutating,
            "contains environment assignment or declaration",
        )
    } else if visitor.has_redirection {
        (BashRiskLevel::Mutating, "contains file redirection")
    } else if visitor.has_quoted_command {
        (
            BashRiskLevel::Mutating,
            "quoted or escaped command name (fail-closed)",
        )
    } else if visitor.commands.is_empty() {
        (BashRiskLevel::Unknown, "no executable command node found")
    } else if visitor.has_mutating_subcommand {
        (BashRiskLevel::Mutating, "subcommand mutates system state")
    } else if visitor
        .commands
        .iter()
        .all(|cmd| READ_ONLY_COMMANDS.contains(&cmd.as_str()))
    {
        (BashRiskLevel::ReadOnly, "all commands in AST are read-only")
    } else {
        (BashRiskLevel::Mutating, "contains non-read-only command")
    };

    BashClassification {
        risk,
        commands: visitor.commands,
        has_syntax_error,
        has_dynamic_expansion: visitor.has_dynamic_expansion,
        reason: reason.to_owned(),
    }
}

#[derive(Default)]
struct AstScan {
    commands: Vec<String>,
    has_dynamic_expansion: bool,
    has_redirection: bool,
    has_mutating_subcommand: bool,
    has_env_or_decl: bool,
    has_quoted_command: bool,
}

fn unquote_shell_token(raw: &str) -> (String, bool) {
    let mut out = String::with_capacity(raw.len());
    let mut quoted = false;
    let mut chars = raw.chars();
    let mut in_single = false;
    let mut in_double = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !in_double => {
                quoted = true;
                in_single = !in_single;
            }
            '"' if !in_single => {
                quoted = true;
                in_double = !in_double;
            }
            '\\' if !in_single => {
                quoted = true;
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            _ => out.push(ch),
        }
    }
    (out, quoted)
}

fn scan_node(node: Node<'_>, bytes: &[u8], out: &mut AstScan) {
    match node.kind() {
        "command_substitution" | "process_substitution" | "expansion" | "simple_expansion" => {
            out.has_dynamic_expansion = true;
        }
        "file_redirect" | "heredoc_redirect" | "herestring_redirect" => {
            out.has_redirection = true;
        }
        "declaration_command" | "unset_command" | "variable_assignment" => {
            out.has_env_or_decl = true;
        }
        "command" => {
            if let Some(name_node) = node.child_by_field_name("name")
                && let Ok(raw_name) = name_node.utf8_text(bytes)
            {
                let (unquoted, was_quoted) = unquote_shell_token(raw_name);
                if was_quoted {
                    out.has_quoted_command = true;
                }
                let base = unquoted.rsplit('/').next().unwrap_or(&unquoted);
                out.commands.push(base.to_owned());

                if matches!(base, "systemctl" | "docker" | "kubectl" | "find")
                    && command_has_mutating_arg(node, bytes, base)
                {
                    out.has_mutating_subcommand = true;
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        scan_node(child, bytes, out);
    }
}

fn command_has_mutating_arg(command_node: Node<'_>, bytes: &[u8], base: &str) -> bool {
    let mut cursor = command_node.walk();
    let mut args = Vec::new();
    for child in command_node.children(&mut cursor) {
        if child.kind() != "command_name"
            && let Ok(text) = child.utf8_text(bytes)
        {
            args.push((child.kind(), text));
        }
    }
    match base {
        "systemctl" => !args.first().is_some_and(|(kind, a)| {
            *kind == "word"
                && matches!(
                    *a,
                    "status" | "is-active" | "is-enabled" | "list-units" | "show" | "cat"
                )
        }),
        "docker" => !args.first().is_some_and(|(kind, a)| {
            *kind == "word"
                && matches!(
                    *a,
                    "ps" | "images" | "logs" | "inspect" | "stats" | "info" | "version" | "top"
                )
        }),
        "kubectl" => !args.first().is_some_and(|(kind, a)| {
            *kind == "word"
                && matches!(
                    *a,
                    "get" | "describe" | "logs" | "top" | "version" | "cluster-info"
                )
        }),
        "find" => args.iter().any(|(_, a)| {
            let (norm, _) = unquote_shell_token(a);
            matches!(
                norm.as_str(),
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprintf"
                    | "-fprint0"
                    | "-fls"
            )
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_chain_matches_electron_policy() {
        let parsed = parse_literal_and_chain("ls -la /var/log && df -h");
        assert_eq!(
            parsed,
            Some(vec![
                vec!["ls".to_owned(), "-la".to_owned(), "/var/log".to_owned()],
                vec!["df".to_owned(), "-h".to_owned()],
            ])
        );

        assert!(parse_literal_and_chain("echo $(whoami)").is_none());
        assert!(parse_literal_and_chain("ls | grep foo").is_none());
        assert!(parse_literal_and_chain("echo hi > /tmp/a").is_none());
        assert!(parse_literal_and_chain("ls\npwd").is_none());
    }

    #[test]
    fn classifies_readonly_mutating_destructive_and_hidden_injection() {
        let ro = classify_bash_command("ls -la /etc && docker ps | head -n 5");
        assert_eq!(ro.risk, BashRiskLevel::ReadOnly);

        let mutating = classify_bash_command("systemctl restart nginx");
        assert_eq!(mutating.risk, BashRiskLevel::Mutating);

        let redirect = classify_bash_command("cat /etc/hosts > /tmp/copy");
        assert_eq!(redirect.risk, BashRiskLevel::Mutating);

        let destructive = classify_bash_command("echo ok && rm -rf /tmp/build");
        assert_eq!(destructive.risk, BashRiskLevel::Destructive);

        // Command substitution hiding a destructive payload must never be ReadOnly.
        let hidden = classify_bash_command("ls $(rm -rf /tmp/x)");
        assert_eq!(hidden.risk, BashRiskLevel::Destructive);

        let dynamic = classify_bash_command("echo $(date)");
        assert_eq!(dynamic.risk, BashRiskLevel::Unknown);
        assert!(dynamic.has_dynamic_expansion);
    }

    #[test]
    fn blocks_readonly_policy_bypasses() {
        assert_ne!(
            classify_bash_command("env rm -rf /").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("env sh -c id").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("find / '-exec' sh \\;").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("find / -fprint /tmp/out").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("LD_PRELOAD=/tmp/x.so ls").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("export PATH=/tmp/evil && ls").risk,
            BashRiskLevel::ReadOnly
        );
        assert_eq!(
            classify_bash_command("'rm' -rf /").risk,
            BashRiskLevel::Destructive
        );
        assert_ne!(
            classify_bash_command("rg --pre sh x").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("ip link set eth0 down").risk,
            BashRiskLevel::ReadOnly
        );
        assert_ne!(
            classify_bash_command("date -s 2020-01-01").risk,
            BashRiskLevel::ReadOnly
        );
    }
}
