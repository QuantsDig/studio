//! Whether a newer version is out, and the announcements (docs/spec/runtime.md §1.9): the
//! Service reads two small public files of the place the versions are handed out from and
//! shows what they say. Nothing is fetched to install and nothing is installed: the person
//! downloads a version themselves, from the page the file names.
//!
//! - What goes out: one `GET` for each file, with no query, no cookie and a fixed
//!   `User-Agent` that names neither the version nor the machine. The place sees the address
//!   the request came from and the time, as any web server does.
//! - `updates/settings.json`: `{"check": bool}` (absent: on). Off: no request is ever made.
//! - `updates/state.json`: what the last check read, and the announcements read on this
//!   machine.
//!
//! The files are not signed: what they say is only shown (as plain text), and the page a
//! person is sent to must be on the project's own site, so a file someone else wrote cannot
//! send them elsewhere.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clock;
use crate::http::Response;
use crate::setup;

/// Where the versions are announced. Fixed: no setting, API or file changes it.
const PLACE: &str = "https://updates.quantsdig.com/";
const LATEST: &str = "latest.json";
const ANNOUNCEMENTS: &str = "announcements.json";
/// The site a download page may be on (itself or a name under it).
const SITE: &str = "quantsdig.com";
const USER_AGENT: &str = "quantsdig";
const TIMEOUT: Duration = Duration::from_secs(20);
/// The largest file read.
const MAX_BODY: u64 = 64 << 10;
/// The longest text shown, in characters.
const MAX_TEXT: usize = 2_000;
const MAX_ANNOUNCEMENTS: usize = 50;
/// Between two checks, and how long after the Service starts the first is made.
const EVERY: i64 = 24 * 3_600;
const FIRST_AFTER: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(600);

/// Test-only override of [`PLACE`], read when the Service starts: a loopback
/// `http://127.0.0.1:<port>/` server, like the data providers' (fetch.rs).
pub const TEST_BASE: &str = "QRP_TEST_UPDATES_BASE";
/// The version of the app this Service belongs to (`2026.12.10` or `2026.12.10+2`), set by
/// what starts it (the desktop app). Without it, or when it is not a version, the Service
/// cannot tell whether the version announced is newer, and says so.
pub const VERSION: &str = "QUANTSDIG_VERSION";

type Answer = std::result::Result<Response, Response>;

static CHECKER: OnceLock<Checker> = OnceLock::new();
/// One check at a time, and one writer of the state.
static BUSY: Mutex<()> = Mutex::new(());

