use lc_protocol::{Connection, Group, KnownHostEntry, LcError, LcResult};
use rusqlite::{Connection as SqliteConnection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::debug;

pub const DB_FILE_NAME: &str = "liteconnect.sqlite";
pub const CURRENT_SCHEMA_VERSION: i64 = 2;

/// Collection names identical to `electron/store/appDatabase.ts`.
#[derive(Debug, Clone, Copy)]
pub struct Collections;

impl Collections {
    pub const SSH_CONNECTIONS: &'static str = "ssh-connections";
    pub const SSH_GROUPS: &'static str = "ssh-groups";
    pub const SAVED_CREDENTIALS: &'static str = "saved-credentials";
    pub const DB_CONNECTIONS: &'static str = "db-connections";
    pub const DB_QUERY_HISTORY: &'static str = "db-query-history";
    pub const SHELL_COMMAND_HISTORY: &'static str = "shell-command-history";
    pub const KNOWN_HOSTS: &'static str = "known-hosts";
    pub const DIRECTORY_APPROVALS: &'static str = "ai-directory-approvals";
}

/// Singleton keys identical to `electron/store/appDatabase.ts`.
#[derive(Debug, Clone, Copy)]
pub struct Singletons;

impl Singletons {
    pub const SETTINGS: &'static str = "settings";
}

/// SQLite-backed document & singleton store binary-compatible with Electron `liteconnect.sqlite`.
#[derive(Debug)]
pub struct AppDatabase {
    conn: SqliteConnection,
}

impl AppDatabase {
    pub fn open(path: impl AsRef<Path>) -> LcResult<Self> {
        let path_ref = path.as_ref();
        if let Some(parent) = path_ref.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| {
                LcError::Storage(format!(
                    "failed to create database directory `{}`: {err}",
                    parent.display()
                ))
            })?;
        }
        let conn = SqliteConnection::open(path_ref)
            .map_err(|err| LcError::Storage(format!("failed to open sqlite database: {err}")))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> LcResult<Self> {
        let conn = SqliteConnection::open_in_memory().map_err(|err| {
            LcError::Storage(format!("failed to open in-memory sqlite database: {err}"))
        })?;
        Self::init(conn)
    }

    fn init(conn: SqliteConnection) -> LcResult<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(map_sqlite_err)?;

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sqlite_err)?;

        if version > CURRENT_SCHEMA_VERSION {
            return Err(LcError::SchemaVersionTooNew {
                found: version,
                supported: CURRENT_SCHEMA_VERSION,
            });
        }

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS documents (
                collection TEXT NOT NULL,
                id TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL,
                data_json TEXT NOT NULL CHECK (json_valid(data_json)),
                PRIMARY KEY (collection, id)
            ) STRICT;
            CREATE INDEX IF NOT EXISTS idx_documents_collection_order
                ON documents(collection, sort_order, id);

            CREATE TABLE IF NOT EXISTS singletons (
                key TEXT PRIMARY KEY,
                updated_at INTEGER NOT NULL,
                data_json TEXT NOT NULL CHECK (json_valid(data_json))
            ) STRICT;

            CREATE TABLE IF NOT EXISTS mcp_audit (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                data_json TEXT NOT NULL CHECK (json_valid(data_json))
            ) STRICT;
            CREATE INDEX IF NOT EXISTS idx_mcp_audit_ts ON mcp_audit(ts);

            CREATE TABLE IF NOT EXISTS data_migrations (
                id TEXT PRIMARY KEY,
                applied_at INTEGER NOT NULL
            ) STRICT;",
        )
        .map_err(map_sqlite_err)?;

        if version < CURRENT_SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version = {CURRENT_SCHEMA_VERSION};"))
                .map_err(map_sqlite_err)?;
        }

        debug!(
            schema_version = CURRENT_SCHEMA_VERSION,
            "initialized AppDatabase"
        );
        Ok(Self { conn })
    }

    pub fn schema_version(&self) -> LcResult<i64> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sqlite_err)
    }

    pub fn get_collection<T: DeserializeOwned>(&self, collection: &str) -> LcResult<Vec<T>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT data_json FROM documents WHERE collection = ?1 ORDER BY sort_order, id",
            )
            .map_err(map_sqlite_err)?;

        let rows = stmt
            .query_map(params![collection], |row| row.get::<_, String>(0))
            .map_err(map_sqlite_err)?;

        let mut items = Vec::new();
        for row in rows {
            let raw = row.map_err(map_sqlite_err)?;
            let parsed = serde_json::from_str::<T>(&raw).map_err(|err| {
                LcError::Storage(format!(
                    "failed to deserialize document in collection `{collection}`: {err}"
                ))
            })?;
            items.push(parsed);
        }
        Ok(items)
    }

    pub fn count_collection(&self, collection: &str) -> LcResult<u64> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM documents WHERE collection = ?1",
                params![collection],
                |row| row.get(0),
            )
            .map_err(map_sqlite_err)?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    pub fn get_document<T: DeserializeOwned>(
        &self,
        collection: &str,
        id: &str,
    ) -> LcResult<Option<T>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT data_json FROM documents WHERE collection = ?1 AND id = ?2")
            .map_err(map_sqlite_err)?;

        let raw: Option<String> = stmt
            .query_row(params![collection, id], |row| row.get(0))
            .optional()
            .map_err(map_sqlite_err)?;

        match raw {
            Some(json) => serde_json::from_str::<T>(&json).map(Some).map_err(|err| {
                LcError::Storage(format!(
                    "failed to deserialize document `{collection}/{id}`: {err}"
                ))
            }),
            None => Ok(None),
        }
    }

    pub fn set_document<T: Serialize>(
        &self,
        collection: &str,
        id: &str,
        value: &T,
        sort_order: i64,
    ) -> LcResult<()> {
        let json = serde_json::to_string(value).map_err(|err| {
            LcError::Storage(format!("failed to serialize `{collection}/{id}`: {err}"))
        })?;
        let now_ms = now_epoch_millis();

        let mut stmt = self
            .conn
            .prepare_cached(
                "INSERT INTO documents(collection, id, sort_order, updated_at, data_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(collection, id) DO UPDATE SET
                   sort_order = excluded.sort_order,
                   updated_at = excluded.updated_at,
                   data_json = excluded.data_json",
            )
            .map_err(map_sqlite_err)?;

        stmt.execute(params![collection, id, sort_order, now_ms, json])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn delete_document(&self, collection: &str, id: &str) -> LcResult<bool> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM documents WHERE collection = ?1 AND id = ?2")
            .map_err(map_sqlite_err)?;
        let affected = stmt
            .execute(params![collection, id])
            .map_err(map_sqlite_err)?;
        Ok(affected > 0)
    }

    pub fn get_singleton<T: DeserializeOwned>(&self, key: &str) -> LcResult<Option<T>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT data_json FROM singletons WHERE key = ?1")
            .map_err(map_sqlite_err)?;
        let raw: Option<String> = stmt
            .query_row(params![key], |row| row.get(0))
            .optional()
            .map_err(map_sqlite_err)?;
        match raw {
            Some(json) => serde_json::from_str::<T>(&json)
                .map(Some)
                .map_err(|err| LcError::Storage(format!("invalid singleton `{key}`: {err}"))),
            None => Ok(None),
        }
    }

    pub fn set_singleton<T: Serialize>(&self, key: &str, value: &T) -> LcResult<()> {
        let json = serde_json::to_string(value).map_err(|err| {
            LcError::Storage(format!("failed to serialize singleton `{key}`: {err}"))
        })?;
        let now_ms = now_epoch_millis();
        let mut stmt = self
            .conn
            .prepare_cached(
                "INSERT INTO singletons(key, updated_at, data_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                   updated_at = excluded.updated_at,
                   data_json = excluded.data_json",
            )
            .map_err(map_sqlite_err)?;
        stmt.execute(params![key, now_ms, json])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    // --- Typed convenience accessors matching existing Electron store ---

    pub fn list_connections_redacted(&self) -> LcResult<Vec<Connection>> {
        let items: Vec<Connection> = self.get_collection(Collections::SSH_CONNECTIONS)?;
        Ok(items
            .into_iter()
            .map(|item| item.redacted_for_list())
            .collect())
    }

    pub fn save_connection(&self, conn: &Connection) -> LcResult<()> {
        if conn.profile.id.trim().is_empty() {
            return Err(LcError::InvalidInput(
                "connection id must not be empty".to_owned(),
            ));
        }
        self.set_document(
            Collections::SSH_CONNECTIONS,
            &conn.profile.id,
            conn,
            conn.order.unwrap_or(0),
        )
    }

    pub fn delete_connection(&self, id: &str) -> LcResult<bool> {
        self.delete_document(Collections::SSH_CONNECTIONS, id)
    }

    pub fn list_groups(&self) -> LcResult<Vec<Group>> {
        self.get_collection(Collections::SSH_GROUPS)
    }

    pub fn save_group(&self, group: &Group) -> LcResult<()> {
        if group.id.trim().is_empty() {
            return Err(LcError::InvalidInput(
                "group id must not be empty".to_owned(),
            ));
        }
        self.set_document(Collections::SSH_GROUPS, &group.id, group, group.order)
    }

    /// Looks up a trusted host key fingerprint in Electron-compatible `known-hosts` format.
    pub fn get_known_host_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>> {
        let key = known_host_key(host, port);
        let row: Option<KnownHostRow> = self.get_document(Collections::KNOWN_HOSTS, &key)?;
        Ok(row.map(|item| item.entry.fingerprint))
    }

    /// Saves or updates a trusted host key fingerprint in Electron-compatible `known-hosts` format.
    pub fn trust_known_host(
        &self,
        host: &str,
        port: u16,
        fingerprint: &str,
    ) -> LcResult<KnownHostEntry> {
        let normalized_host = host.trim();
        if normalized_host.is_empty() {
            return Err(LcError::InvalidInput("host must not be empty".to_owned()));
        }
        if fingerprint.trim().is_empty() {
            return Err(LcError::InvalidInput(
                "fingerprint must not be empty".to_owned(),
            ));
        }
        let key = known_host_key(normalized_host, port);
        let first_seen = now_epoch_millis();
        let row = KnownHostRow {
            key: key.clone(),
            entry: StoredHostKeyEntry {
                fingerprint: fingerprint.trim().to_owned(),
                first_seen,
            },
        };
        self.set_document(Collections::KNOWN_HOSTS, &key, &row, 0)?;
        Ok(KnownHostEntry {
            host: normalized_host.to_owned(),
            port,
            fingerprint: row.entry.fingerprint,
            first_seen,
        })
    }

    pub fn remove_known_host(&self, host: &str, port: u16) -> LcResult<bool> {
        let key = known_host_key(host, port);
        self.delete_document(Collections::KNOWN_HOSTS, &key)
    }

    pub fn list_known_hosts(&self) -> LcResult<Vec<KnownHostEntry>> {
        let rows: Vec<KnownHostRow> = self.get_collection(Collections::KNOWN_HOSTS)?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some((host, port)) = parse_known_host_key(&row.key) {
                entries.push(KnownHostEntry {
                    host,
                    port,
                    fingerprint: row.entry.fingerprint,
                    first_seen: row.entry.first_seen,
                });
            }
        }
        Ok(entries)
    }
}

