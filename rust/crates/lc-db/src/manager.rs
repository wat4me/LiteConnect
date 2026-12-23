use crate::tunnel::SshDbTunnel;
use crate::types::{
    DbBrowseOptions, DbCancelResult, DbColumnInfo, DbConnectionConfig, DbDropReply, DbDropTarget,
    DbEngine, DbErrorPayload, DbIndexInfo, DbQueryOptions, DbQueryReply, DbSessionInfo,
    DbTableBrowseResult, DbTableInfo, DbTestConnectionResult,
};
use crate::{mysql, postgres};
use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::SessionRegistry;
use sqlx::{MySqlPool, PgPool};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::info;
use uuid::Uuid;

enum EnginePool {
    Mysql(MySqlPool),
    Postgres {
        default_pool: PgPool,
        db_pools: AsyncMutex<HashMap<String, PgPool>>,
    },
}

struct DbSessionRecord {
    info: DbSessionInfo,
    config: DbConnectionConfig,
    pool: EnginePool,
    tunnel: Option<SshDbTunnel>,
}

/// Manages active `MySQL` and `PostgreSQL` sessions, optional SSH tunnels, and in-flight query cancellation.
#[derive(Clone)]
pub struct DatabaseManager {
    ssh: SessionRegistry,
    sessions: Arc<Mutex<HashMap<String, Arc<DbSessionRecord>>>>,
    active_queries: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl std::fmt::Debug for DatabaseManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseManager").finish_non_exhaustive()
    }
}

