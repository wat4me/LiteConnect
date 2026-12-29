use lc_protocol::{LcError, LcResult, SshConnectRequest};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh::{
    Channel, Disconnect,
    client::{self, Handle},
};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tracing::{debug, info};

use crate::host_key::{HostKeyReject, HostKeyStore, verify_host_key};
use crate::x11::{X11ForwardTarget, prepare_x11_target, rewrite_x11_setup_prefix};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 15;
const DEFAULT_KEEPALIVE_INTERVAL_SECS: u64 = 30;
const DEFAULT_KEEPALIVE_MAX: usize = 3;

/// `russh` client handler enforcing strict non-TOFU host-key verification.
#[derive(Debug)]
pub struct SshClientHandler {
    host: String,
    port: u16,
    host_key_store: Arc<dyn HostKeyStore>,
    rejected_host_key: Arc<Mutex<Option<HostKeyReject>>>,
    x11_target: Arc<Mutex<Option<Arc<X11ForwardTarget>>>>,
}

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fingerprint = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();

        match verify_host_key(
            self.host_key_store.as_ref(),
            &self.host,
            self.port,
            &fingerprint,
        ) {
            Ok(()) => {
                debug!(host = %self.host, port = self.port, %fingerprint, "host key verified");
                Ok(true)
            }
            Err(reject) => {
                if let Ok(mut guard) = self.rejected_host_key.lock() {
                    *guard = Some(reject);
                }
                Ok(false)
            }
        }
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<client::Msg>,
        originator_address: &str,
        originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self.x11_target.lock().ok().and_then(|guard| guard.clone());
        let Some(target) = target else {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };
        debug!(
            originator_address,
            originator_port,
            target_host = %target.host,
            target_port = target.port,
            "accepting remote X11 channel"
        );
        reply.accept().await;
        tokio::spawn(async move {
            match TcpStream::connect((target.host.as_str(), target.port)).await {
                Ok(mut local_tcp) => {
                    let _ = local_tcp.set_nodelay(true);
                    let mut ssh_stream = channel.into_stream();
                    if let Some(auth) = target.auth_rewrite.clone() {
                        let mut prefix = Vec::with_capacity(64);
                        let mut tmp = [0u8; 64];
                        let rewritten = loop {
                            let read_res = tokio::time::timeout(
                                Duration::from_secs(5),
                                ssh_stream.read(&mut tmp),
                            )
                            .await;
                            let Ok(Ok(n)) = read_res else {
                                tracing::warn!("X11 authorization setup timed out or failed");
                                return;
                            };
                            if n == 0 {
                                return;
                            }
                            prefix.extend_from_slice(&tmp[..n]);
                            match rewrite_x11_setup_prefix(&prefix, &auth) {
                                Ok(Some(out)) => break out,
                                Ok(None) => {
                                    if prefix.len() > 256 {
                                        tracing::warn!("X11 setup prefix exceeded limit");
                                        return;
                                    }
                                }
                                Err(msg) => {
                                    tracing::warn!(reason = msg, "rejected X11 channel auth");
                                    return;
                                }
                            }
                        };
                        if let Err(err) = local_tcp.write_all(&rewritten).await {
                            tracing::warn!(%err, "failed to forward rewritten X11 setup packet");
                            return;
                        }
                    }
                    if let Err(err) =
                        tokio::io::copy_bidirectional(&mut ssh_stream, &mut local_tcp).await
                    {
                        debug!(%err, "X11 forwarding bridge ended with error");
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        %err,
                        host = %target.host,
                        port = target.port,
                        "failed to connect local X11 display server"
                    );
                }
            }
        });
        Ok(())
    }
}

pub(crate) struct OpenedPty {
    pub handle: Handle<SshClientHandler>,
    pub channel: Channel<client::Msg>,
}

