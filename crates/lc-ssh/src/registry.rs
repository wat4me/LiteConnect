use bytes::Bytes;
use lc_protocol::{
    LcError, LcResult, SessionId, SessionSnapshot, SessionState, SshConnectRequest, TerminalEvent,
    TerminalSize,
};
use russh::{Channel, ChannelMsg};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

/// Output collected from a non-interactive SSH `exec` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<u32>,
}

use crate::client::connect_and_open_pty;
use crate::host_key::HostKeyStore;
use crate::session_actor::{ActiveSession, SessionInput, TerminalEventSink, spawn_pty_actor};
use crate::sftp::SftpClient;

/// Request payload to register a newly created SSH session in the registry actor.
#[derive(Debug, Clone)]
pub struct RegisterSessionRequest {
    pub connection_id: String,
    pub host: String,
    pub port: u16,
    pub username: String,
}

/// Handle returned to the session task; cancelling the token tears down all child tasks.
#[derive(Debug, Clone)]
pub struct SessionHandle {
    pub session_id: SessionId,
    pub generation: u64,
    pub cancel: CancellationToken,
}

#[derive(Debug)]
struct SessionRecord {
    snapshot: SessionSnapshot,
    cancel: CancellationToken,
    input_tx: Option<mpsc::Sender<SessionInput>>,
    sftp: Option<Arc<SftpClient>>,
}

#[derive(Debug)]
enum Command {
    Register {
        req: RegisterSessionRequest,
        reply: oneshot::Sender<SessionHandle>,
    },
    AttachActive {
        session_id: SessionId,
        generation: u64,
        active: ActiveSession,
        reply: oneshot::Sender<LcResult<SessionSnapshot>>,
    },
    LookupInput {
        session_id: SessionId,
        reply: oneshot::Sender<LcResult<mpsc::Sender<SessionInput>>>,
    },
    LookupSftp {
        session_id: SessionId,
        reply: oneshot::Sender<LcResult<Option<Arc<SftpClient>>>>,
    },
    AttachSftp {
        session_id: SessionId,
        client: Arc<SftpClient>,
        reply: oneshot::Sender<LcResult<Arc<SftpClient>>>,
    },
    SetState {
        session_id: SessionId,
        generation: u64,
        state: SessionState,
        reply: oneshot::Sender<LcResult<SessionSnapshot>>,
    },
    Close {
        session_id: SessionId,
        reply: oneshot::Sender<bool>,
    },
    List {
        reply: oneshot::Sender<Vec<SessionSnapshot>>,
    },
    Shutdown {
        reply: oneshot::Sender<usize>,
    },
}

/// Actor-based registry managing live SSH session lifecycles without shared locks across `.await`.
///
/// Cloning `SessionRegistry` is cheap (an `mpsc::Sender` clone) and safe to share across
/// Tauri commands, N-API bridges, and background tasks.
#[derive(Debug, Clone)]
pub struct SessionRegistry {
    tx: mpsc::Sender<Command>,
}

