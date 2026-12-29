use crate::decode::decode_oracle_rows;
use crate::sql_util::{
    build_order_clause, build_where_clause, format_sql_value_for, looks_like_result_query,
    quote_oracle_ident, split_oracle_table,
};
use crate::types::{
    DbBrowseOptions, DbColumnInfo, DbConnectionConfig, DbDropResult, DbDropTarget, DbEngine,
    DbIndexInfo, DbQueryOptions, DbQueryResult, DbTableBrowseResult, DbTableIdentity, DbTableInfo,
};
use lc_protocol::{LcError, LcResult};
use oracledb::{Config, Connection, Pool, PoolConfig};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Builds an Oracle Easy Connect string or returns a full descriptor as-is.
///
/// When `host_override` is provided (e.g. via SSH tunnel), always routes through
/// that local host/port while preserving the service name from `cfg.database`.
pub fn build_connect_string(
    cfg: &DbConnectionConfig,
    host_override: Option<(&str, u16)>,
) -> String {
    let raw_db = cfg.database.as_deref().map(str::trim).unwrap_or_default();
    if host_override.is_none()
        && !raw_db.is_empty()
        && (raw_db.starts_with('(') || raw_db.contains('=') || raw_db.contains("://"))
    {
        return raw_db.to_owned();
    }

    let (host, port) = host_override.unwrap_or_else(|| {
        let h = cfg.host.trim();
        (
            if h.is_empty() { "localhost" } else { h },
            cfg.resolved_port(),
        )
    });
    let proto = if cfg.ssl == Some(true) { "tcps://" } else { "" };

    let service = extract_service_name(raw_db);
    if service.is_empty() {
        format!("{proto}{host}:{port}")
    } else {
        format!("{proto}{host}:{port}/{service}")
    }
}

fn extract_service_name(raw_db: &str) -> String {
    let trimmed = raw_db.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('(') || trimmed.contains('=') {
        // Best-effort extraction of SERVICE_NAME=... or SID=... from descriptor
        let upper = trimmed.to_ascii_uppercase();
        for key in ["SERVICE_NAME=", "SID="] {
            if let Some(pos) = upper.find(key) {
                let start = pos + key.len();
                let rest = &trimmed[start..];
                let end = rest
                    .find([')', ' ', '\t', '\r', '\n'])
                    .unwrap_or(rest.len());
                let val = rest[..end].trim();
                if !val.is_empty() {
                    return val.to_owned();
                }
            }
        }
        return String::new();
    }
    if let Some((_, after_scheme)) = trimmed.split_once("://") {
        let after_host = after_scheme.split_once('/').map_or("", |(_, s)| s);
        return after_host
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
    }
    trimmed.to_owned()
}

/// Strips a single trailing semicolon from standard Oracle SQL statements,
/// while preserving trailing semicolons required by PL/SQL blocks.
pub fn strip_trailing_semicolon_for_oracle(sql: &str) -> &str {
    let trimmed = sql.trim();
    let Some(without_semi) = trimmed.strip_suffix(';') else {
        return trimmed;
    };
    if is_plsql_block(trimmed) {
        trimmed
    } else {
        without_semi.trim_end()
    }
}

fn is_plsql_block(sql: &str) -> bool {
    let stripped = strip_leading_comments(sql);
    let mut words = stripped
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase);
    let Some(first) = words.next() else {
        return false;
    };
    if matches!(first.as_str(), "BEGIN" | "DECLARE") {
        return true;
    }
    if first == "CREATE" {
        for tok in words.take(4) {
            if matches!(
                tok.as_str(),
                "PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE" | "TYPE" | "LIBRARY"
            ) {
                return true;
            }
        }
    }
    false
}

fn strip_leading_comments(sql: &str) -> &str {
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
        return s;
    }
}

pub(crate) async fn run_blocking<F, T>(f: F) -> LcResult<T>
where
    F: FnOnce() -> LcResult<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| LcError::Internal(format!("oracle worker join failed: {err}")))?
}

