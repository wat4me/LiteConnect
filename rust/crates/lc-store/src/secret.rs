use lc_protocol::{LcError, LcResult};

/// Mirrors `EncryptedSecret` / `sealSecret` in `electron/utils/secretCrypto.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedSecret {
    pub value: String,
    pub encrypted: bool,
}

/// Platform-agnostic boundary for sealing/unsealing stored secrets.
///
/// Phase 2 will provide a Windows DPAPI / Chromium `safeStorage`-compatible
/// implementation (plus macOS Keychain / Linux Secret Service) behind this trait
/// without leaking platform crates into callers.
pub trait SecretProtector: Send + Sync + std::fmt::Debug {
    fn is_available(&self) -> bool;
    fn encrypt(&self, plaintext: &str) -> LcResult<String>;
    fn decrypt(&self, ciphertext: &str, field: &str) -> LcResult<String>;
}

/// Fail-closed default used until a platform protector is wired.
/// Guarantees non-empty secrets are never silently persisted as plaintext.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopUnavailableProtector;

impl SecretProtector for NoopUnavailableProtector {
    fn is_available(&self) -> bool {
        false
    }

    fn encrypt(&self, _plaintext: &str) -> LcResult<String> {
        Err(LcError::EncryptionUnavailable(
            "platform secret protector is not configured yet".to_owned(),
        ))
    }

    fn decrypt(&self, _ciphertext: &str, field: &str) -> LcResult<String> {
        Err(LcError::DecryptionFailed {
            field: field.to_owned(),
            message: "platform secret protector is not configured yet".to_owned(),
        })
    }
}

/// Encrypt a secret for disk. Empty values stay empty.
/// Never persists a non-empty secret as plaintext.
pub fn seal_secret(value: &str, protector: &dyn SecretProtector) -> LcResult<EncryptedSecret> {
    if value.is_empty() {
        return Ok(EncryptedSecret {
            value: String::new(),
            encrypted: false,
        });
    }
    if !protector.is_available() {
        return Err(LcError::EncryptionUnavailable(
            "secure credential storage is unavailable on this system".to_owned(),
        ));
    }
    Ok(EncryptedSecret {
        value: protector.encrypt(value)?,
        encrypted: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_secret_is_allowed_without_encryption() -> LcResult<()> {
        let sealed = seal_secret("", &NoopUnavailableProtector)?;
        assert!(!sealed.encrypted);
        assert!(sealed.value.is_empty());
        Ok(())
    }

    #[test]
    fn non_empty_secret_never_falls_back_to_plaintext() {
        let err = seal_secret("top-secret", &NoopUnavailableProtector).err();
        assert!(matches!(err, Some(LcError::EncryptionUnavailable(_))));
    }
}
