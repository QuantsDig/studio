//! The install home and its layout (docs/spec/runtime.md §1).
//!
//! - `releases/<build-id>/`: a copied dist (the `quantsdig` binary, `qrp` that runs it under
//!   the old name, `BUILD_ID` and the built screen `web/`).  A release made before the
//!   command was renamed has only `qrp`, the binary itself.
//! - `current`, `previous`: one build id each, replaced atomically by rename. `previous` is
//!   absent when there is no generation to roll back to.
//! - `data/`: the data root.
//! - `run/ops.lock`: held exclusively by `install` / `update` / `rollback` / `start` / `stop`.
//! - `run/service.lock`: held exclusively by the Service for its whole life (liveness).
//! - `run/service.pid`: `<pid> <port>` of the Service, written after it holds the lock.
//! - `logs/service.log`: the Service's stdout and stderr, truncated by each `start`.

use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Context, Error, Result};

pub const CURRENT: &str = "current";
pub const PREVIOUS: &str = "previous";
/// The binary of a dist, and of each release.
pub const BINARY: &str = if cfg!(windows) {
    "quantsdig.exe"
} else {
    "quantsdig"
};
/// The binary of a dist or a release made before the command was renamed (2026-11-30); in
/// a later one, the alias that runs [`BINARY`] (alias.rs).
pub const OLD_BINARY: &str = if cfg!(windows) { "qrp.exe" } else { "qrp" };
/// The variables of the home and of the Service's port, each with its name before the
/// rename, which is still read.
pub const HOME_VARS: (&str, &str) = ("QUANTSDIG_HOME", "QRP_HOME");
pub const PORT_VARS: (&str, &str) = ("QUANTSDIG_PORT", "QRP_PORT");

/// The value of the variable `new`, or of `old` when `new` is not set (empty counts as not
/// set). Both set to different values is an error: they would name two homes or ports.
pub fn variable((new, old): (&str, &str)) -> Result<Option<std::ffi::OsString>> {
    let read = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    match (read(new), read(old)) {
        (Some(a), Some(b)) if a != b => Err(Error::Op(format!(
            "{new} and {old} are both set and differ; set one of them"
        ))),
        (Some(value), _) | (None, Some(value)) => Ok(Some(value)),
        (None, None) => Ok(None),
    }
}

/// A `/bin/sh` command that becomes the current release's binary with `arguments`, read
/// from `current` when it runs (so an `update` or a `rollback` needs no change to it). The
/// home and the port are `QUANTSDIG_HOME` and `QUANTSDIG_PORT` of its environment; a release
/// made before the rename (after a `rollback`) is given them under the names it reads.
pub fn shell_exec(arguments: &str) -> String {
    let (home, port) = (HOME_VARS.0, PORT_VARS.0);
    format!(
        "d=\"${home}/releases/$(cat \"${home}/{CURRENT}\")\"; if [ -x \"$d/quantsdig\" ]; then exec \"$d/quantsdig\" {arguments}; fi; exec env {old_home}=\"${home}\" ${{{port}:+{old_port}=\"${port}\"}} \"$d/qrp\" {arguments}",
        old_home = HOME_VARS.1,
        old_port = PORT_VARS.1,
    )
}

/// The binary of the dist or release `dir`: [`BINARY`], or [`OLD_BINARY`] where that is all
/// there is (made before the rename).
pub fn binary_in(dir: &Path) -> PathBuf {
    let new = dir.join(BINARY);
    if new.is_file() || !dir.join(OLD_BINARY).is_file() {
        new
    } else {
        dir.join(OLD_BINARY)
    }
}
/// The variable that names the user's home directory.
const USER_HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
/// The build identity file of a dist, and of each release.
pub const BUILD_ID: &str = "BUILD_ID";

pub struct Home {
    root: PathBuf,
}

/// The pid and port the running Service recorded.
#[derive(Clone, Copy)]
pub struct ServiceInfo {
    pub pid: u32,
    pub port: u16,
}

