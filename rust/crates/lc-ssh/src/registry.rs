use lc_protocol::{LcError, LcResult, SessionId, SessionSnapshot, SessionState};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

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
}

#[derive(Debug)]
enum Command {
    Register {
        req: RegisterSessionRequest,
        reply: oneshot::Sender<SessionHandle>,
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

async fn run_actor(mut rx: mpsc::Receiver<Command>) {
    let mut sessions: HashMap<SessionId, SessionRecord> = HashMap::new();
    let mut next_generation: u64 = 1;

    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::Register { req, reply } => {
                let session_id = SessionId::generate();
                let generation = next_generation;
                next_generation = next_generation.saturating_add(1);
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
                sessions.insert(
                    session_id.clone(),
                    SessionRecord {
                        snapshot,
                        cancel: cancel.clone(),
                    },
                );

                let _ = reply.send(SessionHandle {
                    session_id,
                    generation,
                    cancel,
                });
            }
            Command::SetState {
                session_id,
                generation,
                state,
                reply,
            } => {
                let result = match sessions.get_mut(&session_id) {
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
                };
                let _ = reply.send(result);
            }
            Command::Close { session_id, reply } => {
                let removed = sessions.remove(&session_id);
                let existed = if let Some(record) = removed {
                    record.cancel.cancel();
                    info!(%session_id, "closed SSH session");
                    true
                } else {
                    false
                };
                let _ = reply.send(existed);
            }
            Command::List { reply } => {
                let mut list: Vec<SessionSnapshot> =
                    sessions.values().map(|r| r.snapshot.clone()).collect();
                list.sort_by_key(|item| item.generation);
                let _ = reply.send(list);
            }
            Command::Shutdown { reply } => {
                let count = sessions.len();
                for (id, record) in sessions.drain() {
                    record.cancel.cancel();
                    debug!(%id, "cancelled SSH session on shutdown");
                }
                let _ = reply.send(count);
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
