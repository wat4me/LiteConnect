use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_protocol::{LcError, LcResult, SessionId, TerminalEvent, TerminalSize};
use russh::client::Handle;
use russh::{Channel, ChannelMsg, Disconnect};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::client::SshClientHandler;
use crate::registry::SessionRegistry;

const COALESCE_FLUSH_DELAY: Duration = Duration::from_millis(2);
const COALESCE_MAX_BYTES: usize = 16 * 1024;
const INPUT_CHANNEL_CAPACITY: usize = 256;

/// Adapter-supplied sink for streaming terminal events out of `lc-ssh`.
///
/// Returning `false` signals that the downstream consumer (e.g. a closed `WebView` window)
/// is gone and the session actor should stop streaming.
pub trait TerminalEventSink: Send + Sync + std::fmt::Debug + 'static {
    fn send(&self, event: TerminalEvent) -> bool;
}

/// Commands delivered from callers to a running SSH session actor.
#[derive(Debug)]
pub enum SessionInput {
    Write(Bytes),
    Resize(TerminalSize),
    OpenSftpChannel {
        reply: oneshot::Sender<LcResult<Channel<russh::client::Msg>>>,
    },
    OpenExecChannel {
        command: String,
        pty: Option<TerminalSize>,
        reply: oneshot::Sender<LcResult<Channel<russh::client::Msg>>>,
    },
    OpenUnixSocket {
        socket_path: String,
        reply: oneshot::Sender<LcResult<Channel<russh::client::Msg>>>,
    },
    OpenDirectTcpIp {
        remote_host: String,
        remote_port: u32,
        reply: oneshot::Sender<LcResult<Channel<russh::client::Msg>>>,
    },
    Disconnect,
}

/// Lightweight handle stored in `SessionRegistry` for lock-free input delivery.
#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub input_tx: mpsc::Sender<SessionInput>,
    pub cancel: CancellationToken,
}

/// Spawns the dedicated per-session Tokio Actor driving a live `russh` PTY channel.
pub(crate) fn spawn_pty_actor(
    session_id: SessionId,
    cancel: CancellationToken,
    registry: SessionRegistry,
    session_handle: Handle<SshClientHandler>,
    channel: Channel<russh::client::Msg>,
    sink: Arc<dyn TerminalEventSink>,
) -> ActiveSession {
    let (input_tx, input_rx) = mpsc::channel(INPUT_CHANNEL_CAPACITY);
    let actor_cancel = cancel.clone();

    tokio::spawn(run_pty_actor(
        session_id,
        actor_cancel,
        registry,
        session_handle,
        channel,
        input_rx,
        sink,
    ));

    ActiveSession { input_tx, cancel }
}