impl SessionRegistry {
    /// Spawns the registry actor on the current Tokio runtime.
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(run_actor(rx));
        Self { tx }
    }

    pub async fn register(&self, req: RegisterSessionRequest) -> LcResult<SessionHandle> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::Register {
                req,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))
    }

    /// Connects to an SSH server, opens a PTY shell, spawns its dedicated session actor,
    /// and registers it for lock-free input/resize routing.
    pub async fn open_ssh_session(
        &self,
        req: SshConnectRequest,
        host_key_store: Arc<dyn HostKeyStore>,
        event_sink: Arc<dyn TerminalEventSink>,
    ) -> LcResult<SessionSnapshot> {
        let connection_id = req
            .connection_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("adhoc:{}:{}", req.host.trim(), req.port));

        let handle = self
            .register(RegisterSessionRequest {
                connection_id,
                host: req.host.trim().to_owned(),
                port: req.port,
                username: req.username.clone(),
            })
            .await?;

        let _ = event_sink.send(TerminalEvent::StateChanged {
            session_id: handle.session_id.clone(),
            state: SessionState::Connecting,
            generation: handle.generation,
        });

        let opened = match connect_and_open_pty(&req, host_key_store).await {
            Ok(opened) => opened,
            Err(err) => {
                let _ = self.close(handle.session_id.clone()).await;
                return Err(err);
            }
        };

        let active = spawn_pty_actor(
            handle.session_id.clone(),
            handle.cancel.clone(),
            self.clone(),
            opened.handle,
            opened.channel,
            Arc::clone(&event_sink),
        );

        let snapshot = self
            .attach_active(handle.session_id.clone(), handle.generation, active)
            .await?;

        let _ = event_sink.send(TerminalEvent::StateChanged {
            session_id: snapshot.session_id.clone(),
            state: SessionState::Connected,
            generation: snapshot.generation,
        });

        Ok(snapshot)
    }

    async fn attach_active(
        &self,
        session_id: SessionId,
        generation: u64,
        active: ActiveSession,
    ) -> LcResult<SessionSnapshot> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::AttachActive {
                session_id,
                generation,
                active,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))?
    }

    async fn lookup_input(&self, session_id: SessionId) -> LcResult<mpsc::Sender<SessionInput>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::LookupInput {
                session_id,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))?
    }

    /// Writes raw bytes to a live PTY session without blocking the central registry actor.
    pub async fn write_input(&self, session_id: SessionId, data: Bytes) -> LcResult<()> {
        let input_tx = self.lookup_input(session_id.clone()).await?;
        input_tx
            .send(SessionInput::Write(data))
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))
    }

    /// Resizes a live PTY session window.
    pub async fn resize(&self, session_id: SessionId, size: TerminalSize) -> LcResult<()> {
        let input_tx = self.lookup_input(session_id.clone()).await?;
        input_tx
            .send(SessionInput::Resize(size))
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))
    }

    /// Lazily opens and caches an SFTP subsystem multiplexed over the existing SSH session.
    pub async fn open_sftp(&self, session_id: SessionId) -> LcResult<Arc<SftpClient>> {
        if let Some(existing) = self.lookup_sftp(session_id.clone()).await? {
            return Ok(existing);
        }

        let input_tx = self.lookup_input(session_id.clone()).await?;
        let (chan_tx, chan_rx) = oneshot::channel();
        input_tx
            .send(SessionInput::OpenSftpChannel { reply: chan_tx })
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?;

        let channel = chan_rx
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))??;

        let client = Arc::new(SftpClient::from_stream(channel.into_stream()).await?);
        self.attach_sftp(session_id, client).await
    }

    /// Opens a multiplexed SSH `exec` channel (with optional PTY) on an existing session.
    pub async fn open_exec_channel(
        &self,
        session_id: SessionId,
        command: impl Into<String>,
        pty: Option<TerminalSize>,
    ) -> LcResult<Channel<russh::client::Msg>> {
        let input_tx = self.lookup_input(session_id.clone()).await?;
        let (chan_tx, chan_rx) = oneshot::channel();
        input_tx
            .send(SessionInput::OpenExecChannel {
                command: command.into(),
                pty,
                reply: chan_tx,
            })
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?;
        chan_rx
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?
    }

    /// Opens an OpenSSH `direct-streamlocal@openssh.com` Unix domain socket channel on an existing session.
    pub async fn open_unix_socket(
        &self,
        session_id: SessionId,
        socket_path: impl Into<String>,
    ) -> LcResult<Channel<russh::client::Msg>> {
        let input_tx = self.lookup_input(session_id.clone()).await?;
        let (chan_tx, chan_rx) = oneshot::channel();
        input_tx
            .send(SessionInput::OpenUnixSocket {
                socket_path: socket_path.into(),
                reply: chan_tx,
            })
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?;
        chan_rx
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?
    }

    /// Opens a `direct-tcpip` forwarded TCP channel through an existing SSH session.
    pub async fn open_direct_tcpip(
        &self,
        session_id: SessionId,
        remote_host: impl Into<String>,
        remote_port: u16,
    ) -> LcResult<Channel<russh::client::Msg>> {
        let input_tx = self.lookup_input(session_id.clone()).await?;
        let (chan_tx, chan_rx) = oneshot::channel();
        input_tx
            .send(SessionInput::OpenDirectTcpIp {
                remote_host: remote_host.into(),
                remote_port: u32::from(remote_port),
                reply: chan_tx,
            })
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?;
        chan_rx
            .await
            .map_err(|_| LcError::SessionClosed(session_id.to_string()))?
    }

    /// Runs a short-lived non-interactive command on an existing SSH session and collects stdout/stderr.
    pub async fn exec_command(
        &self,
        session_id: SessionId,
        command: impl Into<String>,
        timeout: Duration,
    ) -> LcResult<ExecOutput> {
        let cmd = command.into();
        let deadline = tokio::time::Instant::now() + timeout;
        let mut channel = tokio::time::timeout_at(
            deadline,
            self.open_exec_channel(session_id, cmd, None),
        )
        .await
        .map_err(|_| {
            LcError::ConnectTimeout(format!(
                "SSH exec open timed out after {}s",
                timeout.as_secs()
            ))
        })??;
        let work = async {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut exit_code = None;
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        stderr.extend_from_slice(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            ExecOutput {
                stdout,
                stderr,
                exit_code,
            }
        };

        if let Ok(out) = tokio::time::timeout_at(deadline, work).await {
            Ok(out)
        } else {
            let _ = channel.close().await;
            Err(LcError::ConnectTimeout(format!(
                "SSH exec timed out after {}s",
                timeout.as_secs()
            )))
        }
    }

    async fn lookup_sftp(&self, session_id: SessionId) -> LcResult<Option<Arc<SftpClient>>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::LookupSftp {
                session_id,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))?
    }

    async fn attach_sftp(
        &self,
        session_id: SessionId,
        client: Arc<SftpClient>,
    ) -> LcResult<Arc<SftpClient>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::AttachSftp {
                session_id,
                client,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))?
    }

    /// Transitions a session's state only if `generation` still matches the active epoch.
    /// Prevents stale disconnect/reconnect callbacks from corrupting newer sessions.
    pub async fn set_state(
        &self,
        session_id: SessionId,
        generation: u64,
        state: SessionState,
    ) -> LcResult<SessionSnapshot> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::SetState {
                session_id,
                generation,
                state,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))?
    }

    pub async fn close(&self, session_id: SessionId) -> LcResult<bool> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::Close {
                session_id,
                reply: reply_tx,
            })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))
    }

    pub async fn list_snapshots(&self) -> LcResult<Vec<SessionSnapshot>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::List { reply: reply_tx })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))
    }

    pub async fn shutdown_all(&self) -> LcResult<usize> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::Shutdown { reply: reply_tx })
            .await
            .map_err(|_| LcError::Internal("session registry actor stopped".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| LcError::Internal("session registry actor dropped reply".to_owned()))
    }
}

