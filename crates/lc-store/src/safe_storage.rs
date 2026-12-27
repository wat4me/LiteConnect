use crate::dpapi;
use crate::secret::SecretProtector;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use lc_protocol::{LcError, LcResult};
use std::fmt;
use std::path::Path;
use tracing::{debug, warn};

const DPAPI_KEY_PREFIX: &[u8] = b"DPAPI";
const CHROMIUM_V10_PREFIX: &[u8] = b"v10";
const CHROMIUM_V11_PREFIX: &[u8] = b"v11";
const AES_GCM_NONCE_LEN: usize = 12;
const AES_GCM_TAG_LEN: usize = 16;

/// Platform secret protector backed by Windows DPAPI with backward-compatible
/// decryption for Electron `safeStorage` (`v10` AES-256-GCM + DPAPI-wrapped master key
/// in `Local State`, as well as raw DPAPI blobs).
pub struct ElectronCompatibleProtector {
    /// Optional 32-byte AES-256-GCM master key unwrapped from Electron's `Local State`.
    electron_master_key: Option<[u8; 32]>,
}

impl fmt::Debug for ElectronCompatibleProtector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ElectronCompatibleProtector")
            .field("dpapi_supported", &dpapi::is_supported())
            .field(
                "has_electron_master_key",
                &self.electron_master_key.is_some(),
            )
            .finish()
    }
}

impl ElectronCompatibleProtector {
    /// Creates a DPAPI protector without an Electron `Local State` master key.
    pub fn new() -> Self {
        Self {
            electron_master_key: None,
        }
    }

    /// Creates a protector and attempts to load Electron's `os_crypt.encrypted_key`
    /// from the given `Local State` file path. Missing files are ignored gracefully.
    pub fn with_electron_local_state(local_state_path: impl AsRef<Path>) -> Self {
        let path = local_state_path.as_ref();
        let electron_master_key = match load_electron_master_key(path) {
            Ok(Some(key)) => {
                debug!(path = %path.display(), "loaded Electron safeStorage master key");
                Some(key)
            }
            Ok(None) => None,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "could not load Electron Local State master key");
                None
            }
        };
        Self {
            electron_master_key,
        }
    }

    /// Creates a protector with a pre-loaded 32-byte AES-256-GCM master key (primarily for tests).
    pub fn with_master_key(master_key: [u8; 32]) -> Self {
        Self {
            electron_master_key: Some(master_key),
        }
    }

    pub fn has_electron_master_key(&self) -> bool {
        self.electron_master_key.is_some()
    }
}

impl Default for ElectronCompatibleProtector {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretProtector for ElectronCompatibleProtector {
    fn is_available(&self) -> bool {
        dpapi::is_supported()
    }

    fn encrypt(&self, plaintext: &str) -> LcResult<String> {
        let protected = dpapi::protect(plaintext.as_bytes())?;
        Ok(BASE64.encode(protected))
    }