impl Home {
    /// `QUANTSDIG_HOME` (or `QRP_HOME`, its name before) when set, otherwise `$HOME/.qrp-rs`
    /// (`%USERPROFILE%\.qrp-rs` on Windows).
    pub fn resolve() -> Result<Home> {
        let root = match variable(HOME_VARS)? {
            Some(root) => PathBuf::from(root),
            None => match std::env::var_os(USER_HOME).filter(|v| !v.is_empty()) {
                Some(home) => PathBuf::from(home).join(".qrp-rs"),
                None => {
                    return Err(Error::Op(format!(
                        "neither QUANTSDIG_HOME nor {USER_HOME} is set"
                    )));
                }
            },
        };
        Ok(Home::at(root))
    }

    pub fn at(root: PathBuf) -> Home {
        Home { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn release(&self, build_id: &str) -> PathBuf {
        self.root.join("releases").join(build_id)
    }

    pub fn data_root(&self) -> PathBuf {
        self.root.join("data")
    }

    /// The one HTTPS origin besides loopback that the Service answers (a reverse proxy such as
    /// `tailscale serve`), one line. Read when the Service starts; absent means loopback only.
    pub fn public_origin_file(&self) -> PathBuf {
        self.root.join("public-origin")
    }

    /// The memory limit of the Service process in MB (a whole number, one line), read when the
    /// Service starts; absent means the host's default (`qrp_data::memory`).
    pub fn memory_limit_file(&self) -> PathBuf {
        self.root.join("memory-limit-mb")
    }

    /// The private networks (`192.168.1.0/24`, one per line) whose machines may open the screen
    /// over the LAN, read when the Service starts; absent means loopback only (lan.rs).
    pub fn lan_access_file(&self) -> PathBuf {
        self.root.join("lan-access")
    }

    /// The mark that makes the Service a public demo (an empty file), read when the Service
    /// starts; absent means an ordinary Service (public_demo.rs).
    pub fn public_demo_file(&self) -> PathBuf {
        self.root.join("public-demo")
    }

    /// The remote entry (`<port> https://<host>[:<port>]`, one line), read when the Service
    /// starts; absent means no second listener (remote.rs).
    pub fn remote_entry_file(&self) -> PathBuf {
        self.root.join("remote-entry")
    }

    /// The token every call on the remote entry must carry (`Authorization: Bearer`), one line a
    /// person puts there, read when the Service starts; absent means no token is asked
    /// (remote.rs).
    pub fn remote_token_file(&self) -> PathBuf {
        self.root.join("remote-token")
    }

    /// The features a handed-out build keeps shut that this home opens again (one name per
    /// line), read when the Service starts; absent means none (shut.rs).
    pub fn open_features_file(&self) -> PathBuf {
        self.root.join("open-features")
    }

    /// The currency pairs the Service follows minute by minute (`<provider> <pair>`, one per
    /// line), read when the Service starts; absent means off (fx_follow.rs).
    pub fn fx_follow_file(&self) -> PathBuf {
        self.root.join("fx-follow")
    }

    /// The crypto symbols the Service follows minute by minute, as `fx-follow` is for the
    /// currency pairs (`<provider> <symbol>`); absent means off (fx_follow.rs).
    pub fn crypto_follow_file(&self) -> PathBuf {
        self.root.join(crate::fx_follow::CRYPTO.file)
    }

    /// The provider datasets the Service takes in once a day by itself (`<provider> <dataset
    /// id>`, one per line, `at <hour>`), read when the Service starts; absent means off
    /// (provider_data_follow.rs).
    pub fn provider_data_follow_file(&self) -> PathBuf {
        self.root.join(crate::provider_data_follow::FILE)
    }

    /// What the remote entry served: time, method, path, status, milliseconds.
    pub fn remote_log_file(&self) -> PathBuf {
        self.root.join("logs").join("remote.log")
    }

    pub fn log_file(&self) -> PathBuf {
        self.root.join("logs").join("service.log")
    }

    fn run_file(&self, name: &str) -> PathBuf {
        self.root.join("run").join(name)
    }

    /// Creates the directories of the layout that do not exist yet.
    pub fn create_layout(&self) -> Result<()> {
        for dir in ["releases", "data", "run", "logs"] {
            let path = self.root.join(dir);
            fs::create_dir_all(&path).context(|| format!("create {}", path.display()))?;
        }
        Ok(())
    }

    /// The build id a pointer (`current` / `previous`) names, or `None` when it is absent.
    pub fn pointer(&self, name: &str) -> Result<Option<String>> {
        let path = self.root.join(name);
        match qrp_data::fsys::read_replaced_to_string(&path) {
            Ok(text) => Ok(Some(text.trim().to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Io(format!("read {}", path.display()), error)),
        }
    }

    /// The `current` build id; an error when nothing is installed.
    pub fn current(&self) -> Result<String> {
        self.pointer(CURRENT)?.ok_or_else(|| self.not_installed())
    }

    /// The error for a folder that has no `run` directory, when the command only looks for a Service.
    fn no_home_here(&self) -> Error {
        let app = match self.app_home_elsewhere() {
            Some(app) => format!(
                " The desktop app's home is {}: set QUANTSDIG_HOME to it for this command, and to stop the app's Service choose 終了 (quit) in the app's tray menu.",
                app.display()
            ),
            None => String::new(),
        };
        Error::Op(format!(
            "no QuantsDig home found in {} (no run folder in it). QUANTSDIG_HOME names the home to use; when it is not set, the home is `.qrp-rs` in your user folder. Set it to the home of the running Service (for the Windows desktop app, see step 6 of the provider guide).{app}",
            self.root.display()
        ))
    }

    /// The error of an operation that needs an installed home, said the same everywhere.
    ///
    /// When the desktop app has a home that is not this one, the folder looked in is the wrong one
    /// (`QUANTSDIG_HOME` is not set in this shell, and the app gives it only to what it starts), and
    /// `quantsdig install` here would make a second home: the message says so instead of offering it.
    fn not_installed(&self) -> Error {
        Error::Op(match self.app_home_elsewhere() {
            Some(app) => format!(
                "not installed in {root}: that is not the desktop app's home, which is {app}. Set QUANTSDIG_HOME to it for this command (step 6 of the provider guide has the PowerShell lines to paste); do not run `quantsdig install <dist-dir>` here, it would make a second home. To stop the app's Service, choose 終了 (quit) in the app's tray menu (the notification area).",
                root = self.root.display(),
                app = app.display()
            ),
            None => format!(
                "not installed in {} (run `quantsdig install <dist-dir>`; if a Service already runs from another home, such as the desktop app's, set QUANTSDIG_HOME to that home instead and do not install a second one)",
                self.root.display()
            ),
        })
    }

    /// The home of the desktop app, when it has one and it is not this home: what a shell without
    /// `QUANTSDIG_HOME` is most often missing. Only said, never used: no command works in it unless
    /// `QUANTSDIG_HOME` names it. Read from the local app data folder (`LOCALAPPDATA`, set on Windows).
    pub fn app_home_elsewhere(&self) -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        let app = app_home_in(Path::new(&local))?;
        let same = match (fs::canonicalize(&app), fs::canonicalize(&self.root)) {
            (Ok(a), Ok(b)) => a == b,
            _ => app == self.root,
        };
        (!same).then_some(app)
    }

    /// Points `name` at `build_id` by an atomic rename, or removes the pointer for `None`.
    pub fn set_pointer(&self, name: &str, build_id: Option<&str>) -> Result<()> {
        let path = self.root.join(name);
        match build_id {
            Some(id) => write_atomically(&path, &format!("{id}\n")),
            None => match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    Err(Error::Io(format!("remove {}", path.display()), error))
                }
                _ => Ok(()),
            },
        }
    }