fn map_ora_err(err: &oracledb::Error) -> LcError {
    LcError::Storage(err.to_string())
}

pub async fn connect_pool(
    cfg: &DbConnectionConfig,
    host_override: Option<(&str, u16)>,
) -> LcResult<(Arc<Pool>, String)> {
    let connect_str = build_connect_string(cfg, host_override);
    let username = cfg.username.trim().to_owned();
    let password = cfg.password.clone();

    run_blocking(move || {
        let config = Config::default()
            .set_credentials(&username, &password)
            .set_connect_string(&connect_str)
            .map_err(|e| LcError::Storage(format!("Oracle connect string invalid: {e}")))?
            .set_transport_connect_timeout(Some(DEFAULT_CONNECT_TIMEOUT));

        let pool_cfg = PoolConfig::from_connection_config(config)
            .set_min_connections(0)
            .set_max_connections(4)
            .set_connection_increment(1);

        let pool = oracledb::create_pool(pool_cfg)
            .map_err(|e| LcError::Storage(format!("Oracle pool create failed: {e}")))?;

        let conn = pool
            .acquire()
            .map_err(|e| LcError::Storage(format!("Oracle connect failed: {e}")))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CONNECT_TIMEOUT));

        let version = read_oracle_version(&conn);
        drop(conn);
        Ok((Arc::new(pool), version))
    })
    .await
}

fn read_oracle_version(conn: &Connection) -> String {
    if let Ok(ver) = conn.version() {
        return format!("Oracle {ver}");
    }
    for sql in [
        "SELECT banner FROM v$version WHERE ROWNUM = 1",
        "SELECT version FROM product_component_version WHERE ROWNUM = 1",
        "SELECT banner_full FROM v$version WHERE ROWNUM = 1",
    ] {
        if let Ok(row) = conn.query_row(sql, &[])
            && let Ok(Some(v)) = row.get::<Option<String>>(0)
        {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "Oracle".to_owned()
}

pub(crate) fn set_current_schema(conn: &Connection, schema: &str) -> LcResult<()> {
    let trimmed = schema.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "ALTER SESSION SET CURRENT_SCHEMA = {}",
        quote_oracle_ident(trimmed)
    );
    conn.execute(&sql, &[]).map_err(|e| map_ora_err(&e))?;
    Ok(())
}

pub async fn list_databases(pool: &Arc<Pool>, fallback_user: &str) -> LcResult<Vec<String>> {
    let pool = Arc::clone(pool);
    let fallback = fallback_user.trim().to_ascii_uppercase();
    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));

        let owners_sql = "\
            SELECT owner AS name FROM (
                SELECT DISTINCT owner FROM all_tables
                UNION
                SELECT DISTINCT owner FROM all_views
            )
            WHERE owner NOT IN (
                'SYS','SYSTEM','OUTLN','XDB','WMSYS','DBSNMP','APPQOSSYS','GSMADMIN_INTERNAL',
                'ANONYMOUS','CTXSYS','DVSYS','LBACSYS','MDSYS','OLAPSYS','ORDDATA','ORDSYS',
                'SI_INFORMTN_SCHEMA','AUDSYS','OJVMSYS','REMOTE_SCHEDULER_AGENT'
            )
            AND owner NOT LIKE 'APEX\\_%' ESCAPE '\\'
            AND owner NOT LIKE 'FLOWS\\_%' ESCAPE '\\'
            ORDER BY owner";

        if let Ok(cursor) = conn.query(owners_sql, &[]) {
            let mut names = Vec::new();
            for row in cursor.flatten() {
                if let Ok(Some(s)) = row.get::<Option<String>>(0) {
                    let t = s.trim();
                    if !t.is_empty() {
                        names.push(t.to_owned());
                    }
                }
            }
            if !names.is_empty() {
                return Ok(names);
            }
        }

        if let Ok(row) = conn.query_row(
            "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM dual",
            &[],
        ) && let Ok(Some(s)) = row.get::<Option<String>>(0)
        {
            let t = s.trim();
            if !t.is_empty() {
                return Ok(vec![t.to_owned()]);
            }
        }

        if fallback.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![fallback])
        }
    })
    .await
}