/// Connects to an SSH server, verifies its host key, authenticates, and opens an interactive PTY shell.
pub(crate) async fn connect_and_open_pty(
    req: &SshConnectRequest,
    host_key_store: Arc<dyn HostKeyStore>,
) -> LcResult<OpenedPty> {
    let host = req.host.trim();
    if host.is_empty() {
        return Err(LcError::InvalidInput(
            "SSH host must not be empty".to_owned(),
        ));
    }
    if req.username.trim().is_empty() {
        return Err(LcError::InvalidInput(
            "SSH username must not be empty".to_owned(),
        ));
    }

    let keepalive_secs = req
        .keepalive_interval_secs
        .unwrap_or(DEFAULT_KEEPALIVE_INTERVAL_SECS);
    let keepalive_interval = (keepalive_secs > 0).then(|| Duration::from_secs(keepalive_secs));

    let config = Arc::new(client::Config {
        keepalive_interval,
        keepalive_max: DEFAULT_KEEPALIVE_MAX,
        ..client::Config::default()
    });

    let x11_target = if req.x11_forwarding == Some(true) {
        let x11_host = req
            .x11_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("127.0.0.1");
        let x11_mode = req.x11_mode.unwrap_or(lc_protocol::X11Mode::Auto);
        let x11_display = req.x11_display.unwrap_or(0);
        prepare_x11_target(
            x11_mode,
            x11_host,
            x11_display,
            req.x11_auto_start.unwrap_or(true),
            req.x11_executable.as_deref(),
        )
        .await
        .map(Arc::new)
    } else {
        None
    };

    let rejected_host_key: Arc<Mutex<Option<HostKeyReject>>> = Arc::new(Mutex::new(None));
    let active_x11_target: Arc<Mutex<Option<Arc<X11ForwardTarget>>>> = Arc::new(Mutex::new(None));
    let handler = SshClientHandler {
        host: host.to_owned(),
        port: req.port,
        host_key_store,
        rejected_host_key: Arc::clone(&rejected_host_key),
        x11_target: Arc::clone(&active_x11_target),
    };

    let timeout_secs = req
        .connect_timeout_secs
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS)
        .max(1);
    let addr = (host, req.port);

    let connect_result = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        client::connect(config, addr, handler),
    )
    .await;

    let mut session = match connect_result {
        Ok(Ok(handle)) => handle,
        Ok(Err(err)) => {
            if let Ok(mut guard) = rejected_host_key.lock()
                && let Some(reject) = guard.take()
            {
                return Err(LcError::from(reject));
            }
            return Err(LcError::Ssh(format!(
                "failed to connect to {host}:{}: {err}",
                req.port
            )));
        }
        Err(_) => {
            return Err(LcError::ConnectTimeout(format!(
                "{host}:{} did not respond within {timeout_secs}s",
                req.port
            )));
        }
    };

    authenticate_session(&mut session, req).await?;

    let channel = session
        .channel_open_session()
        .await
        .map_err(|err| LcError::Ssh(format!("failed to open SSH session channel: {err}")))?;

    let cols = req.cols.max(1);
    let rows = req.rows.max(1);
    channel
        .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
        .await
        .map_err(|err| LcError::Ssh(format!("failed to allocate PTY: {err}")))?;

    if let Some(target) = x11_target {
        match channel
            .request_x11(
                true,
                false,
                "MIT-MAGIC-COOKIE-1",
                target.remote_cookie_hex.as_str(),
                0,
            )
            .await
        {
            Ok(()) => {
                if let Ok(mut guard) = active_x11_target.lock() {
                    *guard = Some(target);
                }
            }
            Err(err) => {
                tracing::warn!(%err, "remote server rejected X11 forwarding; continuing plain shell");
            }
        }
    }

    channel
        .request_shell(true)
        .await
        .map_err(|err| LcError::Ssh(format!("failed to start interactive shell: {err}")))?;

    info!(host, port = req.port, user = %req.username, cols, rows, "SSH PTY session ready");
    Ok(OpenedPty {
        handle: session,
        channel,
    })
}