struct Checker {
    base: String,
    current: Option<String>,
    http: ureq::Agent,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
struct Settings {
    check: bool,
}

/// The version announced, as checked and kept.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Latest {
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download_page: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Announcement {
    id: String,
    date: String,
    text: String,
    /// `info` or `important`.
    level: String,
    /// The versions it is for (both ends included); absent: every version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_version: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
struct State {
    /// When the last check ended (UTC), whether it read the files or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_at: Option<String>,
    /// Why the last check read nothing (a code), if it did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latest: Option<Latest>,
    #[serde(default)]
    announcements: Vec<Announcement>,
    /// The ids of the announcements read on this machine.
    #[serde(default)]
    read: Vec<String>,
}

fn settings_path(data_root: &Path) -> PathBuf {
    data_root.join("updates").join("settings.json")
}

fn state_path(data_root: &Path) -> PathBuf {
    data_root.join("updates").join("state.json")
}

/// A file of this module, or its default when it is absent or cannot be read (a file that
/// cannot be read is written anew by the next change).
fn read<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    setup::read_json::<T>(path)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn on(data_root: &Path) -> bool {
    setup::read_json::<Settings>(&settings_path(data_root))
        .ok()
        .flatten()
        .is_none_or(|settings| settings.check)
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), Response> {
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .map_err(|error| error.to_string())
        .and_then(|()| setup::write_json(path, value).map_err(|error| error.to_string()));
    written.map_err(|error| {
        eprintln!("qrp service: updates: {error}");
        Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
    })
}

/// A version as numbers: `2026.12.10`, with an optional count of the day after `+` or a
/// fourth `.` (`2026.12.10+2`, `2026.12.10.2`), and an optional `v` before it.
fn version(text: &str) -> Option<[u32; 4]> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (day, count) = match text.split_once('+') {
        Some((day, count)) => (day, Some(count)),
        None => (text, None),
    };
    let mut parts = day.split('.').map(|part| {
        (!part.is_empty() && part.len() <= 4 && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    });
    let mut numbers = [0; 4];
    for number in numbers.iter_mut().take(3) {
        *number = parts.next()??;
    }
    numbers[3] = match (parts.next(), count) {
        (None, None) => 0,
        (Some(fourth), None) => fourth?,
        (None, Some(count)) => count.parse().ok().filter(|_| count.len() <= 4)?,
        (Some(_), Some(_)) => return None,
    };
    parts.next().is_none().then_some(numbers)
}

/// Text to show: not empty, not too long, no control characters but line breaks.
fn shown(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()
        && text.chars().count() <= MAX_TEXT
        && text.chars().all(|c| c == '\n' || !c.is_control()))
    .then(|| text.to_owned())
}

/// A short field with no spaces (a date, an instant).
fn word(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!text.is_empty() && text.len() <= 40 && text.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| text.to_owned())
}

/// A page on the project's own site, over HTTPS, or nothing.
fn page(value: &Value) -> Option<String> {
    let url = value.as_str()?;
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let own = host == SITE
        || host
            .strip_suffix(SITE)
            .is_some_and(|sub| sub.ends_with('.'));
    (own && url.len() <= 300
        && url.bytes().all(|b| b.is_ascii_graphic())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
    .then(|| url.to_owned())
}

/// `latest.json` as kept, or nothing when it does not name a version.
fn latest_of(file: &Value) -> Option<Latest> {
    let named = file["version"].as_str()?;
    version(named)?;
    Some(Latest {
        version: named.to_owned(),
        pub_date: word(&file["pub_date"]),
        notes: shown(&file["notes"]),
        download_page: page(&file["download_page"]),
    })
}

/// The announcements of `announcements.json` that can be shown; the others are left out.
fn announcements_of(file: &Value) -> Vec<Announcement> {
    let Some(list) = file["announcements"].as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let id = item["id"].as_str().filter(|id| {
                (1..=64).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })?;
            let level = match item["level"].as_str() {
                None | Some("info") => "info",
                Some("important") => "important",
                Some(_) => return None,
            };
            let bound = |name: &str| match &item[name] {
                Value::Null => Some(None),
                written => written
                    .as_str()
                    .filter(|text| version(text).is_some())
                    .map(|text| Some(text.to_owned())),
            };
            Some(Announcement {
                id: id.to_owned(),
                date: word(&item["date"])?,
                text: shown(&item["text"])?,
                level: level.to_owned(),
                from_version: bound("from_version")?,
                to_version: bound("to_version")?,
            })
        })
        .take(MAX_ANNOUNCEMENTS)
        .collect()
}

impl Checker {
    fn from_env() -> Result<Checker, String> {
        let base = match std::env::var(TEST_BASE) {
            Ok(base) => {
                let loopback = base
                    .strip_prefix("http://127.0.0.1:")
                    .and_then(|rest| rest.strip_suffix('/'))
                    .is_some_and(|port| port.parse::<u16>().is_ok());
                if !loopback {
                    return Err(format!(
                        "{TEST_BASE} must be http://127.0.0.1:<port>/ (a test-only override)"
                    ));
                }
                base
            }
            Err(_) => PLACE.to_owned(),
        };
        let current = match std::env::var(VERSION) {
            Ok(text) if version(&text).is_some() => Some(text),
            // Not a reason to stop the Service: newer is then not judged.
            Ok(text) => {
                eprintln!("qrp service: updates: {VERSION} is not a version: {text:?}");
                None
            }
            Err(_) => None,
        };
        Ok(Checker::at(&base, current))
    }