pub async fn list_table_infos(pool: &Arc<Pool>, owner: &str) -> LcResult<Vec<DbTableInfo>> {
    let pool = Arc::clone(pool);
    let owner = owner.trim().to_owned();
    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        let sql = "\
            SELECT object_name AS name, object_type AS otype
            FROM all_objects
            WHERE owner = :1
              AND object_type IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW')
            ORDER BY CASE object_type WHEN 'TABLE' THEN 0 ELSE 1 END, object_name";
        let cursor = conn.query(sql, &[&owner]).map_err(|e| map_ora_err(&e))?;
        let mut out = Vec::new();
        for row_res in cursor {
            let row = row_res.map_err(|e| map_ora_err(&e))?;
            let object_name = row
                .get::<Option<String>>(0)
                .ok()
                .flatten()
                .unwrap_or_default();
            let name = object_name.trim().to_owned();
            if name.is_empty() {
                continue;
            }
            let type_raw = row
                .get::<Option<String>>(1)
                .ok()
                .flatten()
                .unwrap_or_default()
                .to_ascii_uppercase();
            out.push(DbTableInfo {
                name,
                kind: if type_raw.contains("VIEW") {
                    "view".to_owned()
                } else {
                    "table".to_owned()
                },
                engine: None,
                rows: None,
                comment: String::new(),
                identity: Some(DbTableIdentity {
                    schema: owner.clone(),
                    name: object_name,
                }),
            });
        }
        Ok(out)
    })
    .await
}

pub async fn get_table_columns(
    pool: &Arc<Pool>,
    database: &str,
    table: &str,
) -> LcResult<Vec<DbColumnInfo>> {
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let owner = owner.to_owned();
    let tbl = tbl.to_owned();
    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        fetch_columns_sync(&conn, &owner, &tbl)
    })
    .await
}

fn fetch_columns_sync(conn: &Connection, owner: &str, table: &str) -> LcResult<Vec<DbColumnInfo>> {
    let sql = "\
        SELECT
          c.column_name AS name,
          c.data_type
            || CASE
                 WHEN c.data_type IN ('VARCHAR2','NVARCHAR2','CHAR','NCHAR')
                   THEN '(' || c.char_length || ')'
                 WHEN c.data_type = 'NUMBER' AND c.data_precision IS NOT NULL
                   THEN '(' || c.data_precision
                        || CASE WHEN c.data_scale IS NOT NULL THEN ',' || c.data_scale ELSE '' END
                        || ')'
                 WHEN c.data_type LIKE 'TIMESTAMP%' AND c.data_scale IS NOT NULL
                   THEN '(' || c.data_scale || ')'
                 ELSE ''
               END AS col_type,
          c.nullable AS nullable,
          c.data_default AS default_value,
          NVL(cc.comments, '') AS comments,
          CASE
            WHEN EXISTS (
              SELECT 1
              FROM all_cons_columns acc
              JOIN all_constraints ac
                ON ac.owner = acc.owner
               AND ac.constraint_name = acc.constraint_name
              WHERE ac.owner = c.owner
                AND ac.table_name = c.table_name
                AND ac.constraint_type = 'P'
                AND acc.column_name = c.column_name
            ) THEN 'PRI'
            WHEN EXISTS (
              SELECT 1
              FROM all_cons_columns acc
              JOIN all_constraints ac
                ON ac.owner = acc.owner
               AND ac.constraint_name = acc.constraint_name
              WHERE ac.owner = c.owner
                AND ac.table_name = c.table_name
                AND ac.constraint_type = 'U'
                AND acc.column_name = c.column_name
            ) THEN 'UNI'
            ELSE ''
          END AS col_key
        FROM all_tab_columns c
        LEFT JOIN all_col_comments cc
          ON cc.owner = c.owner
         AND cc.table_name = c.table_name
         AND cc.column_name = c.column_name
        WHERE c.owner = :1 AND c.table_name = :2
        ORDER BY c.column_id";
    let cursor = conn
        .query(sql, &[&owner, &table])
        .map_err(|e| map_ora_err(&e))?;
    let mut out = Vec::new();
    for row_res in cursor {
        let row = row_res.map_err(|e| map_ora_err(&e))?;
        let name = row
            .get::<Option<String>>(0)
            .ok()
            .flatten()
            .unwrap_or_default();
        let data_type = row
            .get::<Option<String>>(1)
            .ok()
            .flatten()
            .unwrap_or_default();
        let nullable = row
            .get::<Option<String>>(2)
            .ok()
            .flatten()
            .is_none_or(|s| s.eq_ignore_ascii_case("Y"));
        let default_value = row
            .get::<Option<String>>(3)
            .ok()
            .flatten()
            .map(|s| s.trim_end().to_owned())
            .filter(|s| !s.is_empty());
        let comment = row
            .get::<Option<String>>(4)
            .ok()
            .flatten()
            .unwrap_or_default();
        let key = row
            .get::<Option<String>>(5)
            .ok()
            .flatten()
            .unwrap_or_default();
        out.push(DbColumnInfo {
            name,
            data_type,
            nullable,
            key,
            default_value,
            extra: String::new(),
            comment,
        });
    }
    Ok(out)
}

