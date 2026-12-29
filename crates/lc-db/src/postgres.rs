use crate::decode::decode_pg_rows;
use crate::sql_util::{
    build_order_clause, build_where_clause, format_sql_value, looks_like_result_query,
    quote_pg_ident, split_pg_table,
};
use crate::types::{
    DbBrowseOptions, DbColumnInfo, DbConnectionConfig, DbDropResult, DbDropTarget, DbEngine,
    DbIndexInfo, DbQueryOptions, DbQueryResult, DbTableBrowseResult, DbTableIdentity, DbTableInfo,
};
use lc_protocol::{LcError, LcResult};
use serde_json::Value;
use sqlx::Row;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPool, PgPoolOptions, PgSslMode};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

pub async fn connect_pool(
    cfg: &DbConnectionConfig,
    database_override: Option<&str>,
    host_override: Option<(&str, u16)>,
) -> LcResult<(PgPool, String)> {
    let (host, port) = host_override.unwrap_or((cfg.host.trim(), cfg.resolved_port()));
    let db_name = database_override
        .or(cfg.database.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("postgres");

    let mut opts = PgConnectOptions::new()
        .host(host)
        .port(port)
        .username(cfg.username.trim())
        .password(&cfg.password)
        .database(db_name);

    if cfg.ssl == Some(true) {
        opts = opts.ssl_mode(PgSslMode::Require);
    } else {
        opts = opts.ssl_mode(PgSslMode::Prefer);
    }

    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(12))
        .connect_with(opts)
        .await
        .map_err(|err| LcError::Storage(format!("PostgreSQL connect failed: {err}")))?;

    let version: String = sqlx::query_scalar("SELECT version()")
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| "PostgreSQL".to_owned());

    Ok((pool, version))
}

pub async fn list_databases(pool: &PgPool) -> LcResult<Vec<String>> {
    let rows =
        sqlx::query("SELECT datname FROM pg_database WHERE datistemplate = false ORDER BY datname")
            .fetch_all(pool)
            .await
            .map_err(map_sqlx_err)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>(0).ok())
        .collect())
}

pub async fn list_table_infos(pool: &PgPool) -> LcResult<Vec<DbTableInfo>> {
    let rows = sqlx::query(
        "SELECT table_schema, table_name, table_type
         FROM information_schema.tables
         WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
         ORDER BY table_schema, table_name",
    )
    .fetch_all(pool)
    .await
    .map_err(map_sqlx_err)?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let schema: String = row.try_get(0).unwrap_or_else(|_| "public".to_owned());
            let name: String = row.try_get(1).unwrap_or_default();
            let raw_type: String = row.try_get(2).unwrap_or_default();
            let display = if schema == "public" {
                name.clone()
            } else {
                format!("{schema}.{name}")
            };
            DbTableInfo {
                name: display,
                kind: if raw_type.to_ascii_uppercase().contains("VIEW") {
                    "view".to_owned()
                } else {
                    "table".to_owned()
                },
                engine: None,
                rows: None,
                comment: String::new(),
                identity: Some(DbTableIdentity { schema, name }),
            }
        })
        .collect())
}

pub async fn get_table_columns(pool: &PgPool, table: &str) -> LcResult<Vec<DbColumnInfo>> {
    let (schema, tbl) = split_pg_table(table);
    let pk_rows = sqlx::query(
        "SELECT kcu.column_name
         FROM information_schema.table_constraints tc
         JOIN information_schema.key_column_usage kcu
           ON tc.constraint_name = kcu.constraint_name
          AND tc.table_schema = kcu.table_schema
         WHERE tc.constraint_type = 'PRIMARY KEY'
           AND tc.table_schema = $1
           AND tc.table_name = $2",
    )
    .bind(schema)
    .bind(tbl)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let pk_set: HashSet<String> = pk_rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>(0).ok())
        .collect();

    let rows = sqlx::query(
        "SELECT column_name, data_type, is_nullable, column_default
         FROM information_schema.columns
         WHERE table_schema = $1 AND table_name = $2
         ORDER BY ordinal_position",
    )
    .bind(schema)
    .bind(tbl)
    .fetch_all(pool)
    .await
    .map_err(map_sqlx_err)?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let name: String = row.try_get(0).unwrap_or_default();
            let key = if pk_set.contains(&name) {
                "PRI".to_owned()
            } else {
                String::new()
            };
            DbColumnInfo {
                name,
                data_type: row.try_get(1).unwrap_or_default(),
                nullable: row
                    .try_get::<String, _>(2)
                    .is_ok_and(|s| s.eq_ignore_ascii_case("YES")),
                key,
                default_value: row.try_get(3).ok(),
                extra: String::new(),
                comment: String::new(),
            }
        })
        .collect())
}