    fn at(base: &str, current: Option<String>) -> Checker {
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .timeout_global(Some(TIMEOUT))
            .build();
        Checker {
            base: base.to_owned(),
            current,
            http: ureq::Agent::new_with_config(config),
        }
    }

    /// One file of the place as JSON, or why it was not read (a code).
    fn file(&self, name: &str) -> Result<Value, String> {
        let mut response = self
            .http
            .get(format!("{}{name}", self.base))
            .call()
            .map_err(|_| "CONNECT".to_owned())?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP_{status}"));
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|_| "BODY".to_owned())?;
        serde_json::from_slice(&body).map_err(|_| "NOT_JSON".to_owned())
    }

    /// Reads the two files and keeps what they say. A file that was not read leaves what
    /// was kept of it; the announcements read stay read.
    fn check(&self, data_root: &Path) -> Result<State, Response> {
        let _one = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state: State = read(&state_path(data_root));
        state.error = None;
        match self.file(LATEST) {
            Ok(file) => match latest_of(&file) {
                Some(latest) => state.latest = Some(latest),
                None => state.error = Some("LATEST_MALFORMED".into()),
            },
            Err(code) => state.error = Some(code),
        }
        // The announcements are optional: a place without the file has none.
        match self.file(ANNOUNCEMENTS) {
            Ok(file) => state.announcements = announcements_of(&file),
            Err(code) if code == "HTTP_404" => state.announcements.clear(),
            Err(code) => state.error = state.error.or(Some(code)),
        }
        let listed: Vec<&str> = state.announcements.iter().map(|a| a.id.as_str()).collect();
        state.read.retain(|id| listed.contains(&id.as_str()));
        state.checked_at = Some(clock::now_utc());
        write(&state_path(data_root), &state)?;
        eprintln!(
            "qrp service: updates: checked (latest {}, {} announcement(s){})",
            state
                .latest
                .as_ref()
                .map_or("unknown", |l| l.version.as_str()),
            state.announcements.len(),
            state
                .error
                .as_ref()
                .map_or(String::new(), |code| format!(", {code}")),
        );
        Ok(state)
    }

    /// `GET /api/updates`.
    fn answer(&self, data_root: &Path, state: &State) -> Value {
        let ours = self.current.as_deref().and_then(version);
        let newer = match (
            ours,
            state.latest.as_ref().and_then(|l| version(&l.version)),
        ) {
            (Some(ours), Some(latest)) => json!(latest > ours),
            _ => Value::Null,
        };
        let announcements: Vec<Value> = state
            .announcements
            .iter()
            .filter(|a| {
                let Some(ours) = ours else { return true };
                let bound = |text: &Option<String>| text.as_deref().and_then(version);
                bound(&a.from_version).is_none_or(|from| ours >= from)
                    && bound(&a.to_version).is_none_or(|to| ours <= to)
            })
            .map(|a| {
                json!({"id": a.id, "date": a.date, "text": a.text, "level": a.level,
                       "read": state.read.contains(&a.id)})
            })
            .collect();
        json!({
            "check": on(data_root),
            "place": format!("{}{LATEST}", self.base),
            "sends": "この宛先に、接続元の IP アドレスと時刻が届きます。版・OS・口座・キー・Strategy は送りません",
            "current": self.current,
            "latest": state.latest,
            "newer": newer,
            "checked_at": state.checked_at,
            "error": state.error,
            "announcements": announcements,
        })
    }
}

/// Reads the environment when the Service starts (a wrong override stops the start).
pub fn init() -> Result<(), String> {
    let checker = Checker::from_env()?;
    // A second call (tests in one process) keeps the first.
    let _ = CHECKER.set(checker);
    Ok(())
}

