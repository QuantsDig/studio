//! Sending a speed result out (docs/spec/runtime.md §1): the one way a result of
//! `quantsdig bench` leaves this machine, and only when a person presses "send" at this
//! machine's own screen after reading the very body that goes.
//!
//! What goes is [`SENT`] of the run's report (the problem, its answer and the times, the
//! build, the processor's name, the system's name without its version), the model and the size of the disk the run was made on
//! where the system tells them ([`disk`]; never a serial number), and `machine`: the SHA-256
//! of a random id this module makes the first time and keeps in
//! `<data root>/bench/machine-id`. The id is random bytes: it is made of no name, serial
//! number or address of the machine, and removing the file makes the next one another
//! machine to the receiver. Nothing else of the report or of the machine goes. The receiver
//! answers a sent result with a key that takes it back; the keys are kept in
//! `<data root>/bench/sent.json` (a secret file) and never given to the screen.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::http::Response;

/// Where results are received.
const RESULTS: &str = "https://quantsdig.com/api/bench/v1/results";
const USER_AGENT: &str = "quantsdig";
const TIMEOUT: Duration = Duration::from_secs(20);
/// The most of an answer that is read.
const MAX_BODY: u64 = 64 * 1024;
/// What is hashed before the id, so that the id itself is told to nobody.
const SALT: &str = "qdbench";

/// What goes of a run's report, and nothing else of it.
const SENT: [&str; 13] = [
    "bench",
    "years",
    "bars",
    "trades",
    "digest",
    "runs_ms",
    "best_ms",
    "bars_per_second",
    "floor_ms",
    "over_floor",
    "build",
    "cpu",
    // The system's name alone (`linux`, `windows`, `macos`): no version of it.
    "os",
];