pub async fn get_table_indexes(pool: &PgPool, table: &str) -> LcResult<Vec<DbIndexInfo>> {
    let (schema, tbl) = split_pg_table(table);
    let rows = sqlx::query(
        "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname",
    )
    .bind(schema)
    .bind(tbl)
    .fetch_all(pool)
    .await
    .map_err(map_sqlx_err)?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let name: String = row.try_get(0).unwrap_or_default();
            let def: String = row.try_get(1).unwrap_or_default();
            let upper = def.to_ascii_uppercase();
            DbIndexInfo {
                primary: name.ends_with("_pkey"),
                unique: upper.contains("UNIQUE INDEX"),
                name,
                columns: Vec::new(),
                kind: "BTREE".to_owned(),
                comment: def,
            }
        })
        .collect())
}

pub async fn get_create_table(pool: &PgPool, table: &str) -> LcResult<String> {
    let cols = get_table_columns(pool, table).await?;
    let (schema, tbl) = split_pg_table(table);
    let mut lines = Vec::with_capacity(cols.len());
    for col in cols {
        let null_sql = if col.nullable { "" } else { " NOT NULL" };
        let def_sql = col
            .default_value
            .as_deref()
            .map(|d| format!(" DEFAULT {d}"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} {}{null_sql}{def_sql}",
            quote_pg_ident(&col.name),
            col.data_type
        ));
    }
    Ok(format!(
        "CREATE TABLE {}.{} (\n{}\n);",
        quote_pg_ident(schema),
        quote_pg_ident(tbl),
        lines.join(",\n")
    ))
}

pub async fn browse_table(
    pool: &PgPool,
    table: &str,
    page: u64,
    page_size: u64,
    options: &DbBrowseOptions,
) -> LcResult<DbTableBrowseResult> {
    let started = Instant::now();
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 2000);
    let offset = (safe_page - 1).saturating_mul(safe_size);
    let (schema, tbl) = split_pg_table(table);
    let fq_table = format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(tbl));
    let where_sql = build_where_clause(DbEngine::Postgres, options);
    let order_sql = build_order_clause(DbEngine::Postgres, options);

    let count_sql = format!("SELECT COUNT(*) FROM {fq_table}{where_sql}");
    let total: i64 = sqlx::query_scalar(&count_sql)
        .fetch_one(pool)
        .await
        .unwrap_or(0);

    let fetch_limit = safe_size.saturating_add(1);
    let data_sql = format!(
        "SELECT * FROM {fq_table}{where_sql}{order_sql} LIMIT {fetch_limit} OFFSET {offset}"
    );
    let raw_rows = sqlx::query(&data_sql)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_err)?;

    let has_next = u64::try_from(raw_rows.len()).unwrap_or(0) > safe_size;
    let slice_len = usize::try_from(safe_size)
        .unwrap_or(100)
        .min(raw_rows.len());
    let (mut columns, rows) = decode_pg_rows(&raw_rows[..slice_len]);

    if columns.is_empty()
        && let Ok(cols) = get_table_columns(pool, table).await
    {
        columns = cols.into_iter().map(|c| c.name).collect();
    }

    Ok(DbTableBrowseResult {
        columns,
        rows,
        page: safe_page,
        page_size: safe_size,
        total,
        total_mode: "exact".to_owned(),
        has_next,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

pub async fn execute_query_on_conn(
    conn: &mut PgConnection,
    sql: &str,
    options: &DbQueryOptions,
) -> LcResult<DbQueryResult> {
    let started = Instant::now();
    let max_rows = options.max_rows.unwrap_or(1000).clamp(1, 20_000);

    if looks_like_result_query(sql) {
        let raw_rows = sqlx::query(sql)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_err)?;
        let truncated = raw_rows.len() > max_rows;
        let limit = raw_rows.len().min(max_rows);
        let (columns, rows) = decode_pg_rows(&raw_rows[..limit]);
        Ok(DbQueryResult {
            row_count: rows.len(),
            columns,
            rows,
            truncated,
            affected_rows: None,
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            has_result_set: true,
        })
    } else {
        let done = sqlx::query(sql)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_err)?;
        Ok(DbQueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
            truncated: false,
            affected_rows: Some(done.rows_affected()),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            has_result_set: false,
        })
    }
}

pub async fn acquire(pool: &PgPool) -> LcResult<sqlx::pool::PoolConnection<sqlx::Postgres>> {
    pool.acquire().await.map_err(map_sqlx_err)
}

/// Backend process id of `conn`, used to cancel its running statement from another connection.
pub async fn backend_id(conn: &mut PgConnection) -> LcResult<i32> {
    sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_err)
}

/// Asks the server to cancel the statement running in backend `pid` (`pg_cancel_backend`).
pub async fn cancel_backend(pool: &PgPool, pid: i32) -> LcResult<()> {
    sqlx::query("SELECT pg_cancel_backend($1)")
        .bind(pid)
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(())
}