/// Checks shortly after the Service starts and then once a day, while the check is on.
pub fn spawn(data_root: PathBuf) {
    let spawned = thread::Builder::new()
        .name("updates".into())
        .spawn(move || {
            let Some(checker) = CHECKER.get() else { return };
            thread::sleep(FIRST_AFTER);
            loop {
                if due(&data_root, clock::now_secs()) {
                    // What went wrong is in the state and the log.
                    let _ = checker.check(&data_root);
                }
                thread::sleep(TICK);
            }
        });
    if let Err(error) = spawned {
        eprintln!("qrp service: updates: no thread: {error}");
    }
}

/// Whether a check is due at `now`: the check is on, and the last one was a day ago or more
/// (or never, or at a time that cannot be read).
fn due(data_root: &Path, now: i64) -> bool {
    on(data_root)
        && read::<State>(&state_path(data_root))
            .checked_at
            .as_deref()
            .and_then(clock::parse_utc_timestamp)
            .is_none_or(|last| now - last >= EVERY || last > now)
}

/// `/api/updates…`, for the screen of this machine only.
pub fn route(data_root: &Path, method: &str, rest: &[&str], body: &Value) -> Option<Answer> {
    let checker = CHECKER.get()?;
    Some(route_with(checker, data_root, method, rest, body))
}

