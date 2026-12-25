use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use eframe::egui;
use lc_docker::{DockerAvailability, DockerContainerAction, DockerContainerSummary, DockerService};
use lc_mcp::{McpServerHandle, McpServerStatus};
use lc_protocol::{
    Connection, Group, LcError, LcResult, SessionId, SessionSnapshot, SftpEntry, SshConnectRequest,
    TerminalEvent, TerminalSize, TransferEvent, TransferOptions,
};
use lc_ssh::{
    HostKeyStore, MonitorData, MonitorEventSink, MonitorService, SessionRegistry,
    TerminalEventSink, TransferEventSink, TransferTracker, diagnose_connection,
};
use lc_store::{AppDatabase, DB_FILE_NAME, ElectronCompatibleProtector, SecretProtector};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

/// Events delivered from background Tokio tasks back to the `egui` UI loop.
#[derive(Debug)]
pub enum UiEvent {
    SshConnected {
        title: String,
        snapshot: SessionSnapshot,
    },
    SshHostKeyRequired {
        pending: PendingHostKey,
    },
    SshConnectFailed {
        message: String,
    },
    TerminalBytes {
        session_id: SessionId,
        bytes: Vec<u8>,
    },
    TerminalClosed {
        session_id: SessionId,
        reason: String,
    },
    SftpEntries {
        session_id: SessionId,
        dir: String,
        entries: Vec<SftpEntry>,
    },
    SftpError {
        message: String,
    },
    TransferUpdate {
        event: TransferEvent,
    },
    DockerLoaded {
        session_id: SessionId,
        availability: DockerAvailability,
        containers: Vec<DockerContainerSummary>,
    },
    MonitorSample {
        connection_id: String,
        data: MonitorData,
    },
    McpStatusUpdated(McpServerStatus),
    StatusNotice(String),
}

#[derive(Debug, Clone)]
pub struct PendingHostKey {
    pub connection_id: Option<String>,
    pub adhoc_request: Option<SshConnectRequest>,
    pub title: String,
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
    pub existing_fingerprint: Option<String>,
}

#[derive(Debug)]
struct SqliteHostKeyStore {
    db: Arc<Mutex<AppDatabase>>,
}

impl HostKeyStore for SqliteHostKeyStore {
    fn lookup_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        db.get_known_host_fingerprint(host, port)
    }
}

#[derive(Debug)]
struct NativeTerminalSink {
    tx: mpsc::UnboundedSender<UiEvent>,
    ctx: egui::Context,
}

impl TerminalEventSink for NativeTerminalSink {
    fn send(&self, event: TerminalEvent) -> bool {
        let mapped = match event {
            TerminalEvent::Data {
                session_id,
                data_b64,
            } => {
                let Ok(bytes) = BASE64.decode(data_b64) else {
                    return true;
                };
                UiEvent::TerminalBytes { session_id, bytes }
            }
            TerminalEvent::Closed { session_id, reason } => UiEvent::TerminalClosed {
                session_id,
                reason: reason.unwrap_or_else(|| "closed".to_owned()),
            },
            TerminalEvent::ExitStatus { .. } | TerminalEvent::StateChanged { .. } => return true,
        };
        let ok = self.tx.send(mapped).is_ok();
        if ok {
            self.ctx.request_repaint();
        }
        ok
    }
}

#[derive(Debug)]
struct NativeTransferSink {
    tx: mpsc::UnboundedSender<UiEvent>,
    ctx: egui::Context,
}

impl TransferEventSink for NativeTransferSink {
    fn send(&self, event: TransferEvent) {
        let _ = self.tx.send(UiEvent::TransferUpdate { event });
        self.ctx.request_repaint();
    }
}

#[derive(Debug)]
struct NativeMonitorSink {
    connection_id: String,
    tx: mpsc::UnboundedSender<UiEvent>,
    ctx: egui::Context,
}

impl MonitorEventSink for NativeMonitorSink {
    fn send(&self, data: MonitorData) -> bool {
        let ok = self
            .tx
            .send(UiEvent::MonitorSample {
                connection_id: self.connection_id.clone(),
                data,
            })
            .is_ok();
        if ok {
            self.ctx.request_repaint();
        }
        ok
    }
}