struct RegistryState {
    sessions: HashMap<SessionId, SessionRecord>,
    next_generation: u64,
}

impl RegistryState {
    fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            next_generation: 1,
        }
    }

    fn register(&mut self, req: RegisterSessionRequest) -> SessionHandle {
        let session_id = SessionId::generate();
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        let cancel = CancellationToken::new();

        let snapshot = SessionSnapshot {
            session_id: session_id.clone(),
            connection_id: req.connection_id,
            host: req.host,
            port: req.port,
            username: req.username,
            state: SessionState::Connecting,
            has_sftp: false,
            generation,
        };

        debug!(%session_id, generation, "registered SSH session");
        self.sessions.insert(
            session_id.clone(),
            SessionRecord {
                snapshot,
                cancel: cancel.clone(),
                input_tx: None,
                sftp: None,
            },
        );

        SessionHandle {
            session_id,
            generation,
            cancel,
        }
    }

    fn attach_active(
        &mut self,
        session_id: &SessionId,
        generation: u64,
        active: ActiveSession,
    ) -> LcResult<SessionSnapshot> {
        match self.sessions.get_mut(session_id) {
            None => {
                active.cancel.cancel();
                Err(LcError::SessionClosed(session_id.to_string()))
            }
            Some(record) if record.snapshot.generation != generation => {
                active.cancel.cancel();
                Err(LcError::InvalidInput(format!(
                    "stale session generation {generation} (current {})",
                    record.snapshot.generation
                )))
            }
            Some(record) => {
                record.input_tx = Some(active.input_tx);
                record.snapshot.state = SessionState::Connected;
                Ok(record.snapshot.clone())
            }
        }
    }

    fn lookup_input(&self, session_id: &SessionId) -> LcResult<mpsc::Sender<SessionInput>> {
        match self.sessions.get(session_id) {
            Some(record) => match &record.input_tx {
                Some(tx) => Ok(tx.clone()),
                None => Err(LcError::SessionClosed(format!(
                    "{session_id} is not connected yet"
                ))),
            },
            None => Err(LcError::SessionClosed(session_id.to_string())),
        }
    }

    fn set_state(
        &mut self,
        session_id: &SessionId,
        generation: u64,
        state: SessionState,
    ) -> LcResult<SessionSnapshot> {
        match self.sessions.get_mut(session_id) {
            None => Err(LcError::NotFound(format!("session `{session_id}`"))),
            Some(record) if record.snapshot.generation != generation => {
                Err(LcError::InvalidInput(format!(
                    "stale session generation {generation} (current {})",
                    record.snapshot.generation
                )))
            }
            Some(record) => {
                record.snapshot.state = state;
                Ok(record.snapshot.clone())
            }
        }
    }

    fn lookup_sftp(&self, session_id: &SessionId) -> LcResult<Option<Arc<SftpClient>>> {
        match self.sessions.get(session_id) {
            Some(record) => Ok(record.sftp.clone()),
            None => Err(LcError::SessionClosed(session_id.to_string())),
        }
    }

    fn attach_sftp(
        &mut self,
        session_id: &SessionId,
        client: Arc<SftpClient>,
    ) -> LcResult<Arc<SftpClient>> {
        if let Some(record) = self.sessions.get_mut(session_id) {
            if let Some(existing) = &record.sftp {
                let _ = client.close();
                return Ok(Arc::clone(existing));
            }
            record.snapshot.has_sftp = true;
            record.sftp = Some(Arc::clone(&client));
            Ok(client)
        } else {
            let _ = client.close();
            Err(LcError::SessionClosed(session_id.to_string()))
        }
    }

    fn close(&mut self, session_id: &SessionId) -> bool {
        if let Some(record) = self.sessions.remove(session_id) {
            if let Some(sftp) = record.sftp {
                let _ = sftp.close();
            }
            record.cancel.cancel();
            info!(%session_id, "closed SSH session");
            true
        } else {
            false
        }
    }

    fn list(&self) -> Vec<SessionSnapshot> {
        let mut list: Vec<SessionSnapshot> = self
            .sessions
            .values()
            .map(|record| record.snapshot.clone())
            .collect();
        list.sort_by_key(|item| item.generation);
        list
    }

    fn shutdown(&mut self) -> usize {
        let count = self.sessions.len();
        for (id, record) in self.sessions.drain() {
            record.cancel.cancel();
            debug!(%id, "cancelled SSH session on shutdown");
        }
        count
    }
}