/// Wire layout stored by Electron `electron/ssh/trust/knownHosts.ts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnownHostRow {
    key: String,
    entry: StoredHostKeyEntry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredHostKeyEntry {
    fingerprint: String,
    first_seen: i64,
}

pub fn known_host_key(host: &str, port: u16) -> String {
    format!("[{}]:{port}", host.trim())
}

fn parse_known_host_key(key: &str) -> Option<(String, u16)> {
    let rest = key.strip_prefix('[')?;
    let (host, port_str) = rest.rsplit_once("]:")?;
    let port = port_str.parse::<u16>().ok()?;
    Some((host.to_owned(), port))
}

#[allow(clippy::needless_pass_by_value)]
fn map_sqlite_err(err: rusqlite::Error) -> LcError {
    LcError::Storage(err.to_string())
}

fn now_epoch_millis() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lc_protocol::SshConnectProfile;
    use std::collections::BTreeMap;

    fn sample_connection(id: &str, order: i64) -> Connection {
        Connection {
            profile: SshConnectProfile {
                id: id.to_owned(),
                name: format!("Server {id}"),
                host: "192.168.1.10".to_owned(),
                port: 22,
                username: "admin".to_owned(),
                password: "raw-secret-password".to_owned(),
                keepalive_interval: Some(30),
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                private_key: Some("-----BEGIN PRIVATE KEY-----".to_owned()),
                jump_host: None,
                jump_port: None,
                jump_username: None,
                jump_password: None,
                jump_private_key: None,
                use_agent: Some(false),
                local_forwards: None,
                remote_forwards: None,
                dynamic_forwards: None,
            },
            encrypted: Some(false),
            private_key_encrypted: None,
            jump_password_encrypted: None,
            jump_private_key_encrypted: None,
            group: Some("default".to_owned()),
            order: Some(order),
            note: None,
            color_tag: None,
            pinned: Some(false),
            use_count: Some(0),
            last_connected_at: None,
            has_private_key: None,
            has_jump_password: None,
            has_jump_private_key: None,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn crud_and_redaction_roundtrip_on_disk() -> Result<(), Box<dyn std::error::Error>> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join(DB_FILE_NAME);

        let db = AppDatabase::open(&db_path)?;
        assert_eq!(db.schema_version()?, CURRENT_SCHEMA_VERSION);

        db.save_connection(&sample_connection("b", 2))?;
        db.save_connection(&sample_connection("a", 1))?;

        let listed = db.list_connections_redacted()?;
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].profile.id, "a");
        assert_eq!(listed[1].profile.id, "b");
        assert!(listed[0].profile.password.is_empty());
        assert_eq!(listed[0].has_private_key, Some(true));

        assert!(db.delete_connection("a")?);
        assert!(!db.delete_connection("a")?);
        assert_eq!(db.count_collection(Collections::SSH_CONNECTIONS)?, 1);

        // Re-open the same file to verify WAL persistence.
        drop(db);
        let reopened = AppDatabase::open(&db_path)?;
        assert_eq!(reopened.count_collection(Collections::SSH_CONNECTIONS)?, 1);
        Ok(())
    }

    #[test]
    fn rejects_newer_schema_version() -> Result<(), Box<dyn std::error::Error>> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join(DB_FILE_NAME);
        {
            let raw = SqliteConnection::open(&db_path)?;
            raw.execute_batch("PRAGMA user_version = 99;")?;
        }
        let err = AppDatabase::open(&db_path).err();
        assert!(matches!(
            err,
            Some(LcError::SchemaVersionTooNew {
                found: 99,
                supported: CURRENT_SCHEMA_VERSION
            })
        ));
        Ok(())
    }

    #[test]
    fn known_hosts_matches_electron_storage_layout() -> Result<(), Box<dyn std::error::Error>> {
        let db = AppDatabase::open_in_memory()?;
        let fp = "SHA256:abcdef1234567890";
        let entry = db.trust_known_host("::1", 2222, fp)?;
        assert_eq!(entry.host, "::1");
        assert_eq!(entry.port, 2222);
        assert_eq!(entry.fingerprint, fp);

        // Verify raw JSON shape matches `electron/ssh/trust/knownHosts.ts`.
        let raw: Option<serde_json::Value> =
            db.get_document(Collections::KNOWN_HOSTS, "[::1]:2222")?;
        let raw = raw.ok_or("missing known host row")?;
        assert_eq!(raw["key"], "[::1]:2222");
        assert_eq!(raw["entry"]["fingerprint"], fp);

        assert_eq!(
            db.get_known_host_fingerprint("::1", 2222)?.as_deref(),
            Some(fp)
        );
        let listed = db.list_known_hosts()?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].host, "::1");
        assert_eq!(listed[0].port, 2222);

        assert!(db.remove_known_host("::1", 2222)?);
        assert!(db.get_known_host_fingerprint("::1", 2222)?.is_none());
        Ok(())
    }
}