/// Pure-Rust backend runtime shared across the native GPU UI.
pub struct NativeBackend {
    pub rt: Runtime,
    pub db_path: PathBuf,
    pub db: Arc<Mutex<AppDatabase>>,
    pub secrets: Arc<dyn SecretProtector>,
    pub host_keys: Arc<dyn HostKeyStore>,
    pub ssh: SessionRegistry,
    pub docker: DockerService,
    pub monitor: MonitorService,
    pub transfers: TransferTracker,
    pub mcp_server: Arc<Mutex<Option<McpServerHandle>>>,
    pub ui_tx: mpsc::UnboundedSender<UiEvent>,
    pub ui_rx: mpsc::UnboundedReceiver<UiEvent>,
    sys: System,
}

impl NativeBackend {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let rt = Runtime::new()?;
        let data_dir = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("com.liteconnect.rust-exp");
        let db_path = data_dir.join(DB_FILE_NAME);
        let db = Arc::new(Mutex::new(AppDatabase::open(&db_path)?));

        let secrets: Arc<dyn SecretProtector> = build_secret_protector();
        let host_keys: Arc<dyn HostKeyStore> = Arc::new(SqliteHostKeyStore {
            db: Arc::clone(&db),
        });
        let ssh = rt.block_on(async { SessionRegistry::spawn() });
        let docker = DockerService::new(ssh.clone());
        let monitor = MonitorService::new(ssh.clone());
        let transfers = TransferTracker::new();
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();

