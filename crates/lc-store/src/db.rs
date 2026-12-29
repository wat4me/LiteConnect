use crate::secret::{SecretProtector, seal_secret};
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

    /// Replaces every document of `collection` with `items` in one transaction.
    /// Items keep their slice order (`sort_order` = index), like Electron's `replaceCollection`.
    pub fn replace_collection<T: Serialize>(
        &self,
        collection: &str,
        items: &[(String, T)],
    ) -> LcResult<()> {
        let tx = self.conn.unchecked_transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "DELETE FROM documents WHERE collection = ?1",
            params![collection],
        )
        .map_err(map_sqlite_err)?;
        for (index, (id, value)) in items.iter().enumerate() {
            let sort_order = i64::try_from(index).unwrap_or(i64::MAX);
            self.set_document(collection, id, value, sort_order)?;
        }
        tx.commit().map_err(map_sqlite_err)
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

    /// Encrypts any non-empty secret fields (`password`, `private_key`, jump secrets)
    /// before persisting the connection. Preserves existing encrypted secrets when editing
    /// a connection with blank/omitted secret inputs. Fails closed if encryption is unavailable.
    pub fn save_connection_sealed(
        &self,
        conn: &Connection,
        protector: &dyn SecretProtector,
    ) -> LcResult<()> {
        let mut sealed = conn.clone();
        let existing: Option<Connection> =
            self.get_document(Collections::SSH_CONNECTIONS, &sealed.profile.id)?;

        if sealed.profile.password.is_empty()
            && let Some(prev) = &existing
            && !prev.profile.password.is_empty()
        {
            sealed.profile.password.clone_from(&prev.profile.password);
            sealed.encrypted = prev.encrypted;
        } else if !sealed.profile.password.is_empty() {
            let res = seal_secret(&sealed.profile.password, protector)?;
            sealed.profile.password = res.value;
            sealed.encrypted = Some(res.encrypted);
        } else {
            sealed.encrypted = Some(false);
        }

        if sealed.profile.private_key.is_none()
            && let Some(prev) = &existing
            && prev
                .profile
                .private_key
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            sealed
                .profile
                .private_key
                .clone_from(&prev.profile.private_key);
            sealed.private_key_encrypted = prev.private_key_encrypted;
            sealed.has_private_key = Some(true);
        } else if let Some(pk) = sealed.profile.private_key.as_deref()
            && !pk.is_empty()
        {
            let res = seal_secret(pk, protector)?;
            sealed.profile.private_key = Some(res.value);
            sealed.private_key_encrypted = Some(res.encrypted);
            sealed.has_private_key = Some(true);
        } else {
            sealed.private_key_encrypted = Some(false);
        }

        if sealed.profile.jump_password.is_none()
            && let Some(prev) = &existing
            && prev
                .profile
                .jump_password
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            sealed
                .profile
                .jump_password
                .clone_from(&prev.profile.jump_password);
            sealed.jump_password_encrypted = prev.jump_password_encrypted;
            sealed.has_jump_password = Some(true);
        } else if let Some(jp) = sealed.profile.jump_password.as_deref()
            && !jp.is_empty()
        {
            let res = seal_secret(jp, protector)?;
            sealed.profile.jump_password = Some(res.value);
            sealed.jump_password_encrypted = Some(res.encrypted);
            sealed.has_jump_password = Some(true);
        } else {
            sealed.jump_password_encrypted = Some(false);
        }

        if sealed.profile.jump_private_key.is_none()
            && let Some(prev) = &existing
            && prev
                .profile
                .jump_private_key
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        {
            sealed
                .profile
                .jump_private_key
                .clone_from(&prev.profile.jump_private_key);
            sealed.jump_private_key_encrypted = prev.jump_private_key_encrypted;
            sealed.has_jump_private_key = Some(true);
        } else if let Some(jpk) = sealed.profile.jump_private_key.as_deref()
            && !jpk.is_empty()
        {
            let res = seal_secret(jpk, protector)?;
            sealed.profile.jump_private_key = Some(res.value);
            sealed.jump_private_key_encrypted = Some(res.encrypted);
            sealed.has_jump_private_key = Some(true);
        } else {
            sealed.jump_private_key_encrypted = Some(false);
        }

        self.save_connection(&sealed)
    }

    /// Loads a connection and unseals any encrypted secret fields for establishing an SSH session.
    pub fn get_connection_unsealed(
        &self,
        id: &str,
        protector: &dyn SecretProtector,
    ) -> LcResult<Option<Connection>> {
        let Some(mut conn): Option<Connection> =
            self.get_document(Collections::SSH_CONNECTIONS, id)?
        else {
            return Ok(None);
        };

        if conn.encrypted == Some(true) && !conn.profile.password.is_empty() {
            conn.profile.password = protector.decrypt(&conn.profile.password, "password")?;
            conn.encrypted = Some(false);
        }
        if conn.private_key_encrypted == Some(true)
            && let Some(pk) = conn.profile.private_key.as_deref()
            && !pk.is_empty()
        {
            conn.profile.private_key = Some(protector.decrypt(pk, "privateKey")?);
            conn.private_key_encrypted = Some(false);
        }
        if conn.jump_password_encrypted == Some(true)
            && let Some(jp) = conn.profile.jump_password.as_deref()
            && !jp.is_empty()
        {
            conn.profile.jump_password = Some(protector.decrypt(jp, "jumpPassword")?);
            conn.jump_password_encrypted = Some(false);
        }
        if conn.jump_private_key_encrypted == Some(true)
            && let Some(jpk) = conn.profile.jump_private_key.as_deref()
            && !jpk.is_empty()
        {
            conn.profile.jump_private_key = Some(protector.decrypt(jpk, "jumpPrivateKey")?);
            conn.jump_private_key_encrypted = Some(false);
        }

        Ok(Some(conn))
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

    pub fn delete_group(&self, id: &str) -> LcResult<bool> {
        self.delete_document(Collections::SSH_GROUPS, id)
    }

    pub fn delete_singleton(&self, key: &str) -> LcResult<bool> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM singletons WHERE key = ?1")
            .map_err(map_sqlite_err)?;
        let affected = stmt.execute(params![key]).map_err(map_sqlite_err)?;
        Ok(affected > 0)
    }

    pub fn get_renderer_state(&self, key: &str) -> LcResult<Option<String>> {
        self.get_singleton(&format!("renderer-state:{key}"))
    }

    pub fn set_renderer_state(&self, key: &str, value: Option<&str>) -> LcResult<()> {
        let full_key = format!("renderer-state:{key}");
        if let Some(text) = value {
            self.set_singleton(&full_key, &text)
        } else {
            let mut stmt = self
                .conn
                .prepare_cached("DELETE FROM singletons WHERE key = ?1")
                .map_err(map_sqlite_err)?;
            stmt.execute(params![full_key]).map_err(map_sqlite_err)?;
            Ok(())
        }
    }

    /// Loads persisted AI settings and decrypts each provider's DPAPI-sealed `apiKey`.
    pub fn get_ai_settings_unsealed(
        &self,
        protector: &dyn SecretProtector,
    ) -> LcResult<Option<serde_json::Value>> {
        let Some(mut val): Option<serde_json::Value> = self.get_singleton("ai-settings")? else {
            return Ok(None);
        };
        if let Some(providers) = val
            .get_mut("providers")
            .and_then(serde_json::Value::as_array_mut)
        {
            for provider in providers {
                let encrypted = provider
                    .get("apiKeyEncrypted")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if encrypted
                    && let Some(cipher) = provider
                        .get("apiKey")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                    && let Some(obj) = provider.as_object_mut()
                {
                    let plain = protector.decrypt(&cipher, "apiKey")?;
                    obj.insert("apiKey".to_owned(), serde_json::Value::String(plain));
                    obj.remove("apiKeyEncrypted");
                }
            }
        }
        Ok(Some(val))
    }

    /// Encrypts every non-empty provider `apiKey` via `SecretProtector` before persisting AI settings.
    pub fn save_ai_settings_sealed(
        &self,
        settings: &serde_json::Value,
        protector: &dyn SecretProtector,
    ) -> LcResult<()> {
        let mut sealed = settings.clone();
        if let Some(providers) = sealed
            .get_mut("providers")
            .and_then(serde_json::Value::as_array_mut)
        {
            for provider in providers {
                if let Some(plain) = provider
                    .get("apiKey")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                {
                    let res = seal_secret(&plain, protector)?;
                    if let Some(obj) = provider.as_object_mut() {
                        obj.insert("apiKey".to_owned(), serde_json::Value::String(res.value));
                        obj.insert(
                            "apiKeyEncrypted".to_owned(),
                            serde_json::Value::Bool(res.encrypted),
                        );
                    }
                }
            }
        }
        self.set_singleton("ai-settings", &sealed)
    }

    pub fn get_ai_session_store(&self, scope_id: &str) -> LcResult<Option<serde_json::Value>> {
        self.get_singleton(&format!("ai-session:{scope_id}"))
    }

    pub fn save_ai_session_store(&self, scope_id: &str, store: &serde_json::Value) -> LcResult<()> {
        self.set_singleton(&format!("ai-session:{scope_id}"), store)
    }

    // --- Database connection & query history persistence (compatible with Electron) ---

    pub fn list_db_connections_redacted(&self) -> LcResult<Vec<serde_json::Value>> {
        let mut list: Vec<serde_json::Value> = self.get_collection(Collections::DB_CONNECTIONS)?;
        for item in &mut list {
            if let Some(obj) = item.as_object_mut() {
                obj.insert(
                    "password".to_owned(),
                    serde_json::Value::String(String::new()),
                );
                obj.insert("encrypted".to_owned(), serde_json::Value::Bool(false));
            }
        }
        Ok(list)
    }

    pub fn save_db_connection_sealed(
        &self,
        conn: &serde_json::Value,
        protector: &dyn SecretProtector,
    ) -> LcResult<serde_json::Value> {
        let id = conn
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                LcError::InvalidInput("database connection id must not be empty".to_owned())
            })?
            .to_owned();

        let existing: Option<serde_json::Value> =
            self.get_document(Collections::DB_CONNECTIONS, &id)?;
        let mut sealed = conn.clone();

        if let Some(obj) = sealed.as_object_mut() {
            let incoming_pw = obj
                .get("password")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();

            if incoming_pw.is_empty()
                && let Some(prev) = &existing
                && let Some(prev_pw) = prev.get("password").and_then(serde_json::Value::as_str)
                && !prev_pw.is_empty()
            {
                obj.insert(
                    "password".to_owned(),
                    serde_json::Value::String(prev_pw.to_owned()),
                );
                if let Some(prev_enc) = prev.get("encrypted") {
                    obj.insert("encrypted".to_owned(), prev_enc.clone());
                }
            } else if !incoming_pw.is_empty() {
                let res = seal_secret(&incoming_pw, protector)?;
                obj.insert("password".to_owned(), serde_json::Value::String(res.value));
                obj.insert(
                    "encrypted".to_owned(),
                    serde_json::Value::Bool(res.encrypted),
                );
            } else {
                obj.insert("encrypted".to_owned(), serde_json::Value::Bool(false));
            }
        }

        let order = sealed
            .get("order")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        self.set_document(Collections::DB_CONNECTIONS, &id, &sealed, order)?;

        let mut redacted = sealed;
        if let Some(obj) = redacted.as_object_mut() {
            obj.insert(
                "password".to_owned(),
                serde_json::Value::String(String::new()),
            );
            obj.insert("encrypted".to_owned(), serde_json::Value::Bool(false));
        }
        Ok(redacted)
    }

    pub fn get_db_connection_unsealed(
        &self,
        id: &str,
        protector: &dyn SecretProtector,
    ) -> LcResult<Option<serde_json::Value>> {
        let Some(mut conn): Option<serde_json::Value> =
            self.get_document(Collections::DB_CONNECTIONS, id)?
        else {
            return Ok(None);
        };

        if let Some(obj) = conn.as_object_mut() {
            let encrypted = obj
                .get("encrypted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if encrypted
                && let Some(cipher) = obj
                    .get("password")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            {
                let plain = protector.decrypt(&cipher, "password")?;
                obj.insert("password".to_owned(), serde_json::Value::String(plain));
                obj.insert("encrypted".to_owned(), serde_json::Value::Bool(false));
            }
        }
        Ok(Some(conn))
    }

    pub fn delete_db_connection(&self, id: &str) -> LcResult<bool> {
        self.delete_document(Collections::DB_CONNECTIONS, id)
    }

    pub fn list_db_query_history(&self) -> LcResult<Vec<serde_json::Value>> {
        self.get_collection(Collections::DB_QUERY_HISTORY)
    }

    pub fn push_db_query_history(&self, id: &str, entry: &serde_json::Value) -> LcResult<()> {
        let ts = entry
            .get("at")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_else(now_epoch_millis);
        self.set_document(Collections::DB_QUERY_HISTORY, id, entry, -ts)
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
    format!("[{}]:{port}", host.trim().to_ascii_lowercase())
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

    #[derive(Debug)]
    struct FakeProtector;

    impl SecretProtector for FakeProtector {
        fn is_available(&self) -> bool {
            true
        }

        fn encrypt(&self, plaintext: &str) -> LcResult<String> {
            Ok(format!("enc:{plaintext}"))
        }

        fn decrypt(&self, ciphertext: &str, field: &str) -> LcResult<String> {
            ciphertext
                .strip_prefix("enc:")
                .map(str::to_owned)
                .ok_or_else(|| LcError::DecryptionFailed {
                    field: field.to_owned(),
                    message: "bad mock ciphertext".to_owned(),
                })
        }
    }

    #[test]
    fn redacted_connection_roundtrips_new_secret_encrypted()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = AppDatabase::open_in_memory()?;
        let protector = FakeProtector;
        let conn = sample_connection("conn-1", 0);
        db.save_connection_sealed(&conn, &protector)?;

        let mut redacted = db.list_connections_redacted()?;
        assert_eq!(redacted.len(), 1);
        assert_eq!(redacted[0].encrypted, Some(false));
        assert_eq!(redacted[0].profile.password, "");

        redacted[0].profile.password = "new-secret".to_owned();
        db.save_connection_sealed(&redacted[0], &protector)?;
        let raw_saved: Connection = db
            .get_document(Collections::SSH_CONNECTIONS, "conn-1")?
            .ok_or("missing raw conn-1")?;
        assert_eq!(raw_saved.encrypted, Some(true));
        assert_ne!(raw_saved.profile.password, "new-secret");
        let unsealed = db
            .get_connection_unsealed("conn-1", &protector)?
            .ok_or("missing conn-1")?;
        assert_eq!(unsealed.profile.password, "new-secret");

        db.save_db_connection_sealed(
            &serde_json::json!({ "id": "db-1", "name": "m1", "password": "p1" }),
            &protector,
        )?;
        let mut db_list = db.list_db_connections_redacted()?;
        assert_eq!(db_list[0]["encrypted"], false);
        db_list[0]["password"] = serde_json::json!("p2");
        db.save_db_connection_sealed(&db_list[0], &protector)?;
        let db_unsealed = db
            .get_db_connection_unsealed("db-1", &protector)?
            .ok_or("missing db-1")?;
        assert_eq!(db_unsealed["password"], "p2");
        Ok(())
    }
}