/// Structured connection test / diagnostic result aligned with `ConnectionForm.vue`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshDiagnoseResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tcp_latency: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_ready_latency: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_latency: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_unknown: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_base64: Option<String>,
}

impl SshDiagnoseResult {
    fn failed(stage: &str, error: String) -> Self {
        Self {
            ok: false,
            latency: None,
            tcp_latency: None,
            ssh_ready_latency: None,
            total_latency: None,
            stage: Some(stage.to_owned()),
            error: Some(error),
            host_key_host: None,
            host_key_port: None,
            host_key_role: None,
            existing_fingerprint: None,
            new_fingerprint: None,
            host_key_unknown: None,
            host_key_base64: None,
        }
    }
}

/// Runs a full non-interactive SSH connectivity test (TCP -> SSH handshake + host key -> auth)
/// and disconnects cleanly without leaving a session registered.
pub async fn diagnose_connection(
    req: &SshConnectRequest,
    host_key_store: Arc<dyn HostKeyStore>,
) -> SshDiagnoseResult {
    let host = req.host.trim();
    if host.is_empty() {
        return SshDiagnoseResult::failed("tcp", "SSH host must not be empty".to_owned());
    }
    if req.username.trim().is_empty() {
        return SshDiagnoseResult::failed("auth", "SSH username must not be empty".to_owned());
    }

    let timeout_secs = req
        .connect_timeout_secs
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS)
        .max(1);
    let started = Instant::now();

    // 1. Measure raw TCP reachability.
    let tcp_started = Instant::now();
    let tcp_probe = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        TcpStream::connect((host, req.port)),
    )
    .await;
    match tcp_probe {
        Ok(Ok(stream)) => drop(stream),
        Ok(Err(err)) => {
            return SshDiagnoseResult::failed("tcp", format!("TCP connect failed: {err}"));
        }
        Err(_) => {
            return SshDiagnoseResult::failed(
                "tcp",
                format!("TCP connect timed out after {timeout_secs}s"),
            );
        }
    }
    let tcp_ms = u64::try_from(tcp_started.elapsed().as_millis()).unwrap_or(u64::MAX);

    // 2. SSH handshake + strict host-key verification.
    let ssh_started = Instant::now();
    let config = Arc::new(client::Config::default());
    let rejected_host_key: Arc<Mutex<Option<HostKeyReject>>> = Arc::new(Mutex::new(None));
    let handler = SshClientHandler {
        host: host.to_owned(),
        port: req.port,
        host_key_store,
        rejected_host_key: Arc::clone(&rejected_host_key),
        x11_target: Arc::new(Mutex::new(None)),
    };

    let connect_result = tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        client::connect(config, (host, req.port), handler),
    )
    .await;

    let mut session = match connect_result {
        Ok(Ok(handle)) => handle,
        Ok(Err(err)) => {
            if let Ok(mut guard) = rejected_host_key.lock()
                && let Some(reject) = guard.take()
            {
                return host_key_reject_to_diagnose(reject, tcp_ms);
            }
            return SshDiagnoseResult::failed("ssh", format!("SSH handshake failed: {err}"));
        }
        Err(_) => {
            return SshDiagnoseResult::failed(
                "ssh",
                format!("SSH handshake timed out after {timeout_secs}s"),
            );
        }
    };

    // 3. Authentication.
    if let Err(err) = authenticate_session(&mut session, req).await {
        let _ = session
            .disconnect(Disconnect::ByApplication, "diagnose-failed", "en")
            .await;
        return SshDiagnoseResult::failed("auth", err.to_string());
    }

    let ssh_ready_ms = u64::try_from(ssh_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let _ = session
        .disconnect(Disconnect::ByApplication, "diagnose-ok", "en")
        .await;
    let total_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    SshDiagnoseResult {
        ok: true,
        latency: Some(total_ms),
        tcp_latency: Some(tcp_ms),
        ssh_ready_latency: Some(ssh_ready_ms),
        total_latency: Some(total_ms),
        stage: Some("ready".to_owned()),
        error: None,
        host_key_host: None,
        host_key_port: None,
        host_key_role: None,
        existing_fingerprint: None,
        new_fingerprint: None,
        host_key_unknown: None,
        host_key_base64: None,
    }
}