impl DatabaseManager {
    pub fn new(ssh: SessionRegistry) -> Self {
        Self {
            ssh,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            active_queries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn test_connection(
        &self,
        cfg: &DbConnectionConfig,
        ssh_session_id: Option<SessionId>,
    ) -> DbTestConnectionResult {
        if cfg.engine == DbEngine::Oracle {
            return DbTestConnectionResult {
                ok: false,
                latency_ms: None,
                server_version: None,
                error: Some("Oracle driver is not supported in pure-Rust mode yet".to_owned()),
                via_tunnel: None,
            };
        }

        let started = Instant::now();
        let tunnel = match ssh_session_id {
            Some(sid) => {
                match SshDbTunnel::start(
                    self.ssh.clone(),
                    sid,
                    cfg.host.trim().to_owned(),
                    cfg.resolved_port(),
                )
                .await
                {
                    Ok(t) => Some(t),
                    Err(err) => {
                        return DbTestConnectionResult {
                            ok: false,
                            latency_ms: None,
                            server_version: None,
                            error: Some(err.to_string()),
                            via_tunnel: Some(true),
                        };
                    }
                }
            }
            None => None,
        };
        let host_override = tunnel.as_ref().map(|t| ("127.0.0.1", t.local_port));

        let res = match cfg.engine {
            DbEngine::Mysql => mysql::connect_pool(cfg, host_override)
                .await
                .map(|(pool, ver)| {
                    tokio::spawn(async move { pool.close().await });
                    ver
                }),
            DbEngine::Postgres => {
                postgres::connect_pool(cfg, None, host_override)
                    .await
                    .map(|(pool, ver)| {
                        tokio::spawn(async move { pool.close().await });
                        ver
                    })
            }
            DbEngine::Oracle => Err(LcError::InvalidInput("Oracle unsupported".to_owned())),
        };

        let via_tunnel = tunnel.is_some();
        drop(tunnel);

        match res {
            Ok(server_version) => DbTestConnectionResult {
                ok: true,
                latency_ms: Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
                server_version: Some(server_version),
                error: None,
                via_tunnel: Some(via_tunnel),
            },
            Err(err) => DbTestConnectionResult {
                ok: false,
                latency_ms: None,
                server_version: None,
                error: Some(err.to_string()),
                via_tunnel: Some(via_tunnel),
            },
        }
    }

    pub async fn connect(
        &self,
        cfg: DbConnectionConfig,
        ssh_session_id: Option<SessionId>,
    ) -> LcResult<DbSessionInfo> {
        if cfg.engine == DbEngine::Oracle {
            return Err(LcError::InvalidInput(
                "Oracle driver is not supported in pure-Rust mode yet".to_owned(),
            ));
        }

        let tunnel = match ssh_session_id {
            Some(sid) => Some(
                SshDbTunnel::start(
                    self.ssh.clone(),
                    sid,
                    cfg.host.trim().to_owned(),
                    cfg.resolved_port(),
                )
                .await?,
            ),
            None => None,
        };
        let host_override = tunnel.as_ref().map(|t| ("127.0.0.1", t.local_port));

        let (pool, server_version) = match cfg.engine {
            DbEngine::Mysql => {
                let (p, v) = mysql::connect_pool(&cfg, host_override).await?;
                (EnginePool::Mysql(p), v)
            }
            DbEngine::Postgres => {
                let (p, v) = postgres::connect_pool(&cfg, None, host_override).await?;
                (
                    EnginePool::Postgres {
                        default_pool: p,
                        db_pools: AsyncMutex::new(HashMap::new()),
                    },
                    v,
                )
            }
            DbEngine::Oracle => {
                return Err(LcError::InvalidInput(
                    "Oracle driver is not supported in pure-Rust mode yet".to_owned(),
                ));
            }
        };

        let session_id = Uuid::new_v4().to_string();
        let info = DbSessionInfo {
            session_id: session_id.clone(),
            connection_id: cfg.id.clone(),
            connection_name: cfg.name.clone(),
            profile_updated_at: cfg.updated_at,
            engine: cfg.engine,
            host: cfg.host.clone(),
            port: cfg.resolved_port(),
            username: cfg.username.clone(),
            database: cfg.database.clone(),
            server_version,
            via_tunnel: Some(tunnel.is_some()),
        };

        let record = Arc::new(DbSessionRecord {
            info: info.clone(),
            config: cfg,
            pool,
            tunnel,
        });

        if let Ok(mut guard) = self.sessions.lock() {
            guard.insert(session_id.clone(), record);
        }

        info!(%session_id, engine = ?info.engine, "database session connected");
        Ok(info)
    }

    pub async fn disconnect(&self, session_id: &str) {
        let removed = self
            .sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(session_id));
        if let Some(record) = removed {
            close_session_record(&record).await;
        }
    }

    pub async fn disconnect_by_connection_id(&self, connection_id: &str) {
        let to_close: Vec<Arc<DbSessionRecord>> = self
            .sessions
            .lock()
            .ok()
            .map(|mut map| {
                let ids: Vec<String> = map
                    .iter()
                    .filter(|(_, r)| r.info.connection_id == connection_id)
                    .map(|(k, _)| k.clone())
                    .collect();
                ids.into_iter().filter_map(|id| map.remove(&id)).collect()
            })
            .unwrap_or_default();
        for record in to_close {
            close_session_record(&record).await;
        }
    }

    pub fn get_session(&self, session_id: &str) -> Option<DbSessionInfo> {
        self.sessions
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).map(|r| r.info.clone()))
    }

    pub fn list_session_count(&self) -> usize {
        self.sessions.lock().map_or(0, |map| map.len())
    }

    fn require_session(&self, session_id: &str) -> LcResult<Arc<DbSessionRecord>> {
        self.sessions
            .lock()
            .map_err(|_| LcError::Internal("db sessions mutex poisoned".to_owned()))?
            .get(session_id)
            .cloned()
            .ok_or_else(|| LcError::SessionClosed(session_id.to_owned()))
    }

    async fn pg_pool_for_db(record: &DbSessionRecord, database: Option<&str>) -> LcResult<PgPool> {
        let EnginePool::Postgres {
            default_pool,
            db_pools,
        } = &record.pool
        else {
            return Err(LcError::Internal("expected postgres pool".to_owned()));
        };

        let target = database.map(str::trim).filter(|s| !s.is_empty());
        let current_default = record
            .config
            .database
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("postgres");
        let Some(db_name) = target else {
            return Ok(default_pool.clone());
        };
        if db_name == current_default {
            return Ok(default_pool.clone());
        }

        let mut cache = db_pools.lock().await;
        if let Some(existing) = cache.get(db_name) {
            return Ok(existing.clone());
        }
        let host_override = record.tunnel.as_ref().map(|t| ("127.0.0.1", t.local_port));
        let (new_pool, _) =
            postgres::connect_pool(&record.config, Some(db_name), host_override).await?;
        cache.insert(db_name.to_owned(), new_pool.clone());
        Ok(new_pool)
    }

    pub async fn list_databases(&self, session_id: &str) -> LcResult<Vec<String>> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::list_databases(pool).await,
            EnginePool::Postgres { default_pool, .. } => {
                postgres::list_databases(default_pool).await
            }
        }
    }

    pub async fn list_table_infos(
        &self,
        session_id: &str,
        database: Option<&str>,
    ) -> LcResult<Vec<DbTableInfo>> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => {
                let db = database
                    .or(record.config.database.as_deref())
                    .unwrap_or_default();
                mysql::list_table_infos(pool, db).await
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, database).await?;
                postgres::list_table_infos(&pool).await
            }
        }
    }

    pub async fn get_table_columns(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
    ) -> LcResult<Vec<DbColumnInfo>> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::get_table_columns(pool, database, table).await,
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::get_table_columns(&pool, table).await
            }
        }
    }

    pub async fn get_table_indexes(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
    ) -> LcResult<Vec<DbIndexInfo>> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::get_table_indexes(pool, database, table).await,
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::get_table_indexes(&pool, table).await
            }
        }
    }

    pub async fn get_create_table(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
    ) -> LcResult<String> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::get_create_table(pool, database, table).await,
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::get_create_table(&pool, table).await
            }
        }
    }

    pub async fn browse_table(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
        page: u64,
        page_size: u64,
        options: &DbBrowseOptions,
    ) -> LcResult<DbTableBrowseResult> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => {
                mysql::browse_table(pool, database, table, page, page_size, options).await
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::browse_table(&pool, table, page, page_size, options).await
            }
        }
    }

    pub async fn query(
        &self,
        session_id: &str,
        sql: &str,
        options: &DbQueryOptions,
    ) -> DbQueryReply {
        let record = match self.require_session(session_id) {
            Ok(r) => r,
            Err(err) => {
                return DbQueryReply::Err {
                    ok: false,
                    error: DbErrorPayload::query_error(err.to_string()),
                };
            }
        };

        let query_id = options
            .query_id
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let cancel = CancellationToken::new();
        if let Ok(mut guard) = self.active_queries.lock() {
            guard.insert(query_id.clone(), cancel.clone());
        }

        let timeout =
            Duration::from_millis(options.timeout_ms.unwrap_or(30_000).clamp(1_000, 300_000));
        let fut = async {
            match &record.pool {
                EnginePool::Mysql(pool) => mysql::execute_query(pool, sql, options).await,
                EnginePool::Postgres { .. } => {
                    let pool = Self::pg_pool_for_db(&record, options.database.as_deref()).await?;
                    postgres::execute_query(&pool, sql, options).await
                }
            }
        };

        let outcome = tokio::select! {
            () = cancel.cancelled() => {
                DbQueryReply::Err {
                    ok: false,
                    error: DbErrorPayload::cancelled(),
                }
            }
            timed = tokio::time::timeout(timeout, fut) => {
                match timed {
                    Ok(Ok(result)) => DbQueryReply::Ok { ok: true, result },
                    Ok(Err(err)) => DbQueryReply::Err {
                        ok: false,
                        error: DbErrorPayload::query_error(err.to_string()),
                    },
                    Err(_) => DbQueryReply::Err {
                        ok: false,
                        error: DbErrorPayload::query_error(format!(
                            "Query timed out after {}s",
                            timeout.as_secs()
                        )),
                    },
                }
            }
        };

        if let Ok(mut guard) = self.active_queries.lock() {
            guard.remove(&query_id);
        }
        outcome
    }

    pub fn cancel_query(&self, query_id: &str) -> DbCancelResult {
        if let Ok(guard) = self.active_queries.lock()
            && let Some(token) = guard.get(query_id)
        {
            token.cancel();
            return DbCancelResult {
                status: "cancelled".to_owned(),
                error: None,
            };
        }
        DbCancelResult {
            status: "already_finished".to_owned(),
            error: None,
        }
    }

    pub async fn create_database(&self, session_id: &str, name: &str) -> LcResult<()> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::create_database(pool, name).await,
            EnginePool::Postgres { default_pool, .. } => {
                postgres::create_database(default_pool, name).await
            }
        }
    }

    pub async fn drop_object(&self, session_id: &str, target: &DbDropTarget) -> DbDropReply {
        let record = match self.require_session(session_id) {
            Ok(r) => r,
            Err(err) => {
                return DbDropReply::Err {
                    ok: false,
                    error: DbErrorPayload::query_error(err.to_string()),
                };
            }
        };

        let res = match &record.pool {
            EnginePool::Mysql(pool) => mysql::drop_object(pool, target).await,
            EnginePool::Postgres { default_pool, .. } => {
                let target_db = match target {
                    DbDropTarget::Table { database, .. } => Some(database.as_str()),
                    DbDropTarget::Database { .. } => None,
                };
                match target_db {
                    Some(db) => match Self::pg_pool_for_db(&record, Some(db)).await {
                        Ok(pool) => postgres::drop_object(&pool, target).await,
                        Err(err) => Err(err),
                    },
                    None => postgres::drop_object(default_pool, target).await,
                }
            }
        };

        match res {
            Ok(result) => DbDropReply::Ok { ok: true, result },
            Err(err) => DbDropReply::Err {
                ok: false,
                error: DbErrorPayload::query_error(err.to_string()),
            },
        }
    }

    pub async fn shutdown_all(&self) {
        if let Ok(mut queries) = self.active_queries.lock() {
            for (_, token) in queries.drain() {
                token.cancel();
            }
        }
        let records: Vec<Arc<DbSessionRecord>> = self
            .sessions
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for record in records {
            close_session_record(&record).await;
        }
    }
}

async fn close_session_record(record: &DbSessionRecord) {
    match &record.pool {
        EnginePool::Mysql(pool) => pool.close().await,
        EnginePool::Postgres {
            default_pool,
            db_pools,
        } => {
            default_pool.close().await;
            let mut map = db_pools.lock().await;
            for (_, pool) in map.drain() {
                pool.close().await;
            }
        }
    }
    if let Some(tunnel) = &record.tunnel {
        tunnel.close();
    }
}
