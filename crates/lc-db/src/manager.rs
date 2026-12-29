use crate::sql_util::{quote_mysql_ident, split_sql_statements};
use crate::tunnel::SshDbTunnel;
use crate::types::{
    DbBrowseOptions, DbCancelResult, DbColumnInfo, DbConnectionConfig, DbDropReply, DbDropTarget,
    DbEngine, DbErrorPayload, DbIndexInfo, DbQueryOptions, DbQueryReply, DbSessionInfo,
    DbTableBrowseResult, DbTableInfo, DbTestConnectionResult,
};
use crate::{mysql, oracle, postgres};
use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::SessionRegistry;
use serde_json::Value;
use sqlx::pool::PoolConnection;
use sqlx::{MySql, MySqlPool, PgPool, Postgres};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use tracing::info;
use uuid::Uuid;

enum TxConn {
    Mysql(PoolConnection<MySql>),
    Postgres(PoolConnection<Postgres>),
    Oracle(Arc<Mutex<oracledb::Connection>>),
}

enum EnginePool {
    Mysql(MySqlPool),
    Postgres {
        default_pool: PgPool,
        db_pools: AsyncMutex<HashMap<String, PgPool>>,
    },
    Oracle(Arc<oracledb::Pool>),
}

/// A running statement that can be stopped from another connection.
enum ServerQuery {
    Mysql { pool: MySqlPool, id: u64 },
    Postgres { pool: PgPool, pid: i32 },
}

impl ServerQuery {
    async fn cancel(self) -> LcResult<()> {
        match self {
            Self::Mysql { pool, id } => mysql::cancel_backend(&pool, id).await,
            Self::Postgres { pool, pid } => postgres::cancel_backend(&pool, pid).await,
        }
    }
}
enum Stopped {
    Cancelled,
    TimedOut,
}

/// Stops a cancelled or timed-out statement on the server, then gives it a moment to
/// return so its connection is left in a clean state.
async fn stop_on_server<F: std::future::Future + Unpin>(handle: Option<ServerQuery>, fut: &mut F) {
    let Some(handle) = handle else {
        return;
    };
    match tokio::time::timeout(Duration::from_secs(5), handle.cancel()).await {
        Ok(Ok(())) => {
            let _ = tokio::time::timeout(Duration::from_secs(3), fut).await;
        }
        Ok(Err(err)) => tracing::warn!("server-side query cancel failed: {err}"),
        Err(_) => tracing::warn!("server-side query cancel timed out"),
    }
}
struct DbSessionRecord {
    info: DbSessionInfo,
    config: DbConnectionConfig,
    pool: EnginePool,
    tunnel: Option<SshDbTunnel>,
}

