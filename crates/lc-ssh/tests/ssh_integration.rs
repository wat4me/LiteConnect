use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_protocol::{LcError, SshConnectRequest, TerminalEvent, TerminalSize};
use lc_ssh::{InMemoryHostKeyStore, SessionRegistry, TerminalEventSink};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey, ssh_key::LineEnding};
use russh::server::{self, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, Pty};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[derive(Debug)]
struct TestEventSink {
    tx: mpsc::UnboundedSender<TerminalEvent>,
}

impl TerminalEventSink for TestEventSink {
    fn send(&self, event: TerminalEvent) -> bool {
        self.tx.send(event).is_ok()
    }
}

#[derive(Clone)]
struct MockSshServer {
    user: String,
    password: String,
    pubkey: Option<PublicKey>,
}

impl server::Server for MockSshServer {
    type Handler = Self;

    fn new_client(&mut self, _peer_addr: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for MockSshServer {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        if user == self.user && password == self.password {
            Ok(server::Auth::Accept)
        } else {
            Ok(server::Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        if user == self.user
            && self
                .pubkey
                .as_ref()
                .is_some_and(|expected| expected.key_data() == key.public_key.key_data())
        {
            Ok(server::Auth::Accept)
        } else {
            Ok(server::Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, b"welcome$ ".to_vec())?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let notice = format!("[resize:{col_width}x{row_height}]");
        session.data(channel, notice.into_bytes())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let mut echoed = b"echo:".to_vec();
        echoed.extend_from_slice(data);
        session.data(channel, echoed)?;
        Ok(())
    }
}

async fn start_mock_server(
    expected_pubkey: Option<PublicKey>,
) -> Result<(u16, String, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let fingerprint = host_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();

    let config = Arc::new(server::Config {
        inactivity_timeout: Some(Duration::from_secs(30)),
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::from_millis(0)),
        keys: vec![host_key],
        ..server::Config::default()
    });

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();

    let mut server = MockSshServer {
        user: "tester".to_owned(),
        password: "secret".to_owned(),
        pubkey: expected_pubkey,
    };

    let handle = tokio::spawn(async move {
        let _ = server.run_on_socket(config, &listener).await;
    });

    Ok((port, fingerprint, handle))
}

async fn collect_output_until(
    rx: &mut mpsc::UnboundedReceiver<TerminalEvent>,
    needle: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Some(TerminalEvent::Data { data_b64, .. })) => {
                let bytes = BASE64.decode(data_b64)?;
                collected.push_str(&String::from_utf8_lossy(&bytes));
                if collected.contains(needle) {
                    return Ok(collected);
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => return Err("event channel closed unexpectedly".into()),
            Err(_) => break,
        }
    }
    Err(format!("timed out waiting for `{needle}`; collected so far: `{collected}`").into())
}

fn base_request(port: u16) -> SshConnectRequest {
    SshConnectRequest {
        connection_id: Some("test-conn".to_owned()),
        host: "127.0.0.1".to_owned(),
        port,
        username: "tester".to_owned(),
        password: Some("secret".to_owned()),
        private_key: None,
        passphrase: None,
        cols: 80,
        rows: 24,
        keepalive_interval_secs: Some(0),
        connect_timeout_secs: Some(5),
        x11_forwarding: None,
        x11_mode: None,
        x11_host: None,
        x11_display: None,
        x11_executable: None,
        x11_auto_start: None,
    }
}

#[tokio::test]
async fn strict_host_key_verification_and_interactive_pty_roundtrip()
-> Result<(), Box<dyn std::error::Error>> {
    let (port, server_fp, server_task) = start_mock_server(None).await?;
    let registry = SessionRegistry::spawn();
    let host_keys = Arc::new(InMemoryHostKeyStore::new());

    // 1. Unknown host must be rejected with exact SHA256 fingerprint (no TOFU auto-accept).
    let (tx1, _rx1) = mpsc::unbounded_channel();
    let err = registry
        .open_ssh_session(
            base_request(port),
            Arc::clone(&host_keys) as Arc<dyn lc_ssh::HostKeyStore>,
            Arc::new(TestEventSink { tx: tx1 }),
        )
        .await
        .err();

    match err {
        Some(LcError::HostKeyUnknown {
            host,
            port: err_port,
            fingerprint,
        }) => {
            assert_eq!(host, "127.0.0.1");
            assert_eq!(err_port, port);
            assert_eq!(fingerprint, server_fp);
        }
        other => return Err(format!("expected HostKeyUnknown, got {other:?}").into()),
    }

    // 2. Trusting a wrong fingerprint must fail with HostKeyMismatch.
    host_keys.trust("127.0.0.1", port, "SHA256:wrong-fingerprint");
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let mismatch_err = registry
        .open_ssh_session(
            base_request(port),
            Arc::clone(&host_keys) as Arc<dyn lc_ssh::HostKeyStore>,
            Arc::new(TestEventSink { tx: tx2 }),
        )
        .await
        .err();

    assert!(matches!(
        mismatch_err,
        Some(LcError::HostKeyMismatch {
            expected_fingerprint,
            actual_fingerprint,
            ..
        }) if expected_fingerprint == "SHA256:wrong-fingerprint" && actual_fingerprint == server_fp
    ));

    // 3. Trusting the real fingerprint enables full PTY bidirectional I/O and resize.
    host_keys.trust("127.0.0.1", port, &server_fp);
    let (tx3, mut rx3) = mpsc::unbounded_channel();
    let snapshot = registry
        .open_ssh_session(
            base_request(port),
            Arc::clone(&host_keys) as Arc<dyn lc_ssh::HostKeyStore>,
            Arc::new(TestEventSink { tx: tx3 }),
        )
        .await?;

    let banner = collect_output_until(&mut rx3, "welcome$ ").await?;
    assert!(banner.contains("welcome$ "));

    registry
        .write_input(
            snapshot.session_id.clone(),
            Bytes::from_static(b"uname -a\n"),
        )
        .await?;
    let echoed = collect_output_until(&mut rx3, "echo:uname -a\n").await?;
    assert!(echoed.contains("echo:uname -a\n"));

    registry
        .resize(
            snapshot.session_id.clone(),
            TerminalSize {
                cols: 132,
                rows: 42,
            },
        )
        .await?;
    let resized = collect_output_until(&mut rx3, "[resize:132x42]").await?;
    assert!(resized.contains("[resize:132x42]"));

    assert!(registry.close(snapshot.session_id).await?);
    assert!(registry.list_snapshots().await?.is_empty());

    server_task.abort();
    Ok(())
}

#[tokio::test]
async fn publickey_auth_succeeds_and_bad_password_fails() -> Result<(), Box<dyn std::error::Error>>
{
    let client_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let client_pubkey = client_key.public_key().clone();
    let client_pem = client_key.to_openssh(LineEnding::LF)?.to_string();

    let (port, server_fp, server_task) = start_mock_server(Some(client_pubkey)).await?;
    let registry = SessionRegistry::spawn();
    let host_keys = Arc::new(InMemoryHostKeyStore::new());
    host_keys.trust("127.0.0.1", port, &server_fp);

    // Bad password should return AuthFailed.
    let mut bad_req = base_request(port);
    bad_req.password = Some("wrong".to_owned());
    let (tx_bad, _rx_bad) = mpsc::unbounded_channel();
    let bad_err = registry
        .open_ssh_session(
            bad_req,
            Arc::clone(&host_keys) as Arc<dyn lc_ssh::HostKeyStore>,
            Arc::new(TestEventSink { tx: tx_bad }),
        )
        .await
        .err();
    assert!(matches!(bad_err, Some(LcError::AuthFailed(_))));

    // Ed25519 private key auth without password should succeed.
    let mut key_req = base_request(port);
    key_req.password = None;
    key_req.private_key = Some(client_pem);
    let (tx_ok, mut rx_ok) = mpsc::unbounded_channel();
    let _snapshot = registry
        .open_ssh_session(
            key_req,
            Arc::clone(&host_keys) as Arc<dyn lc_ssh::HostKeyStore>,
            Arc::new(TestEventSink { tx: tx_ok }),
        )
        .await?;

    let banner = collect_output_until(&mut rx_ok, "welcome$ ").await?;
    assert!(banner.contains("welcome$ "));

    let _ = registry.shutdown_all().await?;
    server_task.abort();
    Ok(())
}