    /// Takes the operations lock, blocking until any other operation has finished.
    /// A home without its `run` directory has never been installed (`install` makes the layout
    /// first): that is said as such, not as a lock file that cannot be opened.
    pub fn lock_ops(&self) -> Result<File> {
        if !self.root.join("run").is_dir() {
            return Err(self.not_installed());
        }
        let file = open_lock(&self.run_file("ops.lock"))?;
        file.lock().context(|| "lock run/ops.lock".into())?;
        Ok(file)
    }

    /// Opens `run/service.lock` for the Service to hold.
    pub fn service_lock(&self) -> Result<File> {
        open_lock(&self.run_file("service.lock"))
    }

    /// Whether a Service process holds `run/service.lock`.
    /// A folder with no `run` directory is not a home a Service has ever run in (the Service makes the
    /// layout when it starts): that is said as such, with what to check, not as a lock file that
    /// cannot be opened. It is most often `QUANTSDIG_HOME` left unset or pointing at another folder.
    pub fn service_running(&self) -> Result<bool> {
        if !self.root.join("run").is_dir() {
            return Err(self.no_home_here());
        }
        let file = self.service_lock()?;
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => {
                Err(Error::Io("probe run/service.lock".into(), error))
            }
        }
    }

    /// The running Service's pid and port, or `None` when no Service holds the lock.
    pub fn running_service(&self) -> Result<Option<ServiceInfo>> {
        if !self.service_running()? {
            return Ok(None);
        }
        let path = self.run_file("service.pid");
        let text = qrp_data::fsys::read_replaced_to_string(&path)
            .context(|| format!("read {}", path.display()))?;
        let mut fields = text.split_whitespace().map(str::parse::<u32>);
        match (fields.next(), fields.next()) {
            (Some(Ok(pid)), Some(Ok(port))) if port <= u32::from(u16::MAX) => {
                Ok(Some(ServiceInfo {
                    pid,
                    port: port as u16,
                }))
            }
            _ => Err(Error::Op(format!("{} is malformed", path.display()))),
        }
    }

    pub fn write_pid_file(&self, info: ServiceInfo) -> Result<()> {
        write_atomically(
            &self.run_file("service.pid"),
            &format!("{} {}\n", info.pid, info.port),
        )
    }

    pub fn remove_pid_file(&self) -> Result<()> {
        let path = self.run_file("service.pid");
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(Error::Io(format!("remove {}", path.display()), error))
            }
            _ => Ok(()),
        }
    }

    /// Copies a dist to `releases/<build-id>/`, replacing a release of the same id. The copied
    /// binary runs once here: macOS's XprotectService scans a new executable at its first exec,
    /// one at a time (88MB: 2s; 8 at once: the last after 15s), so a first exec in `start` would
    /// spend its health deadline on the scan. A rename keeps the scan's result.
    pub fn add_release(&self, dist: &Dist) -> Result<()> {
        let incoming = self.root.join("releases").join(".incoming");
        remove_dir_if_exists(&incoming)?;
        copy_dir(&dist.dir, &incoming).context(|| format!("copy {}", dist.dir.display()))?;
        // `install` places the demo under the data root; a release runs without it.
        remove_dir_if_exists(&incoming.join("demo"))?;
        run_copied_binary(&binary_in(&incoming), &dist.dir)?;
        let release = self.release(&dist.build_id);
        // On Windows the directory of a binary that has just run can be held for a moment (the
        // scan of a new executable, an image that is still being let go): its rename or its
        // removal then fails with "access denied" or a sharing violation, and goes through
        // when tried again.
        retry_while_held(|| remove_dir_if_exists(&release))?;
        retry_while_held(|| {
            fs::rename(&incoming, &release).context(|| format!("rename to {}", release.display()))
        })
    }

    /// Deletes every release that neither `current` nor `previous` names, and gives those it
    /// could not delete with why. Such a release is left for the next `update` / `rollback`:
    /// on Windows the files of a Service that has just ended can stay held for a moment (its
    /// image, a provider it started), and the version asked for is already the current one,
    /// so the leftover must not stop the Service from being started again.
    pub fn prune_releases(&self) -> Result<Vec<(PathBuf, io::Error)>> {
        self.prune_releases_with(|path| {
            let mut tried = 0;
            loop {
                match fs::remove_dir_all(path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                    Err(error) if tried == PRUNE_TRIES => return Err(error),
                    Err(_) => {
                        tried += 1;
                        std::thread::sleep(PRUNE_WAIT);
                    }
                    Ok(()) => return Ok(()),
                }
            }
        })
    }

    fn prune_releases_with(
        &self,
        remove: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Vec<(PathBuf, io::Error)>> {
        let keep = [self.pointer(CURRENT)?, self.pointer(PREVIOUS)?];
        let releases = self.root.join("releases");
        let mut left = Vec::new();
        for entry in fs::read_dir(&releases).context(|| format!("list {}", releases.display()))? {
            let entry = entry.context(|| format!("list {}", releases.display()))?;
            let name = entry.file_name();
            if !keep.iter().flatten().any(|id| name == id.as_str())
                && let Err(error) = remove(&entry.path())
            {
                left.push((entry.path(), error));
            }
        }
        Ok(left)
    }
}

