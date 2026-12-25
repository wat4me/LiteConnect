use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::SessionRegistry;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

/// Local loopback TCP tunnel forwarding every incoming DB driver connection over an
/// existing SSH session via OpenSSH `direct-tcpip`.
#[derive(Debug)]
pub struct SshDbTunnel {
    pub local_port: u16,
    cancel: CancellationToken,
}

impl SshDbTunnel {
    pub async fn start(
        ssh: SessionRegistry,
        ssh_session_id: SessionId,
        remote_host: String,
        remote_port: u16,
    ) -> LcResult<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|err| LcError::Internal(format!("failed to bind local tunnel port: {err}")))?;
        let local_port = listener
            .local_addr()
            .map_err(|err| LcError::Internal(format!("failed to inspect tunnel port: {err}")))?
            .port();

        let cancel = CancellationToken::new();
        let loop_cancel = cancel.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = loop_cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((mut local_tcp, _peer)) => {
                                let ssh = ssh.clone();
                                let sid = ssh_session_id.clone();
                                let host = remote_host.clone();
                                let child_cancel = loop_cancel.child_token();
                                tokio::spawn(async move {
                                    match ssh.open_direct_tcpip(sid, host, remote_port).await {
                                        Ok(channel) => {
                                            let mut remote = channel.into_stream();
                                            tokio::select! {
                                                () = child_cancel.cancelled() => {}
                                                res = tokio::io::copy_bidirectional(&mut local_tcp, &mut remote) => {
                                                    if let Err(err) = res {
                                                        debug!(error = %err, "DB SSH tunnel stream ended");
                                                    }
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            warn!(error = %err, "DB SSH tunnel direct-tcpip failed");
                                        }
                                    }
                                });
                            }
                            Err(err) => {
                                warn!(error = %err, "DB SSH tunnel accept error");
                                break;
                            }
                        }
                    }
                }
            }
            debug!(local_port, "DB SSH tunnel closed");
        });

        Ok(Self { local_port, cancel })
    }

    pub fn close(&self) {
        self.cancel.cancel();
    }
}

impl Drop for SshDbTunnel {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
