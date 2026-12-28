use lc_protocol::{LcError, LcResult};
use std::collections::HashMap;
use std::sync::RwLock;

/// Dependency-inverted boundary for looking up trusted SSH host key fingerprints.
///
/// `lc-ssh` never depends on `lc-store` directly; adapters inject a SQLite-backed
/// or in-memory implementation.
pub trait HostKeyStore: Send + Sync + std::fmt::Debug {
    fn lookup_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>>;
}

/// Structured reason why a server host key was rejected during SSH handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyReject {
    Unknown {
        host: String,
        port: u16,
        fingerprint: String,
    },
    Mismatch {
        host: String,
        port: u16,
        expected_fingerprint: String,
        actual_fingerprint: String,
    },
    StoreError(String),
}

impl From<HostKeyReject> for LcError {
    fn from(reject: HostKeyReject) -> Self {
        match reject {
            HostKeyReject::Unknown {
                host,
                port,
                fingerprint,
            } => Self::HostKeyUnknown {
                host,
                port,
                fingerprint,
            },
            HostKeyReject::Mismatch {
                host,
                port,
                expected_fingerprint,
                actual_fingerprint,
            } => Self::HostKeyMismatch {
                host,
                port,
                expected_fingerprint,
                actual_fingerprint,
            },
            HostKeyReject::StoreError(msg) => Self::Storage(msg),
        }
    }
}

/// Strict non-TOFU verification matching `electron/ssh/trust/knownHosts.ts`:
/// - known + matching fingerprint => `Ok(())`
/// - unknown host => `Err(HostKeyReject::Unknown)`
/// - known + mismatched fingerprint => `Err(HostKeyReject::Mismatch)`
pub fn verify_host_key(
    store: &dyn HostKeyStore,
    host: &str,
    port: u16,
    actual_fingerprint: &str,
) -> Result<(), HostKeyReject> {
    let normalized_host = host.trim().to_ascii_lowercase();
    match store.lookup_fingerprint(&normalized_host, port) {
        Ok(Some(expected)) if expected == actual_fingerprint => Ok(()),
        Ok(Some(expected)) => Err(HostKeyReject::Mismatch {
            host: normalized_host,
            port,
            expected_fingerprint: expected,
            actual_fingerprint: actual_fingerprint.to_owned(),
        }),
        Ok(None) => Err(HostKeyReject::Unknown {
            host: normalized_host,
            port,
            fingerprint: actual_fingerprint.to_owned(),
        }),
        Err(err) => Err(HostKeyReject::StoreError(err.to_string())),
    }
}

/// Thread-safe in-memory host key store primarily intended for tests.
#[derive(Debug, Default)]
pub struct InMemoryHostKeyStore {
    entries: RwLock<HashMap<(String, u16), String>>,
}

impl InMemoryHostKeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trust(&self, host: &str, port: u16, fingerprint: impl Into<String>) {
        if let Ok(mut guard) = self.entries.write() {
            guard.insert(
                (host.trim().to_ascii_lowercase(), port),
                fingerprint.into(),
            );
        }
    }
}

impl HostKeyStore for InMemoryHostKeyStore {
    fn lookup_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>> {
        let guard = self
            .entries
            .read()
            .map_err(|_| LcError::Internal("host key store lock poisoned".to_owned()))?;
        Ok(guard
            .get(&(host.trim().to_ascii_lowercase(), port))
            .cloned())
    }
}
