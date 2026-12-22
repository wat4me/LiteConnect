use lc_protocol::{LcError, LcResult, SshConnectRequest};
use russh::Channel;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{debug, info};

use crate::host_key::{HostKeyReject, HostKeyStore, verify_host_key};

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

    let rejected_host_key: Arc<Mutex<Option<HostKeyReject>>> = Arc::new(Mutex::new(None));
    let handler = SshClientHandler {
        host: host.to_owned(),
        port: req.port,
        host_key_store,
        rejected_host_key: Arc::clone(&rejected_host_key),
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
