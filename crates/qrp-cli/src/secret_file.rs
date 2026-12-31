//! The secret files of a data root (docs/spec/data.md §4.15): the J-Quants key,
//! the notification credentials and the providers' secrets.
//!
//! A secret file is readable by its owner only ([`crate::private`]) and, where the process
//! has a key store ([`crate::data_keys`]), wrapped with this machine's secrets key, which is
//! kept outside the data root ([`qrp_data::sealed::wrap_secret`]): a copied or backed-up data
//! root does not carry its secrets. A program of the same user can still open them.
//!
//! A file written plain (before 2026-12-02, or without a key store) is read as it is, and
//! wrapped in place when the Service starts ([`wrap_plain`]; the user's permission
//! 2026-12-02: the plain file is replaced, no copy of it is kept).

use std::path::{Path, PathBuf};

use qrp_data::sealed::{Secret, open_secret, wrap_secret};

use crate::error::Result;
use crate::home::replace_file;

/// Why a secret file gives no secret.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unreadable {
    /// No such file (or it cannot be read).
    Missing,
    /// Others than its owner can read it: it is not used.
    NotPrivate,
    /// Wrapped with a key this user on this machine does not hold (a data root brought
    /// from another machine): the secret is to be entered again.
    Locked,
}

/// The secret kept in `path`.
pub fn read(path: &Path) -> std::result::Result<Vec<u8>, Unreadable> {
    if !crate::private::is_private(path).map_err(|_| Unreadable::Missing)? {
        return Err(Unreadable::NotPrivate);
    }
    let bytes = qrp_data::fsys::read_replaced(path).map_err(|_| Unreadable::Missing)?;
    match open_secret(&bytes) {
        Secret::Plain => Ok(bytes),
        Secret::Opened(plain) => Ok(plain),
        Secret::Locked => {
            eprintln!(
                "qrp: {} is wrapped with a key this machine does not hold",
                path.display()
            );
            Err(Unreadable::Locked)
        }
    }
}

/// Whether `path` holds a secret this user on this machine cannot open ([`Unreadable::Locked`]):
/// what the screens tell apart from a secret never entered.
pub fn locked(path: &Path) -> bool {
    qrp_data::fsys::read_replaced(path).is_ok_and(|bytes| open_secret(&bytes) == Secret::Locked)
}

/// [`read`] as text.
pub fn read_text(path: &Path) -> std::result::Result<String, Unreadable> {
    String::from_utf8(read(path)?).map_err(|_| Unreadable::Missing)
}

/// Keeps `plain` in `path`, replacing what it held: wrapped where there is a key store,
/// readable by its owner only everywhere. The directory is the caller's to make.
pub fn write(path: &Path, plain: &[u8]) -> Result<()> {
    let wrapped = wrap_secret(plain).map_err(|e| {
        crate::error::Error::Io(format!("wrap the secret for {}", path.display()), e)
    })?;
    replace_file(path, wrapped.as_deref().unwrap_or(plain), 0o600)
}

/// The files of `credentials/` that are not secrets, and are read plain: who lent the AI's
/// key and until when, and the J-Quants requests per minute.
const NOT_SECRET: [&str; 2] = ["anthropic.provided.json", "jquants-rate-limit"];

/// The secret files a data root holds: every file of `credentials/` but [`NOT_SECRET`] (also
/// one no build reads any more, as the `fred` of 2026-10: a key left there is a key), and
/// each provider's `secrets.json`.
fn files(data_root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(credentials) = std::fs::read_dir(data_root.join("credentials")) {
        files.extend(
            credentials
                .flatten()
                .map(|file| file.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            // A name with a leading dot is a write in progress (`replace_file`).
                            .is_some_and(|name| {
                                !name.starts_with('.') && !NOT_SECRET.contains(&name)
                            })
                }),
        );
    }
    if let Ok(providers) = std::fs::read_dir(data_root.join("providers")) {
        files.extend(
            providers
                .flatten()
                .map(|provider| provider.path().join("secrets.json")),
        );
    }
    files.sort();
    files
}

