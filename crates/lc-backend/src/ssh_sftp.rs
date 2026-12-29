use super::{
    GpuiBackend, GpuiMonitorSink, GpuiTerminalSink, GpuiTransferSink, PendingHostKey,
    SftpLoadSource, UiEvent, settings::ConflictStrategy,
};
use bytes::Bytes;
use lc_protocol::{
    LcError, SessionId, SftpEntry, SshConnectRequest, TerminalSize, TransferOptions,
};
use lc_ssh::{
    HostKeyStore, MonitorEventSink, SessionRegistry, SftpClient, TerminalEventSink,
    TransferEventSink, diagnose_connection,
};
use std::path::PathBuf;
use std::sync::Arc;

impl GpuiBackend {
    // --- SSH Connections & Terminal ---

    pub fn exec_batch_command(&self, targets: Vec<(SessionId, String)>, command: &str) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        for (sid, host_title) in targets {
            let ssh = ssh.clone();
            let tx = tx.clone();
            let cmd = command.to_owned();
            self.rt.spawn(async move {
                match ssh
                    .exec_command(sid, &cmd, std::time::Duration::from_secs(30))
                    .await
                {
                    Ok(res) => {
                        let out = String::from_utf8_lossy(&res.stdout).into_owned();
                        let err = String::from_utf8_lossy(&res.stderr).into_owned();
                        let combined = if err.trim().is_empty() {
                            out
                        } else if out.trim().is_empty() {
                            err
                        } else {
                            format!("{}\n{}", out.trim_end(), err.trim_end())
                        };
                        let _ = tx.try_send(UiEvent::BatchCommandResult {
                            host_title,
                            exit_code: res.exit_code,
                            output: combined,
                            ok: res.exit_code.unwrap_or(0) == 0,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::BatchCommandResult {
                            host_title,
                            exit_code: None,
                            output: err.to_string(),
                            ok: false,
                        });
                    }
                }
            });
        }
    }