/// How many more times, and how far apart, a release that could not be deleted is tried.
const PRUNE_TRIES: u32 = 5;
const PRUNE_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// Whether an error is a file or directory held by another process for a moment (Windows:
/// access denied 5, sharing violation 32, lock violation 33). Nowhere else is it one.
fn held_for_a_moment(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Runs `op`, and again after [`PRUNE_WAIT`] up to [`HELD_TRIES`] times while it fails because
/// something is held for a moment ([`held_for_a_moment`]); any other failure is given at once.
fn retry_while_held(op: impl FnMut() -> Result<()>) -> Result<()> {
    retry_while(held_for_a_moment, HELD_TRIES, PRUNE_WAIT, op)
}

fn retry_while(
    held: impl Fn(&io::Error) -> bool,
    tries: u32,
    wait: std::time::Duration,
    mut op: impl FnMut() -> Result<()>,
) -> Result<()> {
    let mut tried = 0;
    loop {
        match op() {
            Err(Error::Io(_, error)) if tried < tries && held(&error) => {
                tried += 1;
                std::thread::sleep(wait);
            }
            other => return other,
        }
    }
}

/// How many more times a release being put in place is tried while it is held (10 times 300ms).
const HELD_TRIES: u32 = 10;

/// A dist directory: the binary ([`binary_in`]) and a `BUILD_ID` file, plus anything else it
/// carries.
pub struct Dist {
    pub dir: PathBuf,
    pub build_id: String,
}

impl Dist {
    pub fn open(dir: &Path) -> Result<Dist> {
        if !binary_in(dir).is_file() {
            return Err(Error::Op(format!(
                "{} is not a dist: no `{BINARY}` binary",
                dir.display()
            )));
        }
        let path = dir.join(BUILD_ID);
        let build_id = fs::read_to_string(&path)
            .context(|| format!("read {}", path.display()))?
            .trim()
            .to_owned();
        if !valid_build_id(&build_id) {
            return Err(Error::Op(format!(
                "{} must hold one build id of [0-9A-Za-z._-] not starting with '.'",
                path.display()
            )));
        }
        Ok(Dist {
            dir: dir.to_owned(),
            build_id,
        })
    }
}

/// Runs `quantsdig help` from the copied dist, refusing a dist whose binary does not run here.
fn run_copied_binary(binary: &Path, dist: &Path) -> Result<()> {
    let status = Command::new(binary)
        .arg("help")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context(|| format!("run the `{BINARY}` binary of {}", dist.display()))?;
    if !status.success() {
        return Err(Error::Op(format!(
            "the `{BINARY}` binary of {} does not run: `help` ended with {status}",
            dist.display()
        )));
    }
    Ok(())
}

/// A build id is used as a directory name, so it is one plain path component.
fn valid_build_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn open_lock(path: &Path) -> Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .context(|| format!("open {}", path.display()))
}

