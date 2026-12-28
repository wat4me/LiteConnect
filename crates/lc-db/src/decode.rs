use serde_json::{Value, json};
use sqlx::mysql::MySqlRow;
use sqlx::postgres::{PgRow, PgValueFormat};
use sqlx::types::chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use sqlx::{Column, Row, TypeInfo, ValueRef};
use std::collections::BTreeMap;

/// Dynamically decodes an arbitrary `MySqlRow` into `(column_names, row_map)`.
pub fn decode_mysql_rows(rows: &[MySqlRow]) -> (Vec<String>, Vec<BTreeMap<String, Value>>) {
    let Some(first) = rows.first() else {
        return (Vec::new(), Vec::new());
    };
    let columns: Vec<String> = first
        .columns()
        .iter()
        .map(|col| col.name().to_owned())
        .collect();
    let mut out = Vec::with_capacity(rows.len());

    for row in rows {
        let mut map = BTreeMap::new();
        for (idx, col) in row.columns().iter().enumerate() {
            let val = decode_mysql_cell(row, idx, col.type_info().name());
            map.insert(col.name().to_owned(), val);
        }
        out.push(map);
    }

    (columns, out)
}

fn decode_mysql_cell(row: &MySqlRow, idx: usize, type_name: &str) -> Value {
    if row.try_get_raw(idx).is_ok_and(|raw| raw.is_null()) {
        return Value::Null;
    }

    match type_name {
        "BOOLEAN" | "BOOL" => row.try_get::<bool, _>(idx).map_or(Value::Null, Value::Bool),
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "INTEGER" | "BIGINT" => row
            .try_get::<i64, _>(idx)
            .map(Value::from)
            .or_else(|_| row.try_get::<u64, _>(idx).map(Value::from))
            .unwrap_or_else(|_| fallback_mysql_text(row, idx)),
        "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED"
        | "BIGINT UNSIGNED" => row
            .try_get::<u64, _>(idx)
            .map_or_else(|_| fallback_mysql_text(row, idx), Value::from),
        "FLOAT" | "DOUBLE" => row
            .try_get::<f64, _>(idx)
            .map_or_else(|_| fallback_mysql_text(row, idx), |n| json!(n)),
        "DATE" => row
            .try_get::<NaiveDate, _>(idx)
            .map_or_else(|_| fallback_mysql_text(row, idx), |d| Value::String(d.to_string())),
        "TIME" => row
            .try_get::<NaiveTime, _>(idx)
            .map_or_else(|_| fallback_mysql_text(row, idx), |t| Value::String(t.to_string())),
        "DATETIME" => row
            .try_get::<NaiveDateTime, _>(idx)
            .map_or_else(
                |_| fallback_mysql_text(row, idx),
                |dt| Value::String(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
            ),
        "TIMESTAMP" => row
            .try_get::<DateTime<Utc>, _>(idx)
            .map(|dt| Value::String(dt.to_rfc3339()))
            .or_else(|_| {
                row.try_get::<NaiveDateTime, _>(idx)
                    .map(|dt| Value::String(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()))
            })
            .unwrap_or_else(|_| fallback_mysql_text(row, idx)),
        "JSON" => row
            .try_get::<Value, _>(idx)
            .unwrap_or_else(|_| fallback_mysql_text(row, idx)),
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" => {
            if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
                match std::str::from_utf8(&bytes) {
                    Ok(s) => Value::String(s.to_owned()),
                    Err(_) => Value::String(format!("0x{}", hex_preview(&bytes))),
                }
            } else {
                Value::Null
            }
        }
        _ => fallback_mysql_text(row, idx),
    }
}

fn fallback_mysql_text(row: &MySqlRow, idx: usize) -> Value {
    if let Ok(s) = row.try_get::<String, _>(idx) {
        return Value::String(s);
    }
    if let Ok(n) = row.try_get::<i64, _>(idx) {
        return Value::from(n);
    }
    if let Ok(n) = row.try_get::<u64, _>(idx) {
        return Value::from(n);
    }
    if let Ok(n) = row.try_get::<f64, _>(idx) {
        return json!(n);
    }
    if let Ok(bytes) = row.try_get::<Vec<u8>, _>(idx) {
        return Value::String(String::from_utf8_lossy(&bytes).into_owned());
    }
    Value::Null
}