async fn run_actor(mut rx: mpsc::Receiver<Command>) {
    let mut state = RegistryState::new();

    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::Register { req, reply } => {
                let _ = reply.send(state.register(req));
            }
            Command::AttachActive {
                session_id,
                generation,
                active,
                reply,
            } => {
                let _ = reply.send(state.attach_active(&session_id, generation, active));
            }
            Command::LookupInput { session_id, reply } => {
                let _ = reply.send(state.lookup_input(&session_id));
            }
            Command::LookupSftp { session_id, reply } => {
                let _ = reply.send(state.lookup_sftp(&session_id));
            }
            Command::AttachSftp {
                session_id,
                client,
                reply,
            } => {
                let _ = reply.send(state.attach_sftp(&session_id, client));
            }
            Command::SetState {
                session_id,
                generation,
                state: next_state,
                reply,
            } => {
                let _ = reply.send(state.set_state(&session_id, generation, next_state));
            }
            Command::Close { session_id, reply } => {
                let _ = reply.send(state.close(&session_id));
            }
            Command::List { reply } => {
                let _ = reply.send(state.list());
            }
            Command::Shutdown { reply } => {
                let _ = reply.send(state.shutdown());
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn session_lifecycle_and_generation_guard() -> LcResult<()> {
        let registry = SessionRegistry::spawn();
        let handle = registry
            .register(RegisterSessionRequest {
                connection_id: "conn-1".to_owned(),
                host: "10.0.0.2".to_owned(),
                port: 22,
                username: "ubuntu".to_owned(),
            })
            .await?;

        assert!(!handle.cancel.is_cancelled());

        let updated = registry
            .set_state(
                handle.session_id.clone(),
                handle.generation,
                SessionState::Connected,
            )
            .await?;
        assert_eq!(updated.state, SessionState::Connected);

        // Stale generation updates must be rejected.
        let stale = registry
            .set_state(
                handle.session_id.clone(),
                handle.generation + 99,
                SessionState::Closed,
            )
            .await;
        assert!(matches!(stale, Err(LcError::InvalidInput(_))));

        let snapshots = registry.list_snapshots().await?;
        assert_eq!(snapshots.len(), 1);

        assert!(registry.close(handle.session_id.clone()).await?);
        assert!(handle.cancel.is_cancelled());
        assert!(registry.list_snapshots().await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_cancels_all_active_sessions() -> LcResult<()> {
        let registry = SessionRegistry::spawn();
        let h1 = registry
            .register(RegisterSessionRequest {
                connection_id: "c1".to_owned(),
                host: "10.0.0.1".to_owned(),
                port: 22,
                username: "root".to_owned(),
            })
            .await?;
        let h2 = registry
            .register(RegisterSessionRequest {
                connection_id: "c2".to_owned(),
                host: "10.0.0.2".to_owned(),
                port: 22,
                username: "root".to_owned(),
            })
            .await?;

        let closed = registry.shutdown_all().await?;
        assert_eq!(closed, 2);
        assert!(h1.cancel.is_cancelled());
        assert!(h2.cancel.is_cancelled());
        Ok(())
    }
}