    pub fn test_connection_params(&self, mut req: SshConnectRequest, label: String) {
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            if let Some(cid) = req.connection_id.as_deref()
                && req.password.as_deref().is_none_or(str::is_empty)
                && req.private_key.as_deref().is_none_or(str::is_empty)
                && let Some(conn) = db.lock().ok().and_then(|d| {
                    d.get_connection_unsealed(cid, secrets.as_ref())
                        .ok()
                        .flatten()
                })
            {
                if !conn.profile.password.is_empty() {
                    req.password = Some(conn.profile.password);
                }
                if req.private_key.is_none() {
                    req.private_key = conn.profile.private_key;
                }
            }
            let res = diagnose_connection(&req, host_keys).await;
            let msg = if res.ok {
                format!(
                    "连接测试成功 · {label} ({} ms / TCP {} ms)",
                    res.total_latency.unwrap_or(0),
                    res.tcp_latency.unwrap_or(0)
                )
            } else {
                format!(
                    "连接测试失败 ({})：{}",
                    res.stage.unwrap_or_else(|| "ssh".to_owned()),
                    res.error.unwrap_or_else(|| "未知错误".to_owned())
                )
            };
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
        });
    }

    pub fn test_saved_connection(&self, connection_id: String) {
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
                let _ = tx.try_send(UiEvent::StatusNotice(
                    "连接测试失败：未找到连接配置或密钥解密失败".to_owned(),
                ));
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
                x11_forwarding: None,
                x11_mode: None,
                x11_host: None,
                x11_display: None,
                x11_executable: None,
                x11_auto_start: None,
            };
            let res = diagnose_connection(&req, host_keys).await;
            let latency_ms = res.total_latency.unwrap_or(0);
            let err_text = res.error.unwrap_or_else(|| "未知错误".to_owned());
            let msg = if res.ok {
                format!(
                    "连接测试成功 · {} ({latency_ms} ms / TCP {} ms)",
                    conn.profile.name,
                    res.tcp_latency.unwrap_or(0)
                )
            } else {
                format!(
                    "连接测试失败 ({})：{err_text}",
                    res.stage.unwrap_or_else(|| "ssh".to_owned()),
                )
            };
            let _ = tx.try_send(UiEvent::ConnectionTested {
                connection_id,
                ok: res.ok,
                latency_ms,
            });
            let _ = tx.try_send(UiEvent::StatusNotice(msg));
        });
    }

    pub fn test_x11_runtime(&self, custom_exe: String) {
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let opt = (!custom_exe.trim().is_empty()).then_some(custom_exe.as_str());
            match lc_ssh::ensure_managed_x11(opt, true).await {
                Ok(target) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!(
                        "内置 X11 已就绪 · DISPLAY :{} ({}:{})",
                        target.display, target.host, target.port
                    )));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("内置 X11 启动失败：{err}")));
                }
            }
        });
    }

    pub fn connect_saved(&self, connection_id: String, cols: u32, rows: u32) {
        self.connect_for_pane(connection_id, cols, rows, None);
    }

    pub fn connect_for_pane(
        &self,
        connection_id: String,
        cols: u32,
        rows: u32,
        pane: Option<super::PaneRequest>,
    ) {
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
                let _ = tx.try_send(UiEvent::SshConnectFailed {
                    message: "无法加载连接配置或解密凭据失败".to_owned(),
                });
                return;
            };
            let (x11_auto_start, x11_executable, global_keepalive) = {
                let prefs = crate::settings::load(&db);
                let exe =
                    (!prefs.x11_executable_path.is_empty()).then_some(prefs.x11_executable_path);
                (
                    prefs.x11_auto_start,
                    exe,
                    Some(u64::from(prefs.keepalive_secs)),
                )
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
                keepalive_interval_secs: conn
                    .profile
                    .keepalive_interval
                    .map(u64::from)
                    .or(global_keepalive),
                connect_timeout_secs: Some(15),
                x11_forwarding: conn.profile.x11_forwarding,
                x11_mode: conn.profile.x11_mode,
                x11_host: conn.profile.x11_host,
                x11_display: conn.profile.x11_display,
                x11_executable,
                x11_auto_start: Some(x11_auto_start),
            };
            run_connect(
                ssh,
                host_keys,
                tx,
                req,
                title,
                Some(connection_id),
                None,
                pane,
            )
            .await;
        });
    }

    pub fn connect_adhoc(&self, req: SshConnectRequest, title: String) {
        let ssh = self.ssh.clone();
        let host_keys = Arc::clone(&self.host_keys);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let retry_req = req.clone();
            run_connect(ssh, host_keys, tx, req, title, None, Some(retry_req), None).await;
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

    // --- Monitor ---

    pub fn start_monitor(&self, connection_id: String, session_id: SessionId) {
        let sink: Arc<dyn MonitorEventSink> = Arc::new(GpuiMonitorSink {
            connection_id: connection_id.clone(),
            tx: self.ui_tx.clone(),
        });
        let monitor = self.monitor.clone();
        let interval_ms = self.load_preferences().monitor_interval_ms;
        self.rt.spawn(async move {
            monitor.start(connection_id, session_id, interval_ms.into(), sink);
        });
    }

    pub fn stop_monitor(&self, connection_id: &str) {
        self.monitor.stop(connection_id);
    }

    // --- SFTP ---

    pub fn load_sftp_tree_dir(&self, session_id: SessionId, path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.list_dir(&path).await {
                    Ok(entries) => {
                        let _ = tx.try_send(UiEvent::SftpTreeChildren {
                            session_id,
                            dir: path,
                            entries,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn load_sftp_path_chain(&self, session_id: SessionId, path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        let is_initial = path.trim().is_empty();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    let raw = if is_initial {
                        sftp.realpath(".").await.unwrap_or_else(|_| "/".to_owned())
                    } else {
                        path
                    };
                    let normalized = normalize_sftp_path(&raw);
                    match load_sftp_chain_listings(&sftp, &normalized).await {
                        Ok((resolved, listings)) => {
                            let _ = tx.try_send(UiEvent::SftpPathChainLoaded {
                                session_id,
                                target_dir: resolved,
                                listings,
                                source: if is_initial {
                                    SftpLoadSource::Initial
                                } else {
                                    SftpLoadSource::Manual
                                },
                            });
                        }
                        Err(message) => {
                            let _ = tx.try_send(UiEvent::SftpError { message });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_locate_cwd(&self, session_id: SessionId, tracked_pwd: Option<String>) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    let raw = if let Some(p) = tracked_pwd
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        p.to_owned()
                    } else {
                        sftp.realpath(".").await.unwrap_or_else(|_| "/".to_owned())
                    };
                    let normalized = normalize_sftp_path(&raw);
                    match load_sftp_chain_listings(&sftp, &normalized).await {
                        Ok((resolved, listings)) => {
                            let _ = tx.try_send(UiEvent::SftpPathChainLoaded {
                                session_id,
                                target_dir: resolved.clone(),
                                listings,
                                source: SftpLoadSource::Follow,
                            });
                            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                                "已定位到终端目录：{resolved}"
                            )));
                        }
                        Err(message) => {
                            let _ = tx.try_send(UiEvent::SftpError { message });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_follow_to_path(&self, session_id: SessionId, candidate_path: &str) {
        let trimmed = candidate_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let normalized = normalize_sftp_path(trimmed);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let Ok(sftp) = ssh.open_sftp(session_id.clone()).await else {
                return;
            };
            let target = sftp
                .realpath(&normalized)
                .await
                .map(|p| normalize_sftp_path(&p))
                .unwrap_or(normalized);
            if sftp.list_dir(&target).await.is_err() {
                return;
            }
            if let Ok((resolved, listings)) = load_sftp_chain_listings(&sftp, &target).await {
                let _ = tx.try_send(UiEvent::SftpPathChainLoaded {
                    session_id,
                    target_dir: resolved,
                    listings,
                    source: SftpLoadSource::Follow,
                });
            }
        });
    }

    pub fn refresh_sftp_tree(
        &self,
        session_id: SessionId,
        current_dir: String,
        expanded_dirs: Vec<String>,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    let raw = if current_dir.trim().is_empty() {
                        sftp.realpath(".").await.unwrap_or_else(|_| "/".to_owned())
                    } else {
                        current_dir
                    };
                    let normalized = normalize_sftp_path(&raw);
                    match load_sftp_chain_listings(&sftp, &normalized).await {
                        Ok((resolved, mut listings)) => {
                            let mut seen: std::collections::HashSet<String> =
                                listings.iter().map(|(dir, _)| dir.clone()).collect();
                            for raw_dir in expanded_dirs {
                                let trimmed = raw_dir.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let dir = normalize_sftp_path(trimmed);
                                if !seen.insert(dir.clone()) {
                                    continue;
                                }
                                if let Ok(entries) = sftp.list_dir(&dir).await {
                                    listings.push((dir, entries));
                                }
                            }
                            let _ = tx.try_send(UiEvent::SftpPathChainLoaded {
                                session_id,
                                target_dir: resolved,
                                listings,
                                source: SftpLoadSource::Manual,
                            });
                            let _ = tx.try_send(UiEvent::StatusNotice("已刷新目录".to_owned()));
                        }
                        Err(message) => {
                            let _ = tx.try_send(UiEvent::SftpError { message });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_extract_archive(
        &self,
        session_id: SessionId,
        remote_path: String,
        parent_dir: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let is_zip = std::path::Path::new(&remote_path)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            let esc_dir = parent_dir.replace('\'', "'\\''");
            let esc_file = remote_path.replace('\'', "'\\''");
            let cmd = if is_zip {
                format!("cd '{esc_dir}' && unzip -o '{esc_file}'")
            } else {
                format!("cd '{esc_dir}' && tar -xf '{esc_file}'")
            };
            match ssh
                .exec_command(
                    session_id.clone(),
                    &cmd,
                    std::time::Duration::from_secs(120),
                )
                .await
            {
                Ok(res) if res.exit_code.unwrap_or(0) == 0 => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("已解压 {remote_path}")));
                    if let Ok(sftp) = ssh.open_sftp(session_id.clone()).await
                        && let Ok(entries) = sftp.list_dir(&parent_dir).await
                    {
                        let _ = tx.try_send(UiEvent::SftpEntries {
                            session_id,
                            dir: parent_dir,
                            entries,
                        });
                    }
                }
                Ok(res) => {
                    let err = String::from_utf8_lossy(&res.stderr).trim().to_owned();
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: if err.is_empty() {
                            "解压失败".to_owned()
                        } else {
                            err
                        },
                    });
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn cancel_transfer(&self, transfer_id: &str) {
        self.transfers.cancel(transfer_id);
    }

    pub fn sftp_mkdir(&self, session_id: SessionId, parent_dir: String, folder_name: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let target = format!(
                "{}/{}",
                parent_dir.trim_end_matches('/'),
                folder_name.trim()
            );
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.mkdir(&target).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已新建目录 {target}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_rename(
        &self,
        session_id: SessionId,
        parent_dir: String,
        old_path: String,
        new_name: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let trimmed = new_name.trim();
            if trimmed.is_empty() {
                return;
            }
            let new_path = format!("{}/{}", parent_dir.trim_end_matches('/'), trimmed);
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.rename(&old_path, &new_path).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已重命名为 {trimmed}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    /// Loads mode, times and owner for the properties dialog. Owner and group names
    /// come from `stat` on the host when available (SFTP v3 only carries uid/gid).
    pub fn sftp_stat(&self, session_id: SessionId, path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let result = load_stat(&ssh, &session_id, &path).await;
            let _ = tx.try_send(UiEvent::SftpStatLoaded {
                session_id,
                path,
                result,
            });
        });
    }
    /// Electron `sftpChmod`: SFTP setstat for one path, `chmod -R` over exec when
    /// `recursive`. The mode must be 3–4 octal digits; it is checked before it
    /// reaches the shell.
    pub fn sftp_chmod(
        &self,
        session_id: SessionId,
        parent_dir: String,
        path: String,
        mode_octal: String,
        recursive: bool,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            let Some(mode) = parse_chmod_mode(&mode_octal) else {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: format!("权限格式无效：{mode_octal}（示例：755 或 644）"),
                });
                return;
            };
            let sftp = match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => sftp,
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                    return;
                }
            };
            let outcome = if recursive {
                let cmd = format!("chmod -R {:o} -- {}", mode, shell_quote(&path));
                match ssh
                    .exec_command(session_id.clone(), &cmd, std::time::Duration::from_secs(60))
                    .await
                {
                    Ok(out) if out.exit_code.unwrap_or(0) == 0 => Ok(()),
                    Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
                    Err(err) => Err(err.to_string()),
                }
            } else {
                sftp.chmod(&path, mode).await.map_err(|e| e.to_string())
            };
            match outcome {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!(
                        "已修改权限为 {:03o}{}",
                        mode,
                        if recursive { "（含子项）" } else { "" }
                    )));
                    if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                        let _ = tx.try_send(UiEvent::SftpEntries {
                            session_id: session_id.clone(),
                            dir: parent_dir,
                            entries,
                        });
                    }
                    let result = load_stat(&ssh, &session_id, &path).await;
                    let _ = tx.try_send(UiEvent::SftpStatLoaded {
                        session_id,
                        path,
                        result,
                    });
                }
                Err(message) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: if message.is_empty() {
                            "修改权限失败".to_owned()
                        } else {
                            message
                        },
                    });
                }
            }
        });
    }
    pub fn upload_sftp_file(&self, session_id: SessionId, remote_dir: String, local_path: PathBuf) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let file_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload.bin")
            .to_owned();
        let remote_path = format!("{}/{}", remote_dir.trim_end_matches('/'), file_name);
        let transfer_id = format!("ul-{}", uuid::Uuid::new_v4());
        let _ = self.ui_tx.try_send(UiEvent::TransferStarted {
            id: transfer_id.clone(),
            is_upload: true,
            file_name: file_name.clone(),
            local_path: local_path.display().to_string(),
        });

        self.rt.spawn(async move {
            let (cancel, _guard) = transfers.register(transfer_id.clone());
            let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx.clone() });
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => {
                    match sftp
                        .pipelined_upload(
                            &transfer_id,
                            &local_path,
                            &remote_path,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await
                    {
                        Ok(_) => {
                            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                                "已上传 {file_name} 到 {remote_dir}"
                            )));
                            if let Ok(entries) = sftp.list_dir(&remote_dir).await {
                                let _ = tx.try_send(UiEvent::SftpEntries {
                                    session_id,
                                    dir: remote_dir,
                                    entries,
                                });
                            }
                        }
                        Err(err) => {
                            let _ = tx.try_send(UiEvent::SftpError {
                                message: err.to_string(),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_delete(
        &self,
        session_id: SessionId,
        parent_dir: String,
        path: String,
        is_dir: bool,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.delete_path(&path, is_dir).await {
                    Ok(()) => {
                        let _ = tx.try_send(UiEvent::StatusNotice(format!("已删除 {path}")));
                        if let Ok(entries) = sftp.list_dir(&parent_dir).await {
                            let _ = tx.try_send(UiEvent::SftpEntries {
                                session_id,
                                dir: parent_dir,
                                entries,
                            });
                        }
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_open_editor(&self, session_id: SessionId, remote_path: String) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id.clone()).await {
                Ok(sftp) => match sftp.editor_snapshot(&remote_path).await {
                    Ok(snapshot) => {
                        let _ = tx.try_send(UiEvent::SftpFileLoaded {
                            session_id,
                            path: remote_path,
                            snapshot,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn sftp_save_editor(
        &self,
        session_id: SessionId,
        remote_path: String,
        content: String,
        revision: String,
    ) {
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match ssh.open_sftp(session_id).await {
                Ok(sftp) => match sftp.editor_save(&remote_path, &content, &revision).await {
                    Ok(result) => {
                        let _ = tx.try_send(UiEvent::SftpFileSaved {
                            path: remote_path,
                            result,
                        });
                    }
                    Err(err) => {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: err.to_string(),
                        });
                    }
                },
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn download_sftp_file(&self, session_id: SessionId, remote_path: String) {
        let prefs = self.load_preferences();
        let download_dir = if prefs.download_dir.trim().is_empty() {
            dirs::download_dir().unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(prefs.download_dir.trim())
        };
        self.download_sftp_file_to(session_id, remote_path, &download_dir, None);
    }

    fn read_sftp_prefs(&self) -> (ConflictStrategy, usize) {
        let prefs = self.load_preferences();
        (
            prefs.sftp_conflict_strategy,
            usize::from(prefs.sftp_concurrency),
        )
    }

    pub fn download_sftp_file_to(
        &self,
        session_id: SessionId,
        remote_path: String,
        download_dir: &std::path::Path,
        strategy_override: Option<ConflictStrategy>,
    ) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let raw_name = remote_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download.bin");
        let file_name = match sanitize_single_filename(raw_name) {
            Ok(name) => name,
            Err(err) => {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: format!("拒绝不安全的远端文件名: {err}"),
                });
                return;
            }
        };
        let raw_dest = download_dir.join(&file_name);
        if !raw_dest.starts_with(download_dir) {
            let _ = tx.try_send(UiEvent::SftpError {
                message: "拒绝写入下载目录之外的路径".to_owned(),
            });
            return;
        }
        let (pref_strategy, _) = self.read_sftp_prefs();
        let effective = strategy_override.unwrap_or(pref_strategy);
        if effective == ConflictStrategy::Ask && raw_dest.exists() {
            let _ = tx.try_send(UiEvent::SftpDownloadConflict {
                session_id,
                remote_path,
                download_dir: download_dir.to_path_buf(),
                file_name,
            });
            return;
        }
        let Some(dest) = resolve_download_dest(&raw_dest, effective) else {
            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                "文件已存在，已跳过：{file_name}"
            )));
            return;
        };
        let display_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&file_name)
            .to_owned();
        let transfer_id = format!("dl-{}", uuid::Uuid::new_v4());
        let _ = tx.try_send(UiEvent::TransferStarted {
            id: transfer_id.clone(),
            is_upload: false,
            file_name: display_name,
            local_path: dest.display().to_string(),
        });

        self.rt.spawn(async move {
            let (cancel, _guard) = transfers.register(transfer_id.clone());
            let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx.clone() });
            match ssh.open_sftp(session_id).await {
                Ok(sftp) => {
                    if let Some(parent) = dest.parent()
                        && let Err(err) = tokio::fs::create_dir_all(parent).await
                    {
                        let _ = tx.try_send(UiEvent::SftpError {
                            message: format!("创建下载目录失败: {err}"),
                        });
                        return;
                    }
                    match sftp
                        .pipelined_download(
                            &transfer_id,
                            &remote_path,
                            &dest,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await
                    {
                        Ok(_) => {
                            let _ = tx.try_send(UiEvent::StatusNotice(format!(
                                "文件已保存到 {}",
                                dest.display()
                            )));
                        }
                        Err(lc_protocol::LcError::TransferCancelled(_)) => {
                            let _ = tx.try_send(UiEvent::StatusNotice("下载已取消".to_owned()));
                        }
                        Err(err) => {
                            let _ = tx.try_send(UiEvent::SftpError {
                                message: format!("下载失败: {err}"),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::SftpError {
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    pub fn upload_sftp_folder(
        &self,
        session_id: SessionId,
        remote_parent: String,
        local_dir: PathBuf,
    ) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let root_name = local_dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("folder")
            .to_owned();
        let remote_root = format!("{}/{}", remote_parent.trim_end_matches('/'), root_name);

        let (_, concurrency) = self.read_sftp_prefs();
        self.rt.spawn(async move {
            let Ok(sftp) = ssh.open_sftp(session_id.clone()).await else {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: "无法打开 SFTP 通道".to_owned(),
                });
                return;
            };
            let sftp = Arc::new(sftp);
            let root_remote_for_walk = remote_root.clone();
            let walk_res = tokio::task::spawn_blocking(move || {
                let mut dirs = vec![root_remote_for_walk.clone()];
                let mut files: Vec<(PathBuf, String, String)> = Vec::new();
                let mut stack = vec![(local_dir, root_remote_for_walk)];
                while let Some((cur_local, cur_remote)) = stack.pop() {
                    let Ok(read_dir) = std::fs::read_dir(&cur_local) else {
                        continue;
                    };
                    for item in read_dir.flatten() {
                        let Ok(ft) = item.file_type() else {
                            continue;
                        };
                        if ft.is_symlink() {
                            continue;
                        }
                        let path = item.path();
                        let Some(name) =
                            path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
                        else {
                            continue;
                        };
                        let remote_target =
                            format!("{}/{}", cur_remote.trim_end_matches('/'), name);
                        if ft.is_dir() {
                            dirs.push(remote_target.clone());
                            stack.push((path, remote_target));
                        } else if ft.is_file() {
                            files.push((path, remote_target, name));
                        }
                    }
                }
                (dirs, files)
            })
            .await;
            let Ok((dirs_to_create, files_to_upload)) = walk_res else {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: "扫描本地文件夹失败".to_owned(),
                });
                return;
            };
            for dir in dirs_to_create {
                let _ = sftp.mkdir(&dir).await;
            }
            let sem = Arc::new(tokio::sync::Semaphore::new(concurrency));
            let mut join_set = tokio::task::JoinSet::new();
            for (path, remote_target, name) in files_to_upload {
                let sem_c = Arc::clone(&sem);
                let sftp_c = Arc::clone(&sftp);
                let transfers_c = transfers.clone();
                let tx_c = tx.clone();
                let root_c = root_name.clone();
                join_set.spawn(async move {
                    let Ok(_permit) = sem_c.acquire_owned().await else {
                        return false;
                    };
                    let transfer_id = format!("ul-{}", uuid::Uuid::new_v4());
                    let _ = tx_c.try_send(UiEvent::TransferStarted {
                        id: transfer_id.clone(),
                        is_upload: true,
                        file_name: format!("{root_c}/{name}"),
                        local_path: path.display().to_string(),
                    });
                    let (cancel, _guard) = transfers_c.register(transfer_id.clone());
                    let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx_c });
                    sftp_c
                        .pipelined_upload(
                            &transfer_id,
                            &path,
                            &remote_target,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await
                        .is_ok()
                });
            }
            let mut uploaded_files = 0usize;
            let mut failed_files = 0usize;
            while let Some(res) = join_set.join_next().await {
                if matches!(res, Ok(true)) {
                    uploaded_files += 1;
                } else {
                    failed_files += 1;
                }
            }
            let summary = if failed_files > 0 {
                format!("文件夹 {root_name} 上传完成（成功 {uploaded_files}，失败 {failed_files}）")
            } else {
                format!("文件夹 {root_name} 上传完成（共 {uploaded_files} 个文件）")
            };
            let _ = tx.try_send(UiEvent::StatusNotice(summary));
            if let Ok(entries) = sftp.list_dir(&remote_parent).await {
                let _ = tx.try_send(UiEvent::SftpEntries {
                    session_id,
                    dir: remote_parent,
                    entries,
                });
            }
        });
    }

    pub fn download_sftp_folder(
        &self,
        session_id: SessionId,
        remote_dir: String,
        local_parent_dir: &std::path::Path,
    ) {
        let ssh = self.ssh.clone();
        let transfers = self.transfers.clone();
        let tx = self.ui_tx.clone();
        let raw_root_name = remote_dir
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("folder");
        let root_name = match sanitize_single_filename(raw_root_name) {
            Ok(name) => name,
            Err(err) => {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: format!("拒绝不安全的远端目录名: {err}"),
                });
                return;
            }
        };
        let local_root = local_parent_dir.join(&root_name);
        if !local_root.starts_with(local_parent_dir) {
            let _ = tx.try_send(UiEvent::SftpError {
                message: "拒绝写入目标目录之外的路径".to_owned(),
            });
            return;
        }
        let (pref_strategy, concurrency) = self.read_sftp_prefs();
        // Folder downloads do not prompt per file; `Ask` keeps both copies.
        let batch_strategy = match pref_strategy {
            ConflictStrategy::Ask => ConflictStrategy::Rename,
            other => other,
        };

        self.rt.spawn(async move {
            let Ok(sftp) = ssh.open_sftp(session_id).await else {
                let _ = tx.try_send(UiEvent::SftpError {
                    message: "无法打开 SFTP 通道".to_owned(),
                });
                return;
            };
            let sftp = Arc::new(sftp);
            let _ = tokio::fs::create_dir_all(&local_root).await;
            let mut dirs_to_walk = vec![(remote_dir, local_root.clone())];
            let mut files_to_download: Vec<(String, PathBuf, String)> = Vec::new();
            let mut skipped_files = 0usize;
            while let Some((cur_remote, cur_local)) = dirs_to_walk.pop() {
                let Ok(entries) = sftp.list_dir(&cur_remote).await else {
                    continue;
                };
                for entry in entries {
                    let Ok(safe_name) = sanitize_single_filename(&entry.name) else {
                        continue;
                    };
                    let child_local = cur_local.join(&safe_name);
                    if !child_local.starts_with(&local_root) {
                        continue;
                    }
                    if entry.is_dir {
                        if !entry.is_symlink {
                            let _ = tokio::fs::create_dir_all(&child_local).await;
                            dirs_to_walk.push((entry.path, child_local));
                        }
                    } else if let Some(resolved) =
                        resolve_download_dest(&child_local, batch_strategy)
                    {
                        files_to_download.push((entry.path, resolved, entry.name));
                    } else {
                        skipped_files += 1;
                    }
                }
            }
            let sem = Arc::new(tokio::sync::Semaphore::new(concurrency));
            let mut join_set = tokio::task::JoinSet::new();
            for (rpath, ldest, name) in files_to_download {
                let sem_c = Arc::clone(&sem);
                let sftp_c = Arc::clone(&sftp);
                let transfers_c = transfers.clone();
                let tx_c = tx.clone();
                let root_c = root_name.clone();
                join_set.spawn(async move {
                    let Ok(_permit) = sem_c.acquire_owned().await else {
                        return false;
                    };
                    let transfer_id = format!("dl-{}", uuid::Uuid::new_v4());
                    let _ = tx_c.try_send(UiEvent::TransferStarted {
                        id: transfer_id.clone(),
                        is_upload: false,
                        file_name: format!("{root_c}/{name}"),
                        local_path: ldest.display().to_string(),
                    });
                    let (cancel, _guard) = transfers_c.register(transfer_id.clone());
                    let sink: Arc<dyn TransferEventSink> =
                        Arc::new(GpuiTransferSink { tx: tx_c });
                    sftp_c
                        .pipelined_download(
                            &transfer_id,
                            &rpath,
                            &ldest,
                            TransferOptions::default(),
                            cancel,
                            sink,
                        )
                        .await
                        .is_ok()
                });
            }
            let mut downloaded_files = 0usize;
            let mut failed_files = 0usize;
            while let Some(res) = join_set.join_next().await {
                if matches!(res, Ok(true)) {
                    downloaded_files += 1;
                } else {
                    failed_files += 1;
                }
            }
            let summary = if failed_files > 0 || skipped_files > 0 {
                format!(
                    "文件夹 {root_name} 下载完成（成功 {downloaded_files}，跳过 {skipped_files}，失败 {failed_files}）"
                )
            } else {
                format!("文件夹 {root_name} 下载完成（共 {downloaded_files} 个文件）")
            };
            let _ = tx.try_send(UiEvent::StatusNotice(summary));
        });
    }

    pub fn open_local_in_explorer(local_path: &str) {
        #[cfg(target_os = "windows")]
        {
            if local_path.is_empty() {
                return;
            }
            let win_path = local_path.replace('/', "\\");
            let _ = std::process::Command::new("explorer")
                .arg("/select,")
                .arg(win_path)
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = local_path;
        }
    }

    /// Creates a native OS virtual-file drag-out provider backed by live SFTP streaming.
    pub fn create_sftp_drag_provider(
        &self,
        session_id: SessionId,
        roots: Vec<SftpEntry>,
    ) -> Arc<dyn lc_dnd::VirtualFileProvider> {
        Arc::new(SftpVirtualDragProvider {
            rt: self.rt.handle().clone(),
            ssh: self.ssh.clone(),
            transfers: self.transfers.clone(),
            tx: self.ui_tx.clone(),
            session_id,
            roots,
            resolved: std::sync::Mutex::new(None),
        })
    }
}

struct SftpVirtualDragProvider {
    rt: tokio::runtime::Handle,
    ssh: SessionRegistry,
    transfers: lc_ssh::TransferTracker,
    tx: async_channel::Sender<UiEvent>,
    session_id: SessionId,
    roots: Vec<SftpEntry>,
    resolved: std::sync::Mutex<Option<Vec<lc_ssh::SftpTreeItem>>>,
}

impl SftpVirtualDragProvider {
    fn ensure_resolved(&self) -> Result<Vec<lc_ssh::SftpTreeItem>, String> {
        {
            let guard = self
                .resolved
                .lock()
                .map_err(|_| "drag provider lock poisoned".to_owned())?;
            if let Some(items) = guard.as_ref() {
                return Ok(items.clone());
            }
        }

        // Fast path: dragging files only needs zero SFTP round-trips before drop.
        let items = if self.roots.iter().any(|e| e.is_dir) {
            let ssh = self.ssh.clone();
            let sid = self.session_id.clone();
            let roots = self.roots.clone();
            self.rt.block_on(async move {
                let sftp = ssh.open_sftp(sid).await.map_err(|e| e.to_string())?;
                sftp.collect_tree_entries(&roots)
                    .await
                    .map_err(|e| e.to_string())
            })?
        } else {
            self.roots
                .iter()
                .filter_map(|e| {
                    let rel = e.name.trim_matches(['/', '\\']).to_owned();
                    (!rel.is_empty()).then(|| lc_ssh::SftpTreeItem {
                        relative_path: rel,
                        remote_path: e.path.clone(),
                        is_dir: false,
                        size: e.size,
                        modified_ms: e.modified_ms,
                    })
                })
                .collect()
        };

        let mut guard = self
            .resolved
            .lock()
            .map_err(|_| "drag provider lock poisoned".to_owned())?;
        Ok(guard.get_or_insert(items).clone())
    }
}

impl lc_dnd::VirtualFileProvider for SftpVirtualDragProvider {
    fn entries(&self) -> Result<Vec<lc_dnd::VirtualFileEntry>, String> {
        let items = self.ensure_resolved()?;
        Ok(items
            .into_iter()
            .map(|item| lc_dnd::VirtualFileEntry {
                relative_path: item.relative_path,
                is_dir: item.is_dir,
                size: item.size,
                modified_ms: item.modified_ms,
            })
            .collect())
    }

    fn open_stream(&self, index: usize) -> Result<Box<dyn std::io::Read + Send>, String> {
        let items = self.ensure_resolved()?;
        let Some(item) = items.get(index).cloned() else {
            return Err(format!("drag file index out of range: {index}"));
        };
        if item.is_dir {
            return Err(format!(
                "cannot stream directory entry: {}",
                item.relative_path
            ));
        }

        let display_name = item
            .relative_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&item.relative_path)
            .to_owned();
        let transfer_id = format!("drag-dl-{}", uuid::Uuid::new_v4());
        let _ = self.tx.try_send(UiEvent::TransferStarted {
            id: transfer_id.clone(),
            is_upload: false,
            file_name: display_name,
            local_path: String::new(),
        });

        let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, String>>(16);
        let (cancel, guard) = self.transfers.register(transfer_id.clone());
        let cancel_on_drop = cancel.clone();
        let ssh = self.ssh.clone();
        let sid = self.session_id.clone();
        let tx = self.tx.clone();
        let remote_path = item.remote_path;

        self.rt.spawn(async move {
            let _guard = guard;
            let sink: Arc<dyn TransferEventSink> = Arc::new(GpuiTransferSink { tx: tx.clone() });
            match ssh.open_sftp(sid).await {
                Ok(sftp) => {
                    let _ = sftp
                        .pipelined_download_stream(
                            &transfer_id,
                            &remote_path,
                            TransferOptions::default(),
                            cancel,
                            sink,
                            chunk_tx,
                        )
                        .await;
                }
                Err(err) => {
                    let msg = err.to_string();
                    let _ = chunk_tx.try_send(Err(msg.clone()));
                    sink.send(lc_protocol::TransferEvent::Failed {
                        transfer_id,
                        message: msg,
                    });
                }
            }
        });

        Ok(Box::new(ChannelStreamReader {
            rx: chunk_rx,
            buf: Vec::new(),
            offset: 0,
            eof: false,
            cancel: cancel_on_drop,
        }))
    }

    fn on_async_finished(&self, succeeded: bool) {
        let msg = if succeeded {
            "拖出下载已完成".to_owned()
        } else {
            "拖出下载已取消".to_owned()
        };
        let _ = self.tx.try_send(UiEvent::StatusNotice(msg));
    }
}

struct ChannelStreamReader {
    rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
    buf: Vec<u8>,
    offset: usize,
    eof: bool,
    cancel: tokio_util::sync::CancellationToken,
}

impl std::io::Read for ChannelStreamReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() || self.eof {
            return Ok(0);
        }
        while self.offset >= self.buf.len() {
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) if chunk.is_empty() => {}
                Some(Ok(chunk)) => {
                    self.buf = chunk;
                    self.offset = 0;
                }
                Some(Err(err)) => {
                    self.eof = true;
                    return Err(std::io::Error::other(err));
                }
                None => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
        let avail = &self.buf[self.offset..];
        let to_copy = avail.len().min(out.len());
        out[..to_copy].copy_from_slice(&avail[..to_copy]);
        self.offset += to_copy;
        Ok(to_copy)
    }
}

