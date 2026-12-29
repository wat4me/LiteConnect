//! SFTP bookmarks, DB saved queries and DB query history, stored in the Electron
//! formats so data imported from Electron is visible and stays usable both ways.
//!
//! | Data | Storage (canonical, Electron) | Earlier Rust format (read as fallback) |
//! |---|---|---|
//! | SFTP bookmarks | singleton `renderer-state:sftp-path-bookmarks`, JSON string | `sftp-bookmarks:{connectionId}` |
//! | DB saved queries | singleton `renderer-state:db-saved-queries`, JSON string | `db-saved-queries` |
//! | DB query history | collection `db-query-history` | singleton `db-query-history` |
//!
//! The UI keeps its own record shapes; the conversions live here. Saving always
//! writes the canonical format and removes the earlier Rust key.
use lc_protocol::LcResult;
use lc_store::{AppDatabase, Collections};
use serde_json::{Map, Value, json};

const BOOKMARKS_KEY: &str = "sftp-path-bookmarks";
const SAVED_QUERIES_KEY: &str = "db-saved-queries";
const LEGACY_SAVED_QUERIES: &str = "db-saved-queries";
const LEGACY_HISTORY: &str = "db-query-history";
/// Bookmark list key the UI uses for global (not connection-scoped) bookmarks.
pub const GLOBAL_BOOKMARK_SCOPE: &str = "__global__";
/// Electron `SFTP_PATH_BOOKMARK_LIMIT`.
pub const BOOKMARK_LIMIT: usize = 300;
/// Electron `MAX_HISTORY` in `dbQueryHistoryStore`.
pub const QUERY_HISTORY_LIMIT: usize = 200;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or_default()
}

fn read_json_string(db: &AppDatabase, key: &str) -> Option<Vec<Value>> {
    db.get_renderer_state(key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_array().cloned())
}

fn write_json_string(db: &AppDatabase, key: &str, items: &[Value]) -> LcResult<()> {
    let text = Value::Array(items.to_vec()).to_string();
    db.set_renderer_state(key, Some(&text))
}

// --- SFTP bookmarks ---

/// Electron `normalizeBookmarkPath`.
pub fn normalize_bookmark_path(raw: &str) -> String {
    let mut path = raw.trim().replace('\\', "/");
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    if path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}

