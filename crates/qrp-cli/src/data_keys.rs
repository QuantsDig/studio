//! Where the keys of sealed Data Planes are kept (docs/spec/data.md §4.14): outside the data
//! root, in what the system gives a user to keep secrets, so that a copied data root does not
//! carry its key.
//!
//! - macOS: the login keychain, one generic password per key (service `qrp-data-key`), through
//!   `/usr/bin/security`. The item allows every program of the user (`-A`): a build is
//!   replaced at each update, and a prompt per build would stop a Service nobody watches.
//! - Windows: a file per key under `<home>/keys`, protected with DPAPI for the current user:
//!   another user, or the same file on another machine, cannot open it.
//! - Elsewhere: a file per key under `<home>/keys`, readable by its owner only. A copy of the
//!   whole home carries the keys; a copy of the data root does not.
//!
//! `QRP_DATA_KEYS=file` keeps the keys as plain owner-only files under `<home>/keys` on every
//! system (tests, and machines without a login keychain).

use std::path::Path;
use std::sync::Arc;

use qrp_data::sealed::{FileKeys, KeyStore};

/// Sets this process's key store for the home at `home`.
pub fn install(home: &Path) {
    qrp_data::sealed::install(store(home));
}

fn store(home: &Path) -> Arc<dyn KeyStore> {
    let dir = home.join("keys");
    if std::env::var_os("QRP_DATA_KEYS").is_some_and(|v| v == "file") {
        return Arc::new(FileKeys::new(&dir));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = dir;
        Arc::new(keychain::Keychain)
    }
    #[cfg(windows)]
    {
        Arc::new(dpapi::Protected { dir })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Arc::new(FileKeys::new(&dir))
    }
}

/// A key as the text kept for it: 64 hex digits.
#[cfg(any(target_os = "macos", test))]
fn to_hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(any(target_os = "macos", test))]
fn from_hex(text: &str) -> std::io::Result<[u8; 32]> {
    let text = text.trim();
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "kept key is not 64 hex digits",
        )
    };
    if text.len() != 64 || !text.is_ascii() {
        return Err(invalid());
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
    }
    Ok(key)
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::io;
    use std::process::{Command, Stdio};

    use qrp_data::sealed::{Key, KeyStore};

    const SECURITY: &str = "/usr/bin/security";
    const SERVICE: &str = "qrp-data-key";
    /// `security` exits with this when the keychain holds no such item.
    const NOT_FOUND: i32 = 44;

    pub struct Keychain;

    impl KeyStore for Keychain {
        fn get(&self, id: &str) -> io::Result<Option<Key>> {
            let output = Command::new(SECURITY)
                .args(["find-generic-password", "-s", SERVICE, "-a", id, "-w"])
                .stdin(Stdio::null())
                .output()?;
            if output.status.code() == Some(NOT_FOUND) {
                return Ok(None);
            }
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "security find-generic-password: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            super::from_hex(&String::from_utf8_lossy(&output.stdout)).map(Some)
        }

        fn put(&self, id: &str, key: &Key) -> io::Result<()> {
            // Without `-U`: an item of this name is never replaced.
            let output = Command::new(SECURITY)
                .args(["add-generic-password", "-s", SERVICE, "-a", id, "-A", "-w"])
                .arg(super::to_hex(key))
                .stdin(Stdio::null())
                .output()?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "security add-generic-password: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod dpapi {
    use std::io::{self, Write};
    use std::path::PathBuf;

    use qrp_data::sealed::{Key, KeyStore};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    pub struct Protected {
        pub dir: PathBuf,
    }

    /// Runs one of the two DPAPI calls over `input` and copies what it allocated.
    fn transform(input: &[u8], protect: bool) -> io::Result<Vec<u8>> {
        let source = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: input.as_ptr().cast_mut(),
        };
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: `source` points to `input` for the call, which does not write to it; `out`
        // receives a buffer the system allocated, copied and freed below.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &source,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &source,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            }
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: on success `out` holds `cbData` bytes at `pbData`, allocated with LocalAlloc.
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        // SAFETY: `pbData` is the system's allocation, freed once.
        unsafe { LocalFree(out.pbData.cast()) };
        Ok(bytes)
    }

    impl KeyStore for Protected {
        fn get(&self, id: &str) -> io::Result<Option<Key>> {
            let blob = match std::fs::read(self.dir.join(id)) {
                Ok(blob) => blob,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            // A blob of another user or machine does not open: the key is not here.
            let Ok(bytes) = transform(&blob, false) else {
                return Ok(None);
            };
            Key::try_from(&bytes[..])
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "key length"))
        }

        fn put(&self, id: &str, key: &Key) -> io::Result<()> {
            let blob = transform(key, true)?;
            std::fs::create_dir_all(&self.dir)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.dir.join(id))?;
            file.write_all(&blob)?;
            file.sync_all()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_kept_as_hex_and_read_back() {
        let key: [u8; 32] = std::array::from_fn(|i| (i * 7) as u8);
        let text = to_hex(&key);
        assert_eq!(text.len(), 64);
        assert_eq!(from_hex(&format!("{text}\n")).unwrap(), key);
        assert!(from_hex("zz").is_err());
        assert!(from_hex(&"g".repeat(64)).is_err());
    }
}