pub async fn execute_query(
    pool: &PgPool,
    sql: &str,
    options: &DbQueryOptions,
) -> LcResult<DbQueryResult> {
    let mut conn = pool.acquire().await.map_err(map_sqlx_err)?;
    execute_query_on_conn(&mut conn, sql, options).await
}

pub async fn insert_row(
    pool: &PgPool,
    table: &str,
    values: &BTreeMap<String, Value>,
) -> LcResult<u64> {
    if values.is_empty() {
        return Err(LcError::InvalidInput("插入数据不能为空".to_owned()));
    }
    let (schema, tbl) = split_pg_table(table);
    let fq = format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(tbl));
    let cols: Vec<String> = values.keys().map(|k| quote_pg_ident(k)).collect();
    let vals: Vec<String> = values.values().map(format_sql_value).collect();
    let sql = format!(
        "INSERT INTO {fq} ({}) VALUES ({})",
        cols.join(", "),
        vals.join(", ")
    );
    let done = sqlx::query(&sql)
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(done.rows_affected())
}

pub async fn update_row(
    pool: &PgPool,
    table: &str,
    pk_values: &BTreeMap<String, Value>,
    updates: &BTreeMap<String, Value>,
) -> LcResult<u64> {
    if pk_values.is_empty() {
        return Err(LcError::InvalidInput("缺少主键条件，无法更新行".to_owned()));
    }
    if updates.is_empty() {
        return Err(LcError::InvalidInput("没有可更新的字段".to_owned()));
    }
    let (schema, tbl) = split_pg_table(table);
    let fq = format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(tbl));
    let sets: Vec<String> = updates
        .iter()
        .map(|(k, v)| format!("{} = {}", quote_pg_ident(k), format_sql_value(v)))
        .collect();
    let preds: Vec<String> = pk_values
        .iter()
        .map(|(k, v)| {
            let col = quote_pg_ident(k);
            if v.is_null() {
                format!("{col} IS NULL")
            } else {
                format!("{col} = {}", format_sql_value(v))
            }
        })
        .collect();
    let sql = format!(
        "UPDATE {fq} SET {} WHERE {}",
        sets.join(", "),
        preds.join(" AND ")
    );
    let done = sqlx::query(&sql)
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(done.rows_affected())
}

pub async fn delete_rows(
    pool: &PgPool,
    table: &str,
    pk_rows: &[BTreeMap<String, Value>],
) -> LcResult<u64> {
    if pk_rows.is_empty() {
        return Err(LcError::InvalidInput("没有选中需要删除的行".to_owned()));
    }
    let (schema, tbl) = split_pg_table(table);
    let fq = format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(tbl));
    let mut total = 0u64;
    for pk_values in pk_rows {
        if pk_values.is_empty() {
            return Err(LcError::InvalidInput("缺少主键条件，无法删除行".to_owned()));
        }
        let preds: Vec<String> = pk_values
            .iter()
            .map(|(k, v)| {
                let col = quote_pg_ident(k);
                if v.is_null() {
                    format!("{col} IS NULL")
                } else {
                    format!("{col} = {}", format_sql_value(v))
                }
            })
            .collect();
        let sql = format!("DELETE FROM {fq} WHERE {}", preds.join(" AND "));
        let done = sqlx::query(&sql)
            .execute(pool)
            .await
            .map_err(map_sqlx_err)?;
        total = total.saturating_add(done.rows_affected());
    }
    Ok(total)
}

pub async fn create_database(pool: &PgPool, name: &str) -> LcResult<()> {
    let sql = format!("CREATE DATABASE {}", quote_pg_ident(name.trim()));
    sqlx::query(&sql)
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(())
}

pub async fn drop_object(pool: &PgPool, target: &DbDropTarget) -> LcResult<DbDropResult> {
    match target {
        DbDropTarget::Database { database } => {
            let sql = format!("DROP DATABASE {}", quote_pg_ident(database));
            sqlx::query(&sql)
                .execute(pool)
                .await
                .map_err(map_sqlx_err)?;
            Ok(DbDropResult { database: None })
        }
        DbDropTarget::Table {
            database,
            table,
            schema,
        } => {
            let (s, t) = match schema.as_deref() {
                Some(sc) if !sc.trim().is_empty() => (sc.trim(), table.as_str()),
                _ => split_pg_table(table),
            };
            let sql = format!("DROP TABLE {}.{}", quote_pg_ident(s), quote_pg_ident(t));
            sqlx::query(&sql)
                .execute(pool)
                .await
                .map_err(map_sqlx_err)?;
            Ok(DbDropResult {
                database: Some(database.clone()),
            })
        }
    }
}

#[allow(clippy::needless_pass_by_value)]
fn map_sqlx_err(err: sqlx::Error) -> LcError {
    LcError::Storage(err.to_string())
}