/// A model's name as it goes: printable ASCII, runs of spaces as one, 64 letters at most.
#[cfg(any(test, target_os = "linux", target_os = "windows", target_os = "macos"))]
fn model_name(raw: &str) -> Option<String> {
    let ascii: String = raw
        .chars()
        .filter(|c| c.is_ascii_graphic() || c.is_ascii_whitespace())
        .collect();
    let words: Vec<&str> = ascii.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(64).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The model and the size (whole GB, of 10^9 bytes) of the disk that holds the temporary
/// directory the run is made in, where the system tells them. The model's own field is read
/// and never the serial number's. Nothing where it is not a plain disk (a memory file
/// system, a volume over several disks) or the system is one this does not read.
#[cfg(target_os = "linux")]
fn disk() -> Option<(String, u64)> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(std::env::temp_dir()).ok()?.dev();
    let (major, minor) = (libc_major(dev), libc_minor(dev));
    let mut block = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
    // A partition's directory is inside its disk's.
    if block.join("partition").exists() {
        block = block.parent()?.to_path_buf();
    }
    let model = model_name(&std::fs::read_to_string(block.join("device/model")).ok()?)?;
    let sectors: u64 = std::fs::read_to_string(block.join("size"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some((model, sectors * 512 / 1_000_000_000))
}

/// The major number of a Linux device number (glibc's `gnu_dev_major`).
#[cfg(target_os = "linux")]
fn libc_major(dev: u64) -> u64 {
    ((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0x0000_0fff)
}

/// The minor number of a Linux device number (glibc's `gnu_dev_minor`).
#[cfg(target_os = "linux")]
fn libc_minor(dev: u64) -> u64 {
    ((dev >> 12) & 0xffff_ff00) | (dev & 0x0000_00ff)
}

/// On Windows, the first disk as the system lists them (`Win32_DiskDrive`, its `Model` and
/// `Size` alone).
#[cfg(target_os = "windows")]
fn disk() -> Option<(String, u64)> {
    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_DiskDrive | Sort-Object Index | Select-Object -First 1 | ForEach-Object { $_.Model; $_.Size }",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let model = model_name(lines.next()?)?;
    let bytes: u64 = lines.next()?.parse().ok()?;
    Some((model, bytes / 1_000_000_000))
}

/// On macOS, the first disk (`diskutil info -plist disk0`, its `MediaName` and `Size` alone).
#[cfg(target_os = "macos")]
fn disk() -> Option<(String, u64)> {
    let output = std::process::Command::new("/usr/sbin/diskutil")
        .args(["info", "-plist", "disk0"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    of_diskutil(&String::from_utf8(output.stdout).ok()?)
}

/// The model and the size of a disk in what `diskutil info -plist` prints: the values of the
/// keys `MediaName` and `Size`, and of no other key.
#[cfg(any(test, target_os = "macos"))]
fn of_diskutil(plist: &str) -> Option<(String, u64)> {
    let value = |key: &str, tag: &str| {
        let after = plist
            .split_once(&format!("<key>{key}</key>"))?
            .1
            .trim_start();
        let inner = after.strip_prefix(&format!("<{tag}>"))?;
        Some(inner.split_once(&format!("</{tag}>"))?.0)
    };
    let model = model_name(value("MediaName", "string")?)?;
    let bytes: u64 = value("Size", "integer")?.trim().parse().ok()?;
    Some((model, bytes / 1_000_000_000))
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn disk() -> Option<(String, u64)> {
    None
}

/// What goes of a report of the grid of trials: [`SENT`], how many trials, and the threads
/// they were worked out on.
const SENT_GRID: [&str; 2] = ["points", "worked_threads"];

/// What goes of a report of the path from a rate to a signal, and nothing else of it: the
/// problem and its answer, the times of a judgement, the build, the processor's and the
/// system's name. (Where the time went, `steps`, stays here.)
const SENT_TICK: [&str; 14] = [
    "bench",
    "years",
    "bars",
    "frame_bars",
    "signals",
    "samples",
    "digest",
    "median_ms",
    "p95_ms",
    "best_ms",
    "first_ms",
    "build",
    "cpu",
    "os",
];

/// The body a sending of `report` sends.
fn body_of(data_root: &Path, report: &Value) -> Result<Value, Response> {
    let mut body = serde_json::Map::new();
    let bench = report["bench"].as_str().unwrap_or_default();
    let (sent, more): (&[&str], &[&str]) = if bench == crate::bench_tick::NAME {
        (&SENT_TICK, &[])
    } else if bench == crate::bench_fx::NAME_MT {
        (&SENT, &SENT_GRID)
    } else {
        (&SENT, &[])
    };
    for key in sent.iter().chain(more) {
        if let Some(value) = report.get(*key).filter(|value| !value.is_null()) {
            body.insert((*key).to_owned(), value.clone());
        }
    }
    if let Some((model, gb)) = disk() {
        body.insert("ssd_model".into(), json!(model));
        body.insert("ssd_gb".into(), json!(gb));
    }
    body.insert("machine".into(), json!(machine(&machine_id(data_root)?)));
    Ok(Value::Object(body))
}

/// One sending or taking back at a time: the file of the sent results is read and written.
static BUSY: Mutex<()> = Mutex::new(());

pub struct Sender {
    url: String,
    http: ureq::Agent,
}

impl Default for Sender {
    fn default() -> Self {
        Self::at(RESULTS)
    }
}

fn refuse(status: u16, code: &str, message: &str) -> Response {
    Response::error(status, code, message)
}

fn dir(data_root: &Path) -> PathBuf {
    data_root.join("bench")
}

fn id_path(data_root: &Path) -> PathBuf {
    dir(data_root).join("machine-id")
}

fn sent_path(data_root: &Path) -> PathBuf {
    dir(data_root).join("sent.json")
}

fn failed(what: &str, error: impl std::fmt::Display) -> Response {
    refuse(500, "BENCH_SEND_STATE", &format!("{what}: {error}"))
}

/// The id of this installation: read, or made now of random bytes and kept.
fn machine_id(data_root: &Path) -> Result<String, Response> {
    let path = id_path(data_root);
    let well_formed = |id: &str| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    match std::fs::read_to_string(&path) {
        Ok(text) if well_formed(text.trim()) => return Ok(text.trim().to_owned()),
        // Not an id of ours: left as it is, and nothing is sent under a name nobody made.
        Ok(_) => {
            return Err(refuse(
                500,
                "BENCH_SEND_STATE",
                &format!("{} は機械の識別ではありません", path.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed("read the machine id", error)),
    }
    let id = qrp_data::sealed::random_id().map_err(|e| failed("make the machine id", e))?;
    std::fs::create_dir_all(dir(data_root)).map_err(|e| failed("make the directory", e))?;
    crate::home::replace_file(&path, format!("{id}\n").as_bytes(), 0o600)
        .map_err(|e| failed("keep the machine id", e))?;
    Ok(id)
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The key of this installation at the receiver: it stays here, and is shown to the receiver
/// only to take back everything this installation sent ([`Sender::forget`]).
fn machine_key(id: &str) -> String {
    sha256_hex(&format!("{SALT}{id}"))
}

/// What the receiver knows this installation by: the hash of its key, so that one who reads
/// the receiver's rows cannot take them back.
fn machine(id: &str) -> String {
    sha256_hex(&machine_key(id))
}

/// The results sent and not taken back, with their keys.
fn kept(data_root: &Path) -> Result<Vec<Value>, Response> {
    let path = sent_path(data_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = crate::secret_file::read_text(&path)
        .map_err(|why| failed("read the sent results", format!("{why:?}")))?;
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.get("sent")?.as_array().cloned())
        .ok_or_else(|| failed("read the sent results", "not a list of them"))
}

fn keep(data_root: &Path, sent: &[Value]) -> Result<(), Response> {
    std::fs::create_dir_all(dir(data_root)).map_err(|e| failed("make the directory", e))?;
    crate::secret_file::write(
        &sent_path(data_root),
        json!({ "sent": sent }).to_string().as_bytes(),
    )
    .map_err(|e| failed("keep the sent results", e))
}

/// The id the receiver gave a result, as text: it may say it as a number or as a string.
/// Kept and told as text either way (the path that takes it back is made of it).
fn id_of(answer: &Value) -> Option<String> {
    match &answer["id"] {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// A sent result as the screen is told of it: never its key.
fn shown(row: &Value) -> Value {
    json!({
        "id": row["id"], "problem": row["problem"], "official": row["official"],
        "digest": row["digest"], "sent_at": row["sent_at"],
    })
}

/// What names a body as it was shown: the SHA-256 of its text. The result's `digest` does
/// not (a run again of the same bars gives the same digest and other times).
fn seen_of(body: &Value) -> String {
    sha256_hex(&body.to_string())
}

/// The very body a sending of `report` sends, what names it as shown (`seen`), and the
/// results sent so far.
pub fn outgoing(data_root: &Path, report: &Value) -> Result<Value, Response> {
    let body = body_of(data_root, report)?;
    let sent: Vec<Value> = kept(data_root)?.iter().map(shown).collect();
    Ok(json!({ "body": body, "seen": seen_of(&body), "to": RESULTS, "sent": sent }))
}

impl Sender {
    fn at(url: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .timeout_global(Some(TIMEOUT))
            .build();
        Self {
            url: url.to_owned(),
            http: ureq::Agent::new_with_config(config),
        }
    }

    /// The status and the JSON of an answer; an answer that is not JSON is `Null`.
    fn answer(
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<(u16, Value), Response> {
        let mut response = response.map_err(|_| {
            refuse(
                502,
                "BENCH_SEND_UNREACHABLE",
                "送り先につながりません。時間をおいてもう一度試してください",
            )
        })?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .unwrap_or_default();
        Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    /// The receiver's refusal, told as it said it.
    fn refused(status: u16, answer: &Value) -> Response {
        let code = answer["code"].as_str().unwrap_or("BENCH_SEND_REFUSED");
        let message = answer["message"]
            .as_str()
            .map_or_else(|| format!("送り先が {status} を返しました"), str::to_owned);
        refuse(
            if (400..500).contains(&status) {
                status
            } else {
                502
            },
            code,
            &message,
        )
    }

    /// Sends the body of `report` ([`body_of`]) and keeps the key that takes it back. A
    /// better result of the same machine, processor, disk, build and problem replaces the
    /// one sent before at the receiver, whose key then is the new one alone.
    ///
    /// `seen` is the `seen` of the body the person read ([`outgoing`]): a body that is not
    /// that one to the letter (a run measured again since) is not sent.
    pub fn send(&self, data_root: &Path, report: &Value, seen: &str) -> Result<Value, Response> {
        let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        let body = body_of(data_root, report)?;
        if seen_of(&body) != seen {
            return Err(refuse(
                409,
                "BENCH_RESULT_CHANGED",
                "見ていた結果と最新の結果が違います。もう一度確かめてください",
            ));
        }
        let mut sent = kept(data_root)?;
        let (status, answer) = Self::answer(
            self.http
                .post(&self.url)
                .header("content-type", "application/json")
                .send(body.to_string().as_bytes()),
        )?;
        // A result no better than the one this machine sent before changes nothing at the
        // receiver: the row and its key stay as they were.
        if status == 200 && answer["improved"] == Value::Bool(false) {
            return Ok(json!({
                "id": id_of(&answer), "problem": answer["problem"],
                "official": answer["official"], "improved": false,
                "best_bars_per_second": answer["best_bars_per_second"],
                "best_median_ms": answer["best_median_ms"],
                "best_score": answer["best_score"], "better": answer["better"],
            }));
        }
        let (Some(id), Some(key)) = (
            id_of(&answer).filter(|_| status == 201),
            answer["delete_key"].as_str(),
        ) else {
            return Err(Self::refused(status, &answer));
        };
        let row = json!({
            "id": id, "problem": answer["problem"], "official": answer["official"],
            "digest": report["digest"], "sent_at": crate::clock::now_utc(), "delete_key": key,
        });
        sent.retain(|old| old["id"] != row["id"]);
        sent.push(row.clone());
        keep(data_root, &sent)?;
        Ok(shown(&row))
    }

    /// Takes the sent result `id` back with its key, and forgets the key. One the receiver
    /// no longer has is forgotten too.
    pub fn withdraw(&self, data_root: &Path, id: &str) -> Result<Value, Response> {
        let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        let mut sent = kept(data_root)?;
        let Some(key) = sent
            .iter()
            .find(|row| row["id"] == id)
            .and_then(|row| row["delete_key"].as_str().map(str::to_owned))
        else {
            return Err(refuse(
                404,
                "BENCH_NOT_SENT",
                "この機械から送った結果ではありません",
            ));
        };
        // The id is the receiver's own word and goes into a path: nothing but its letters.
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(refuse(
                500,
                "BENCH_SEND_STATE",
                "送った結果の id が読めません",
            ));
        }
        let (status, answer) = Self::answer(
            self.http
                .delete(format!("{}/{id}", self.url))
                .header("x-delete-key", &key)
                .call(),
        )?;
        if status != 200 && status != 404 {
            return Err(Self::refused(status, &answer));
        }
        sent.retain(|row| row["id"] != id);
        keep(data_root, &sent)?;
        Ok(json!({ "withdrawn": id }))
    }
}

impl Sender {
    /// Takes back everything this installation sent, by its key, and forgets the id and the
    /// keys kept here: the next sending is another machine's to the receiver. With no id
    /// (nothing was ever shown or sent) there is nothing to do.
    pub fn forget(&self, data_root: &Path) -> Result<Value, Response> {
        let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if !id_path(data_root).exists() {
            return Ok(json!({ "forgotten": true, "deleted": 0 }));
        }
        let id = machine_id(data_root)?;
        let machine_url = match self.url.strip_suffix("/results") {
            Some(base) => format!("{base}/machine"),
            None => return Err(refuse(500, "BENCH_SEND_STATE", "送り先の形が違います")),
        };
        let (status, answer) = Self::answer(
            self.http
                .delete(machine_url)
                .header("x-machine-key", machine_key(&id))
                .call(),
        )?;
        if status != 200 {
            return Err(Self::refused(status, &answer));
        }
        for path in [sent_path(data_root), id_path(data_root)] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(failed("remove what was kept", error)),
            }
        }
        Ok(json!({ "forgotten": true, "deleted": answer["deleted"] }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Arc;

    use super::*;

    /// What came to the receiver: each request's first line, its key header and its body.
    type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

    /// A receiver on 127.0.0.1 that answers each request with the next of `answers` and keeps
    /// what came: the request line, the `x-delete-key` header and the body.
    fn receiver(answers: Vec<(u16, Value)>) -> (Sender, Seen) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!(
            "http://127.0.0.1:{}/api/bench/v1/results",
            listener.local_addr().unwrap().port()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let came = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (stream, (status, answer)) in listener.incoming().zip(answers) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut key, mut length) = (String::new(), String::new(), 0);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let (name, value) = line.trim_end().split_once(": ").unwrap_or_default();
                    match name.to_ascii_lowercase().as_str() {
                        "content-length" => length = value.parse().unwrap(),
                        "x-delete-key" | "x-machine-key" => key = value.to_owned(),
                        _ => {}
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                came.lock().unwrap().push((
                    first.trim_end().to_owned(),
                    key,
                    serde_json::from_slice(&body).unwrap_or(Value::Null),
                ));
                let text = answer.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                )
                .unwrap();
            }
        });
        (Sender::at(&url), seen)
    }

    /// The answer, or the refusal's body as the failure's text.
    fn ok(answer: Result<Value, Response>) -> Value {
        answer.unwrap_or_else(|refused| panic!("{}", String::from_utf8_lossy(&refused.body)))
    }

    fn refusal(answer: Result<Value, Response>) -> Response {
        match answer {
            Ok(value) => panic!("not refused: {value}"),
            Err(refused) => refused,
        }
    }

    /// What names the body of [`report`] as a person read it.
    fn read(root: &Path) -> String {
        ok(outgoing(root, &report()))["seen"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn report() -> Value {
        json!({
            "bench": "fx-sma-1", "digest": "ff48080bce692037", "best_ms": 230.0, "cpu": "x",
            "build": "b1", "os": "linux", "arch": "x86_64", "threads": 4, "generate_ms": 1.0,
        })
    }

    #[test]
    fn the_body_shown_is_the_body_sent_and_the_key_stays_here() {
        let root = tempfile::tempdir().unwrap();
        let shown_first = ok(outgoing(root.path(), &report()));
        // The machine is 64 hex letters made of a random id kept here, the same every time.
        let machine = shown_first["body"]["machine"].as_str().unwrap().to_owned();
        assert!(machine.len() == 64 && machine.bytes().all(|b| b.is_ascii_hexdigit()));
        let id = std::fs::read_to_string(id_path(root.path())).unwrap();
        assert!(!machine.contains(id.trim()));
        assert_eq!(ok(outgoing(root.path(), &report())), shown_first);
        assert_eq!(shown_first["sent"], json!([]));
        // Of the report, the listed fields alone; of the machine, the processor's name, the
        // disk's model and size where they are told, and the hash.
        let keys: Vec<&str> = shown_first["body"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|key| !["ssd_model", "ssd_gb"].contains(key))
            .collect();
        assert_eq!(
            keys,
            [
                "bench", "best_ms", "build", "cpu", "digest", "machine", "os"
            ]
        );
        // The grid says its trials and threads too; the path from a rate to a signal says
        // its own times, and not where they went.
        let keys_of = |report: Value| -> Vec<String> {
            ok(outgoing(root.path(), &report))["body"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|key| !["ssd_model", "ssd_gb"].contains(&key.as_str()))
                .cloned()
                .collect()
        };
        assert_eq!(
            keys_of(json!({
                "bench": "fx-sma-mt-1", "digest": "g1", "best_ms": 300.0, "points": 64,
                "worked_threads": 3, "threads": 4, "peak_rss_bytes": 1, "steps": [],
            })),
            [
                "bench",
                "best_ms",
                "digest",
                "machine",
                "points",
                "worked_threads"
            ]
        );
        assert_eq!(
            keys_of(json!({
                "bench": "fx-tick-1", "digest": "t1", "best_ms": 1.0, "median_ms": 2.0,
                "p95_ms": 3.0, "first_ms": 9.0, "samples": 115, "signals": 120, "bars": 10,
                "frame_bars": 2, "years": 3, "steps": [], "bound_ms": 1.0, "calls": 4,
                "threads": 4, "frame": "m5", "runs_ms": [1.0], "points": 1,
            })),
            [
                "bars",
                "bench",
                "best_ms",
                "digest",
                "first_ms",
                "frame_bars",
                "machine",
                "median_ms",
                "p95_ms",
                "samples",
                "signals",
                "years"
            ]
        );
        assert_eq!(
            model_name("  ACME  SSD\t970 \u{3042}\n").as_deref(),
            Some("ACME SSD 970")
        );
        assert_eq!(model_name(" \n"), None);

        let (sender, seen) = receiver(vec![
            (
                201,
                json!({"id": "r1", "problem": "fx-sma-1", "official": true, "delete_key": "k1"}),
            ),
            (
                201,
                json!({"id": "r1", "problem": "fx-sma-1", "official": true, "delete_key": "k2"}),
            ),
            (
                200,
                json!({"id": "r1", "problem": "fx-sma-1", "official": true, "improved": false, "best_bars_per_second": 9.0}),
            ),
            (200, json!({"deleted": "r1"})),
        ]);
        let told = ok(sender.send(root.path(), &report(), &read(root.path())));
        assert_eq!(told["id"], "r1");
        assert_eq!(told.get("delete_key"), None);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0].0, "POST /api/bench/v1/results HTTP/1.1");
            assert_eq!(seen[0].2, shown_first["body"]);
        }
        // Sent again, the receiver replaces the row: the key kept is the last one.
        ok(sender.send(root.path(), &report(), &read(root.path())));
        let listed = ok(outgoing(root.path(), &report()));
        assert_eq!(listed["sent"].as_array().unwrap().len(), 1);
        assert!(!listed.to_string().contains("k2"));
        assert_eq!(refusal(sender.withdraw(root.path(), "other")).status, 404);
        // A result that is no better leaves the row and the key as they were.
        let slower = ok(sender.send(root.path(), &report(), &read(root.path())));
        assert_eq!(slower["improved"], false);
        ok(sender.withdraw(root.path(), "r1"));
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[3].0, "DELETE /api/bench/v1/results/r1 HTTP/1.1");
            assert_eq!(seen[3].1, "k2");
        }
        assert_eq!(ok(outgoing(root.path(), &report()))["sent"], json!([]));
    }

    /// The receiver may say the id as a number: the result is kept (with its key) and told
    /// under the id as text, and is taken back by it.
    #[test]
    fn an_id_the_receiver_says_as_a_number_is_kept_and_taken_back() {
        let root = tempfile::tempdir().unwrap();
        let (sender, asked) = receiver(vec![
            (
                201,
                json!({"id": 12, "problem": "fx-sma-1", "official": true, "delete_key": "k1"}),
            ),
            (
                200,
                json!({"id": 12, "problem": "fx-sma-1", "official": true, "improved": false, "best_bars_per_second": 9.0}),
            ),
            (200, json!({"deleted": 12})),
        ]);
        let told = ok(sender.send(root.path(), &report(), &read(root.path())));
        assert_eq!(told["id"], "12");
        let listed = ok(outgoing(root.path(), &report()));
        assert_eq!(listed["sent"][0]["id"], "12");
        let slower = ok(sender.send(root.path(), &report(), &read(root.path())));
        assert_eq!(
            (&slower["id"], &slower["improved"]),
            (&json!("12"), &json!(false))
        );
        ok(sender.withdraw(root.path(), "12"));
        {
            let asked = asked.lock().unwrap();
            assert_eq!(asked[2].0, "DELETE /api/bench/v1/results/12 HTTP/1.1");
            assert_eq!(asked[2].1, "k1");
        }
        assert_eq!(ok(outgoing(root.path(), &report()))["sent"], json!([]));
    }

    /// A run measured again gives the same digest and other times: what was read is not
    /// what would go, so nothing goes (the receiver is not asked).
    #[test]
    fn a_body_other_than_the_one_read_is_not_sent() {
        let root = tempfile::tempdir().unwrap();
        let (sender, asked) = receiver(vec![(
            201,
            json!({"id": "r1", "problem": "fx-sma-1", "official": true, "delete_key": "k1"}),
        )]);
        let read = read(root.path());
        let mut again = report();
        again["best_ms"] = json!(199.0);
        assert_eq!(again["digest"], report()["digest"]);
        for seen in [read.as_str(), ""] {
            let refused = refusal(sender.send(root.path(), &again, seen));
            assert_eq!(refused.status, 409);
            assert!(String::from_utf8_lossy(&refused.body).contains("BENCH_RESULT_CHANGED"));
        }
        assert!(asked.lock().unwrap().is_empty());
        // Read again, it goes.
        let seen = ok(outgoing(root.path(), &again))["seen"].clone();
        ok(sender.send(root.path(), &again, seen.as_str().unwrap()));
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn forgetting_takes_everything_back_by_the_key_and_the_next_machine_is_another() {
        let root = tempfile::tempdir().unwrap();
        let (sender, seen) = receiver(vec![(200, json!({"deleted": 2}))]);
        // Nothing was shown or sent: nothing is asked of the receiver.
        assert_eq!(ok(sender.forget(root.path()))["deleted"], 0);
        let before = ok(outgoing(root.path(), &report()))["body"]["machine"].clone();
        assert_eq!(ok(sender.forget(root.path()))["deleted"], 2);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0].0, "DELETE /api/bench/v1/machine HTTP/1.1");
            // The key is not the machine the receiver holds, but hashes to it.
            assert_ne!(json!(seen[0].1), before);
            assert_eq!(json!(sha256_hex(&seen[0].1)), before);
        }
        assert!(!id_path(root.path()).exists());
        assert_ne!(
            ok(outgoing(root.path(), &report()))["body"]["machine"],
            before
        );
    }

    #[test]
    fn a_refusal_is_told_as_the_receiver_said_it_and_nothing_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let (sender, _seen) = receiver(vec![
            (
                422,
                json!({"code": "WRONG_ANSWER", "message": "照合値が違います"}),
            ),
            (
                429,
                json!({"code": "TOO_MANY", "message": "1日 20 件までです"}),
            ),
        ]);
        for (status, code) in [(422, "WRONG_ANSWER"), (429, "TOO_MANY")] {
            let refused = refusal(sender.send(root.path(), &report(), &read(root.path())));
            let body: Value = serde_json::from_slice(&refused.body).unwrap();
            assert_eq!(
                (refused.status, body["error"]["code"].as_str()),
                (status, Some(code))
            );
        }
        assert!(!sent_path(root.path()).exists());
        // Nobody listens: told as unreachable.
        let nowhere = Sender::at("http://127.0.0.1:9/api/bench/v1/results");
        assert_eq!(
            refusal(nowhere.send(root.path(), &report(), &read(root.path()))).status,
            502
        );
    }

    /// What macOS prints of a disk: the model and the size are taken, and a serial number
    /// beside them is not.
    #[test]
    fn the_model_and_size_are_read_from_diskutil_and_nothing_else() {
        let plist = "<dict>\n\t<key>IORegistryEntryName</key>\n\t<string>S3RIAL123</string>\n\
            \t<key>MediaName</key>\n\t<string>APPLE SSD  AP0512Q</string>\n\
            \t<key>Size</key>\n\t<integer>500277792768</integer>\n\
            \t<key>TotalSize</key>\n\t<integer>1</integer>\n</dict>";
        assert_eq!(
            of_diskutil(plist),
            Some(("APPLE SSD AP0512Q".to_owned(), 500))
        );
        assert_eq!(of_diskutil("<dict></dict>"), None);
    }
}