fn host_key_reject_to_diagnose(reject: HostKeyReject, tcp_ms: u64) -> SshDiagnoseResult {
    match reject {
        HostKeyReject::Unknown {
            host,
            port,
            fingerprint,
        } => SshDiagnoseResult {
            ok: false,
            latency: None,
            tcp_latency: Some(tcp_ms),
            ssh_ready_latency: None,
            total_latency: None,
            stage: Some("host_key".to_owned()),
            error: Some(format!(
                "Unknown host key for {host}:{port} ({fingerprint})"
            )),
            host_key_host: Some(host),
            host_key_port: Some(port),
            host_key_role: Some("target".to_owned()),
            existing_fingerprint: Some(String::new()),
            new_fingerprint: Some(fingerprint.clone()),
            host_key_unknown: Some(true),
            host_key_base64: Some(fingerprint),
        },
        HostKeyReject::Mismatch {
            host,
            port,
            expected_fingerprint,
            actual_fingerprint,
        } => SshDiagnoseResult {
            ok: false,
            latency: None,
            tcp_latency: Some(tcp_ms),
            ssh_ready_latency: None,
            total_latency: None,
            stage: Some("host_key".to_owned()),
            error: Some(format!(
                "Host key mismatch for {host}:{port}: expected {expected_fingerprint}, got {actual_fingerprint}"
            )),
            host_key_host: Some(host),
            host_key_port: Some(port),
            host_key_role: Some("target".to_owned()),
            existing_fingerprint: Some(expected_fingerprint),
            new_fingerprint: Some(actual_fingerprint.clone()),
            host_key_unknown: Some(false),
            host_key_base64: Some(actual_fingerprint),
        },
        HostKeyReject::StoreError(msg) => SshDiagnoseResult::failed("host_key", msg),
    }
}

async fn authenticate_session(
    session: &mut Handle<SshClientHandler>,
    req: &SshConnectRequest,
) -> LcResult<()> {
    let mut attempted = false;

    if let Some(private_key_pem) = req
        .private_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        attempted = true;
        let passphrase = req.passphrase.as_deref().filter(|value| !value.is_empty());
        let key_pair = decode_secret_key(private_key_pem, passphrase)
            .map_err(|err| LcError::AuthFailed(format!("invalid private key: {err}")))?;

        let rsa_hash = session
            .best_supported_rsa_hash()
            .await
            .map_err(|err| LcError::Ssh(format!("failed to query server RSA algorithms: {err}")))?
            .flatten();

        let auth_result = session
            .authenticate_publickey(
                &req.username,
                PrivateKeyWithHashAlg::new(Arc::new(key_pair), rsa_hash),
            )
            .await
            .map_err(|err| LcError::AuthFailed(format!("publickey auth error: {err}")))?;

        if auth_result.success() {
            return Ok(());
        }
    }

    if let Some(password) = req.password.as_deref()
        && (!password.is_empty() || !attempted)
    {
        attempted = true;
        let auth_result = session
            .authenticate_password(&req.username, password)
            .await
            .map_err(|err| LcError::AuthFailed(format!("password auth error: {err}")))?;
        if auth_result.success() {
            return Ok(());
        }
    }

    if !attempted {
        return Err(LcError::AuthFailed(
            "no authentication credentials (password or privateKey) provided".to_owned(),
        ));
    }

    Err(LcError::AuthFailed(format!(
        "authentication rejected for user `{}`",
        req.username
    )))
}
