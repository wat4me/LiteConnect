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
        "DATE" => row.try_get::<NaiveDate, _>(idx).map_or_else(
            |_| fallback_mysql_text(row, idx),
            |d| Value::String(d.to_string()),
        ),
        "TIME" => row.try_get::<NaiveTime, _>(idx).map_or_else(
            |_| fallback_mysql_text(row, idx),
            |t| Value::String(t.to_string()),
        ),
        "DATETIME" => row.try_get::<NaiveDateTime, _>(idx).map_or_else(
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
        "DATE" => row.try_get::<NaiveDate, _>(idx).map_or_else(
            |_| fallback_pg_text(row, idx),
            |d| Value::String(d.to_string()),
        ),
        "TIME" | "TIMETZ" => row.try_get::<NaiveTime, _>(idx).map_or_else(
            |_| fallback_pg_text(row, idx),
            |t| Value::String(t.to_string()),
        ),
        "TIMESTAMP" => row.try_get::<NaiveDateTime, _>(idx).map_or_else(
            |_| fallback_pg_text(row, idx),
            |dt| Value::String(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string()),
        ),
        "TIMESTAMPTZ" => row.try_get::<DateTime<Utc>, _>(idx).map_or_else(
            |_| fallback_pg_text(row, idx),
            |dt| Value::String(dt.to_rfc3339()),
        ),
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

const MAX_ORACLE_CLOB_BYTES: usize = 1024 * 1024;
const MAX_ORACLE_BLOB_PREVIEW: usize = 64;

/// Dynamically decodes an arbitrary slice of `oracledb::Row` into `(column_names, row_map)`.
pub fn decode_oracle_rows(
    mut rows: Vec<oracledb::Row>,
) -> (Vec<String>, Vec<BTreeMap<String, Value>>) {
    let Some(first) = rows.first() else {
        return (Vec::new(), Vec::new());
    };
    let col_meta: Vec<(String, &'static oracledb::DbType)> = first
        .columns()
        .iter()
        .map(|col| (col.name().to_owned(), col.db_type()))
        .collect();
    let columns: Vec<String> = col_meta.iter().map(|(n, _)| n.clone()).collect();
    let mut out = Vec::with_capacity(rows.len());

    for row in &mut rows {
        let mut map = BTreeMap::new();
        for (idx, (col_name, db_type)) in col_meta.iter().enumerate() {
            let val = decode_oracle_cell(row, idx, db_type);
            map.insert(col_name.clone(), val);
        }
        out.push(map);
    }

    (columns, out)
}

fn decode_oracle_cell(
    row: &mut oracledb::Row,
    idx: usize,
    db_type: &'static oracledb::DbType,
) -> Value {
    if db_type == oracledb::DB_TYPE_BOOLEAN {
        return row
            .get::<Option<bool>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, Value::Bool);
    }
    if db_type == oracledb::DB_TYPE_BINARY_FLOAT || db_type == oracledb::DB_TYPE_BINARY_DOUBLE {
        return row
            .get::<Option<f64>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |n| json!(n));
    }
    if db_type == oracledb::DB_TYPE_NUMBER {
        return row
            .get::<Option<oracledb::OracleNumber>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |n| decode_oracle_number(&n.to_string()));
    }
    if db_type == oracledb::DB_TYPE_DATE
        || db_type == oracledb::DB_TYPE_TIMESTAMP
        || db_type == oracledb::DB_TYPE_TIMESTAMP_TZ
        || db_type == oracledb::DB_TYPE_TIMESTAMP_LTZ
    {
        return row
            .get::<Option<oracledb::OracleTimestamp>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |ts| Value::String(ts.to_string()));
    }
    if db_type == oracledb::DB_TYPE_INTERVAL_DS {
        return row
            .get::<Option<oracledb::OracleIntervalDS>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |v| Value::String(v.to_string()));
    }
    if db_type == oracledb::DB_TYPE_INTERVAL_YM {
        return row
            .get::<Option<oracledb::OracleIntervalYM>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |v| Value::String(v.to_string()));
    }
    if db_type == oracledb::DB_TYPE_JSON {
        return row
            .get::<Option<oracledb::JsonValue>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |v| oracle_json_to_serde(&v));
    }
    if db_type == oracledb::DB_TYPE_RAW || db_type == oracledb::DB_TYPE_LONG_RAW {
        return row
            .get::<Option<Vec<u8>>>(idx)
            .ok()
            .flatten()
            .map_or(Value::Null, |b| {
                Value::String(format!("0x{}", hex_preview(&b)))
            });
    }
    if db_type == oracledb::DB_TYPE_CLOB || db_type == oracledb::DB_TYPE_NCLOB {
        return match row.take::<Option<oracledb::Lob>>(idx) {
            Ok(Some(mut lob)) => read_oracle_clob(&mut lob),
            Ok(None) => Value::Null,
            Err(_) => fallback_oracle_text(row, idx),
        };
    }
    if db_type == oracledb::DB_TYPE_BLOB || db_type == oracledb::DB_TYPE_BFILE {
        return match row.take::<Option<oracledb::Lob>>(idx) {
            Ok(Some(mut lob)) => read_oracle_blob_preview(&mut lob),
            Ok(None) => Value::Null,
            Err(_) => Value::String("<BLOB>".to_owned()),
        };
    }

    fallback_oracle_text(row, idx)
}