pub async fn get_table_indexes(
    pool: &Arc<Pool>,
    database: &str,
    table: &str,
) -> LcResult<Vec<DbIndexInfo>> {
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let owner = owner.to_owned();
    let tbl = tbl.to_owned();
    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        fetch_indexes_sync(&conn, &owner, &tbl)
    })
    .await
}

fn fetch_indexes_sync(conn: &Connection, owner: &str, table: &str) -> LcResult<Vec<DbIndexInfo>> {
    let sql = "\
        SELECT
          i.index_name AS name,
          i.uniqueness AS uniqueness,
          i.index_type AS index_type,
          ic.column_name AS col_name,
          ic.column_position AS col_pos,
          CASE WHEN EXISTS (
            SELECT 1 FROM all_constraints c
            WHERE c.owner = i.table_owner
              AND c.table_name = i.table_name
              AND c.index_name = i.index_name
              AND c.constraint_type = 'P'
          ) THEN 1 ELSE 0 END AS is_pk
        FROM all_indexes i
        JOIN all_ind_columns ic
          ON ic.index_owner = i.owner
         AND ic.index_name = i.index_name
        WHERE i.table_owner = :1 AND i.table_name = :2
        ORDER BY i.index_name, ic.column_position";
    let cursor = conn
        .query(sql, &[&owner, &table])
        .map_err(|e| map_ora_err(&e))?;
    let mut order = Vec::<String>::new();
    let mut map = HashMap::<String, DbIndexInfo>::new();
    for row_res in cursor {
        let row = row_res.map_err(|e| map_ora_err(&e))?;
        let name = row
            .get::<Option<String>>(0)
            .ok()
            .flatten()
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let col = row
            .get::<Option<String>>(3)
            .ok()
            .flatten()
            .unwrap_or_default();
        if let Some(entry) = map.get_mut(&name) {
            if !col.is_empty() {
                entry.columns.push(col);
            }
        } else {
            let uniq = row
                .get::<Option<String>>(1)
                .ok()
                .flatten()
                .is_some_and(|s| s.eq_ignore_ascii_case("UNIQUE"));
            let kind = row
                .get::<Option<String>>(2)
                .ok()
                .flatten()
                .unwrap_or_default();
            let is_pk = row.get::<Option<i64>>(5).ok().flatten().unwrap_or(0) == 1;
            let mut columns = Vec::new();
            if !col.is_empty() {
                columns.push(col);
            }
            order.push(name.clone());
            map.insert(
                name.clone(),
                DbIndexInfo {
                    name,
                    columns,
                    unique: uniq || is_pk,
                    primary: is_pk,
                    kind,
                    comment: String::new(),
                },
            );
        }
    }
    Ok(order.into_iter().filter_map(|k| map.remove(&k)).collect())
}

