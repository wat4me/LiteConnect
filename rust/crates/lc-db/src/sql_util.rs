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
}