/// Manages active `MySQL`, `PostgreSQL`, and `Oracle` sessions, optional SSH tunnels, and in-flight query cancellation.
#[derive(Clone)]
pub struct DatabaseManager {
    ssh: SessionRegistry,
    sessions: Arc<Mutex<HashMap<String, Arc<DbSessionRecord>>>>,
    active_queries: Arc<Mutex<HashMap<String, CancellationToken>>>,
    tx_conns: Arc<AsyncMutex<HashMap<String, (String, Arc<AsyncMutex<TxConn>>)>>>,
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
            tx_conns: Arc::new(AsyncMutex::new(HashMap::new())),
        }
    }

    pub async fn test_connection(
        &self,
        cfg: &DbConnectionConfig,
        ssh_session_id: Option<SessionId>,
    ) -> DbTestConnectionResult {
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
            DbEngine::Oracle => {
                oracle::connect_pool(cfg, host_override)
                    .await
                    .map(|(pool, ver)| {
                        drop(tokio::task::spawn_blocking(move || drop(pool)));
                        ver
                    })
            }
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
                let (p, v) = oracle::connect_pool(&cfg, host_override).await?;
                (EnginePool::Oracle(p), v)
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
        self.rollback_txs_for_session(session_id).await;
        if let Some(record) = removed {
            close_session_record(record).await;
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
            self.rollback_txs_for_session(&record.info.session_id).await;
            close_session_record(record).await;
        }
    }

    async fn rollback_txs_for_session(&self, session_id: &str) {
        let drained: Vec<Arc<AsyncMutex<TxConn>>> = {
            let mut map = self.tx_conns.lock().await;
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, (sid, _))| sid == session_id)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| map.remove(&k).map(|(_, c)| c))
                .collect()
        };
        for tx_arc in drained {
            rollback_tx_arc(tx_arc).await;
        }
    }

    pub async fn begin_transaction(
        &self,
        session_id: &str,
        tx_id: &str,
        database: Option<&str>,
    ) -> LcResult<()> {
        let record = self.require_session(session_id)?;
        let tx_conn = match &record.pool {
            EnginePool::Mysql(pool) => {
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                if let Some(db) = database.map(str::trim).filter(|s| !s.is_empty()) {
                    let use_sql = format!("USE {}", quote_mysql_ident(db));
                    sqlx::query(&use_sql)
                        .execute(&mut *conn)
                        .await
                        .map_err(|e| LcError::Storage(e.to_string()))?;
                }
                sqlx::query("BEGIN")
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                TxConn::Mysql(conn)
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, database).await?;
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                sqlx::query("BEGIN")
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                TxConn::Postgres(conn)
            }
            EnginePool::Oracle(pool) => {
                let pool = Arc::clone(pool);
                let db = database.map(str::to_owned);
                let conn =
                    oracle::run_blocking(move || oracle::acquire_script_conn(&pool, db.as_deref()))
                        .await?;
                TxConn::Oracle(Arc::new(Mutex::new(conn)))
            }
        };
        let old = self.tx_conns.lock().await.insert(
            tx_id.to_owned(),
            (session_id.to_owned(), Arc::new(AsyncMutex::new(tx_conn))),
        );
        if let Some((_, prev_arc)) = old {
            rollback_tx_arc(prev_arc).await;
        }
        Ok(())
    }

    pub async fn commit_transaction(&self, tx_id: &str) -> LcResult<()> {
        let removed = self.tx_conns.lock().await.remove(tx_id);
        let Some((_, tx_arc)) = removed else {
            return Err(LcError::InvalidInput("当前没有进行中的事务".to_owned()));
        };
        let mut guard = tx_arc.lock().await;
        match &mut *guard {
            TxConn::Mysql(conn) => {
                sqlx::query("COMMIT")
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
            }
            TxConn::Postgres(conn) => {
                sqlx::query("COMMIT")
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
            }
            TxConn::Oracle(conn) => {
                let conn = Arc::clone(conn);
                oracle::run_blocking(move || {
                    let guard = conn.lock().map_err(|_| {
                        LcError::Internal("oracle connection mutex poisoned".to_owned())
                    })?;
                    guard.commit().map_err(|e| LcError::Storage(e.to_string()))
                })
                .await?;
            }
        }
        Ok(())
    }

    pub async fn rollback_transaction(&self, tx_id: &str) -> LcResult<()> {
        let removed = self.tx_conns.lock().await.remove(tx_id);
        let Some((_, tx_arc)) = removed else {
            return Err(LcError::InvalidInput("当前没有进行中的事务".to_owned()));
        };
        let mut guard = tx_arc.lock().await;
        match &mut *guard {
            TxConn::Mysql(conn) => {
                sqlx::query("ROLLBACK")
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
            }
            TxConn::Postgres(conn) => {
                sqlx::query("ROLLBACK")
                    .execute(&mut **conn)
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
            }
            TxConn::Oracle(conn) => {
                let conn = Arc::clone(conn);
                oracle::run_blocking(move || {
                    let guard = conn.lock().map_err(|_| {
                        LcError::Internal("oracle connection mutex poisoned".to_owned())
                    })?;
                    guard
                        .rollback()
                        .map_err(|e| LcError::Storage(e.to_string()))
                })
                .await?;
            }
        }
        Ok(())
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
            EnginePool::Oracle(pool) => oracle::list_databases(pool, &record.config.username).await,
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
            EnginePool::Oracle(pool) => {
                let owner = database.filter(|s| !s.trim().is_empty()).map_or_else(
                    || record.config.username.trim().to_ascii_uppercase(),
                    str::to_owned,
                );
                oracle::list_table_infos(pool, &owner).await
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
            EnginePool::Oracle(pool) => oracle::get_table_columns(pool, database, table).await,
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
            EnginePool::Oracle(pool) => oracle::get_table_indexes(pool, database, table).await,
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
            EnginePool::Oracle(pool) => oracle::get_create_table(pool, database, table).await,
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
            EnginePool::Oracle(pool) => {
                oracle::browse_table(pool, database, table, page, page_size, options).await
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

        // Upper bound matches the 600s maximum of the `dbDefaultQueryTimeoutSec` setting.
        let timeout =
            Duration::from_millis(options.timeout_ms.unwrap_or(30_000).clamp(1_000, 600_000));
        let active_tx_id = options
            .tx_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        // Set once the query holds a connection, so cancel/timeout can stop it on the server too.
        let server_query: Mutex<Option<ServerQuery>> = Mutex::new(None);
        let mut fut = Box::pin(self.execute_on_session(
            &record,
            session_id,
            sql,
            options,
            active_tx_id.as_deref(),
            &server_query,
        ));

        let finished = tokio::select! {
            () = cancel.cancelled() => Err(Stopped::Cancelled),
            () = tokio::time::sleep(timeout) => Err(Stopped::TimedOut),
            res = &mut fut => Ok(res),
        };
        let mut drop_tainted_tx = false;
        let outcome = match finished {
            Ok(Ok(result)) => DbQueryReply::Ok { ok: true, result },
            Ok(Err(err)) => DbQueryReply::Err {
                ok: false,
                error: DbErrorPayload::query_error(err.to_string()),
            },
            Err(stopped) => {
                drop_tainted_tx = true;
                let handle = server_query.lock().ok().and_then(|mut slot| slot.take());
                stop_on_server(handle, &mut fut).await;

                match stopped {
                    Stopped::Cancelled => DbQueryReply::Err {
                        ok: false,
                        error: DbErrorPayload::cancelled(),
                    },
                    Stopped::TimedOut => DbQueryReply::Err {
                        ok: false,
                        error: DbErrorPayload::query_error(format!(
                            "Query timed out after {}s",
                            timeout.as_secs()
                        )),
                    },
                }
            }
        };
        drop(fut);
        if drop_tainted_tx
            && let Some(ref tx_id) = active_tx_id
            && let Some((_, tx_arc)) = self.tx_conns.lock().await.remove(tx_id)
            && let Ok(tx_conn) = Arc::try_unwrap(tx_arc)
        {
            // Close the connection rather than returning it to the pool inside an open transaction.
            match tx_conn.into_inner() {
                TxConn::Mysql(conn) => drop(conn.detach()),
                TxConn::Postgres(conn) => drop(conn.detach()),
                TxConn::Oracle(_) => {}
            }
        }

        if let Ok(mut guard) = self.active_queries.lock() {
            guard.remove(&query_id);
        }
        outcome
    }

    /// Runs one query on the session (or its open transaction), recording the server
    /// handle in `server_query` as soon as a connection is held.
    async fn execute_on_session(
        &self,
        record: &DbSessionRecord,
        session_id: &str,
        sql: &str,
        options: &DbQueryOptions,
        active_tx_id: Option<&str>,
        server_query: &Mutex<Option<ServerQuery>>,
    ) -> LcResult<crate::types::DbQueryResult> {
        let remember = |handle: Option<ServerQuery>| {
            if let (Some(h), Ok(mut slot)) = (handle, server_query.lock()) {
                *slot = Some(h);
            }
        };
        if let Some(tx_id) = active_tx_id {
            let tx_arc = {
                let map = self.tx_conns.lock().await;
                match map.get(tx_id) {
                    Some((stored_sid, arc)) if stored_sid == session_id => Arc::clone(arc),
                    _ => {
                        return Err(LcError::InvalidInput("事务会话已失效或已结束".to_owned()));
                    }
                }
            };
            let mut tx_conn = tx_arc.lock().await;
            return match &mut *tx_conn {
                TxConn::Mysql(conn) => {
                    if let EnginePool::Mysql(pool) = &record.pool {
                        remember(
                            mysql::backend_id(conn)
                                .await
                                .ok()
                                .map(|id| ServerQuery::Mysql {
                                    pool: pool.clone(),
                                    id,
                                }),
                        );
                    }
                    mysql::execute_query_on_conn(conn, sql, options).await
                }
                TxConn::Postgres(conn) => {
                    if let EnginePool::Postgres { default_pool, .. } = &record.pool {
                        remember(postgres::backend_id(conn).await.ok().map(|pid| {
                            ServerQuery::Postgres {
                                pool: default_pool.clone(),
                                pid,
                            }
                        }));
                    }
                    postgres::execute_query_on_conn(conn, sql, options).await
                }
                TxConn::Oracle(conn) => {
                    oracle::execute_query_on_conn(Arc::clone(conn), sql, options, false).await
                }
            };
        }
        match &record.pool {
            EnginePool::Mysql(pool) => {
                let mut conn = mysql::acquire(pool).await?;
                remember(
                    mysql::backend_id(&mut conn)
                        .await
                        .ok()
                        .map(|id| ServerQuery::Mysql {
                            pool: pool.clone(),
                            id,
                        }),
                );
                mysql::execute_query_on_conn(&mut conn, sql, options).await
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(record, options.database.as_deref()).await?;
                let mut conn = postgres::acquire(&pool).await?;
                remember(postgres::backend_id(&mut conn).await.ok().map(|pid| {
                    ServerQuery::Postgres {
                        pool: pool.clone(),
                        pid,
                    }
                }));
                postgres::execute_query_on_conn(&mut conn, sql, options).await
            }
            // Oracle statements are not cancelled on the server yet; see docs/parity/ipc.md.
            EnginePool::Oracle(pool) => oracle::execute_query(pool, sql, options).await,
        }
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
            EnginePool::Oracle(_) => Err(oracle::create_database_unsupported()),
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
            EnginePool::Postgres {
                default_pool,
                db_pools,
            } => {
                let target_db = match target {
                    DbDropTarget::Table { database, .. } => Some(database.as_str()),
                    DbDropTarget::Database { .. } => None,
                };
                match target_db {
                    Some(db) => match Self::pg_pool_for_db(&record, Some(db)).await {
                        Ok(pool) => postgres::drop_object(&pool, target).await,
                        Err(err) => Err(err),
                    },
                    None => {
                        if let DbDropTarget::Database { database } = target {
                            let evicted = db_pools.lock().await.remove(database.trim());
                            if let Some(p) = evicted {
                                p.close().await;
                            }
                        }
                        postgres::drop_object(default_pool, target).await
                    }
                }
            }
            EnginePool::Oracle(pool) => oracle::drop_object(pool, target).await,
        };

        match res {
            Ok(result) => DbDropReply::Ok { ok: true, result },
            Err(err) => DbDropReply::Err {
                ok: false,
                error: DbErrorPayload::query_error(err.to_string()),
            },
        }
    }

    pub async fn insert_row(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
        values: &BTreeMap<String, Value>,
    ) -> LcResult<u64> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::insert_row(pool, database, table, values).await,
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::insert_row(&pool, table, values).await
            }
            EnginePool::Oracle(pool) => oracle::insert_row(pool, database, table, values).await,
        }
    }

    pub async fn update_row(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
        pk_values: &BTreeMap<String, Value>,
        updates: &BTreeMap<String, Value>,
    ) -> LcResult<u64> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => {
                mysql::update_row(pool, database, table, pk_values, updates).await
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::update_row(&pool, table, pk_values, updates).await
            }
            EnginePool::Oracle(pool) => {
                oracle::update_row(pool, database, table, pk_values, updates).await
            }
        }
    }

    pub async fn delete_rows(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
        pk_rows: &[BTreeMap<String, Value>],
    ) -> LcResult<u64> {
        let record = self.require_session(session_id)?;
        match &record.pool {
            EnginePool::Mysql(pool) => mysql::delete_rows(pool, database, table, pk_rows).await,
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, Some(database)).await?;
                postgres::delete_rows(&pool, table, pk_rows).await
            }
            EnginePool::Oracle(pool) => oracle::delete_rows(pool, database, table, pk_rows).await,
        }
    }

    pub async fn run_sql_script<F>(
        &self,
        session_id: &str,
        database: Option<&str>,
        sql: &str,
        cancel: CancellationToken,
        mut on_progress: F,
    ) -> LcResult<Option<usize>>
    where
        F: FnMut(usize, usize),
    {
        let record = self.require_session(session_id)?;
        let stmts = split_sql_statements(sql);
        let mut done = 0usize;

        match &record.pool {
            EnginePool::Mysql(pool) => {
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                if let Some(db) = database.map(str::trim).filter(|s| !s.is_empty()) {
                    let use_sql = format!("USE {}", quote_mysql_ident(db));
                    sqlx::query(&use_sql)
                        .execute(&mut *conn)
                        .await
                        .map_err(|e| LcError::Storage(e.to_string()))?;
                }
                for (line, stmt) in stmts {
                    if cancel.is_cancelled() {
                        return Ok(None);
                    }
                    let res = tokio::select! {
                        () = cancel.cancelled() => return Ok(None),
                        r = sqlx::query(&stmt).execute(&mut *conn) => r,
                    };
                    if let Err(err) = res {
                        return Err(LcError::Storage(format!("第 {line} 行执行失败: {err}")));
                    }
                    done += 1;
                    on_progress(done, line);
                }
            }
            EnginePool::Postgres { .. } => {
                let pool = Self::pg_pool_for_db(&record, database).await?;
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| LcError::Storage(e.to_string()))?;
                for (line, stmt) in stmts {
                    if cancel.is_cancelled() {
                        return Ok(None);
                    }
                    let res = tokio::select! {
                        () = cancel.cancelled() => return Ok(None),
                        r = sqlx::query(&stmt).execute(&mut *conn) => r,
                    };
                    if let Err(err) = res {
                        return Err(LcError::Storage(format!("第 {line} 行执行失败: {err}")));
                    }
                    done += 1;
                    on_progress(done, line);
                }
            }
            EnginePool::Oracle(pool) => {
                let pool = Arc::clone(pool);
                let db = database.map(str::to_owned);
                let conn =
                    oracle::run_blocking(move || oracle::acquire_script_conn(&pool, db.as_deref()))
                        .await?;
                let conn = Arc::new(Mutex::new(conn));
                for (line, raw_stmt) in stmts {
                    if cancel.is_cancelled() {
                        let c = Arc::clone(&conn);
                        let _ = oracle::run_blocking(move || {
                            if let Ok(guard) = c.lock() {
                                let _ = guard.rollback();
                            }
                            Ok(())
                        })
                        .await;
                        return Ok(None);
                    }
                    let stmt = oracle::strip_trailing_semicolon_for_oracle(&raw_stmt).to_owned();
                    if stmt.is_empty() {
                        continue;
                    }
                    let c = Arc::clone(&conn);
                    let res = oracle::run_blocking(move || {
                        let guard = c.lock().map_err(|_| {
                            LcError::Internal("oracle connection mutex poisoned".to_owned())
                        })?;
                        if let Err(err) = guard.execute(&stmt, &[]) {
                            let _ = guard.rollback();
                            return Err(LcError::Storage(format!("第 {line} 行执行失败: {err}")));
                        }
                        Ok(())
                    })
                    .await;
                    res?;
                    done += 1;
                    on_progress(done, line);
                }
                let c = Arc::clone(&conn);
                oracle::run_blocking(move || {
                    let guard = c.lock().map_err(|_| {
                        LcError::Internal("oracle connection mutex poisoned".to_owned())
                    })?;
                    guard.commit().map_err(|e| LcError::Storage(e.to_string()))
                })
                .await?;
            }
        }
        Ok(Some(done))
    }

    pub async fn export_table_csv(
        &self,
        session_id: &str,
        database: &str,
        table: &str,
        options: &DbBrowseOptions,
        out_path: &Path,
    ) -> LcResult<u64> {
        let mut file = std::fs::File::create(out_path)
            .map_err(|e| LcError::Storage(format!("创建导出文件失败: {e}")))?;
        let mut page = 1u64;
        let mut wrote_header = false;
        let mut rows_written = 0u64;
        loop {
            let res = self
                .browse_table(session_id, database, table, page, 500, options)
                .await?;
            if !wrote_header {
                let hdr = res
                    .columns
                    .iter()
                    .map(|c| csv_escape_field(c))
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(file, "{hdr}")
                    .map_err(|e| LcError::Storage(format!("写入导出文件失败: {e}")))?;
                wrote_header = true;
            }
            for row in &res.rows {
                let line = res
                    .columns
                    .iter()
                    .map(|col| match row.get(col) {
                        None | Some(Value::Null) => String::new(),
                        Some(Value::String(s)) => csv_escape_field(s),
                        Some(other) => csv_escape_field(&other.to_string()),
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(file, "{line}")
                    .map_err(|e| LcError::Storage(format!("写入导出文件失败: {e}")))?;
                rows_written = rows_written.saturating_add(1);
            }
            if !res.has_next || res.rows.is_empty() {
                break;
            }
            page = page.saturating_add(1);
        }
        Ok(rows_written)
    }

    pub async fn shutdown_all(&self) {
        if let Ok(mut queries) = self.active_queries.lock() {
            for (_, token) in queries.drain() {
                token.cancel();
            }
        }
        let tx_drained: Vec<Arc<AsyncMutex<TxConn>>> = {
            let mut map = self.tx_conns.lock().await;
            map.drain().map(|(_, (_, c))| c).collect()
        };
        for tx_arc in tx_drained {
            rollback_tx_arc(tx_arc).await;
        }
        let records: Vec<Arc<DbSessionRecord>> = self
            .sessions
            .lock()
            .ok()
            .map(|mut map| map.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for record in records {
            close_session_record(record).await;
        }
    }
}

fn csv_escape_field(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

async fn rollback_tx_conn(tx_conn: TxConn) {
    match tx_conn {
        TxConn::Mysql(mut conn) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
        }
        TxConn::Postgres(mut conn) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
        }
        TxConn::Oracle(conn) => {
            let _ = oracle::run_blocking(move || {
                if let Ok(guard) = conn.lock() {
                    let _ = guard.rollback();
                }
                Ok(())
            })
            .await;
        }
    }
}

async fn rollback_tx_arc(tx_arc: Arc<AsyncMutex<TxConn>>) {
    match Arc::try_unwrap(tx_arc) {
        Ok(mutex) => rollback_tx_conn(mutex.into_inner()).await,
        Err(shared) => {
            let mut guard = shared.lock().await;
            match &mut *guard {
                TxConn::Mysql(conn) => {
                    let _ = sqlx::query("ROLLBACK").execute(&mut **conn).await;
                }
                TxConn::Postgres(conn) => {
                    let _ = sqlx::query("ROLLBACK").execute(&mut **conn).await;
                }
                TxConn::Oracle(conn) => {
                    let conn = Arc::clone(conn);
                    let _ = oracle::run_blocking(move || {
                        if let Ok(guard) = conn.lock() {
                            let _ = guard.rollback();
                        }
                        Ok(())
                    })
                    .await;
                }
            }
        }
    }
}

async fn close_session_record(record: Arc<DbSessionRecord>) {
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
        EnginePool::Oracle(_) => {
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(tunnel) = &record.tunnel {
                    tunnel.close();
                }
                drop(record);
            })
            .await;
            return;
        }
    }
    if let Some(tunnel) = &record.tunnel {
        tunnel.close();
    }
}
