use crate::types::{DbBrowseOptions, DbColumnFilter, DbEngine};

/// Escapes a `MySQL` identifier with backticks (`foo` -> `` `foo` ``).
pub fn quote_mysql_ident(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

/// Escapes a `PostgreSQL` identifier with double quotes (`foo` -> `"foo"`).
pub fn quote_pg_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

/// Splits an optional `schema.table` display name into `(schema, table)` for `PostgreSQL`.
pub fn split_pg_table(table: &str) -> (&str, &str) {
    table.split_once('.').unwrap_or(("public", table))
}

/// Escapes a SQL single-quoted string literal safely.
pub fn quote_sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Formats a JSON cell value into a SQL literal expression.
pub fn format_sql_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "NULL".to_owned(),
        serde_json::Value::Bool(b) => {
            if *b {
                "TRUE".to_owned()
            } else {
                "FALSE".to_owned()
            }
        }
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => quote_sql_literal(s),
        other => quote_sql_literal(&other.to_string()),
    }
}

/// Splits a SQL script into `(1-based start_line, trimmed_statement)` pairs,
/// ignoring `;` inside single/double/backtick quotes and `--` / `/* ... */` comments.
pub fn split_sql_statements(sql: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut line = 1usize;
    let mut stmt_start_line = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if in_line_comment {
            cur.push(ch);
            if ch == '\n' {
                in_line_comment = false;
                line += 1;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            cur.push(ch);
            if ch == '\n' {
                line += 1;
            }
            if ch == '*' && next == Some('/') {
                cur.push('/');
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if in_single {
            cur.push(ch);
            if ch == '\n' {
                line += 1;
            }
            if ch == '\\' && next.is_some() {
                if let Some(n) = next {
                    cur.push(n);
                    if n == '\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
            } else if ch == '\'' {
                if next == Some('\'') {
                    cur.push('\'');
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            cur.push(ch);
            if ch == '\n' {
                line += 1;
            }
            if ch == '"' {
                if next == Some('"') {
                    cur.push('"');
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            cur.push(ch);
            if ch == '\n' {
                line += 1;
            }
            if ch == '`' {
                if next == Some('`') {
                    cur.push('`');
                    i += 2;
                    continue;
                }
                in_backtick = false;
            }
            i += 1;
            continue;
        }

        if ch == '-' && next == Some('-') {
            if cur.trim().is_empty() {
                stmt_start_line = line;
            }
            cur.push(ch);
            cur.push('-');
            in_line_comment = true;
            i += 2;
            continue;
        }
        if ch == '/' && next == Some('*') {
            if cur.trim().is_empty() {
                stmt_start_line = line;
            }
            cur.push(ch);
            cur.push('*');
            in_block_comment = true;
            i += 2;
            continue;
        }

        if ch == ';' {
            let trimmed = cur.trim().to_owned();
            if !trimmed.is_empty() && !is_only_sql_comments(&trimmed) {
                out.push((stmt_start_line, trimmed));
            }
            cur.clear();
            i += 1;
            stmt_start_line = line;
            continue;
        }

        if cur.trim().is_empty() && !ch.is_whitespace() {
            stmt_start_line = line;
        }
        cur.push(ch);
        if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch == '`' {
            in_backtick = true;
        } else if ch == '\n' {
            line += 1;
        }
        i += 1;
    }

    let trimmed = cur.trim().to_owned();
    if !trimmed.is_empty() && !is_only_sql_comments(&trimmed) {
        out.push((stmt_start_line, trimmed));
    }
    out
}

fn is_only_sql_comments(s: &str) -> bool {
    strip_leading_sql_comments(s).trim().is_empty()
}

fn strip_leading_sql_comments(sql: &str) -> &str {
    let mut s = sql;
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            match rest.find('\n') {
                Some(idx) => s = &rest[idx + 1..],
                None => return "",
            }
            continue;
        }
        if let Some(rest) = s.strip_prefix("/*") {
            match rest.find("*/") {
                Some(idx) => s = &rest[idx + 2..],
                None => return "",
            }
            continue;
        }
        if let Some(rest) = s.strip_prefix('#') {
            match rest.find('\n') {
                Some(idx) => s = &rest[idx + 1..],
                None => return "",
            }
            continue;
        }
        return s;
    }
}

/// Returns true if the SQL statement appears to be read-only.
pub fn is_read_only_sql(sql: &str) -> bool {
    let trimmed = strip_leading_sql_comments(sql).trim_start_matches('(');
    let first = trimmed
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    match first.as_str() {
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "TABLE" | "VALUES" => true,
        "WITH" => {
            let upper = trimmed.to_ascii_uppercase();
            !upper.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|tok| {
                matches!(
                    tok,
                    "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "DROP" | "ALTER"
                        | "CREATE" | "TRUNCATE"
                )
            })
        }
        _ => false,
    }
}

/// Builds a safe WHERE clause from structured column filters + optional raw user WHERE expression.
pub fn build_where_clause(engine: DbEngine, options: &DbBrowseOptions) -> String {
    let mut predicates = Vec::new();
    for filter in &options.filters {
        if let Some(expr) = format_filter(engine, filter) {
            predicates.push(expr);
        }
    }
    if let Some(raw) = options
        .where_clause
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        predicates.push(format!("({raw})"));
    }
    if predicates.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", predicates.join(" AND "))
    }
}

fn format_filter(engine: DbEngine, filter: &DbColumnFilter) -> Option<String> {
    let col_raw = filter.column.trim();
    if col_raw.is_empty() {
        return None;
    }
    let col = match engine {
        DbEngine::Mysql => quote_mysql_ident(col_raw),
        DbEngine::Postgres | DbEngine::Oracle => quote_pg_ident(col_raw),
    };
    let val = filter.value.as_deref().unwrap_or_default();
    match filter.op.as_str() {
        "eq" => Some(format!("{col} = {}", quote_sql_literal(val))),
        "ne" => Some(format!("{col} <> {}", quote_sql_literal(val))),
        "like" => Some(format!("{col} LIKE {}", quote_sql_literal(val))),
        "gt" => Some(format!("{col} > {}", quote_sql_literal(val))),
        "lt" => Some(format!("{col} < {}", quote_sql_literal(val))),
        "gte" => Some(format!("{col} >= {}", quote_sql_literal(val))),
        "lte" => Some(format!("{col} <= {}", quote_sql_literal(val))),
        "is_null" => Some(format!("{col} IS NULL")),
        "is_not_null" => Some(format!("{col} IS NOT NULL")),
        _ => None,
    }
}

/// Builds an ORDER BY clause with safely quoted identifier and whitelisted direction.
pub fn build_order_clause(engine: DbEngine, options: &DbBrowseOptions) -> String {
    let Some(col_raw) = options
        .order_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return String::new();
    };
    let col = match engine {
        DbEngine::Mysql => quote_mysql_ident(col_raw),
        DbEngine::Postgres | DbEngine::Oracle => quote_pg_ident(col_raw),
    };
    let dir = if options
        .order_dir
        .as_deref()
        .is_some_and(|d| d.eq_ignore_ascii_case("desc"))
    {
        "DESC"
    } else {
        "ASC"
    };
    format!(" ORDER BY {col} {dir}")
}

/// Heuristic to detect statements that return rows vs DML/DDL statements.
pub fn looks_like_result_query(sql: &str) -> bool {
    let first = sql
        .trim_start()
        .trim_start_matches('(')
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(
        first.as_str(),
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "WITH" | "TABLE" | "VALUES"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_identifiers_and_builds_safe_filters() {
        assert_eq!(quote_mysql_ident("a`b"), "`a``b`");
        assert_eq!(quote_pg_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(split_pg_table("app.users"), ("app", "users"));
        assert_eq!(split_pg_table("users"), ("public", "users"));

        let opts = DbBrowseOptions {
            order_by: Some("created_at".to_owned()),
            order_dir: Some("desc".to_owned()),
            where_clause: None,
            filters: vec![
                DbColumnFilter {
                    column: "status".to_owned(),
                    op: "eq".to_owned(),
                    value: Some("active".to_owned()),
                },
                DbColumnFilter {
                    column: "deleted_at".to_owned(),
                    op: "is_null".to_owned(),
                    value: None,
                },
            ],
        };
        assert_eq!(
            build_where_clause(DbEngine::Mysql, &opts),
            " WHERE `status` = 'active' AND `deleted_at` IS NULL"
        );
        assert_eq!(
            build_order_clause(DbEngine::Postgres, &opts),
            " ORDER BY \"created_at\" DESC"
        );
    }

    #[test]
    fn formats_sql_values() {
        assert_eq!(format_sql_value(&serde_json::Value::Null), "NULL");
        assert_eq!(format_sql_value(&serde_json::json!(true)), "TRUE");
        assert_eq!(format_sql_value(&serde_json::json!(false)), "FALSE");
        assert_eq!(format_sql_value(&serde_json::json!(42)), "42");
        assert_eq!(format_sql_value(&serde_json::json!("it's")), "'it''s'");
        assert_eq!(
            format_sql_value(&serde_json::json!({"a": 1})),
            "'{\"a\":1}'"
        );
    }

    #[test]
    fn splits_sql_statements_safely() {
        let script = "-- leading comment\nSELECT 'a;b' FROM t;\n/* block ; comment */\nINSERT INTO t VALUES (1, 'x''y;z');\n  -- trailing";
        let stmts = split_sql_statements(script);
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0].0, 1);
        assert!(stmts[0].1.contains("SELECT 'a;b'"));
        assert_eq!(stmts[1].0, 3);
        assert!(stmts[1].1.contains("INSERT INTO t"));
    }

    #[test]
    fn detects_read_only_sql() {
        assert!(is_read_only_sql("SELECT * FROM users"));
        assert!(is_read_only_sql("  -- c\n  /* b */ SHOW TABLES"));
        assert!(is_read_only_sql("EXPLAIN SELECT 1"));
        assert!(is_read_only_sql("WITH cte AS (SELECT 1) SELECT * FROM cte"));
        assert!(!is_read_only_sql("WITH cte AS (SELECT 1) DELETE FROM users"));
        assert!(!is_read_only_sql("UPDATE users SET a = 1"));
        assert!(!is_read_only_sql("INSERT INTO users VALUES (1)"));
        assert!(!is_read_only_sql("DROP TABLE users"));
    }
}