impl Drop for ChannelStreamReader {
    fn drop(&mut self) {
        if !self.eof {
            self.cancel.cancel();
        }
    }
}

async fn run_connect(
    ssh: SessionRegistry,
    host_keys: Arc<dyn HostKeyStore>,
    tx: async_channel::Sender<UiEvent>,
    req: SshConnectRequest,
    title: String,
    connection_id: Option<String>,
    adhoc_retry: Option<SshConnectRequest>,
    pane: Option<super::PaneRequest>,
) {
    let sink: Arc<dyn TerminalEventSink> = Arc::new(GpuiTerminalSink { tx: tx.clone() });
    match ssh.open_ssh_session(req, host_keys, sink).await {
        Ok(snapshot) => {
            let _ = tx.try_send(UiEvent::SshConnected {
                title,
                snapshot,
                pane,
            });
        }
        Err(LcError::HostKeyUnknown {
            host,
            port,
            fingerprint,
        }) => {
            let _ = tx.try_send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    pane,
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
            let _ = tx.try_send(UiEvent::SshHostKeyRequired {
                pending: PendingHostKey {
                    pane,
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
            let _ = tx.try_send(UiEvent::SshConnectFailed {
                message: err.to_string(),
            });
        }
    }
}

/// Resolves the local path for a download. `None` means skip. `Ask` must be handled by
/// the caller before this point; if it arrives here it keeps both copies rather than
/// overwriting.
pub fn resolve_download_dest(
    dest: &std::path::Path,
    strategy: ConflictStrategy,
) -> Option<std::path::PathBuf> {
    if !dest.exists() {
        return Some(dest.to_path_buf());
    }
    match strategy {
        ConflictStrategy::Skip => None,
        ConflictStrategy::Rename | ConflictStrategy::Ask => {
            let parent = dest.parent().unwrap_or_else(|| std::path::Path::new("."));
            let stem = dest.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
            let ext = dest.extension().and_then(|e| e.to_str());
            for n in 1..=9999u32 {
                let candidate_name = match ext {
                    Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
                    _ => format!("{stem} ({n})"),
                };
                let candidate = parent.join(candidate_name);
                if !candidate.exists() {
                    return Some(candidate);
                }
            }
            Some(dest.to_path_buf())
        }
        ConflictStrategy::Overwrite => Some(dest.to_path_buf()),
    }
}

fn sanitize_single_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(format!("invalid filename `{raw}`"));
    }
    if trimmed.contains(['/', '\\', ':', '\0']) || trimmed.chars().any(char::is_control) {
        return Err(format!("unsafe characters in filename `{raw}`"));
    }
    Ok(trimmed.to_owned())
}

fn normalize_sftp_path(raw: &str) -> String {
    let converted = raw.trim().replace('\\', "/");
    let trimmed = converted.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn sftp_ancestor_chain(target: &str) -> Vec<String> {
    let mut chain = vec!["/".to_owned()];
    let mut acc = String::new();
    for seg in target.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(seg);
        chain.push(acc.clone());
    }
    chain
}

async fn load_sftp_chain_listings(
    sftp: &SftpClient,
    target_dir: &str,
) -> Result<(String, Vec<(String, Vec<SftpEntry>)>), String> {
    let chain = sftp_ancestor_chain(target_dir);
    let canonical_target = chain.last().cloned().unwrap_or_else(|| "/".to_owned());
    let total = chain.len();
    let mut listings = Vec::with_capacity(total);
    for (idx, dir) in chain.into_iter().enumerate() {
        let is_target = idx + 1 == total;
        match sftp.list_dir(&dir).await {
            Ok(entries) => listings.push((dir, entries)),
            Err(err) => {
                if is_target {
                    return Err(err.to_string());
                }
            }
        }
    }
    Ok((canonical_target, listings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_download_conflicts_for_all_strategies() -> Result<(), Box<dyn std::error::Error>> {
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir_path =
            std::env::temp_dir().join(format!("lc-sftp-conflict-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir_path)?;
        let dir = TempDir(dir_path);
        let target = dir.0.join("report.txt");
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Skip),
            Some(target.clone())
        );
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Rename),
            Some(target.clone())
        );

        std::fs::write(&target, b"existing")?;
        assert_eq!(resolve_download_dest(&target, ConflictStrategy::Skip), None);
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Overwrite),
            Some(target.clone())
        );
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Rename),
            Some(dir.0.join("report (1).txt"))
        );
        std::fs::write(dir.0.join("report (1).txt"), b"dup")?;
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Rename),
            Some(dir.0.join("report (2).txt"))
        );
        // `Ask` is handled before this point; reaching here must never overwrite.
        assert_eq!(
            resolve_download_dest(&target, ConflictStrategy::Ask),
            Some(dir.0.join("report (2).txt"))
        );
        Ok(())
    }
}