/// Electron `defaultBookmarkName`.
pub fn default_bookmark_name(path: &str) -> String {
    if path == "/" {
        return "/".to_owned();
    }
    path.rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn bookmark_in_scope(record: &Value, scope: &str) -> bool {
    let is_global = record.get("scope").and_then(Value::as_str) == Some("global");
    if scope == GLOBAL_BOOKMARK_SCOPE {
        is_global
    } else {
        !is_global && record.get("connectionId").and_then(Value::as_str) == Some(scope)
    }
}

fn legacy_bookmarks_key(scope: &str) -> String {
    format!("sftp-bookmarks:{scope}")
}

/// Paths of one scope (a connection id or [`GLOBAL_BOOKMARK_SCOPE`]), in stored order.
pub(crate) fn load_bookmarks(db: &AppDatabase, scope: &str) -> Vec<String> {
    let mut paths: Vec<String> = read_json_string(db, BOOKMARKS_KEY)
        .unwrap_or_default()
        .iter()
        .filter(|r| bookmark_in_scope(r, scope))
        .filter_map(|r| r.get("path").and_then(Value::as_str))
        .map(normalize_bookmark_path)
        .collect();
    // Bookmarks saved by earlier Rust builds; folded into the canonical list on next save.
    if let Some(legacy) = db
        .get_singleton::<Vec<String>>(&legacy_bookmarks_key(scope))
        .ok()
        .flatten()
    {
        for p in legacy.iter().map(|p| normalize_bookmark_path(p)) {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }
    paths
}

/// Replaces the bookmarks of one scope. Records of other scopes are untouched; a
/// bookmark whose path already existed keeps its id, name and `createdAt`.
pub(crate) fn merge_bookmarks(
    existing: &[Value],
    scope: &str,
    paths: &[String],
    now: i64,
) -> Vec<Value> {
    let (mine, mut others): (Vec<Value>, Vec<Value>) = existing
        .iter()
        .cloned()
        .partition(|r| bookmark_in_scope(r, scope));
    let mut seen = Vec::new();
    for raw in paths {
        let path = normalize_bookmark_path(raw);
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        let previous = mine.iter().find(|r| {
            r.get("path")
                .and_then(Value::as_str)
                .map(normalize_bookmark_path)
                .as_deref()
                == Some(path.as_str())
        });
        let record = previous.cloned().unwrap_or_else(|| {
            let mut m = Map::new();
            m.insert("id".to_owned(), json!(uuid::Uuid::new_v4().to_string()));
            m.insert("name".to_owned(), json!(default_bookmark_name(&path)));
            m.insert("path".to_owned(), json!(path));
            if scope == GLOBAL_BOOKMARK_SCOPE {
                m.insert("scope".to_owned(), json!("global"));
            } else {
                m.insert("scope".to_owned(), json!("connection"));
                m.insert("connectionId".to_owned(), json!(scope));
            }
            m.insert("createdAt".to_owned(), json!(now));
            m.insert("updatedAt".to_owned(), json!(now));
            Value::Object(m)
        });
        others.push(record);
    }
    others.truncate(BOOKMARK_LIMIT);
    others
}

pub(crate) fn save_bookmarks(db: &AppDatabase, scope: &str, paths: &[String]) -> LcResult<()> {
    let existing = read_json_string(db, BOOKMARKS_KEY).unwrap_or_default();
    let merged = merge_bookmarks(&existing, scope, paths, now_ms());
    write_json_string(db, BOOKMARKS_KEY, &merged)?;
    db.delete_singleton(&legacy_bookmarks_key(scope))?;
    Ok(())
}

/// Display names of one scope's bookmarks, keyed by normalized path.
pub(crate) fn load_bookmark_names(
    db: &AppDatabase,
    scope: &str,
) -> std::collections::HashMap<String, String> {
    read_json_string(db, BOOKMARKS_KEY)
        .unwrap_or_default()
        .iter()
        .filter(|r| bookmark_in_scope(r, scope))
        .filter_map(|r| {
            let path = normalize_bookmark_path(r.get("path").and_then(Value::as_str)?);
            let name = r.get("name").and_then(Value::as_str)?.trim().to_owned();
            (!name.is_empty()).then_some((path, name))
        })
        .collect()
}

/// Electron `renamePathBookmark`: a blank name falls back to the default name.
/// Returns false when the bookmark is not stored (yet).
pub(crate) fn rename_bookmark_in(
    items: &mut [Value],
    scope: &str,
    path: &str,
    name: &str,
    now: i64,
) -> bool {
    let path = normalize_bookmark_path(path);
    let trimmed = name.trim();
    let next = if trimmed.is_empty() {
        default_bookmark_name(&path)
    } else {
        trimmed.to_owned()
    };
    let Some(Value::Object(obj)) = items.iter_mut().find(|r| {
        bookmark_in_scope(r, scope)
            && r.get("path")
                .and_then(Value::as_str)
                .map(normalize_bookmark_path)
                .as_deref()
                == Some(path.as_str())
    }) else {
        return false;
    };
    obj.insert("name".to_owned(), json!(next));
    obj.insert("updatedAt".to_owned(), json!(now));
    true
}

pub(crate) fn rename_bookmark(
    db: &AppDatabase,
    scope: &str,
    path: &str,
    name: &str,
) -> LcResult<()> {
    let mut items = read_json_string(db, BOOKMARKS_KEY).unwrap_or_default();
    if !rename_bookmark_in(&mut items, scope, path, name, now_ms()) {
        // Bookmark only known from the legacy Rust key: store it canonically first.
        let paths = load_bookmarks(db, scope);
        save_bookmarks(db, scope, &paths)?;
        items = read_json_string(db, BOOKMARKS_KEY).unwrap_or_default();
        rename_bookmark_in(&mut items, scope, path, name, now_ms());
    }
    write_json_string(db, BOOKMARKS_KEY, &items)
}

// --- DB saved queries (UI shape adds `updatedAt`; Electron keeps `createdAt`) ---

pub(crate) fn load_saved_queries(db: &AppDatabase) -> Vec<Value> {
    let items = read_json_string(db, SAVED_QUERIES_KEY).or_else(|| {
        db.get_singleton::<Value>(LEGACY_SAVED_QUERIES)
            .ok()
            .flatten()
            .and_then(|v| v.as_array().cloned())
    });
    items
        .unwrap_or_default()
        .into_iter()
        .map(|mut q| {
            if let Some(obj) = q.as_object_mut()
                && !obj.get("updatedAt").is_some_and(Value::is_number)
            {
                let created = obj.get("createdAt").cloned().unwrap_or(json!(0));
                obj.insert("updatedAt".to_owned(), created);
            }
            q
        })
        .collect()
}

/// Converts UI records to Electron's `SavedQuery`, keeping `createdAt` of known ids.
pub(crate) fn to_electron_saved_queries(
    existing: &[Value],
    items: &[Value],
    now: i64,
) -> Vec<Value> {
    items
        .iter()
        .map(|q| {
            let mut obj = q.as_object().cloned().unwrap_or_default();
            let id = obj.get("id").and_then(Value::as_str).unwrap_or_default();
            let created = existing
                .iter()
                .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|e| e.get("createdAt").cloned())
                .filter(Value::is_number)
                .or_else(|| obj.get("createdAt").cloned().filter(Value::is_number))
                .or_else(|| {
                    obj.get("updatedAt")
                        .cloned()
                        .filter(|v| v.as_i64().is_some_and(|n| n > 0))
                })
                .unwrap_or(json!(now));
            obj.insert("createdAt".to_owned(), created);
            Value::Object(obj)
        })
        .collect()
}

pub(crate) fn save_saved_queries(db: &AppDatabase, items: &[Value]) -> LcResult<()> {
    let existing = read_json_string(db, SAVED_QUERIES_KEY).unwrap_or_default();
    let out = to_electron_saved_queries(&existing, items, now_ms());
    write_json_string(db, SAVED_QUERIES_KEY, &out)?;
    db.delete_singleton(LEGACY_SAVED_QUERIES)?;
    Ok(())
}

// --- DB query history ---

/// Electron `DbQueryHistoryItem` -> UI record.
pub(crate) fn history_from_electron(item: &Value) -> Option<Value> {
    let sql = item.get("sql").and_then(Value::as_str)?.trim();
    if sql.is_empty() {
        return None;
    }
    let at = item.get("at").and_then(Value::as_u64).unwrap_or(0);
    let mut obj = item.as_object().cloned().unwrap_or_default();
    obj.insert("timestampMs".to_owned(), json!(at));
    obj.insert(
        "rows".to_owned(),
        json!(item.get("rowCount").and_then(Value::as_u64).unwrap_or(0)),
    );
    if !obj.contains_key("status") {
        obj.insert("status".to_owned(), json!("success"));
    }
    Some(Value::Object(obj))
}

/// UI record -> Electron `DbQueryHistoryItem` (unknown fields such as
/// `connectionName` are kept; Electron ignores them).
pub(crate) fn history_to_electron(item: &Value, index: usize) -> (String, Value) {
    let mut obj = item.as_object().cloned().unwrap_or_default();
    let at = obj
        .get("timestampMs")
        .and_then(Value::as_u64)
        .or_else(|| obj.get("at").and_then(Value::as_u64))
        .unwrap_or(0);
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("{at}-{index}"), str::to_owned);
    obj.insert("id".to_owned(), json!(id));
    obj.insert("at".to_owned(), json!(at));
    if let Some(rows) = obj.get("rows").cloned() {
        obj.insert("rowCount".to_owned(), rows);
    }
    obj.remove("timestampMs");
    obj.remove("rows");
    (id, Value::Object(obj))
}

