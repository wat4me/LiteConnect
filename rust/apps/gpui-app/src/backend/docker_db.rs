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
            let _ = docker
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
            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                "容器操作已完成：{}",
                action.as_str()
            )));
        });
    }

    pub fn start_docker_logs(
        &self,
        session_id: SessionId,
        container_id: String,
        container_name: String,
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
                    200,
                    true,
                    uuid::Uuid::new_v4().to_string(),
                    sink,
                )
                .await;
            if let Some(stream_id) = res.stream_id {
                let _ = tx.try_send(UiEvent::DockerLogStarted {
                    session_id,
                    container_name,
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
        container_name: String,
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
                    container_name,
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

    pub fn test_db_connection(&self, cfg: DbConnectionConfig) {
        let ssh = self.ssh.clone();
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let ssh_sid = if let Some(cid) = cfg
                .ssh_connection_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let snaps = ssh.list_snapshots().await.unwrap_or_default();
                let Some(found) = snaps.into_iter().find(|s| s.connection_id == cid) else {
                    let _ = tx.try_send(UiEvent::StatusNotice(
                        "请先连接所选 SSH 主机，再测试隧道数据库连接".to_owned(),
                    ));
                    return;
                };
                Some(found.session_id)
            } else {
                None
            };
            let res = db_mgr.test_connection(&cfg, ssh_sid).await;
            let msg = if res.ok {
                format!(
                    "数据库连接测试成功 · {} ({} ms)",
                    res.server_version.unwrap_or_default(),
                    res.latency_ms.unwrap_or(0)
                )
            } else {
                format!(
                    "数据库连接测试失败：{}",
                    res.error.unwrap_or_else(|| "未知错误".to_owned())
                )
            };
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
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
                let _ = tx.try_send(UiEvent::StatusNotice("未找到该数据库连接".to_owned()));
                return;
            };
            let Ok(cfg) = serde_json::from_value::<DbConnectionConfig>(val) else {
                let _ = tx.try_send(UiEvent::StatusNotice("数据库连接配置格式错误".to_owned()));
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
                    let _ = tx.try_send(UiEvent::StatusNotice(
                        "请先连接绑定的 SSH 主机，再通过隧道连接数据库".to_owned(),
                    ));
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
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("数据库连接失败: {err}")));
                }
            }
        });
    }

    pub fn load_db_tables(&self, session_id: String, database: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr.list_table_infos(&session_id, Some(&database)).await {
                Ok(tables) => {
                    let _ = tx.try_send(UiEvent::DbTablesLoaded { database, tables });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("读取表列表失败: {err}")));
                }
            }
        });
    }

    pub fn browse_db_table(&self, session_id: String, database: String, table: String, page: u64) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match db_mgr
                .browse_table(
                    &session_id,
                    &database,
                    &table,
                    page,
                    50,
                    &DbBrowseOptions::default(),
                )
                .await
            {
                Ok(result) => {
                    let _ = tx.try_send(UiEvent::DbBrowseLoaded {
                        database,
                        table,
                        result,
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("读取表数据失败: {err}")));
                }
            }
        });
    }

    pub fn load_db_table_structure(&self, session_id: String, database: String, table: String) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let columns = db_mgr
                .get_table_columns(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let ddl = db_mgr
                .get_create_table(&session_id, &database, &table)
                .await
                .unwrap_or_default();
            let _ = tx.try_send(UiEvent::DbStructureLoaded {
                database,
                table,
                columns,
                ddl,
            });
        });
    }

    pub fn run_db_query(&self, session_id: String, sql: String, database: Option<String>) {
        let db_mgr = self.db_manager.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let reply = db_mgr
                .query(
                    &session_id,
                    &sql,
                    &DbQueryOptions {
                        max_rows: Some(500),
                        timeout_ms: Some(30_000),
                        query_id: None,
                        database,
                    },
                )
                .await;
            let _ = tx.try_send(UiEvent::DbQueryFinished { reply });
        });
    }
}