pub async fn get_create_table(pool: &Arc<Pool>, database: &str, table: &str) -> LcResult<String> {
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let owner = owner.to_owned();
    let tbl = tbl.to_owned();
    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));

        if let Ok(mut row) = conn.query_row(
            "SELECT DBMS_METADATA.GET_DDL('TABLE', :1, :2) AS ddl FROM dual",
            &[&tbl, &owner],
        ) {
            let ddl = if let Ok(Some(s)) = row.get::<Option<String>>(0) {
                Some(s)
            } else if let Ok(Some(mut lob)) = row.take::<Option<oracledb::Lob>>(0) {
                use std::io::Read as _;
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 64 * 1024];
                loop {
                    match lob.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                Some(String::from_utf8_lossy(&buf).into_owned())
            } else {
                None
            };
            if let Some(text) = ddl {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Ok(trimmed.to_owned());
                }
            }
        }

        let cols = fetch_columns_sync(&conn, &owner, &tbl)?;
        let indexes = fetch_indexes_sync(&conn, &owner, &tbl)?;
        let fq = format!(
            "{}.{}",
            quote_oracle_ident(&owner),
            quote_oracle_ident(&tbl)
        );
        if cols.is_empty() {
            return Ok(format!("-- No columns found for {fq}"));
        }
        let mut lines: Vec<String> = cols
            .into_iter()
            .map(|c| {
                let null_sql = if c.nullable { "" } else { " NOT NULL" };
                let def_sql = c
                    .default_value
                    .as_deref()
                    .map(|d| format!(" DEFAULT {d}"))
                    .unwrap_or_default();
                format!(
                    "  {} {}{null_sql}{def_sql}",
                    quote_oracle_ident(&c.name),
                    c.data_type
                )
            })
            .collect();
        if let Some(pk) = indexes
            .into_iter()
            .find(|i| i.primary && !i.columns.is_empty())
        {
            let pk_cols: Vec<String> = pk.columns.iter().map(|c| quote_oracle_ident(c)).collect();
            lines.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
        }
        Ok(format!("CREATE TABLE {fq} (\n{}\n);", lines.join(",\n")))
    })
    .await
}

pub async fn browse_table(
    pool: &Arc<Pool>,
    database: &str,
    table: &str,
    page: u64,
    page_size: u64,
    options: &DbBrowseOptions,
) -> LcResult<DbTableBrowseResult> {
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let owner = owner.to_owned();
    let tbl = tbl.to_owned();
    let where_sql = build_where_clause(DbEngine::Oracle, options);
    let order_sql = build_order_clause(DbEngine::Oracle, options);
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 2000);
    let offset = (safe_page - 1).saturating_mul(safe_size);

    run_blocking(move || {
        let started = Instant::now();
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        let fq = format!("{}.{}", quote_oracle_ident(&owner), quote_oracle_ident(&tbl));

        let count_sql = format!("SELECT COUNT(*) FROM {fq}{where_sql}");
        let total = conn
            .query_row(&count_sql, &[])
            .ok()
            .and_then(|r| r.get::<Option<i64>>(0).ok().flatten())
            .unwrap_or(0);

        let fetch_limit = safe_size.saturating_add(1);
        let data_sql = format!(
            "SELECT * FROM {fq}{where_sql}{order_sql} OFFSET {offset} ROWS FETCH NEXT {fetch_limit} ROWS ONLY"
        );
        let cursor = conn.query(&data_sql, &[]).map_err(|e| map_ora_err(&e))?;
        let meta_cols: Vec<String> = cursor
            .columns()
            .iter()
            .map(|c| c.name().to_owned())
            .collect();
        let mut raw_rows = Vec::new();
        for row_res in cursor {
            raw_rows.push(row_res.map_err(|e| map_ora_err(&e))?);
        }

        let has_next = u64::try_from(raw_rows.len()).unwrap_or(0) > safe_size;
        let slice_len = usize::try_from(safe_size)
            .unwrap_or(100)
            .min(raw_rows.len());
        raw_rows.truncate(slice_len);
        let (mut columns, rows) = decode_oracle_rows(raw_rows);
        if columns.is_empty() {
            if meta_cols.is_empty() {
                if let Ok(cols) = fetch_columns_sync(&conn, &owner, &tbl) {
                    columns = cols.into_iter().map(|c| c.name).collect();
                }
            } else {
                columns = meta_cols;
            }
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
    })
    .await
}