pub(crate) fn load_query_history(db: &AppDatabase) -> Vec<Value> {
    let canonical: Vec<Value> = db
        .get_collection::<Value>(Collections::DB_QUERY_HISTORY)
        .unwrap_or_default()
        .iter()
        .filter_map(history_from_electron)
        .take(QUERY_HISTORY_LIMIT)
        .collect();
    if !canonical.is_empty() {
        return canonical;
    }
    db.get_singleton::<Value>(LEGACY_HISTORY)
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

pub(crate) fn save_query_history(db: &AppDatabase, items: &[Value]) -> LcResult<()> {
    let docs: Vec<(String, Value)> = items
        .iter()
        .take(QUERY_HISTORY_LIMIT)
        .enumerate()
        .map(|(i, item)| history_to_electron(item, i))
        .collect();
    db.replace_collection(Collections::DB_QUERY_HISTORY, &docs)?;
    db.delete_singleton(LEGACY_HISTORY)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn db() -> AppDatabase {
        AppDatabase::open_in_memory().expect("db")
    }

    #[test]
    fn normalizes_paths_like_electron() {
        assert_eq!(normalize_bookmark_path("var//log/"), "/var/log");
        assert_eq!(normalize_bookmark_path(" C:\\data\\x "), "/C:/data/x");
        assert_eq!(normalize_bookmark_path("/"), "/");
    }

    #[test]
    fn reads_electron_bookmarks_by_scope() {
        let db = db();
        let raw = json!([
            { "id": "1", "name": "logs", "path": "/var/log", "scope": "connection", "connectionId": "c1", "createdAt": 1, "updatedAt": 1 },
            { "id": "2", "name": "etc", "path": "/etc", "scope": "global", "createdAt": 1, "updatedAt": 1 },
            { "id": "3", "name": "tmp", "path": "/tmp", "scope": "connection", "connectionId": "c2", "createdAt": 1, "updatedAt": 1 }
        ])
        .to_string();
        db.set_renderer_state(BOOKMARKS_KEY, Some(&raw))
            .expect("seed");
        assert_eq!(load_bookmarks(&db, "c1"), vec!["/var/log"]);
        assert_eq!(load_bookmarks(&db, GLOBAL_BOOKMARK_SCOPE), vec!["/etc"]);
    }

    #[test]
    fn saving_one_scope_keeps_other_scopes_and_existing_metadata() {
        let existing = vec![
            json!({ "id": "1", "name": "my logs", "path": "/var/log", "scope": "connection", "connectionId": "c1", "createdAt": 5, "updatedAt": 5 }),
            json!({ "id": "2", "name": "etc", "path": "/etc", "scope": "global", "createdAt": 1, "updatedAt": 1 }),
        ];
        let merged = merge_bookmarks(
            &existing,
            "c1",
            &["/srv/app".into(), "/var/log/".into()],
            99,
        );
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0]["id"], "2", "other scope untouched");
        assert_eq!(merged[1]["path"], "/srv/app");
        assert_eq!(merged[1]["name"], "app");
        assert_eq!(merged[1]["connectionId"], "c1");
        assert_eq!(merged[1]["createdAt"], 99);
        assert_eq!(merged[2]["id"], "1", "existing bookmark keeps id");
        assert_eq!(merged[2]["name"], "my logs");
    }

    #[test]
    fn renaming_a_bookmark_keeps_path_and_falls_back_to_default_name() {
        let db = db();
        save_bookmarks(&db, "c1", &["/var/log".into()]).expect("save");
        save_bookmarks(&db, GLOBAL_BOOKMARK_SCOPE, &["/var/log".into()]).expect("save");
        rename_bookmark(&db, "c1", "/var/log/", "  日志  ").expect("rename");
        assert_eq!(load_bookmarks(&db, "c1"), vec!["/var/log"]);
        assert_eq!(
            load_bookmark_names(&db, "c1")
                .get("/var/log")
                .map(String::as_str),
            Some("日志")
        );
        assert_eq!(
            load_bookmark_names(&db, GLOBAL_BOOKMARK_SCOPE)
                .get("/var/log")
                .map(String::as_str),
            Some("log"),
            "other scope untouched"
        );
        rename_bookmark(&db, "c1", "/var/log", " ").expect("rename");
        assert_eq!(
            load_bookmark_names(&db, "c1")
                .get("/var/log")
                .map(String::as_str),
            Some("log")
        );
        // Name survives a later save of the same scope.
        save_bookmarks(&db, "c1", &["/var/log".into(), "/etc".into()]).expect("save");
        rename_bookmark(&db, "c1", "/etc", "配置").expect("rename");
        save_bookmarks(&db, "c1", &["/etc".into()]).expect("save");
        assert_eq!(
            load_bookmark_names(&db, "c1")
                .get("/etc")
                .map(String::as_str),
            Some("配置")
        );
    }

    #[test]
    fn renaming_a_legacy_only_bookmark_migrates_it() {
        let db = db();
        db.set_singleton("sftp-bookmarks:c1", &vec!["/opt".to_owned()])
            .expect("seed");
        rename_bookmark(&db, "c1", "/opt", "软件").expect("rename");
        assert_eq!(
            load_bookmark_names(&db, "c1")
                .get("/opt")
                .map(String::as_str),
            Some("软件")
        );
    }

    #[test]
    fn legacy_rust_bookmarks_are_read_and_migrated_on_save() {
        let db = db();
        db.set_singleton("sftp-bookmarks:c1", &vec!["/opt".to_owned()])
            .expect("seed");
        assert_eq!(load_bookmarks(&db, "c1"), vec!["/opt"]);
        save_bookmarks(&db, "c1", &load_bookmarks(&db, "c1")).expect("save");
        assert!(
            db.get_singleton::<Value>("sftp-bookmarks:c1")
                .expect("get")
                .is_none()
        );
        assert_eq!(load_bookmarks(&db, "c1"), vec!["/opt"]);
        let raw = db
            .get_renderer_state(BOOKMARKS_KEY)
            .expect("get")
            .expect("some");
        assert!(raw.contains("\"scope\":\"connection\""));
    }

    #[test]
    fn saved_queries_round_trip_in_electron_format() {
        let db = db();
        let electron = json!([{ "id": "q1", "title": "t", "sql": "select 1", "connectionId": "c", "database": "d", "createdAt": 7 }]).to_string();
        db.set_renderer_state(SAVED_QUERIES_KEY, Some(&electron))
            .expect("seed");
        let loaded = load_saved_queries(&db);
        assert_eq!(loaded[0]["updatedAt"], 7);

        let mut edited = loaded.clone();
        edited[0]["sql"] = json!("select 2");
        edited[0]["updatedAt"] = json!(50);
        edited.push(json!({ "id": "q2", "title": "n", "sql": "select 3", "connectionId": "c", "database": "", "updatedAt": 60 }));
        save_saved_queries(&db, &edited).expect("save");
        let raw: Vec<Value> = serde_json::from_str(
            &db.get_renderer_state(SAVED_QUERIES_KEY)
                .expect("get")
                .expect("some"),
        )
        .expect("json");
        assert_eq!(raw[0]["createdAt"], 7, "createdAt kept");
        assert_eq!(raw[0]["sql"], "select 2");
        assert_eq!(raw[1]["createdAt"], 60);
    }

    #[test]
    fn legacy_rust_saved_queries_are_read_then_migrated() {
        let db = db();
        db.set_singleton(
            LEGACY_SAVED_QUERIES,
            &json!([{ "id": "q", "title": "t", "sql": "s", "updatedAt": 3 }]),
        )
        .expect("seed");
        let loaded = load_saved_queries(&db);
        assert_eq!(loaded.len(), 1);
        save_saved_queries(&db, &loaded).expect("save");
        assert!(
            db.get_singleton::<Value>(LEGACY_SAVED_QUERIES)
                .expect("get")
                .is_none()
        );
        assert_eq!(load_saved_queries(&db).len(), 1);
    }

    #[test]
    fn query_history_maps_electron_fields_and_back() {
        let db = db();
        db.set_document(
            Collections::DB_QUERY_HISTORY,
            "h1",
            &json!({
                "id": "h1", "sql": "select 1", "database": "d", "at": 1000, "connectionId": "c",
                "status": "failed", "durationMs": 5, "rowCount": 3, "errorSummary": "boom"
            }),
            0,
        )
        .expect("seed");
        let loaded = load_query_history(&db);
        assert_eq!(loaded[0]["timestampMs"], 1000);
        assert_eq!(loaded[0]["rows"], 3);
        assert_eq!(loaded[0]["status"], "failed");

        save_query_history(&db, &loaded).expect("save");
        let stored: Vec<Value> = db
            .get_collection(Collections::DB_QUERY_HISTORY)
            .expect("get");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["id"], "h1");
        assert_eq!(stored[0]["at"], 1000);
        assert_eq!(stored[0]["rowCount"], 3);
        assert_eq!(
            stored[0]["errorSummary"], "boom",
            "Electron-only fields survive"
        );
        assert!(stored[0].get("timestampMs").is_none());
    }

    #[test]
    fn legacy_rust_history_is_read_then_migrated_and_capped() {
        let db = db();
        let legacy: Vec<Value> = (0..250)
            .map(|i| json!({ "sql": format!("select {i}"), "timestampMs": 1000 + i, "rows": i, "status": "success" }))
            .collect();
        db.set_singleton(LEGACY_HISTORY, &legacy).expect("seed");
        let loaded = load_query_history(&db);
        assert_eq!(loaded.len(), 250);
        save_query_history(&db, &loaded).expect("save");
        assert!(
            db.get_singleton::<Value>(LEGACY_HISTORY)
                .expect("get")
                .is_none()
        );
        let stored: Vec<Value> = db
            .get_collection(Collections::DB_QUERY_HISTORY)
            .expect("get");
        assert_eq!(stored.len(), QUERY_HISTORY_LIMIT);
        assert_eq!(stored[0]["sql"], "select 0", "order preserved");
        assert_eq!(load_query_history(&db).len(), QUERY_HISTORY_LIMIT);
    }
}