fn write_atomically(path: &Path, text: &str) -> Result<()> {
    replace_file(path, text.as_bytes(), 0o666)
}

/// Distinguishes the temporary files of writes running at once in this process.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Replaces `path` with `bytes` so that a reader, or the file after a crash or power loss,
/// is the old content or the new one, never a part: the bytes go to a temporary file of its
/// own (created with `mode`, less the umask) in the same directory, are synced, and the file
/// is renamed into place. Two writers never share a temporary file.
pub fn replace_file(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = File::options();
    options.write(true).create_new(true);
    crate::private::set_mode(&mut options, mode);
    let written = options
        .open(&tmp)
        .and_then(|mut file| {
            crate::private::restrict(&file, mode)?;
            file.write_all(bytes)?;
            file.sync_all()
        })
        .context(|| format!("write {}", tmp.display()));
    if let Err(error) = written
        .and_then(|()| fs::rename(&tmp, path).context(|| format!("rename to {}", path.display())))
    {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    // The rename itself survives a power loss once the directory is synced.
    qrp_data::fsys::sync_dir(dir).context(|| format!("sync {}", dir.display()))
}

fn remove_dir_if_exists(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(Error::Io(format!("remove {}", path.display()), error))
        }
        _ => Ok(()),
    }
}

/// Copies regular files and directories; anything else (a symlink, a device) is an error so
/// that a release never depends on a path outside itself.
pub(crate) fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        } else {
            return Err(io::Error::other(format!(
                "{} is not a regular file or directory",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

/// The name of the desktop app's folder in the local app data folder (its identifier).
const APP_FOLDER: &str = "io.github.quantsdig.studio";

/// What the app writes in its own folder when its home is in a folder of an earlier name: that
/// folder's name (`desktop/src-tauri/src/home.rs`, `RECORD`).
const APP_HOME_RECORD: &str = "home-in-place";

/// The desktop app's home under the local app data folder `local`: its own `home`, or, when it has
/// none, the `home` of the folder its record names (only a name of the shape `io.github.…`, in
/// `local`, is followed). `None` when the app has none.
pub fn app_home_in(local: &Path) -> Option<PathBuf> {
    let own = local.join(APP_FOLDER);
    let here = own.join("home");
    if here.exists() {
        return Some(here);
    }
    let text = fs::read_to_string(own.join(APP_HOME_RECORD)).ok()?;
    let name = text.trim();
    let plain =
        name.starts_with("io.github.") && !name.contains(['/', '\\', ':']) && !name.contains("..");
    let home = local.join(name).join("home");
    (plain && home.is_dir()).then_some(home)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    use super::*;

    /// The desktop app's home is its own `home`, or the `home` of the folder its record names when it has
    /// none; a record that names anything but a sibling folder `io.github.…` is not followed.
    #[test]
    fn the_desktop_apps_home_is_found_as_the_app_chooses_it() {
        // One level down, so that a name with `..` in it stays inside the temporary folder.
        let root = tempfile::tempdir().unwrap();
        let local = root.path().join("local");
        let local = local.as_path();
        fs::create_dir_all(local).unwrap();
        assert_eq!(app_home_in(local), None);
        let own = local.join(APP_FOLDER);
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join(APP_HOME_RECORD), "io.github.someone.quantsdig").unwrap();
        // The record names a folder with no home: none.
        assert_eq!(app_home_in(local), None);
        let earlier = local.join("io.github.someone.quantsdig").join("home");
        fs::create_dir_all(&earlier).unwrap();
        assert_eq!(app_home_in(local), Some(earlier));
        // A home of its own is the one, whatever the record says.
        let here = own.join("home");
        fs::create_dir_all(&here).unwrap();
        assert_eq!(app_home_in(local), Some(here));
        // A record that is not the name of a folder beside it is not followed.
        fs::remove_dir_all(own.join("home")).unwrap();
        for name in ["../x", "other", "io.github.a/../../x", "io.github.a\\..\\x"] {
            fs::write(own.join(APP_HOME_RECORD), name).unwrap();
            fs::create_dir_all(local.join(name).join("home")).ok();
            assert_eq!(app_home_in(local), None, "{name}");
        }
    }

    /// A folder with no `run` directory (`QUANTSDIG_HOME` unset or pointing elsewhere) is said to be no
    /// home, with the variable to check, and the folder is left as it was; a home is probed as before.
    #[test]
    fn looking_for_a_service_in_a_folder_that_is_no_home_says_what_to_check() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().to_path_buf());
        let said = home.running_service().err().unwrap().to_string();
        assert!(
            said.contains("no QuantsDig home found in") && said.contains("QUANTSDIG_HOME"),
            "{said}"
        );
        assert!(
            !said.contains("open "),
            "the message is not a lock file that cannot be opened: {said}"
        );
        assert!(!dir.path().join("run").exists(), "looking made nothing");
        home.create_layout().unwrap();
        assert!(!home.service_running().unwrap());
        assert!(home.running_service().unwrap().is_none());
    }

    /// A release that cannot be deleted (on Windows, files a Service that has just ended still
    /// holds) is given back and left; the others are deleted and the ones pointed at stay.
    #[test]
    fn a_release_that_cannot_be_deleted_is_left_and_the_others_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().to_path_buf());
        home.create_layout().unwrap();
        for id in ["now", "before", "held", "old"] {
            fs::create_dir_all(home.release(id).join("web")).unwrap();
        }
        home.set_pointer(CURRENT, Some("now")).unwrap();
        home.set_pointer(PREVIOUS, Some("before")).unwrap();
        let left = home
            .prune_releases_with(|path| {
                if path.ends_with("held") {
                    Err(io::Error::from(io::ErrorKind::PermissionDenied))
                } else {
                    fs::remove_dir_all(path)
                }
            })
            .unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0, home.release("held"));
        let there = |id: &str| home.release(id).is_dir();
        assert!(there("now") && there("before") && there("held") && !there("old"));
        // The next time nothing holds it: it goes, and nothing is left to say.
        assert!(home.prune_releases().unwrap().is_empty());
        assert!(there("now") && there("before") && !there("held"));
    }

    #[test]
    fn concurrent_replaces_never_show_a_part() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("settings.json"));
        replace_file(&path, &[b'a'; 1 << 16], 0o666).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let writers: Vec<_> = (b'b'..=b'e')
            .map(|byte| {
                let path = Arc::clone(&path);
                thread::spawn(move || {
                    for _ in 0..50 {
                        replace_file(&path, &[byte; 1 << 16], 0o666).unwrap();
                    }
                })
            })
            .collect();
        let reader = {
            let (path, done) = (Arc::clone(&path), Arc::clone(&done));
            thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let bytes = qrp_data::fsys::read_replaced(&path).unwrap();
                    assert_eq!(bytes.len(), 1 << 16, "a partial file was read");
                    assert!(bytes.iter().all(|b| *b == bytes[0]), "mixed contents");
                }
            })
        };
        for writer in writers {
            writer.join().unwrap();
        }
        done.store(true, Ordering::Relaxed);
        reader.join().unwrap();
        // No temporary file is left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_replace_is_private_whatever_the_umask() {
        // The mask is the whole process's: a process of its own (旧Issue 1902).
        crate::alone::run(
            module_path!(),
            "a_private_replace_is_private_whatever_the_umask",
            a_private_replace_is_private,
        );
    }

    #[cfg(unix)]
    fn a_private_replace_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        // SAFETY: umask only changes this process's file creation mask.
        let old = unsafe { libc::umask(0) };
        let result = replace_file(&path, b"k\n", 0o600);
        unsafe { libc::umask(old) };
        result.unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    /// A release put in place while something holds it for a moment is tried again; an error that
    /// is not that one, and one that does not end, are given back.
    #[test]
    fn a_release_held_for_a_moment_is_tried_again_and_other_errors_are_not() {
        let held = |_: &io::Error| true;
        let none = std::time::Duration::ZERO;
        let fail = || Error::Io("x".into(), io::Error::from_raw_os_error(5));
        // Held twice, then it goes through.
        let mut calls = 0;
        let result = retry_while(held, 10, none, || {
            calls += 1;
            if calls < 3 { Err(fail()) } else { Ok(()) }
        });
        assert!(result.is_ok() && calls == 3);
        // Held for ever: the first try and the tries after it, then the error.
        let mut calls = 0;
        let result = retry_while(held, 4, none, || {
            calls += 1;
            Err(fail())
        });
        assert!(result.is_err() && calls == 5);
        // Another error is given at once.
        let mut calls = 0;
        let result = retry_while(
            |_| false,
            4,
            none,
            || {
                calls += 1;
                Err(fail())
            },
        );
        assert!(result.is_err() && calls == 1);
        // Where the machine is not Windows nothing is held for a moment.
        assert_eq!(
            held_for_a_moment(&io::Error::from_raw_os_error(5)),
            cfg!(windows)
        );
    }
}
