//! Windows DPAPI wrapping for the secrets kept in `sync.json` â€” the sync
//! passphrase and the Dropbox refresh token.
//!
//! Values are stored as `dpapi:v1:<base64>`; only the same Windows user on
//! the same machine can unwrap them. That keeps a copied or backed-up config
//! file from leaking the key, and keeps the passphrase out of plain text on
//! disk. It is not a defence against malware running as that user â€” nothing
//! short of a separate master password would be.
//!
//! A value without the prefix is legacy plain text; callers rewrite it.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

/// Marks a value that DPAPI wrapped.
pub const PREFIX: &str = "dpapi:v1:";

/// Extra entropy binds the blob to this app, so another app's DPAPI blob
/// can't simply be dropped into `sync.json`.
const ENTROPY: &[u8] = b"jobtracker.sync.v1";

pub fn is_sealed(value: &str) -> bool {
    value.starts_with(PREFIX)
}

/// Wraps `plain` for storage. Empty stays empty â€” there is nothing to protect.
pub fn seal(plain: &str) -> Result<String, String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    let blob = protect(plain.as_bytes())?;
    Ok(format!("{PREFIX}{}", STANDARD.encode(blob)))
}

/// Unwraps a stored value. `None` means it exists but cannot be read here
/// (copied from another machine or Windows profile) â€” callers treat that as
/// "not saved" and ask for the passphrase once.
pub fn open(stored: &str) -> Result<Option<String>, String> {
    if stored.is_empty() {
        return Ok(Some(String::new()));
    }
    if !is_sealed(stored) {
        return Ok(Some(stored.to_string())); // legacy plain text
    }
    let raw = STANDARD
        .decode(&stored[PREFIX.len()..])
        .map_err(|e| format!("Unreadable saved secret: {e}"))?;
    match unprotect(&raw) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "Saved secret is not valid UTF-8.".to_string()),
        Err(_) => Ok(None),
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };

    let input = blob_in(data);
    let entropy = blob_in(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return Err("Windows could not protect the saved secret.".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(bytes)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };

    let input = blob_in(data);
    let entropy = blob_in(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return Err("Windows could not read the saved secret.".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(bytes)
}

#[cfg(windows)]
fn blob_in(data: &[u8]) -> windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
    windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

#[cfg(not(windows))]
fn protect(_data: &[u8]) -> Result<Vec<u8>, String> {
    Err("Protected storage is only available on Windows.".into())
}

#[cfg(not(windows))]
fn unprotect(_data: &[u8]) -> Result<Vec<u8>, String> {
    Err("Protected storage is only available on Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_values_stay_empty() {
        assert_eq!(seal("").unwrap(), "");
        assert_eq!(open("").unwrap().as_deref(), Some(""));
    }

    #[test]
    fn legacy_plain_text_is_read_as_is() {
        assert!(!is_sealed("hunter2"));
        assert_eq!(open("hunter2").unwrap().as_deref(), Some("hunter2"));
    }

    #[cfg(windows)]
    #[test]
    fn sealed_values_round_trip() {
        let sealed = seal("correct horse battery").unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.contains("correct horse"));
        assert_eq!(open(&sealed).unwrap().as_deref(), Some("correct horse battery"));
    }

    #[cfg(windows)]
    #[test]
    fn a_corrupt_blob_reads_as_missing() {
        assert_eq!(open("dpapi:v1:bm90LWEtcmVhbC1ibG9i").unwrap(), None);
    }
}