pub async fn execute_query_on_conn(
    conn: Arc<Mutex<Connection>>,
    sql: &str,
    options: &DbQueryOptions,
    auto_commit: bool,
) -> LcResult<DbQueryResult> {
    let sql = sql.to_owned();
    let max_rows = options.max_rows.unwrap_or(1000).clamp(1, 20_000);
    let timeout = Duration::from_millis(options.timeout_ms.unwrap_or(30_000).clamp(1_000, 300_000));
    let database = options.database.clone();

    run_blocking(move || {
        let guard = conn
            .lock()
            .map_err(|_| LcError::Internal("oracle connection mutex poisoned".to_owned()))?;
        execute_query_sync(
            &guard,
            &sql,
            max_rows,
            timeout,
            database.as_deref(),
            auto_commit,
        )
    })
    .await
}

pub async fn execute_query(
    pool: &Arc<Pool>,
    sql: &str,
    options: &DbQueryOptions,
) -> LcResult<DbQueryResult> {
    let pool = Arc::clone(pool);
    let sql = sql.to_owned();
    let max_rows = options.max_rows.unwrap_or(1000).clamp(1, 20_000);
    let timeout = Duration::from_millis(options.timeout_ms.unwrap_or(30_000).clamp(1_000, 300_000));
    let database = options.database.clone();

    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        execute_query_sync(&conn, &sql, max_rows, timeout, database.as_deref(), true)
    })
    .await
}

fn execute_query_sync(
    conn: &Connection,
    sql: &str,
    max_rows: usize,
    timeout: Duration,
    database: Option<&str>,
    auto_commit: bool,
) -> LcResult<DbQueryResult> {
    let started = Instant::now();
    let _ = conn.set_call_timeout(Some(timeout));
    if auto_commit && let Some(db) = database.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = set_current_schema(conn, db);
    }

    let stmt = strip_trailing_semicolon_for_oracle(sql);
    if stmt.is_empty() {
        return Err(LcError::InvalidInput("SQL 语句不能为空".to_owned()));
    }

    if looks_like_result_query(stmt) {
        let cursor = conn.query(stmt, &[]).map_err(|e| map_ora_err(&e))?;
        let meta_cols: Vec<String> = cursor
            .columns()
            .iter()
            .map(|c| c.name().to_owned())
            .collect();
        let mut raw_rows = Vec::new();
        let mut truncated = false;
        for row_res in cursor {
            if raw_rows.len() >= max_rows {
                truncated = true;
                break;
            }
            raw_rows.push(row_res.map_err(|e| map_ora_err(&e))?);
        }
        let (mut columns, rows) = decode_oracle_rows(raw_rows);
        if columns.is_empty() {
            columns = meta_cols;
        }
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
        let done = conn.execute(stmt, &[]).map_err(|e| map_ora_err(&e))?;
        if auto_commit {
            conn.commit().map_err(|e| map_ora_err(&e))?;
        }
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

pub async fn insert_row(
    pool: &Arc<Pool>,
    database: &str,
    table: &str,
    values: &BTreeMap<String, Value>,
) -> LcResult<u64> {
    if values.is_empty() {
        return Err(LcError::InvalidInput("插入数据不能为空".to_owned()));
    }
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let fq = format!("{}.{}", quote_oracle_ident(owner), quote_oracle_ident(tbl));
    let cols: Vec<String> = values.keys().map(|k| quote_oracle_ident(k)).collect();
    let vals: Vec<String> = values
        .values()
        .map(|v| format_sql_value_for(DbEngine::Oracle, v))
        .collect();
    let sql = format!(
        "INSERT INTO {fq} ({}) VALUES ({})",
        cols.join(", "),
        vals.join(", ")
    );

    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        let done = conn.execute(&sql, &[]).map_err(|e| map_ora_err(&e))?;
        conn.commit().map_err(|e| map_ora_err(&e))?;
        Ok(done.rows_affected())
    })
    .await
}