fn decode_oracle_number(raw: &str) -> Value {
    let trimmed = raw.trim();
    if let Ok(i) = trimmed.parse::<i64>() {
        return Value::from(i);
    }
    let sig_digits = trimmed.bytes().filter(u8::is_ascii_digit).count();
    if sig_digits <= 15
        && let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return json!(f);
    }
    Value::String(trimmed.to_owned())
}

fn read_oracle_clob(lob: &mut oracledb::Lob) -> Value {
    use std::io::Read as _;
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut truncated = false;
    loop {
        match lob.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = MAX_ORACLE_CLOB_BYTES.saturating_sub(out.len());
                if n > remaining {
                    out.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                out.extend_from_slice(&chunk[..n]);
                if out.len() >= MAX_ORACLE_CLOB_BYTES {
                    truncated = true;
                    break;
                }
            }
        }
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if truncated {
        text.push_str("...(truncated)");
    }
    Value::String(text)
}

fn read_oracle_blob_preview(lob: &mut oracledb::Lob) -> Value {
    use std::io::Read as _;
    let mut buf = [0u8; MAX_ORACLE_BLOB_PREVIEW + 1];
    match lob.read(&mut buf) {
        Ok(n) => {
            let take = n.min(MAX_ORACLE_BLOB_PREVIEW);
            let mut preview = format!("0x{}", hex_preview(&buf[..take]));
            if n > MAX_ORACLE_BLOB_PREVIEW && !preview.ends_with("...") {
                preview.push_str("...");
            }
            Value::String(preview)
        }
        Err(_) => Value::String("<BLOB>".to_owned()),
    }
}

fn oracle_json_to_serde(value: &oracledb::JsonValue) -> Value {
    match value {
        oracledb::JsonValue::Null => Value::Null,
        oracledb::JsonValue::Boolean(b) => Value::Bool(*b),
        oracledb::JsonValue::BinaryDouble(n) => json!(*n),
        oracledb::JsonValue::BinaryFloat(n) => json!(*n),
        oracledb::JsonValue::Number(n) => decode_oracle_number(&n.to_string()),
        oracledb::JsonValue::String(s) => Value::String(s.clone()),
        oracledb::JsonValue::Timestamp(ts) => Value::String(ts.to_string()),
        oracledb::JsonValue::IntervalDS(v) => Value::String(v.to_string()),
        oracledb::JsonValue::IntervalYM(v) => Value::String(v.to_string()),
        oracledb::JsonValue::Raw(b) | oracledb::JsonValue::JsonId(b) => {
            Value::String(format!("0x{}", hex_preview(b)))
        }
        oracledb::JsonValue::JsonArray(items) => {
            Value::Array(items.iter().map(oracle_json_to_serde).collect())
        }
        oracledb::JsonValue::JsonObject(map) => {
            let obj = map
                .iter()
                .map(|(k, v)| (k.clone(), oracle_json_to_serde(v)))
                .collect();
            Value::Object(obj)
        }
        oracledb::JsonValue::Vector(_) => Value::String("<VECTOR>".to_owned()),
    }
}

fn fallback_oracle_text(row: &oracledb::Row, idx: usize) -> Value {
    if let Ok(opt) = row.get::<Option<String>>(idx) {
        return opt.map_or(Value::Null, Value::String);
    }
    if let Ok(opt) = row.get::<Option<oracledb::OracleNumber>>(idx) {
        return opt.map_or(Value::Null, |n| decode_oracle_number(&n.to_string()));
    }
    if let Ok(opt) = row.get::<Option<f64>>(idx) {
        return opt.map_or(Value::Null, |n| json!(n));
    }
    if let Ok(opt) = row.get::<Option<bool>>(idx) {
        return opt.map_or(Value::Null, Value::Bool);
    }
    if let Ok(opt) = row.get::<Option<Vec<u8>>>(idx) {
        return opt.map_or(Value::Null, |b| {
            Value::String(format!("0x{}", hex_preview(&b)))
        });
    }
    Value::Null
}