async fn run_pty_actor(
    session_id: SessionId,
    cancel: CancellationToken,
    registry: SessionRegistry,
    session_handle: Handle<SshClientHandler>,
    mut channel: Channel<russh::client::Msg>,
    mut input_rx: mpsc::Receiver<SessionInput>,
    sink: Arc<dyn TerminalEventSink>,
) {
    let mut pending_output: Vec<u8> = Vec::with_capacity(4096);
    let close_reason: Option<String>;

    let flush_sleep = tokio::time::sleep(COALESCE_FLUSH_DELAY);
    tokio::pin!(flush_sleep);
    let mut flush_armed = false;

    let session_handle = Arc::new(session_handle);
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                debug!(%session_id, "SSH session cancelled by application");
                close_reason = Some("closed by user".to_owned());
                break;
            }
            () = &mut flush_sleep, if flush_armed => {
                flush_armed = false;
                if !flush_pending(&session_id, &mut pending_output, sink.as_ref()) {
                    close_reason = Some("event consumer closed".to_owned());
                    break;
                }
            }
            maybe_input = input_rx.recv() => {
                if let Some(reason) = handle_session_input(
                    &session_id,
                    maybe_input,
                    &session_handle,
                    &channel,
                ).await {
                    close_reason = Some(reason);
                    break;
                }
            }
            maybe_msg = channel.wait() => {
                match maybe_msg {
                    Some(ChannelMsg::Data { data }) => {
                        pending_output.extend_from_slice(&data);
                        if pending_output.len() >= COALESCE_MAX_BYTES {
                            flush_armed = false;
                            if !flush_pending(&session_id, &mut pending_output, sink.as_ref()) {
                                close_reason = Some("event consumer closed".to_owned());
                                break;
                            }
                        } else if !flush_armed {
                            flush_sleep.as_mut().reset(tokio::time::Instant::now() + COALESCE_FLUSH_DELAY);
                            flush_armed = true;
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        pending_output.extend_from_slice(&data);
                        if !flush_armed {
                            flush_sleep.as_mut().reset(tokio::time::Instant::now() + COALESCE_FLUSH_DELAY);
                            flush_armed = true;
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        let _ = flush_pending(&session_id, &mut pending_output, sink.as_ref());
                        flush_armed = false;
                        let _ = sink.send(TerminalEvent::ExitStatus {
                            session_id: session_id.clone(),
                            code: exit_status,
                        });
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                        debug!(%session_id, "remote SSH channel closed");
                        close_reason = Some("remote closed".to_owned());
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
    }

    let _ = flush_pending(&session_id, &mut pending_output, sink.as_ref());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        let _ = channel.eof().await;
        let _ = channel.close().await;
        let _ = session_handle
            .disconnect(Disconnect::ByApplication, "closed", "en")
            .await;
    })
    .await;

    // Remove from registry (idempotent if already removed by explicit `close()`).
    let _ = registry.close(session_id.clone()).await;

    let _ = sink.send(TerminalEvent::Closed {
        session_id,
        reason: close_reason,
    });
}

async fn handle_session_input(
    session_id: &SessionId,
    input: Option<SessionInput>,
    session_handle: &Arc<Handle<SshClientHandler>>,
    channel: &Channel<russh::client::Msg>,
) -> Option<String> {
    match input {
        Some(SessionInput::Write(bytes)) => {
            if let Err(err) = channel.data(bytes.as_ref()).await {
                warn!(%session_id, error = %err, "failed to write PTY input");
                return Some(format!("write failed: {err}"));
            }
            None
        }
        Some(SessionInput::Resize(size)) => {
            let cols = size.cols.max(1);
            let rows = size.rows.max(1);
            if let Err(err) = channel.window_change(cols, rows, 0, 0).await {
                warn!(%session_id, cols, rows, error = %err, "failed to resize PTY");
            }
            None
        }
        Some(SessionInput::OpenSftpChannel { reply }) => {
            let h = Arc::clone(session_handle);
            tokio::spawn(async move {
                let _ = reply.send(open_sftp_channel(&h).await);
            });
            None
        }
        Some(SessionInput::OpenExecChannel {
            command,
            pty,
            reply,
        }) => {
            let h = Arc::clone(session_handle);
            tokio::spawn(async move {
                let _ = reply.send(open_exec_channel(&h, &command, pty).await);
            });
            None
        }
        Some(SessionInput::OpenUnixSocket { socket_path, reply }) => {
            let h = Arc::clone(session_handle);
            tokio::spawn(async move {
                let _ = reply.send(open_unix_socket_channel(&h, &socket_path).await);
            });
            None
        }
        Some(SessionInput::OpenDirectTcpIp {
            remote_host,
            remote_port,
            reply,
        }) => {
            let h = Arc::clone(session_handle);
            tokio::spawn(async move {
                let _ = reply.send(open_direct_tcpip_channel(&h, &remote_host, remote_port).await);
            });
            None
        }
        Some(SessionInput::Disconnect) | None => {
            debug!(%session_id, "disconnect requested on input channel");
            Some("disconnected".to_owned())
        }
    }
}

fn flush_pending(
    session_id: &SessionId,
    pending: &mut Vec<u8>,
    sink: &dyn TerminalEventSink,
) -> bool {
    if pending.is_empty() {
        return true;
    }
    let data_b64 = BASE64.encode(&pending);
    pending.clear();
    sink.send(TerminalEvent::Data {
        session_id: session_id.clone(),
        data_b64,
    })
}

async fn open_sftp_channel(
    session_handle: &Handle<SshClientHandler>,
) -> LcResult<Channel<russh::client::Msg>> {
    let channel = session_handle
        .channel_open_session()
        .await
        .map_err(|err| LcError::Ssh(format!("failed to open SFTP SSH channel: {err}")))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|err| LcError::Ssh(format!("failed to start SFTP subsystem: {err}")))?;
    Ok(channel)
}

async fn open_exec_channel(
    session_handle: &Handle<SshClientHandler>,
    command: &str,
    pty: Option<TerminalSize>,
) -> LcResult<Channel<russh::client::Msg>> {
    let channel = session_handle
        .channel_open_session()
        .await
        .map_err(|err| LcError::Ssh(format!("failed to open SSH exec channel: {err}")))?;
    if let Some(size) = pty {
        channel
            .request_pty(
                true,
                "xterm-256color",
                size.cols.max(1),
                size.rows.max(1),
                0,
                0,
                &[],
            )
            .await
            .map_err(|err| LcError::Ssh(format!("failed to allocate exec PTY: {err}")))?;
    }
    channel
        .exec(true, command)
        .await
        .map_err(|err| LcError::Ssh(format!("failed to start SSH exec command: {err}")))?;
    Ok(channel)
}

async fn open_unix_socket_channel(
    session_handle: &Handle<SshClientHandler>,
    socket_path: &str,
) -> LcResult<Channel<russh::client::Msg>> {
    session_handle
        .channel_open_direct_streamlocal(socket_path)
        .await
        .map_err(|err| {
            LcError::Ssh(format!(
                "failed to open SSH streamlocal `{socket_path}`: {err}"
            ))
        })
}

async fn open_direct_tcpip_channel(
    session_handle: &Handle<SshClientHandler>,
    remote_host: &str,
    remote_port: u32,
) -> LcResult<Channel<russh::client::Msg>> {
    session_handle
        .channel_open_direct_tcpip(remote_host, remote_port, "127.0.0.1", 0)
        .await
        .map_err(|err| {
            LcError::Ssh(format!(
                "failed to open SSH direct-tcpip `{remote_host}:{remote_port}`: {err}"
            ))
        })
}