async fn load_stat(
    ssh: &SessionRegistry,
    session_id: &SessionId,
    path: &str,
) -> Result<lc_ssh::SftpFileStat, String> {
    let sftp = ssh
        .open_sftp(session_id.clone())
        .await
        .map_err(|e| e.to_string())?;
    let mut stat = sftp.stat_meta(path).await.map_err(|e| e.to_string())?;
    let cmd = format!("stat -c '%U %G' -- {}", shell_quote(path));
    if let Ok(out) = ssh
        .exec_command(session_id.clone(), &cmd, std::time::Duration::from_secs(10))
        .await
        && out.exit_code.unwrap_or(1) == 0
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text.split_whitespace();
        if let (Some(user), Some(group)) = (parts.next(), parts.next()) {
            user.clone_into(&mut stat.owner);
            group.clone_into(&mut stat.group);
        }
    }
    Ok(stat)
}
/// 3–4 octal digits (`755`, `0644`, `4755`), as accepted by Electron's mode input.
pub fn parse_chmod_mode(raw: &str) -> Option<u32> {
    let t = raw.trim();
    if !(3..=4).contains(&t.len()) || !t.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return None;
    }
    u32::from_str_radix(t, 8).ok()
}

/// POSIX single-quote escaping for one shell argument.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod chmod_tests {
    use super::{parse_chmod_mode, shell_quote};

    #[test]
    fn chmod_mode_accepts_only_octal_digits() {
        assert_eq!(parse_chmod_mode("777"), Some(0o777));
        assert_eq!(parse_chmod_mode(" 0644 "), Some(0o644));
        assert_eq!(parse_chmod_mode("4755"), Some(0o4755));
        for bad in ["", "77", "778", "12345", "7a7", "777; rm -rf /", "-R 7"] {
            assert_eq!(parse_chmod_mode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("/a b/it's"), "'/a b/it'\\''s'");
    }
}