/// Dynamically decodes an arbitrary `PgRow` into `(column_names, row_map)`.
pub fn decode_pg_rows(rows: &[PgRow]) -> (Vec<String>, Vec<BTreeMap<String, Value>>) {
    let Some(first) = rows.first() else {
        return (Vec::new(), Vec::new());
    };
    let columns: Vec<String> = first
        .columns()
        .iter()
        .map(|col| col.name().to_owned())
        .collect();
    let mut out = Vec::with_capacity(rows.len());

    for row in rows {
        let mut map = BTreeMap::new();
        for (idx, col) in row.columns().iter().enumerate() {
            let val = decode_pg_cell(row, idx, col.type_info().name());
            map.insert(col.name().to_owned(), val);
        }
        out.push(map);
    }

    (columns, out)
}

fn decode_pg_cell(row: &PgRow, idx: usize, type_name: &str) -> Value {
    if row.try_get_raw(idx).is_ok_and(|raw| raw.is_null()) {
        return Value::Null;
    }

    match type_name {
        "BOOL" => row.try_get::<bool, _>(idx).map_or(Value::Null, Value::Bool),
        "INT2" => row.try_get::<i16, _>(idx).map_or(Value::Null, Value::from),
        "INT4" => row.try_get::<i32, _>(idx).map_or(Value::Null, Value::from),
        "INT8" => row.try_get::<i64, _>(idx).map_or(Value::Null, Value::from),
        "FLOAT4" => row.try_get::<f32, _>(idx).map_or(Value::Null, |n| json!(n)),
        "FLOAT8" => row.try_get::<f64, _>(idx).map_or(Value::Null, |n| json!(n)),
        "DATE" => row
            .try_get::<NaiveDate, _>(idx)
            .map_or_else(|_| fallback_pg_text(row, idx), |d| Value::String(d.to_string())),
        "TIME" | "TIMETZ" => row
            .try_get::<NaiveTime, _>(idx)
            .map_or_else(|_| fallback_pg_text(row, idx), |t| Value::String(t.to_string())),
        "TIMESTAMP" => row
            .try_get::<NaiveDateTime, _>(idx)
            .map_or_else(
                |_| fallback_pg_text(row, idx),
                |dt| Value::String(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
            ),
        "TIMESTAMPTZ" => row
            .try_get::<DateTime<Utc>, _>(idx)
            .map_or_else(|_| fallback_pg_text(row, idx), |dt| Value::String(dt.to_rfc3339())),
        "JSON" | "JSONB" => row
            .try_get::<Value, _>(idx)
            .unwrap_or_else(|_| fallback_pg_text(row, idx)),
        "BYTEA" => row.try_get::<Vec<u8>, _>(idx).map_or(Value::Null, |b| {
            Value::String(format!("\\x{}", hex_preview(&b)))
        }),
        _ => fallback_pg_text(row, idx),
    }
}

fn fallback_pg_text(row: &PgRow, idx: usize) -> Value {
    if let Ok(s) = row.try_get::<String, _>(idx) {
        return Value::String(s);
    }
    if let Ok(n) = row.try_get::<i64, _>(idx) {
        return Value::from(n);
    }
    if let Ok(n) = row.try_get::<f64, _>(idx) {
        return json!(n);
    }
    if let Ok(b) = row.try_get::<bool, _>(idx) {
        return Value::Bool(b);
    }
    if let Ok(v) = row.try_get::<Value, _>(idx) {
        return v;
    }
    if let Ok(raw) = row.try_get_raw(idx)
        && raw.format() == PgValueFormat::Text
        && let Ok(s) = raw.as_str()
    {
        return Value::String(s.to_owned());
    }
    Value::String("<unsupported>".to_owned())
}

fn hex_preview(bytes: &[u8]) -> String {
    let take = bytes.len().min(64);
    let mut out = String::with_capacity(take * 2 + 3);
    for b in &bytes[..take] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    if bytes.len() > take {
        out.push_str("...");
    }
    out
}