fn route_with(
    checker: &Checker,
    data_root: &Path,
    method: &str,
    rest: &[&str],
    body: &Value,
) -> Answer {
    match (method, rest) {
        ("GET", []) => {
            let state = read::<State>(&state_path(data_root));
            Ok(Response::json(200, &checker.answer(data_root, &state)))
        }
        // `{"check": bool}`: turning it off stops every request from the next tick on.
        ("PUT", ["settings"]) => {
            let Some(check) = body["check"].as_bool() else {
                return Err(Response::error(
                    400,
                    "UPDATES_INVALID",
                    "check は true か false です",
                ));
            };
            write(&settings_path(data_root), &Settings { check })?;
            let state = read::<State>(&state_path(data_root));
            Ok(Response::json(200, &checker.answer(data_root, &state)))
        }
        // The person asks now. Off stays off: nothing is sent.
        ("POST", ["check"]) => {
            if !on(data_root) {
                return Err(Response::error(
                    409,
                    "UPDATES_OFF",
                    "更新の確認はオフです（オンにすると確かめられます）",
                ));
            }
            let state = checker.check(data_root)?;
            Ok(Response::json(200, &checker.answer(data_root, &state)))
        }
        ("POST", ["announcements", id, "read"]) => {
            let _one = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state: State = read(&state_path(data_root));
            if !state.announcements.iter().any(|a| a.id == *id) {
                return Err(Response::error(404, "NOT_FOUND", "no such announcement"));
            }
            if !state.read.iter().any(|read| read == id) {
                state.read.push((*id).to_owned());
                write(&state_path(data_root), &state)?;
            }
            Ok(Response::json(200, &checker.answer(data_root, &state)))
        }
        _ => Err(Response::error(404, "NOT_FOUND", "no such API")),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Arc;

    use super::*;

    /// A server on 127.0.0.1 that answers each path with its body (404 for the others) and
    /// keeps the requests' heads as they came.
    fn place(files: &[(&str, String)]) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!(
            "http://127.0.0.1:{}/",
            listener.local_addr().unwrap().port()
        );
        let files: Vec<(String, String)> = files
            .iter()
            .map(|(path, body)| (format!("/{path}"), body.clone()))
            .collect();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heads = Arc::clone(&seen);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                heads.lock().unwrap().push(head);
                let answer = match files.iter().find(|(name, _)| *name == path) {
                    Some((_, body)) => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    None => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .into()
                    }
                };
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (base, seen)
    }

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|refusal| refusal);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    #[test]
    fn versions_are_compared_as_numbers_and_what_is_not_a_version_is_none() {
        assert_eq!(version("2026.12.10"), Some([2026, 12, 10, 0]));
        assert_eq!(version("v2026.12.10.2"), Some([2026, 12, 10, 2]));
        assert_eq!(version("2026.12.10+3"), Some([2026, 12, 10, 3]));
        assert!(version("2026.12.10") > version("2026.12.9+7"));
        assert!(version("2026.12.10+1") > version("2026.12.10"));
        for wrong in [
            "",
            "2026.12",
            "2026.12.10.1.1",
            "2026.12.x",
            "2026.12.10+",
            "1.2.3+4.5",
            "2026.12.10.1+2",
            "20261.1.1",
        ] {
            assert_eq!(version(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_page_is_shown_only_on_the_projects_own_site() {
        for own in [
            "https://quantsdig.com/download",
            "https://dl.quantsdig.com/",
            "https://quantsdig.com",
        ] {
            assert_eq!(page(&json!(own)).as_deref(), Some(own));
        }
        for other in [
            "http://quantsdig.com/download",
            "https://evilquantsdig.com/",
            "https://quantsdig.com.evil.example/",
            "https://quantsdig.com@evil.example/",
            "https://evil.example/quantsdig.com",
            "https://quantsdig.com /x",
            "javascript:alert(1)",
        ] {
            assert_eq!(page(&json!(other)), None, "{other}");
        }
    }

    /// A check reads the two files, sends nothing about this machine, and what it read is
    /// answered with whether it is newer; off, nothing is sent at all.
    #[test]
    fn a_check_reads_the_two_files_and_says_nothing_of_this_machine() {
        let latest = json!({"version": "2026.12.10", "pub_date": "2026-12-10T00:00:00Z",
            "notes": "為替の画面の不具合を直しました。", "download_page": "https://quantsdig.com/download",
            "platforms": {"windows-x86_64": {"url": "https://dl.quantsdig.com/x.exe", "signature": "s"}}});
        let announcements = json!({"announcements": [
            {"id": "a1", "date": "2026-12-09", "text": "お知らせです", "level": "important"},
            {"id": "old", "date": "2026-12-01", "text": "前の版だけ", "to_version": "2026.12.1"},
            {"id": "Bad Id", "date": "2026-12-01", "text": "x"},
            {"id": "a2", "date": "2026-12-01", "text": "x", "level": "urgent"},
        ]});
        let (base, seen) = place(&[
            (LATEST, latest.to_string()),
            (ANNOUNCEMENTS, announcements.to_string()),
        ]);
        let root = tempfile::tempdir().unwrap();
        let checker = Checker::at(&base, Some("2026.12.5+1".into()));
        let call = |method: &str, rest: &[&str], sent: Value| {
            body(route_with(&checker, root.path(), method, rest, &sent))
        };

        // Before any check: on, nothing known, nothing sent.
        let (status, before) = call("GET", &[], Value::Null);
        assert_eq!(status, 200);
        assert_eq!(
            (
                &before["check"],
                &before["latest"],
                &before["newer"],
                &before["current"]
            ),
            (
                &json!(true),
                &Value::Null,
                &Value::Null,
                &json!("2026.12.5+1")
            )
        );
        assert!(seen.lock().unwrap().is_empty());
        assert!(due(root.path(), 0));

        let (status, checked) = call("POST", &["check"], Value::Null);
        assert_eq!(status, 200, "{checked}");
        assert_eq!(checked["latest"]["version"], "2026.12.10");
        assert_eq!(
            checked["latest"]["download_page"],
            "https://quantsdig.com/download"
        );
        assert_eq!(checked["newer"], true);
        assert_eq!(checked["error"], Value::Null);
        // The announcement of another version and the ones that cannot be shown are left out.
        assert_eq!(
            checked["announcements"],
            json!([{"id": "a1", "date": "2026-12-09", "text": "お知らせです", "level": "important", "read": false}])
        );
        // What went out: two GETs, each a path with no query, the fixed User-Agent, and no
        // header that carries a version, a cookie or a name of this machine.
        let heads = seen.lock().unwrap().clone();
        assert_eq!(heads.len(), 2);
        assert!(
            heads[0].starts_with("GET /latest.json HTTP/1.1\r\n"),
            "{}",
            heads[0]
        );
        assert!(
            heads[1].starts_with("GET /announcements.json HTTP/1.1\r\n"),
            "{}",
            heads[1]
        );
        for head in &heads {
            let mut names: Vec<String> = head
                .lines()
                .skip(1)
                .map(|line| line.split(':').next().unwrap().to_ascii_lowercase())
                .collect();
            names.sort();
            assert_eq!(names, ["accept", "host", "user-agent"], "{head}");
            assert!(
                head.to_ascii_lowercase()
                    .contains("user-agent: quantsdig\r\n"),
                "{head}"
            );
            assert!(!head.contains("2026.12.5"), "{head}");
        }
        // A day has not passed: not due.
        assert!(!due(root.path(), clock::now_secs()));
        assert!(due(root.path(), clock::now_secs() + EVERY));

        // Read on this machine, and kept over the next check.
        let (status, read) = call("POST", &["announcements", "a1", "read"], Value::Null);
        assert_eq!(
            (status, &read["announcements"][0]["read"]),
            (200, &json!(true))
        );
        assert_eq!(
            call("POST", &["announcements", "nope", "read"], Value::Null).0,
            404
        );
        let (_, again) = call("POST", &["check"], Value::Null);
        assert_eq!(again["announcements"][0]["read"], true);

        // Off: asked or due, nothing goes out; what was read stays shown.
        let sent = seen.lock().unwrap().len();
        let (status, off) = call("PUT", &["settings"], json!({"check": false}));
        assert_eq!(
            (status, &off["check"], &off["latest"]["version"]),
            (200, &json!(false), &json!("2026.12.10"))
        );
        let (status, refused) = call("POST", &["check"], Value::Null);
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("UPDATES_OFF"))
        );
        assert!(!due(root.path(), clock::now_secs() + 10 * EVERY));
        assert_eq!(seen.lock().unwrap().len(), sent);
        assert_eq!(call("PUT", &["settings"], json!({"check": "no"})).0, 400);
    }

    /// A place that cannot be read, or a file that names no version, is said so; what an
    /// earlier check read stays. Without the app's version, newer is not judged.
    #[test]
    fn a_check_that_reads_nothing_says_why_and_keeps_what_was_read() {
        let root = tempfile::tempdir().unwrap();
        let (good, _) = place(&[(
            LATEST,
            json!({"version": "2026.12.10", "download_page": "https://evil.example/"}).to_string(),
        )]);
        let checker = Checker::at(&good, None);
        let (_, first) = body(route_with(
            &checker,
            root.path(),
            "POST",
            &["check"],
            &Value::Null,
        ));
        assert_eq!(first["latest"], json!({"version": "2026.12.10"}));
        assert_eq!(
            (&first["newer"], &first["current"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(first["announcements"], json!([]));

        let (bad, _) = place(&[(LATEST, json!({"version": "newest"}).to_string())]);
        let (_, second) = body(route_with(
            &Checker::at(&bad, None),
            root.path(),
            "POST",
            &["check"],
            &Value::Null,
        ));
        assert_eq!(second["error"], "LATEST_MALFORMED");
        assert_eq!(second["latest"]["version"], "2026.12.10");

        let (empty, _) = place(&[]);
        let (_, third) = body(route_with(
            &Checker::at(&empty, None),
            root.path(),
            "POST",
            &["check"],
            &Value::Null,
        ));
        assert_eq!(third["error"], "HTTP_404");
        assert_eq!(third["latest"]["version"], "2026.12.10");
    }
}
