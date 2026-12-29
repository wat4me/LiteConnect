use super::{GpuiBackend, GpuiDockerExecSink, GpuiDockerLogSink, UiEvent};
use bytes::Bytes;
use lc_db::{DbBrowseOptions, DbConnectionConfig, DbQueryOptions};
use lc_docker::{
    DockerAvailability, DockerContainerAction, DockerExecShell, DockerExecSink, DockerLogSink,
};
use lc_protocol::{SessionId, TerminalSize};
use std::sync::Arc;

impl GpuiBackend {
    // --- Docker (List, Actions, Live Logs, Interactive Exec Terminal) ---

    pub fn load_docker(&self, session_id: SessionId) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let availability = docker.probe(&session_id).await;
            let containers = if matches!(availability, DockerAvailability::Available { .. }) {
                docker
                    .list_containers(&session_id)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let _ = tx.try_send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
        });
    }

    pub fn docker_action(
        &self,
        session_id: SessionId,
        container_id: String,
        action: DockerContainerAction,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let action_res = docker
                .container_action(&session_id, &container_id, action)
                .await;
            let availability = docker.probe(&session_id).await;
            let containers = docker
                .list_containers(&session_id)
                .await
                .unwrap_or_default();
            let _ = tx.try_send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
            match action_res {
                lc_docker::DockerContainerActionIpcResponse::Ok { .. } => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!(
                        "容器操作已完成：{}",
                        action.as_str()
                    )));
                }
                lc_docker::DockerContainerActionIpcResponse::Err { code, .. } => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!(
                        "容器操作失败 ({}): {code}",
                        action.as_str()
                    )));
                }
            }
        });
    }

    pub fn inspect_docker_container(&self, session_id: SessionId, container_id: String) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = docker
                .inspect_container(&session_id, &container_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.try_send(UiEvent::DockerInspected {
                session_id,
                container_id,
                result,
            });
        });
    }

    pub fn start_docker_logs(
        &self,
        session_id: SessionId,
        container_id: String,
        tail: u32,
        follow: bool,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let sink: Arc<dyn DockerLogSink> = Arc::new(GpuiDockerLogSink {
                session_id: session_id.clone(),
                tx: tx.clone(),
            });
            let res = docker
                .start_container_logs(
                    &session_id,
                    &container_id,
                    tail,
                    follow,
                    uuid::Uuid::new_v4().to_string(),
                    sink,
                )
                .await;
            if let Some(stream_id) = res.stream_id {
                let _ = tx.try_send(UiEvent::DockerLogStarted {
                    session_id,
                    container_id,
                    stream_id,
                });
            } else {
                let _ = tx.try_send(UiEvent::StatusNotice("无法打开容器日志流".to_owned()));
            }
        });
    }

    pub fn stop_docker_logs(&self, stream_id: &str) {
        self.docker.stop_container_logs(stream_id);
    }

    pub fn start_docker_exec(
        &self,
        session_id: SessionId,
        container_id: String,
        shell: DockerExecShell,
    ) {
        let docker = self.docker.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let sink: Arc<dyn DockerExecSink> = Arc::new(GpuiDockerExecSink {
                session_id: session_id.clone(),
                tx: tx.clone(),
            });
            let res = docker
                .start_container_exec(
                    &session_id,
                    &container_id,
                    shell,
                    uuid::Uuid::new_v4().to_string(),
                    TerminalSize {
                        cols: 110,
                        rows: 30,
                    },
                    sink,
                )
                .await;
            if let Some(terminal_id) = res.terminal_id {
                let _ = tx.try_send(UiEvent::DockerExecStarted {
                    session_id,
                    container_id,
                    terminal_id,
                });
            } else {
                let _ = tx.try_send(UiEvent::StatusNotice("无法进入容器终端".to_owned()));
            }
        });
    }

    pub fn write_docker_exec(&self, terminal_id: String, bytes: Bytes) {
        let docker = self.docker.clone();
        self.rt.spawn(async move {
            let _ = docker.write_container_exec(&terminal_id, bytes).await;
        });
    }

    pub fn resize_docker_exec(&self, terminal_id: String, cols: u32, rows: u32) {
        let docker = self.docker.clone();
        self.rt.spawn(async move {
            let _ = docker
                .resize_container_exec(&terminal_id, TerminalSize { cols, rows })
                .await;
        });
    }

    pub fn stop_docker_exec(&self, terminal_id: &str) {
        self.docker.stop_container_exec(terminal_id);
    }

    // --- Database ---

    pub fn test_db_connection(&self, mut cfg: DbConnectionConfig) {
        let db_store = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let ssh = self.ssh.clone();
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if cfg.password.is_empty() && !cfg.id.trim().is_empty() {
                let saved_pw = db_store.lock().ok().and_then(|d| {
                    d.get_db_connection_unsealed(&cfg.id, secrets.as_ref())
                        .ok()
                        .flatten()
                        .and_then(|v| {
                            v.get("password")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_owned)
                        })
                });
                if let Some(pw) = saved_pw {
                    cfg.password = pw;
                }
            }
            let ssh_sid = if let Some(cid) = cfg
                .ssh_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let snaps = ssh.list_snapshots().await.unwrap_or_default();
                let Some(found) = snaps.into_iter().find(|s| s.connection_id == cid) else {
                    let _ = tx.try_send(UiEvent::DbTestResult {
                        ok: false,
                        message: "请先连接所选 SSH 主机，再测试隧道数据库连接".to_owned(),
                    });
                    return;
                };
                Some(found.session_id)
            } else {
                None
            };
            let res = db_mgr.test_connection(&cfg, ssh_sid).await;
            let (ok, message) = if res.ok {
                (
                    true,
                    format!(
                        "连接成功 · {} ({} ms)",
                        res.server_version.unwrap_or_default(),
                        res.latency_ms.unwrap_or(0)
                    ),
                )
            } else {
                (
                    false,
                    format!(
                        "连接失败：{}",
                        res.error.unwrap_or_else(|| "未知错误".to_owned())
                    ),
                )
            };
            let _ = tx.try_send(UiEvent::DbTestResult { ok, message });
        });
    }

    pub fn connect_db(&self, connection_id: String) {
        let db_store = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let ssh = self.ssh.clone();
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();

        self.rt.spawn(async move {
            let raw = {
                let guard = db_store.lock().ok();
                guard.and_then(|d| {
                    d.get_db_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(val) = raw else {
                let _ = tx.try_send(UiEvent::DbConnectFailed {
                    connection_id,
                    message: "未找到该数据库连接".to_owned(),
                });
                return;
            };
            let Ok(cfg) = serde_json::from_value::<DbConnectionConfig>(val) else {
                let _ = tx.try_send(UiEvent::DbConnectFailed {
                    connection_id,
                    message: "数据库连接配置格式错误".to_owned(),
                });
                return;
            };

            let ssh_sid = if let Some(cid) = cfg
                .ssh_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let snaps = ssh.list_snapshots().await.unwrap_or_default();
                if let Some(s) = snaps.into_iter().find(|s| s.connection_id == cid) {
                    Some(s.session_id)
                } else {
                    let _ = tx.try_send(UiEvent::DbConnectFailed {
                        connection_id,
                        message: "请先连接绑定的 SSH 主机，再通过隧道连接数据库".to_owned(),
                    });
                    return;
                }
            } else {
                None
            };

            match db_mgr.connect(cfg, ssh_sid).await {
                Ok(session) => {
                    let databases = db_mgr
                        .list_databases(&session.session_id)
                        .await
                        .unwrap_or_default();
                    let _ = tx.try_send(UiEvent::DbConnected { session, databases });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbConnectFailed {
                        connection_id,
                        message: format!("数据库连接失败: {err}"),
                    });
                }
            }
        });
    }

    pub fn disconnect_db(&self, session_id: String) {
        let db_mgr = self.db_manager.clone();
        self.rt.spawn(async move {
            db_mgr.disconnect(&session_id).await;
        });
    }

    pub fn refresh_db_databases(&self, connection_id: String, session_id: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.list_databases(&session_id).await {
                Ok(databases) => {
                    let _ = tx.try_send(UiEvent::DbDatabasesLoaded {
                        connection_id,
                        databases,
                    });
                }
                Err(err) => {
                    let _ =
                        tx.try_send(UiEvent::StatusNotice(format!("刷新数据库列表失败: {err}")));
                }
            }
        });
    }

    pub fn load_db_tables(&self, connection_id: String, session_id: String, database: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.list_table_infos(&session_id, Some(&database)).await {
                Ok(tables) => {
                    let _ = tx.try_send(UiEvent::DbTablesLoaded {
                        connection_id,
                        database,
                        tables,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbTablesLoaded {
                        connection_id,
                        database,
                        tables: Vec::new(),
                    });
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("读取表列表失败: {err}")));
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn browse_db_table(
        &self,
        tab_id: String,
        session_id: String,
        database: String,
        table: String,
        page: u64,
        page_size: u64,
        options: DbBrowseOptions,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .browse_table(&session_id, &database, &table, page, page_size, &options)
                .await
            {
                Ok(result) => {
                    let _ = tx.try_send(UiEvent::DbBrowseLoaded { tab_id, result });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbBrowseFailed {
                        tab_id,
                        error: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn load_db_table_structure(
        &self,
        tab_id: String,
        session_id: String,
        database: String,
        table: String,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let columns = db_mgr
                .get_table_columns(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let indexes = db_mgr
                .get_table_indexes(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let ddl = db_mgr
                .get_create_table(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let _ = tx.try_send(UiEvent::DbStructureLoaded {
                tab_id,
                columns,
                indexes,
                ddl,
            });
        });
    }

    pub fn run_db_query(
        &self,
        tab_id: String,
        session_id: String,
        sql: String,
        options: DbQueryOptions,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        let database = options.database.clone();
        let query_id = options.query_id.clone();
        self.rt.spawn(async move {
            let reply = db_mgr.query(&session_id, &sql, &options).await;
            let _ = tx.try_send(UiEvent::DbQueryFinished {
                tab_id,
                query_id,
                sql,
                database,
                reply,
            });
        });
    }

    pub fn cancel_db_query(&self, query_id: &str) {
        let _ = self.db_manager.cancel_query(query_id);
    }

    pub fn begin_db_tx(&self, tab_id: String, session_id: String, database: Option<String>) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .begin_transaction(&session_id, &tab_id, database.as_deref())
                .await
            {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: true,
                        error: None,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: false,
                        error: Some(err.to_string()),
                    });
                }
            }
        });
    }

    pub fn commit_db_tx(&self, tab_id: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.commit_transaction(&tab_id).await {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: false,
                        error: None,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: false,
                        error: Some(err.to_string()),
                    });
                }
            }
        });
    }

    pub fn rollback_db_tx(&self, tab_id: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.rollback_transaction(&tab_id).await {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: false,
                        error: None,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbTxChanged {
                        tab_id,
                        in_transaction: false,
                        error: Some(err.to_string()),
                    });
                }
            }
        });
    }

    pub fn insert_db_row(
        &self,
        tab_id: String,
        session_id: String,
        database: String,
        table: String,
        values: std::collections::BTreeMap<String, serde_json::Value>,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .insert_row(&session_id, &database, &table, &values)
                .await
            {
                Ok(n) => {
                    let _ = tx.try_send(UiEvent::DbRowMutated {
                        tab_id,
                        summary: format!("已插入 {n} 行"),
                        error: None,
                        reload: true,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbRowMutated {
                        tab_id,
                        summary: String::new(),
                        error: Some(err.to_string()),
                        reload: false,
                    });
                }
            }
        });
    }

    pub fn update_db_rows(
        &self,
        tab_id: String,
        session_id: String,
        database: String,
        table: String,
        changes: Vec<(
            std::collections::BTreeMap<String, serde_json::Value>,
            std::collections::BTreeMap<String, serde_json::Value>,
        )>,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let mut updated = 0u64;
            for (pk, updates) in &changes {
                match db_mgr
                    .update_row(&session_id, &database, &table, pk, updates)
                    .await
                {
                    Ok(n) => updated = updated.saturating_add(n),
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::DbRowMutated {
                            tab_id,
                            summary: String::new(),
                            error: Some(format!("已更新 {updated} 行后失败: {err}")),
                            reload: updated > 0,
                        });
                        return;
                    }
                }
            }
            let _ = tx.try_send(UiEvent::DbRowMutated {
                tab_id,
                summary: format!("已保存 {updated} 行修改"),
                error: None,
                reload: true,
            });
        });
    }

    pub fn delete_db_rows(
        &self,
        tab_id: String,
        session_id: String,
        database: String,
        table: String,
        pk_rows: Vec<std::collections::BTreeMap<String, serde_json::Value>>,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .delete_rows(&session_id, &database, &table, &pk_rows)
                .await
            {
                Ok(n) => {
                    let _ = tx.try_send(UiEvent::DbRowMutated {
                        tab_id,
                        summary: format!("已删除 {n} 行"),
                        error: None,
                        reload: true,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbRowMutated {
                        tab_id,
                        summary: String::new(),
                        error: Some(err.to_string()),
                        reload: false,
                    });
                }
            }
        });
    }

    pub fn create_db_database(&self, connection_id: String, session_id: String, name: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.create_database(&session_id, &name).await {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::DbObjectMutated {
                        connection_id,
                        reload_databases: true,
                        reload_tables_db: None,
                        message: format!("已创建数据库 {name}"),
                        is_error: false,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbObjectMutated {
                        connection_id,
                        reload_databases: false,
                        reload_tables_db: None,
                        message: format!("创建数据库失败: {err}"),
                        is_error: true,
                    });
                }
            }
        });
    }

    pub fn drop_db_object(
        &self,
        connection_id: String,
        session_id: String,
        target: lc_db::DbDropTarget,
        label: String,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        let is_db = matches!(target, lc_db::DbDropTarget::Database { .. });
        let tbl_db = match &target {
            lc_db::DbDropTarget::Table { database, .. } => Some(database.clone()),
            lc_db::DbDropTarget::Database { .. } => None,
        };
        self.rt.spawn(async move {
            match db_mgr.drop_object(&session_id, &target).await {
                lc_db::DbDropReply::Ok { .. } => {
                    let _ = tx.try_send(UiEvent::DbObjectMutated {
                        connection_id,
                        reload_databases: is_db,
                        reload_tables_db: tbl_db,
                        message: format!("已删除 {label}"),
                        is_error: false,
                    });
                }
                lc_db::DbDropReply::Err { error, .. } => {
                    let _ = tx.try_send(UiEvent::DbObjectMutated {
                        connection_id,
                        reload_databases: false,
                        reload_tables_db: None,
                        message: format!("删除 {label} 失败: {}", error.message),
                        is_error: true,
                    });
                }
            }
        });
    }

    pub fn run_sql_script_file(
        &self,
        session_id: String,
        database: Option<String>,
        path: std::path::PathBuf,
    ) -> String {
        let job_id = uuid::Uuid::new_v4().to_string();
        let cancel = tokio_util::sync::CancellationToken::new();
        if let Ok(mut map) = self.db_script_cancels.lock() {
            map.insert(job_id.clone(), cancel.clone());
        }
        let db_mgr = self.db_manager.clone();
        let cancels = Arc::clone(&self.db_script_cancels);
        let tx = self.ui_tx.clone();
        let job_out = job_id.clone();
        let name = path.file_name().map_or_else(
            || "script.sql".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.rt.spawn(async move {
            let sql = match tokio::fs::read_to_string(&path).await {
                Ok(s) => s,
                Err(err) => {
                    if let Ok(mut map) = cancels.lock() {
                        map.remove(&job_out);
                    }
                    let _ = tx.try_send(UiEvent::DbScriptStatus {
                        job_id: job_out,
                        state: "failed".to_owned(),
                        text: format!("读取 SQL 文件 {name} 失败: {err}"),
                    });
                    return;
                }
            };
            let _ = tx.try_send(UiEvent::DbScriptStatus {
                job_id: job_out.clone(),
                state: "running".to_owned(),
                text: format!("正在执行 SQL 脚本 {name}…"),
            });
            let tx_prog = tx.clone();
            let job_prog = job_out.clone();
            let name_prog = name.clone();
            let res = db_mgr
                .run_sql_script(
                    &session_id,
                    database.as_deref(),
                    &sql,
                    cancel,
                    move |done, line| {
                        if done == 1 || done % 20 == 0 {
                            let _ = tx_prog.try_send(UiEvent::DbScriptStatus {
                                job_id: job_prog.clone(),
                                state: "running".to_owned(),
                                text: format!(
                                    "执行中 {name_prog} · 已完成 {done} 条（第 {line} 行）"
                                ),
                            });
                        }
                    },
                )
                .await;
            if let Ok(mut map) = cancels.lock() {
                map.remove(&job_out);
            }
            match res {
                Ok(Some(total)) => {
                    let _ = tx.try_send(UiEvent::DbScriptStatus {
                        job_id: job_out,
                        state: "completed".to_owned(),
                        text: format!("SQL 脚本 {name} 执行完成 · 共 {total} 条语句"),
                    });
                }
                Ok(None) => {
                    let _ = tx.try_send(UiEvent::DbScriptStatus {
                        job_id: job_out,
                        state: "cancelled".to_owned(),
                        text: format!("已取消执行 SQL 脚本 {name}"),
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbScriptStatus {
                        job_id: job_out,
                        state: "failed".to_owned(),
                        text: format!("SQL 脚本 {name} 失败: {err}"),
                    });
                }
            }
        });
        job_id
    }

    pub fn cancel_sql_script(&self, job_id: &str) {
        if let Ok(map) = self.db_script_cancels.lock()
            && let Some(tok) = map.get(job_id)
        {
            tok.cancel();
        }
    }

    pub fn export_table_all_csv(
        &self,
        session_id: String,
        database: String,
        table: String,
        options: DbBrowseOptions,
        out_path: std::path::PathBuf,
    ) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .export_table_csv(&session_id, &database, &table, &options, &out_path)
                .await
            {
                Ok(rows) => {
                    let _ = tx.try_send(UiEvent::DbExportFinished {
                        message: format!("已导出 {table} · {rows} 行到 {}", out_path.display()),
                        is_error: false,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::DbExportFinished {
                        message: format!("导出失败: {err}"),
                        is_error: true,
                    });
                }
            }
        });
    }
}
