//! Starting and stopping the bundled Service with the `quantsdig` operations (runtime.md §1.1):
//! the app installs or updates its dist into the app's home, starts the Service on the first
//! free port of 8100–8199 (so the URL is known, and a browser on the same PC opens it too), and
//! stops it when the app ends (its tray's "quit", or the window's close before the Service started).

use std::fs::File;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The bundled dist (`quantsdig`, `BUILD_ID`, `web/`) and the home it is installed into.
pub struct Qrp {
    pub dist: PathBuf,
    pub home: PathBuf,
    /// The app's version (`2026.12.10+2`), told to the Service so that it can say whether
    /// the version announced is newer (runtime.md §1.9).
    pub version: String,
    /// The names of the folders of earlier names the app could not choose a home between (`home::told_to_service`), empty when it could:
    /// told to the Service (`QUANTSDIG_HOMES_UNDECIDED`) so that the screen can say why the data are in a new place.
    pub undecided: String,
}

impl Qrp {
    fn binary(&self) -> PathBuf {
        self.dist
            .join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX))
    }

    /// Runs one operation; its output, or why it failed.
    fn run(&self, args: &[&str], port: Option<u16>) -> Result<String, String> {
        let mut command = Command::new(self.binary());
        command
            .args(args)
            .env("QUANTSDIG_HOME", &self.home)
            .env("QUANTSDIG_VERSION", &self.version);
        if let Some(port) = port {
            command.env("QUANTSDIG_PORT", port.to_string());
        }
        if !self.undecided.is_empty() {
            command.env("QUANTSDIG_HOMES_UNDECIDED", &self.undecided);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window flashes up for each operation.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        // The output goes to a file, not a pipe: `start` leaves the Service running, and on
        // Windows it inherits the pipe's write end (every inheritable handle of this process),
        // so reading the pipe to its end would wait until the Service exits.
        let out_path =
            std::env::temp_dir().join(format!("quantsdig-desktop-{}.out", std::process::id()));
        let out = File::create(&out_path)
            .map_err(|e| format!("{} を作れません: {e}", out_path.display()))?;
        let out_err = out
            .try_clone()
            .map_err(|e| format!("{} を開けません: {e}", out_path.display()))?;
        let status = command
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(out_err)
            .status()
            .map_err(|e| format!("quantsdig {} を実行できません: {e}", args.join(" ")))?;
        let text = std::fs::read(&out_path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let _ = std::fs::remove_file(&out_path);
        if status.success() {
            Ok(text)
        } else {
            Err(text)
        }
    }

    /// Installs the dist on the first run and updates to it when the app was updated; the
    /// home is left as it is when the dist is already current.
    pub fn prepare(&self) -> Result<(), String> {
        match self.run(&["install", &path_arg(&self.dist)], None) {
            Ok(_) => Ok(()),
            Err(error) if error.contains("already installed") => {
                match self.run(&["update", &path_arg(&self.dist)], None) {
                    Ok(_) => Ok(()),
                    Err(error) if error.contains("is already current") => Ok(()),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Starts the Service on a free port, or finds the one already running; its URL. (Until
    /// 2026-12-19 it also asked the Service how it held the screen's AI and started it again
    /// when that was not this build's way: the Service has no AI of its own now, runtime.md
    /// §1.4.)
    pub fn start(&self) -> Result<String, String> {
        on_a_free_port(PORTS, START_TRIES, |port| {
            match self.run(&["start"], Some(port)) {
                Ok(text) => started_url(&text).ok_or(text),
                Err(text) => running_url(&text).ok_or(text),
            }
        })
    }

    pub fn stop(&self) -> Result<String, String> {
        self.run(&["stop"], None)
    }
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The ports the Service is tried on, in order.
const PORTS: std::ops::RangeInclusive<u16> = 8100..=8199;

/// How many ports `start` is tried on.
const START_TRIES: usize = 3;

/// `start` on the first free port of `ports`; when it fails (another program may have taken the
/// port between the look and the Service's bind), on the next free one after it, `tries` times
/// in all. The URL `start` gave, or its last failure.
fn on_a_free_port(
    ports: std::ops::RangeInclusive<u16>,
    tries: usize,
    mut start: impl FnMut(u16) -> Result<String, String>,
) -> Result<String, String> {
    let mut from = *ports.start();
    let mut last = String::from("空いている port がありません");
    for _ in 0..tries {
        let port = free_port(from..=*ports.end())
            .map_err(|e| format!("空いている port がありません: {e}"))?;
        match start(port) {
            Ok(url) => return Ok(url),
            Err(text) => last = text,
        }
        if ports.contains(&port) {
            from = port.saturating_add(1);
        }
    }
    Err(last)
}

/// The first of `ports` on 127.0.0.1 no one listens on now; when none is free, any free one.
fn free_port(ports: std::ops::RangeInclusive<u16>) -> std::io::Result<u16> {
    if let Some(port) = first_free(ports, |port| {
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
    }) {
        return Ok(port);
    }
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

/// The first of `ports` that `is_free` says is free (the choice, apart from the look at the
/// machine's sockets, so that it is tested without them).
fn first_free(
    ports: std::ops::RangeInclusive<u16>,
    mut is_free: impl FnMut(u16) -> bool,
) -> Option<u16> {
    ports.into_iter().find(|port| is_free(*port))
}

/// The URL in `started build <id> (pid <n>, http://127.0.0.1:<port>)`.
fn started_url(text: &str) -> Option<String> {
    let start = text.find("http://127.0.0.1:")?;
    let rest = &text[start..];
    let end = rest.find(')')?;
    Some(format!("{}/", &rest[..end]))
}

/// The URL of `the Service is already running (pid <n>, port <port>)`.
fn running_url(text: &str) -> Option<String> {
    let rest = &text[text.find("already running (")?..];
    let port: u16 = rest
        .split("port ")
        .nth(1)?
        .split(')')
        .next()?
        .trim()
        .parse()
        .ok()?;
    Some(format!("http://127.0.0.1:{port}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_is_read_from_start_and_from_an_already_running_service() {
        assert_eq!(
            started_url("started build abc (pid 12, http://127.0.0.1:51234)\n").as_deref(),
            Some("http://127.0.0.1:51234/")
        );
        assert_eq!(
            running_url("qrp: the Service is already running (pid 12, port 8000)\n").as_deref(),
            Some("http://127.0.0.1:8000/")
        );
        assert_eq!(started_url("qrp: no build installed"), None);
        assert_eq!(running_url("qrp: no build installed"), None);
    }

    #[test]
    fn the_first_free_port_of_the_range_is_taken() {
        // The choice, with the look at the machine's ports replaced: nothing here depends on
        // which ports other programs (or the other tests, which bind ports of their own) hold
        // at this moment.
        assert_eq!(first_free(8100..=8105, |_| true), Some(8100));
        assert_eq!(first_free(8100..=8105, |p| p >= 8102), Some(8102));
        // A free port after a taken one is not preferred to an earlier free one.
        assert_eq!(
            first_free(8100..=8105, |p| p != 8100 && p != 8102),
            Some(8101)
        );
        // Every port of the range taken: none (`free_port` then takes some other free port).
        assert_eq!(first_free(8100..=8105, |_| false), None);
        // The look at the sockets is asked once per port, in order, and stops at the first free one.
        let mut asked = Vec::new();
        assert_eq!(
            first_free(8100..=8105, |p| {
                asked.push(p);
                p == 8102
            }),
            Some(8102)
        );
        assert_eq!(asked, [8100, 8101, 8102]);
    }

    #[test]
    fn a_port_this_program_holds_is_not_free() {
        // The real look, with a port that only this test holds: whatever the machine does
        // meanwhile, a range of just that port has no free port, so some other free port is
        // given (never the held one, and not a failure).
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        assert_eq!(
            first_free(port..=port, |p| TcpListener::bind((Ipv4Addr::LOCALHOST, p))
                .is_ok()),
            None
        );
        assert_ne!(free_port(port..=port).unwrap(), port);
    }

    #[test]
    fn a_failed_start_is_tried_again_on_the_next_free_port() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let first = held.local_addr().unwrap().port();
        let range = first.saturating_add(1)..=first.saturating_add(60);
        // The second try succeeds, on a later port than the first.
        let mut seen = Vec::new();
        let url = on_a_free_port(range.clone(), 3, |port| {
            seen.push(port);
            if seen.len() == 1 {
                Err("bind failed".to_string())
            } else {
                Ok(format!("http://127.0.0.1:{port}/"))
            }
        });
        assert_eq!(seen.len(), 2);
        assert!(range.contains(&seen[0]) && seen[1] > seen[0]);
        assert_eq!(url, Ok(format!("http://127.0.0.1:{}/", seen[1])));
        // Every try fails: the last failure, after exactly the tries.
        let mut count = 0;
        let failed = on_a_free_port(range.clone(), 3, |_| {
            count += 1;
            Err(format!("failure {count}"))
        });
        assert_eq!((count, failed), (3, Err("failure 3".to_string())));
        // A Service already running is an answer, not a failure: one try.
        let mut count = 0;
        let found = on_a_free_port(range, 3, |_| {
            count += 1;
            Ok("http://127.0.0.1:8000/".to_string())
        });
        assert_eq!(
            (count, found),
            (1, Ok("http://127.0.0.1:8000/".to_string()))
        );
    }
}
