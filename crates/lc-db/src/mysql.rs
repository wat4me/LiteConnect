use crate::decode::decode_mysql_rows;
use crate::sql_util::{
    build_order_clause, build_where_clause, format_sql_value_for, looks_like_result_query,
    quote_mysql_ident,
};
use crate::types::{
    DbBrowseOptions, DbColumnInfo, DbConnectionConfig, DbDropResult, DbDropTarget, DbEngine,
    DbIndexInfo, DbQueryOptions, DbQueryResult, DbTableBrowseResult, DbTableInfo,
};
use lc_protocol::{LcError, LcResult};
use serde_json::Value;
use sqlx::Row;
use sqlx::mysql::{
    MySqlConnectOptions, MySqlConnection, MySqlPool, MySqlPoolOptions, MySqlSslMode,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub async fn connect_pool(
    cfg: &DbConnectionConfig,
    host_override: Option<(&str, u16)>,
) -> LcResult<(MySqlPool, String)> {
    let (host, port) = host_override.unwrap_or((cfg.host.trim(), cfg.resolved_port()));
    let mut opts = MySqlConnectOptions::new()
        .host(host)
        .port(port)
        .username(cfg.username.trim())
        .password(&cfg.password);

    if let Some(db) = cfg
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        opts = opts.database(db);
    }

    if cfg.ssl == Some(true) {
        opts = opts.ssl_mode(MySqlSslMode::Required);
    } else {
        opts = opts.ssl_mode(MySqlSslMode::Preferred);
    }

    let pool = MySqlPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(12))
        .connect_with(opts)
        .await
        .map_err(|err| LcError::Storage(format!("MySQL connect failed: {err}")))?;

    let version: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|_| "MySQL".to_owned());

    Ok((pool, version))
}

pub async fn list_databases(pool: &MySqlPool) -> LcResult<Vec<String>> {
    let rows = sqlx::query("SHOW DATABASES")
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.try_get::<String, _>(0).ok())
        .collect())
}

pub async fn list_table_infos(pool: &MySqlPool, database: &str) -> LcResult<Vec<DbTableInfo>> {
    let rows = sqlx::query(
        "SELECT TABLE_NAME, TABLE_TYPE, ENGINE, TABLE_ROWS, TABLE_COMMENT
         FROM information_schema.TABLES
         WHERE TABLE_SCHEMA = ?
         ORDER BY TABLE_NAME",
    )
    .bind(database)
    .fetch_all(pool)
    .await
    .map_err(map_sqlx_err)?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let name: String = row.try_get(0).unwrap_or_default();
            let raw_type: String = row.try_get(1).unwrap_or_default();
            let engine: Option<String> = row.try_get(2).ok();
            let rows_est: Option<i64> = row
                .try_get::<u64, _>(3)
                .ok()
                .and_then(|v| i64::try_from(v).ok())
                .or_else(|| row.try_get::<i64, _>(3).ok());
            let comment: String = row.try_get(4).unwrap_or_default();
            DbTableInfo {
                name,
                kind: if raw_type.to_ascii_uppercase().contains("VIEW") {
                    "view".to_owned()
                } else {
                    "table".to_owned()
                },
                engine,
                rows: rows_est,
                comment,
                identity: None,
            }
        })
        .collect())
}

pub async fn get_table_columns(
    pool: &MySqlPool,
    database: &str,
    table: &str,
) -> LcResult<Vec<DbColumnInfo>> {
    let rows = sqlx::query(
        "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA, COLUMN_COMMENT
         FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
         ORDER BY ORDINAL_POSITION",
    )
    .bind(database)
    .bind(table)
    .fetch_all(pool)
    .await
    .map_err(map_sqlx_err)?;

    Ok(rows
        .into_iter()
        .map(|row| DbColumnInfo {
            name: row.try_get(0).unwrap_or_default(),
            data_type: row.try_get(1).unwrap_or_default(),
            nullable: row
                .try_get::<String, _>(2)
                .is_ok_and(|s| s.eq_ignore_ascii_case("YES")),
            key: row.try_get(3).unwrap_or_default(),
            default_value: row.try_get(4).ok(),
            extra: row.try_get(5).unwrap_or_default(),
            comment: row.try_get(6).unwrap_or_default(),
        })
        .collect())
}

