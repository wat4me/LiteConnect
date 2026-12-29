//! SFTP and transfer events, routed here from `handle_ui_event` (ARCHITECTURE.md, batch 2).
use crate::app::{LiteConnectGpuiApp, SftpConflictModal, SftpEditorModal, fmt_bytes};
use crate::backend::{SftpLoadSource, UiEvent};
use crate::views_sftp::{SftpSidebarTab, TransferItemStatus, TransferRecord};
use lc_protocol::TransferEvent;
use lc_ssh::SftpEditorSaveResult;

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn handle_sftp_ui_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::SftpEntries {
                session_id,
                dir,
                entries,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    let norm = if dir.trim_end_matches('/').is_empty() {
                        "/".to_owned()
                    } else {
                        dir.trim_end_matches('/').to_owned()
                    };
                    sess.sftp_tree_cache.insert(norm.clone(), entries.clone());
                    if sess.sftp_dir.is_empty() || sess.sftp_dir == norm {
                        sess.sftp_dir = norm;
                        sess.sftp_entries = entries;
                    }
                }
            }
            UiEvent::SftpPathChainLoaded {
                session_id,
                target_dir,
                listings,
                source,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    for (d, items) in listings {
                        let norm = if d.trim_end_matches('/').is_empty() {
                            "/".to_owned()
                        } else {
                            d.trim_end_matches('/').to_owned()
                        };
                        if norm != "/" && !sess.sftp_expanded.contains(&norm) {
                            sess.sftp_expanded.push(norm.clone());
                        }
                        if norm == target_dir {
                            sess.sftp_entries.clone_from(&items);
                        }
                        sess.sftp_tree_cache.insert(norm, items);
                    }
                    match source {
                        SftpLoadSource::Initial => {
                            sess.pwd_tracker.init_home(&target_dir);
                            sess.pwd_tracker.set_verified_pwd(&target_dir);
                        }
                        SftpLoadSource::Follow => {
                            sess.pwd_tracker.set_verified_pwd(&target_dir);
                        }
                        SftpLoadSource::Manual => {}
                    }
                    sess.sftp_dir.clone_from(&target_dir);
                    let is_active = self
                        .active_session_idx
                        .and_then(|i| self.sessions.get(i))
                        .is_some_and(|s| s.session_id == session_id);
                    if is_active {
                        let norm_target = if target_dir.trim_end_matches('/').is_empty() {
                            "/".to_owned()
                        } else {
                            target_dir.trim_end_matches('/').to_owned()
                        };
                        self.sftp.pending_center_dir = Some(norm_target);
                    }
                }
            }
            UiEvent::SftpTreeChildren {
                session_id,
                dir,
                entries,
            } => {
                if let Some(sess) = self
                    .sessions
                    .iter_mut()
                    .find(|s| s.session_id == session_id)
                {
                    let norm = if dir.trim_end_matches('/').is_empty() {
                        "/".to_owned()
                    } else {
                        dir.trim_end_matches('/').to_owned()
                    };
                    sess.sftp_tree_cache.insert(norm, entries);
                }
            }
            UiEvent::TransferStarted {
                id,
                is_upload,
                file_name,
                local_path,
            } => {
                self.sftp.transfers.push(TransferRecord {
                    id,
                    is_upload,
                    file_name,
                    local_path,
                    transferred: 0,
                    total: 0,
                    bytes_per_sec: 0,
                    status: TransferItemStatus::Running,
                    error: None,
                });
                if self.sftp.transfers.len() > 100 {
                    self.sftp.transfers.remove(0);
                }
            }
            UiEvent::SftpFileLoaded {
                session_id,
                path,
                snapshot,
            } => {
                self.status_line = format!("已打开远程文件 {path}");
                self.sftp.editor = Some(SftpEditorModal {
                    session_id,
                    path,
                    content: snapshot.content,
                    revision: snapshot.revision,
                });
            }
            UiEvent::SftpFileSaved { path, result } => match result {
                SftpEditorSaveResult::Saved { revision, .. } => {
                    if let Some(ed) = &mut self.sftp.editor
                        && ed.path == path
                    {
                        ed.revision = revision;
                    }
                    self.status_line = format!("已安全保存远程文件 {path}");
                }
                SftpEditorSaveResult::Conflict { .. } => {
                    self.status_line = format!("保存冲突：{path} 已被远端修改，请重新打开");
                }
            },
            UiEvent::SftpError { message } => {
                if let Some(m) = self.sftp.props_modal.as_mut().filter(|m| m.loading) {
                    m.loading = false;
                    m.error = Some(message.clone());
                }
                self.status_line = format!("SFTP 错误: {message}");
            }
            UiEvent::SftpStatLoaded {
                session_id,
                path,
                result,
            } => {
                if let Some(m) = self
                    .sftp
                    .props_modal
                    .as_mut()
                    .filter(|m| m.session_id == session_id && m.entry.path == path)
                {
                    m.loading = false;
                    match result {
                        Ok(stat) => {
                            if let Some(bits) = crate::backend::parse_chmod_mode(&stat.mode) {
                                m.mode_bits = bits;
                                m.draft_valid = true;
                            }
                            m.error = None;
                            m.stat = Some(stat);
                        }
                        Err(err) => m.error = Some(err),
                    }
                }
            }
            UiEvent::SftpDownloadConflict {
                session_id,
                remote_path,
                download_dir,
                file_name,
            } => {
                let conflict = SftpConflictModal {
                    session_id,
                    remote_path,
                    download_dir,
                    file_name,
                };
                if self.sftp.conflict_modal.is_some() {
                    self.sftp.conflict_queue.push_back(conflict);
                } else {
                    self.sftp.conflict_modal = Some(conflict);
                }
            }
            UiEvent::TransferUpdate { event } => match event {
                TransferEvent::Progress {
                    transfer_id,
                    transferred_bytes,
                    total_bytes,
                    bytes_per_sec,
                } => {
                    if let Some(rec) = self.sftp.transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.transferred = transferred_bytes;
                        rec.total = total_bytes;
                        rec.bytes_per_sec = bytes_per_sec;
                        rec.status = TransferItemStatus::Running;
                    }
                    self.transfer_line = Some(format!(
                        "正在传输: {} / {} ({}/s)",
                        fmt_bytes(transferred_bytes),
                        fmt_bytes(total_bytes),
                        fmt_bytes(bytes_per_sec)
                    ));
                }
                TransferEvent::Completed {
                    transfer_id,
                    total_bytes,
                    elapsed_ms,
                } => {
                    if let Some(rec) = self.sftp.transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.transferred = total_bytes;
                        rec.total = total_bytes;
                        rec.status = TransferItemStatus::Completed;
                    }
                    if self.sftp.tab != SftpSidebarTab::Transfers {
                        self.sftp.transfers_unseen = self.sftp.transfers_unseen.saturating_add(1);
                    }
                    self.transfer_line = Some(format!(
                        "传输完成: {} ({elapsed_ms} ms)",
                        fmt_bytes(total_bytes)
                    ));
                }
                TransferEvent::Cancelled { transfer_id } => {
                    if let Some(rec) = self.sftp.transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.status = TransferItemStatus::Cancelled;
                    }
                    self.transfer_line = Some("传输已取消".to_owned());
                }
                TransferEvent::Failed {
                    transfer_id,
                    message,
                } => {
                    if let Some(rec) = self.sftp.transfers.iter_mut().find(|t| t.id == transfer_id)
                    {
                        rec.status = TransferItemStatus::Error;
                        rec.error = Some(message.clone());
                    }
                    if self.sftp.tab != SftpSidebarTab::Transfers {
                        self.sftp.transfers_unseen = self.sftp.transfers_unseen.saturating_add(1);
                        self.sftp.transfers_unseen_error = true;
                    }
                    self.transfer_line = Some(format!("传输失败: {message}"));
                }
            },
            // Only the variants listed in the routing arm of `handle_ui_event` arrive here.
            _ => {}
        }
    }
}