pub async fn update_row(
    pool: &Arc<Pool>,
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
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let fq = format!("{}.{}", quote_oracle_ident(owner), quote_oracle_ident(tbl));
    let sets: Vec<String> = updates
        .iter()
        .map(|(k, v)| {
            format!(
                "{} = {}",
                quote_oracle_ident(k),
                format_sql_value_for(DbEngine::Oracle, v)
            )
        })
        .collect();
    let preds: Vec<String> = pk_values
        .iter()
        .map(|(k, v)| {
            let col = quote_oracle_ident(k);
            if v.is_null() {
                format!("{col} IS NULL")
            } else {
                format!("{col} = {}", format_sql_value_for(DbEngine::Oracle, v))
            }
        })
        .collect();
    let sql = format!(
        "UPDATE {fq} SET {} WHERE {}",
        sets.join(", "),
        preds.join(" AND ")
    );

    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        let done = conn.execute(&sql, &[]).map_err(|e| map_ora_err(&e))?;
        conn.commit().map_err(|e| map_ora_err(&e))?;
        Ok(done.rows_affected())
    })
    .await
}

pub async fn delete_rows(
    pool: &Arc<Pool>,
    database: &str,
    table: &str,
    pk_rows: &[BTreeMap<String, Value>],
) -> LcResult<u64> {
    if pk_rows.is_empty() {
        return Err(LcError::InvalidInput("没有选中需要删除的行".to_owned()));
    }
    let pool = Arc::clone(pool);
    let (owner, tbl) = split_oracle_table(database, table);
    let fq = format!("{}.{}", quote_oracle_ident(owner), quote_oracle_ident(tbl));
    let mut sqls = Vec::with_capacity(pk_rows.len());
    for pk_values in pk_rows {
        if pk_values.is_empty() {
            return Err(LcError::InvalidInput("缺少主键条件，无法删除行".to_owned()));
        }
        let preds: Vec<String> = pk_values
            .iter()
            .map(|(k, v)| {
                let col = quote_oracle_ident(k);
                if v.is_null() {
                    format!("{col} IS NULL")
                } else {
                    format!("{col} = {}", format_sql_value_for(DbEngine::Oracle, v))
                }
            })
            .collect();
        sqls.push(format!("DELETE FROM {fq} WHERE {}", preds.join(" AND ")));
    }

    run_blocking(move || {
        let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
        let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
        let mut total = 0u64;
        for sql in sqls {
            let done = conn.execute(&sql, &[]).map_err(|e| map_ora_err(&e))?;
            total = total.saturating_add(done.rows_affected());
        }
        conn.commit().map_err(|e| map_ora_err(&e))?;
        Ok(total)
    })
    .await
}

pub fn create_database_unsupported() -> LcError {
    LcError::InvalidInput(
        "Oracle 不支持直接 CREATE DATABASE，请使用 DBA 账号执行 CREATE USER ... 创建 Schema"
            .to_owned(),
    )
}