/// Wraps the secret files of `data_root` that are still plain, each in place; how many were
/// wrapped. A file others can read is left as it is (it is not used either). Without a key
/// store nothing is done.
pub fn wrap_plain(data_root: &Path) -> usize {
    let mut wrapped = 0;
    for path in files(data_root) {
        if !crate::private::is_private(&path).unwrap_or(false) {
            continue;
        }
        let Ok(bytes) = qrp_data::fsys::read_replaced(&path) else {
            continue;
        };
        if bytes.is_empty() || open_secret(&bytes) != Secret::Plain {
            continue;
        }
        match wrap_secret(&bytes) {
            Ok(Some(sealed)) => match replace_file(&path, &sealed, 0o600) {
                Ok(()) => wrapped += 1,
                Err(error) => eprintln!("qrp: {} not wrapped: {error}", path.display()),
            },
            Ok(None) => return wrapped,
            Err(error) => {
                eprintln!("qrp: the secrets key is not available: {error}");
                return wrapped;
            }
        }
    }
    wrapped
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use qrp_data::sealed::FileKeys;

    use super::*;

    #[test]
    fn plain_secrets_are_read_and_wrapped_in_place() {
        // The key store is the whole process's, and this test puts one in and takes it out. A test
        // beside it that writes a secret and reads it back (`cargo test` runs the tests of a
        // binary as threads) could see the store go between its write and its read, and then
        // find its own secret locked (setup::tests, 12-31). A process of its own (旧Issue 1902).
        crate::alone::run(
            module_path!(),
            "plain_secrets_are_read_and_wrapped_in_place",
            plain_secrets_are_read_and_wrapped,
        );
    }

    fn plain_secrets_are_read_and_wrapped() {
        // The key store is the process's: from none, and the only test with one at a time.
        let scope = qrp_data::sealed::scoped(None);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        // Written by a process without a key store: plain, as the earlier builds wrote them.
        crate::setup::write_credential(&root, "jq-key").unwrap();
        let provider = root.join("providers").join("gmo-fx");
        std::fs::create_dir_all(&provider).unwrap();
        write(&provider.join("secrets.json"), br#"{"key":"s3cret"}"#).unwrap();
        let jquants = root.join("credentials").join("jquants");
        assert_eq!(std::fs::read(&jquants).unwrap(), b"jq-key\n");
        // A key no build reads any more is wrapped too; what is not a secret stays plain.
        let fred = root.join("credentials").join("fred");
        write(&fred, b"fr-key\n").unwrap();
        crate::setup::write_rate_limit(&root, 60).unwrap();
        assert_eq!(wrap_plain(&root), 0);

        scope.install(Arc::new(FileKeys::new(&dir.path().join("keys"))));
        assert_eq!(read_text(&jquants).unwrap(), "jq-key\n");
        assert_eq!(wrap_plain(&root), 3);
        assert_eq!(wrap_plain(&root), 0);
        assert_eq!(crate::fetch::jquants_per_minute(&root).unwrap(), 60);
        for path in [&jquants, &fred, &provider.join("secrets.json")] {
            let kept = std::fs::read(path).unwrap();
            assert!(kept.starts_with(b"QDSECRT1"), "{}", path.display());
            assert!(
                !kept
                    .windows(6)
                    .any(|w| w == b"jq-key" || w == b"fr-key" || w == b"s3cret")
            );
            assert!(crate::private::is_private(path).unwrap());
        }
        assert_eq!(crate::fetch::credential(&root).unwrap(), "jq-key");
        assert_eq!(
            read(&provider.join("secrets.json")).unwrap(),
            br#"{"key":"s3cret"}"#
        );
        // A key saved now is wrapped from the start.
        crate::setup::write_key(&root.join("credentials").join("anthropic"), "sk-new").unwrap();
        let kept = std::fs::read(root.join("credentials").join("anthropic")).unwrap();
        assert!(kept.starts_with(b"QDSECRT1"));
        assert_eq!(
            read(&root.join("credentials").join("none")),
            Err(Unreadable::Missing)
        );
    }
}