pub async fn get_table_indexes(
    pool: &MySqlPool,
    database: &str,
    table: &str,
) -> LcResult<Vec<DbIndexInfo>> {
    let sql = format!(
        "SHOW INDEX FROM {}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let rows = sqlx::query(&sql)
        .fetch_all(pool)
        .await
        .map_err(map_sqlx_err)?;

    let mut grouped: BTreeMap<String, DbIndexInfo> = BTreeMap::new();
    for row in rows {
        let name: String = row.try_get("Key_name").unwrap_or_default();
        let col_name: String = row.try_get("Column_name").unwrap_or_default();
        let non_unique: i64 = row.try_get("Non_unique").unwrap_or(1);
        let idx_type: String = row.try_get("Index_type").unwrap_or_default();
        let comment: String = row.try_get("Index_comment").unwrap_or_default();

        let entry = grouped.entry(name.clone()).or_insert_with(|| DbIndexInfo {
            primary: name.eq_ignore_ascii_case("PRIMARY"),
            unique: non_unique == 0,
            name,
            columns: Vec::new(),
            kind: idx_type,
            comment,
        });
        if !col_name.is_empty() {
            entry.columns.push(col_name);
        }
    }
    Ok(grouped.into_values().collect())
}

pub async fn get_create_table(pool: &MySqlPool, database: &str, table: &str) -> LcResult<String> {
    let sql = format!(
        "SHOW CREATE TABLE {}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let row = sqlx::query(&sql)
        .fetch_one(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(row.try_get::<String, _>(1).unwrap_or_default())
}

pub async fn browse_table(
    pool: &MySqlPool,
    database: &str,
    table: &str,
    page: u64,
    page_size: u64,
    options: &DbBrowseOptions,
) -> LcResult<DbTableBrowseResult> {
    let started = Instant::now();
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 2000);
    let offset = (safe_page - 1).saturating_mul(safe_size);
    let fq_table = format!(
        "{}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let where_sql = build_where_clause(DbEngine::Mysql, options);
    let order_sql = build_order_clause(DbEngine::Mysql, options);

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
    let (mut columns, rows) = decode_mysql_rows(&raw_rows[..slice_len]);

    if columns.is_empty()
        && let Ok(cols) = get_table_columns(pool, database, table).await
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
    conn: &mut MySqlConnection,
    sql: &str,
    options: &DbQueryOptions,
) -> LcResult<DbQueryResult> {
    let started = Instant::now();
    let max_rows = options.max_rows.unwrap_or(1000).clamp(1, 20_000);

    if options.tx_id.is_none()
        && let Some(db) = options
            .database
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let use_sql = format!("USE {}", quote_mysql_ident(db));
        sqlx::query(&use_sql)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_err)?;
    }

    if looks_like_result_query(sql) {
        let raw_rows = sqlx::query(sql)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_err)?;
        let truncated = raw_rows.len() > max_rows;
        let limit = raw_rows.len().min(max_rows);
        let (columns, rows) = decode_mysql_rows(&raw_rows[..limit]);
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

pub async fn acquire(pool: &MySqlPool) -> LcResult<sqlx::pool::PoolConnection<sqlx::MySql>> {
    pool.acquire().await.map_err(map_sqlx_err)
}

/// Server thread id of `conn`, used to cancel its running statement from another connection.
pub async fn backend_id(conn: &mut MySqlConnection) -> LcResult<u64> {
    sqlx::query_scalar::<_, u64>("SELECT CONNECTION_ID()")
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_err)
}

/// Stops the statement running on server thread `id` (`KILL QUERY`); the connection stays open.
pub async fn cancel_backend(pool: &MySqlPool, id: u64) -> LcResult<()> {
    sqlx::query(&format!("KILL QUERY {id}"))
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(())
}

pub async fn execute_query(
    pool: &MySqlPool,
    sql: &str,
    options: &DbQueryOptions,
) -> LcResult<DbQueryResult> {
    let mut conn = pool.acquire().await.map_err(map_sqlx_err)?;
    execute_query_on_conn(&mut conn, sql, options).await
}

pub async fn insert_row(
    pool: &MySqlPool,
    database: &str,
    table: &str,
    values: &BTreeMap<String, Value>,
) -> LcResult<u64> {
    if values.is_empty() {
        return Err(LcError::InvalidInput("插入数据不能为空".to_owned()));
    }
    let fq = format!(
        "{}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let cols: Vec<String> = values.keys().map(|k| quote_mysql_ident(k)).collect();
    let vals: Vec<String> = values
        .values()
        .map(|v| format_sql_value_for(DbEngine::Mysql, v))
        .collect();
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
    pool: &MySqlPool,
    database: &str,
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
    let fq = format!(
        "{}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let sets: Vec<String> = updates
        .iter()
        .map(|(k, v)| {
            format!(
                "{} = {}",
                quote_mysql_ident(k),
                format_sql_value_for(DbEngine::Mysql, v)
            )
        })
        .collect();
    let preds: Vec<String> = pk_values
        .iter()
        .map(|(k, v)| {
            let col = quote_mysql_ident(k);
            if v.is_null() {
                format!("{col} IS NULL")
            } else {
                format!("{col} = {}", format_sql_value_for(DbEngine::Mysql, v))
            }
        })
        .collect();
    let sql = format!(
        "UPDATE {fq} SET {} WHERE {} LIMIT 1",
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
    pool: &MySqlPool,
    database: &str,
    table: &str,
    pk_rows: &[BTreeMap<String, Value>],
) -> LcResult<u64> {
    if pk_rows.is_empty() {
        return Err(LcError::InvalidInput("没有选中需要删除的行".to_owned()));
    }
    let fq = format!(
        "{}.{}",
        quote_mysql_ident(database),
        quote_mysql_ident(table)
    );
    let mut total = 0u64;
    for pk_values in pk_rows {
        if pk_values.is_empty() {
            return Err(LcError::InvalidInput("缺少主键条件，无法删除行".to_owned()));
        }
        let preds: Vec<String> = pk_values
            .iter()
            .map(|(k, v)| {
                let col = quote_mysql_ident(k);
                if v.is_null() {
                    format!("{col} IS NULL")
                } else {
                    format!("{col} = {}", format_sql_value_for(DbEngine::Mysql, v))
                }
            })
            .collect();
        let sql = format!("DELETE FROM {fq} WHERE {} LIMIT 1", preds.join(" AND "));
        let done = sqlx::query(&sql)
            .execute(pool)
            .await
            .map_err(map_sqlx_err)?;
        total = total.saturating_add(done.rows_affected());
    }
    Ok(total)
}

pub async fn create_database(pool: &MySqlPool, name: &str) -> LcResult<()> {
    let sql = format!("CREATE DATABASE {}", quote_mysql_ident(name.trim()));
    sqlx::query(&sql)
        .execute(pool)
        .await
        .map_err(map_sqlx_err)?;
    Ok(())
}

pub async fn drop_object(pool: &MySqlPool, target: &DbDropTarget) -> LcResult<DbDropResult> {
    match target {
        DbDropTarget::Database { database } => {
            let sql = format!("DROP DATABASE {}", quote_mysql_ident(database));
            sqlx::query(&sql)
                .execute(pool)
                .await
                .map_err(map_sqlx_err)?;
            Ok(DbDropResult { database: None })
        }
        DbDropTarget::Table {
            database, table, ..
        } => {
            let sql = format!(
                "DROP TABLE {}.{}",
                quote_mysql_ident(database),
                quote_mysql_ident(table)
            );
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