    fn decrypt(&self, ciphertext: &str, field: &str) -> LcResult<String> {
        let raw = BASE64
            .decode(ciphertext)
            .map_err(|err| LcError::DecryptionFailed {
                field: field.to_owned(),
                message: format!("invalid base64 ciphertext: {err}"),
            })?;

        if raw.starts_with(CHROMIUM_V10_PREFIX) || raw.starts_with(CHROMIUM_V11_PREFIX) {
            let key =
                self.electron_master_key
                    .as_ref()
                    .ok_or_else(|| LcError::DecryptionFailed {
                        field: field.to_owned(),
                        message: "Electron v10/v11 ciphertext requires Local State master key"
                            .to_owned(),
                    })?;
            return decrypt_chromium_v10(&raw, key, field);
        }

        let plain_bytes = dpapi::unprotect(&raw).map_err(|err| LcError::DecryptionFailed {
            field: field.to_owned(),
            message: err.to_string(),
        })?;
        String::from_utf8(plain_bytes).map_err(|err| LcError::DecryptionFailed {
            field: field.to_owned(),
            message: format!("decrypted payload is not valid UTF-8: {err}"),
        })
    }
}

/// Reads Electron/Chromium `Local State` JSON and unwraps `os_crypt.encrypted_key` via DPAPI.
pub fn load_electron_master_key(local_state_path: &Path) -> LcResult<Option<[u8; 32]>> {
    if !local_state_path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(local_state_path).map_err(|err| {
        LcError::Storage(format!(
            "failed to read `{}`: {err}",
            local_state_path.display()
        ))
    })?;
    let json: serde_json::Value = serde_json::from_str(&content)
        .map_err(|err| LcError::Storage(format!("invalid Local State JSON: {err}")))?;

    let Some(encrypted_b64) = json
        .get("os_crypt")
        .and_then(|v| v.get("encrypted_key"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(None);
    };

    let decoded = BASE64
        .decode(encrypted_b64)
        .map_err(|err| LcError::Storage(format!("invalid os_crypt.encrypted_key base64: {err}")))?;

    let dpapi_blob = decoded.strip_prefix(DPAPI_KEY_PREFIX).ok_or_else(|| {
        LcError::Storage("os_crypt.encrypted_key missing DPAPI prefix".to_owned())
    })?;

    let unwrapped = dpapi::unprotect(dpapi_blob)?;
    let key: [u8; 32] = unwrapped.try_into().map_err(|bytes: Vec<u8>| {
        LcError::Storage(format!(
            "unexpected Electron master key length: expected 32 bytes, got {}",
            bytes.len()
        ))
    })?;
    Ok(Some(key))
}

fn decrypt_chromium_v10(raw: &[u8], master_key: &[u8; 32], field: &str) -> LcResult<String> {
    let min_len = CHROMIUM_V10_PREFIX.len() + AES_GCM_NONCE_LEN + AES_GCM_TAG_LEN;
    if raw.len() < min_len {
        return Err(LcError::DecryptionFailed {
            field: field.to_owned(),
            message: "truncated Electron v10 ciphertext".to_owned(),
        });
    }

    let nonce_start = CHROMIUM_V10_PREFIX.len();
    let payload_start = nonce_start + AES_GCM_NONCE_LEN;
    let nonce = Nonce::from_slice(&raw[nonce_start..payload_start]);
    let ciphertext_and_tag = &raw[payload_start..];

    let cipher = Aes256Gcm::new(master_key.into());
    let plaintext =
        cipher
            .decrypt(nonce, ciphertext_and_tag)
            .map_err(|_| LcError::DecryptionFailed {
                field: field.to_owned(),
                message: "AES-256-GCM authentication failed".to_owned(),
            })?;

    String::from_utf8(plaintext).map_err(|err| LcError::DecryptionFailed {
        field: field.to_owned(),
        message: format!("decrypted Electron secret is not valid UTF-8: {err}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypts_chromium_v10_aes_gcm_ciphertext_with_master_key()
    -> Result<(), Box<dyn std::error::Error>> {
        let master_key = [0x42_u8; 32];
        let cipher = Aes256Gcm::new((&master_key).into());
        let nonce_bytes = [0x11_u8; AES_GCM_NONCE_LEN];
        let nonce = Nonce::from_slice(&nonce_bytes);
        let secret = "P@ssw0rd-中文密钥-2026!";

        let mut blob = Vec::new();
        blob.extend_from_slice(CHROMIUM_V10_PREFIX);
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(
            &cipher
                .encrypt(nonce, secret.as_bytes())
                .map_err(|_| "encrypt failed")?,
        );
        let encoded = BASE64.encode(blob);

        let protector = ElectronCompatibleProtector::with_master_key(master_key);
        let decrypted = protector.decrypt(&encoded, "password")?;
        assert_eq!(decrypted, secret);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_dpapi_roundtrip_and_electron_local_state_migration()
    -> Result<(), Box<dyn std::error::Error>> {
        let protector = ElectronCompatibleProtector::new();
        assert!(protector.is_available());

        // 1. Native DPAPI encrypt/decrypt roundtrip.
        let secret = "ssh-secret-私钥内容-🚀";
        let encrypted = protector.encrypt(secret)?;
        assert_ne!(encrypted, secret);
        assert_eq!(protector.decrypt(&encrypted, "password")?, secret);

        // 2. Full Electron `Local State` -> DPAPI unwrap -> `v10` AES-256-GCM decrypt roundtrip.
        let master_key = [0xA5_u8; 32];
        let mut wrapped_key = DPAPI_KEY_PREFIX.to_vec();
        wrapped_key.extend_from_slice(&dpapi::protect(&master_key)?);

        let temp_dir = tempfile::tempdir()?;
        let local_state_path = temp_dir.path().join("Local State");
        let local_state_json = serde_json::json!({
            "os_crypt": {
                "encrypted_key": BASE64.encode(wrapped_key),
            }
        });
        std::fs::write(&local_state_path, serde_json::to_string(&local_state_json)?)?;

        let migrating = ElectronCompatibleProtector::with_electron_local_state(&local_state_path);
        assert!(migrating.has_electron_master_key());

        let cipher = Aes256Gcm::new((&master_key).into());
        let nonce_bytes = [0x24_u8; AES_GCM_NONCE_LEN];
        let mut v10_blob = Vec::new();
        v10_blob.extend_from_slice(CHROMIUM_V10_PREFIX);
        v10_blob.extend_from_slice(&nonce_bytes);
        v10_blob.extend_from_slice(
            &cipher
                .encrypt(
                    Nonce::from_slice(&nonce_bytes),
                    b"legacy-electron-password".as_slice(),
                )
                .map_err(|_| "encrypt failed")?,
        );

        let recovered = migrating.decrypt(&BASE64.encode(v10_blob), "password")?;
        assert_eq!(recovered, "legacy-electron-password");
        Ok(())
    }
}
