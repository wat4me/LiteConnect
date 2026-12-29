//! Minimal, audited Win32 DPAPI FFI boundary.
//!
//! This is the only module in the workspace permitted to contain `unsafe` code.
//! Every Win32 heap allocation returned by DPAPI is immediately wrapped in an
//! RAII [`LocalFreeGuard`] so memory cannot leak on error or panic.

#![allow(unsafe_code)]

use lc_protocol::{LcError, LcResult};

/// Protects arbitrary bytes for the current Windows user via `CryptProtectData`.
#[cfg(windows)]
pub fn protect(plaintext: &[u8]) -> LcResult<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let len = u32::try_from(plaintext.len())
        .map_err(|_| LcError::InvalidInput("secret exceeds DPAPI maximum length".to_owned()))?;

    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: if plaintext.is_empty() {
            ptr::null_mut()
        } else {
            plaintext.as_ptr().cast_mut()
        },
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY:
    // - `input_blob.pbData` is valid for `input_blob.cbData` bytes for the duration of the call;
    //   DPAPI treats `pDataIn` as read-only input.
    // - `output_blob` is a valid mutable out-parameter initialized to zero.
    // - `CRYPTPROTECT_UI_FORBIDDEN` prevents modal UI dialogs in background threads.
    let ok = unsafe {
        CryptProtectData(
            &raw const input_blob,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut output_blob,
        )
    };

    if ok == 0 {
        let code = std::io::Error::last_os_error();
        return Err(LcError::Storage(format!(
            "DPAPI CryptProtectData failed: {code}"
        )));
    }

    let _guard = LocalFreeGuard(output_blob.pbData.cast());
    if output_blob.pbData.is_null() || output_blob.cbData == 0 {
        return Ok(Vec::new());
    }

    // SAFETY:
    // - On success (`ok != 0`), Windows guarantees `output_blob.pbData` points to an allocated
    //   buffer of `output_blob.cbData` initialized bytes owned until `LocalFree`.
    // - `_guard` keeps the allocation alive until after `to_vec()` completes.
    let slice =
        unsafe { std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize) };
    Ok(slice.to_vec())
}

/// Unprotects bytes previously sealed with `CryptProtectData` for the current Windows user.
#[cfg(windows)]
pub fn unprotect(ciphertext: &[u8]) -> LcResult<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    let len = u32::try_from(ciphertext.len())
        .map_err(|_| LcError::InvalidInput("ciphertext exceeds DPAPI maximum length".to_owned()))?;

    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: if ciphertext.is_empty() {
            ptr::null_mut()
        } else {
            ciphertext.as_ptr().cast_mut()
        },
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY:
    // - `input_blob` points to `ciphertext` for the duration of the synchronous FFI call.
    // - `output_blob` is a valid zero-initialized out-parameter.
    let ok = unsafe {
        CryptUnprotectData(
            &raw const input_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut output_blob,
        )
    };

    if ok == 0 {
        let code = std::io::Error::last_os_error();
        return Err(LcError::Storage(format!(
            "DPAPI CryptUnprotectData failed: {code}"
        )));
    }

    let _guard = LocalFreeGuard(output_blob.pbData.cast());
    if output_blob.pbData.is_null() || output_blob.cbData == 0 {
        return Ok(Vec::new());
    }

    // SAFETY:
    // - On success (`ok != 0`), Windows guarantees `output_blob.pbData` is valid for
    //   `output_blob.cbData` bytes until freed by `_guard`.
    let slice =
        unsafe { std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize) };
    Ok(slice.to_vec())
}

#[cfg(windows)]
pub const fn is_supported() -> bool {
    true
}

#[cfg(windows)]
struct LocalFreeGuard(*mut core::ffi::c_void);

#[cfg(windows)]
impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by Windows DPAPI (`CryptProtectData` or
            // `CryptUnprotectData`), which documents `LocalFree` as its allocator pair.
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
pub const fn is_supported() -> bool {
    false
}

#[cfg(not(windows))]
pub fn protect(_plaintext: &[u8]) -> LcResult<Vec<u8>> {
    Err(LcError::EncryptionUnavailable(
        "DPAPI is only available on Windows".to_owned(),
    ))
}

#[cfg(not(windows))]
pub fn unprotect(_ciphertext: &[u8]) -> LcResult<Vec<u8>> {
    Err(LcError::EncryptionUnavailable(
        "DPAPI is only available on Windows".to_owned(),
    ))
}