        Ok(Self {
            rt,
            db_path,
            db,
            secrets,
            host_keys,
            ssh,
            docker,
            monitor,
            transfers,
            mcp_server: Arc::new(Mutex::new(None)),
            ui_tx,
            ui_rx,
            sys: System::new(),
        })
    }

    /// Samples this single native process's exact OS `WorkingSet` memory in bytes.
    pub fn sample_self_memory_bytes(&mut self) -> u64 {
        let pid = Pid::from_u32(std::process::id());
        let refresh = ProcessRefreshKind::nothing().with_memory();
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh);
        self.sys.process(pid).map_or(0, sysinfo::Process::memory)
    }

    pub fn list_connections(&self) -> Vec<Connection> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_connections_redacted().ok())
            .unwrap_or_default()
    }

    pub fn list_groups(&self) -> Vec<Group> {
        self.db
            .lock()
            .ok()
            .and_then(|db| db.list_groups().ok())
            .unwrap_or_default()
    }

    pub fn save_connection(&self, conn: &Connection) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.save_connection_sealed(conn, self.secrets.as_ref())
    }

    pub fn toggle_pin(&self, conn: &Connection) -> LcResult<()> {
        let mut next = conn.clone();
        next.pinned = Some(!conn.pinned.unwrap_or(false));
        next.profile.password.clear();
        self.save_connection(&next)
    }

    pub fn delete_connection(&self, id: &str) -> LcResult<bool> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        db.delete_connection(id)
    }

    pub fn trust_host_key(&self, host: &str, port: u16, fingerprint: &str) -> LcResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
        let _ = db.trust_known_host(host, port, fingerprint)?;
        Ok(())
    }

    pub fn test_saved_connection(&self, connection_id: String, ctx: egui::Context) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let conn = {
                let guard = db.lock().ok();
                guard.and_then(|d| {
                    d.get_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(conn) = conn else {
                let _ = tx.send(UiEvent::StatusNotice(
                    "测试失败：找不到连接或解密失败".to_owned(),
                ));
                ctx.request_repaint();
                return;
            };
            let req = SshConnectRequest {
                connection_id: Some(conn.profile.id.clone()),
                host: conn.profile.host,
                port: conn.profile.port,
                username: conn.profile.username,
                password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
                private_key: conn.profile.private_key,
                passphrase: None,
                cols: 80,
                rows: 24,
                keepalive_interval_secs: Some(0),
                connect_timeout_secs: Some(10),
            };
            let res = diagnose_connection(&req, host_keys).await;
            let msg = if res.ok {
                format!(
                    "测试成功 · {} (总耗时 {} ms / TCP {} ms)",
                    conn.profile.name,
                    res.total_latency.unwrap_or(0),
                    res.tcp_latency.unwrap_or(0)
                )
            } else {
                format!(
                    "测试失败 ({})：{}",
                    res.stage.unwrap_or_else(|| "ssh".to_owned()),
                    res.error.unwrap_or_else(|| "unknown error".to_owned())
                )
            };
            let _ = tx.send(UiEvent::StatusNotice(msg));
            ctx.request_repaint();
        });
    }

    pub fn connect_saved(&self, connection_id: String, cols: u32, rows: u32, ctx: egui::Context) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let ssh = self.ssh.clone();
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();

        self.rt.spawn(async move {
            let conn = {
                let guard = db.lock().ok();
                guard.and_then(|d| {
                    d.get_connection_unsealed(&connection_id, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            };
            let Some(conn) = conn else {
                let _ = tx.send(UiEvent::SshConnectFailed {
                    message: format!("无法加载连接 `{connection_id}`（可能解密失败）"),
                });
                ctx.request_repaint();
                return;
            };
            let title = conn.profile.name.clone();
            let req = SshConnectRequest {
                connection_id: Some(conn.profile.id.clone()),
                host: conn.profile.host,
                port: conn.profile.port,
                username: conn.profile.username,
                password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
                private_key: conn.profile.private_key,
                passphrase: None,
                cols,
                rows,
                keepalive_interval_secs: conn.profile.keepalive_interval.map(u64::from),
                connect_timeout_secs: Some(15),
            };
            run_connect(
                ssh,
                host_keys,
                tx,
                ctx,
                req,
                title,
                Some(connection_id),
                None,
            )
            .await;
        });
    }

    pub fn connect_adhoc(&self, req: SshConnectRequest, title: String, ctx: egui::Context) {
        let ssh = self.ssh.clone();
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let retry_req = req.clone();
            run_connect(ssh, host_keys, tx, ctx, req, title, None, Some(retry_req)).await;
        });
    }

    pub fn write_ssh(&self, session_id: SessionId, bytes: Bytes) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.write_input(session_id, bytes).await;
        });
    }

    pub fn resize_ssh(&self, session_id: SessionId, cols: u32, rows: u32) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.resize(session_id, TerminalSize { cols, rows }).await;
        });
    }

    pub fn close_ssh(&self, session_id: SessionId) {
        let ssh = self.ssh.clone();
        self.rt.spawn(async move {
            let _ = ssh.close(session_id).await;
        });
    }

    pub fn load_sftp_dir(&self, session_id: SessionId, path: String, ctx: egui::Context) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    let resolved = if path.trim().is_empty() {
                        sftp.realpath(".").await.unwrap_or_else(|_| "/".to_owned())
                    } else {
                        path
                    };
                    match sftp.list_dir(&resolved).await {
                        Ok(entries) => {
                            let _ = tx.send(UiEvent::SftpEntries {
                                session_id,
                                dir: resolved,
                                entries,
                            });
                        }
                        Err(err) => {
                            let _ = tx.send(UiEvent::SftpError {
                                message: err.to_string(),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn download_sftp_file(
        &self,
        session_id: SessionId,
        remote_path: String,
        ctx: egui::Context,
    ) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let download_dir = dirs::download_dir().unwrap_or_else(|| PathBuf::from("."));
        let file_name = remote_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin")
            .to_owned();
        let dest = download_dir.join(&file_name);
        let transfer_id = format!("native-{}", uuid::Uuid::new_v4());

        self.rt.spawn(async move {
            let (cancel, _guard) = transfers.register(transfer_id.clone());
            let sink: Arc<dyn TransferEventSink> = Arc::new(NativeTransferSink {
                tx: tx.clone(),
                ctx: ctx.clone(),
            });
            match ssh.open_sftp(session_id).await {
                Ok(sftp) => {
                    let _ = sftp
                        .pipelined_download(
                            &transfer_id,
                            &remote_path,
                            &dest,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await;
                    let _ = tx.send(UiEvent::StatusNotice(format!(
                        "已保存到 {}",
                        dest.display()
                    )));
                }
                Err(err) => {
                    let _ = tx.send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn load_docker(&self, session_id: SessionId, ctx: egui::Context) {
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
            let _ = tx.send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
            ctx.request_repaint();
        });
    }

    pub fn docker_action(
        &self,
        session_id: SessionId,
        container_id: String,
        action: DockerContainerAction,
        ctx: egui::Context,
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
            let _ = tx.send(UiEvent::DockerLoaded {
                session_id,
                availability,
                containers,
            });
            let _ = tx.send(UiEvent::StatusNotice(format!(
                "Docker {} 操作完成 ({container_id})",
                action.as_str()
            )));
            ctx.request_repaint();
        });
    }

    pub fn start_monitor(&self, connection_id: String, session_id: SessionId, ctx: egui::Context) {
        let sink: Arc<dyn MonitorEventSink> = Arc::new(NativeMonitorSink {
            connection_id: connection_id.clone(),
            tx: self.ui_tx.clone(),
            ctx,
        });
        let monitor = self.monitor.clone();
        self.rt.spawn(async move {
            monitor.start(connection_id, session_id, 3000, sink);
        });
    }

    pub fn stop_monitor(&self, connection_id: &str) {
        self.monitor.stop(connection_id);
    }

    pub fn toggle_mcp(&self, enable: bool, port: u16, ctx: egui::Context) {
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if !enable {
                if let Ok(mut guard) = holder.lock()
                    && let Some(h) = guard.take()
                {
                    h.stop();
                }
                let _ = tx.send(UiEvent::McpStatusUpdated(McpServerStatus {
                    running: false,
                    url: String::new(),
                    port,
                    token: String::new(),
                }));
                ctx.request_repaint();
                return;
            }
            match lc_mcp::start_mcp_server(port, None, ssh).await {
                Ok(handle) => {
                    let status = handle.status();
                    if let Ok(mut guard) = holder.lock() {
                        *guard = Some(handle);
                    }
                    let _ = tx.send(UiEvent::McpStatusUpdated(status));
                }
                Err(err) => {
                    let _ = tx.send(UiEvent::StatusNotice(format!("启动 MCP 失败: {err}")));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.mcp_server.lock()
            && let Some(h) = guard.take()
        {
            h.stop();
        }
        self.monitor.shutdown_all();
        self.docker.shutdown_all();
        let ssh = self.ssh.clone();
        let _ = self.rt.block_on(async move { ssh.shutdown_all().await });
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_connect(
    ssh: SessionRegistry,
    host_keys: Arc<dyn HostKeyStore>,
    tx: mpsc::UnboundedSender<UiEvent>,
    ctx: egui::Context,
    req: SshConnectRequest,
    title: String,
    connection_id: Option<String>,
    adhoc_retry: Option<SshConnectRequest>,
) {
    let sink: Arc<dyn TerminalEventSink> = Arc::new(NativeTerminalSink {
        tx: tx.clone(),
        ctx: ctx.clone(),
    });
    match ssh.open_ssh_session(req, host_keys, sink).await {
        Ok(snapshot) => {
            let _ = tx.send(UiEvent::SshConnected { title, snapshot });
        }
        Err(LcError::HostKeyUnknown {
            host,
            port,
            fingerprint,
        }) => {
            let _ = tx.send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    connection_id,
                    adhoc_request: adhoc_retry,
                    title,
                    host,
                    port,
                    fingerprint,
                    existing_fingerprint: None,
                },
            });
        }
        Err(LcError::HostKeyMismatch {
            host,
            port,
            expected_fingerprint,
            actual_fingerprint,
        }) => {
            let _ = tx.send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    connection_id,
                    adhoc_request: adhoc_retry,
                    title,
                    host,
                    port,
                    fingerprint: actual_fingerprint,
                    existing_fingerprint: Some(expected_fingerprint),
                },
            });
        }
        Err(err) => {
            let _ = tx.send(UiEvent::SshConnectFailed {
                message: err.to_string(),
            });
        }
    }
    ctx.request_repaint();
}

fn build_secret_protector() -> Arc<dyn SecretProtector> {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let electron_local_state = PathBuf::from(appdata)
            .join("lite-connect")
            .join("Local State");
        if electron_local_state.exists() {
            return Arc::new(ElectronCompatibleProtector::with_electron_local_state(
                electron_local_state,
            ));
        }
    }
    Arc::new(ElectronCompatibleProtector::new())
}