pub async fn drop_object(pool: &Arc<Pool>, target: &DbDropTarget) -> LcResult<DbDropResult> {
    match target {
        DbDropTarget::Database { .. } => Err(LcError::InvalidInput(
            "Oracle 不支持直接 DROP DATABASE，请手动执行 DROP USER <schema> CASCADE".to_owned(),
        )),
        DbDropTarget::Table {
            database,
            table,
            schema,
        } => {
            let pool = Arc::clone(pool);
            let (owner, tbl) = match schema.as_deref() {
                Some(sc) if !sc.trim().is_empty() => {
                    (sc.trim().to_owned(), table.trim().to_owned())
                }
                _ => {
                    let (o, t) = split_oracle_table(database, table);
                    (o.to_owned(), t.to_owned())
                }
            };
            let db_ret = database.clone();
            let sql = format!(
                "DROP TABLE {}.{}",
                quote_oracle_ident(&owner),
                quote_oracle_ident(&tbl)
            );
            run_blocking(move || {
                let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
                let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
                conn.execute(&sql, &[]).map_err(|e| map_ora_err(&e))?;
                Ok(DbDropResult {
                    database: Some(db_ret),
                })
            })
            .await
        }
    }
}

pub(crate) fn acquire_script_conn(
    pool: &Arc<Pool>,
    database: Option<&str>,
) -> LcResult<Connection> {
    let conn = pool.acquire().map_err(|e| map_ora_err(&e))?;
    let _ = conn.set_call_timeout(Some(DEFAULT_CALL_TIMEOUT));
    if let Some(db) = database.map(str::trim).filter(|s| !s.is_empty()) {
        set_current_schema(&conn, db)?;
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_cfg(database: Option<&str>, ssl: Option<bool>) -> DbConnectionConfig {
        DbConnectionConfig {
            id: "1".to_owned(),
            name: "ora".to_owned(),
            engine: DbEngine::Oracle,
            host: "db.internal".to_owned(),
            port: Some(1521),
            username: "hr".to_owned(),
            password: "pw".to_owned(),
            database: database.map(str::to_owned),
            default_query_database: None,
            group: None,
            ssl,
            ssh_connection_id: None,
            updated_at: None,
        }
    }

    #[test]
    fn builds_oracle_connect_strings() {
        assert_eq!(
            build_connect_string(&base_cfg(Some("FREEPDB1"), None), None),
            "db.internal:1521/FREEPDB1"
        );
        assert_eq!(
            build_connect_string(&base_cfg(Some("FREEPDB1"), Some(true)), None),
            "tcps://db.internal:1521/FREEPDB1"
        );
        let desc = "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=10.0.0.1)(PORT=1522))(CONNECT_DATA=(SERVICE_NAME=ORCLPDB1)))";
        assert_eq!(
            build_connect_string(&base_cfg(Some(desc), None), None),
            desc
        );
        assert_eq!(
            build_connect_string(
                &base_cfg(Some("FREEPDB1"), None),
                Some(("127.0.0.1", 55123))
            ),
            "127.0.0.1:55123/FREEPDB1"
        );
        assert_eq!(
            build_connect_string(
                &base_cfg(Some(desc), Some(true)),
                Some(("127.0.0.1", 55123))
            ),
            "tcps://127.0.0.1:55123/ORCLPDB1"
        );
    }

    #[test]
    fn strips_trailing_semicolon_except_plsql() {
        assert_eq!(
            strip_trailing_semicolon_for_oracle("SELECT 1 FROM dual;"),
            "SELECT 1 FROM dual"
        );
        assert_eq!(
            strip_trailing_semicolon_for_oracle("  INSERT INTO t VALUES (1) ;  "),
            "INSERT INTO t VALUES (1)"
        );
        let plsql = "BEGIN NULL; END;";
        assert_eq!(strip_trailing_semicolon_for_oracle(plsql), plsql);
        let decl = "DECLARE x NUMBER := 1; BEGIN NULL; END;";
        assert_eq!(strip_trailing_semicolon_for_oracle(decl), decl);
        let proc_ddl = "CREATE OR REPLACE PROCEDURE p AS BEGIN NULL; END;";
        assert_eq!(strip_trailing_semicolon_for_oracle(proc_ddl), proc_ddl);
    }
}
