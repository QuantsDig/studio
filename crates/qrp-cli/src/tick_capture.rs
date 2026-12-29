//! Writing down the ticks of a few instruments for a while, started and stopped by a person at
//! this machine's own screen: the vessel shared by the currency rates (fx_ticks.rs, qql.md
//! §2.9f) and the crypto trades (crypto_ticks.rs, qql.md §2.9h). What differs is a [`Kind`]:
//! the folder, the instruments allowed, the limits, and the words of the answers. The line
//! itself is made by the caller.
//!
//! - `<data_root>/<folder>/<KEY>/<UTC day of receipt>.ndjson`, one line per tick the caller
//!   hands over; the state in `<data_root>/<folder>/capture.json`.
//! - It goes on until a person stops it, and deletes the oldest days (a rolling year; the
//!   user's decisions 2026-12-15 for the crypto trades, 「揃える」 for the
//!   currency rates): when the UTC day of the ticks changes (and at the first tick), the day
//!   files older than the kind's days, and, while its files are over its most bytes, the
//!   oldest day before today. Only files named `<KEY>/<YYYY-MM-DD>.ndjson` under its folder
//!   are deleted. Full with today alone, it ends (`FULL`).
//! - The lines are written by a thread of their own: the receiver only hands them over (the
//!   path from a tick to a signal does not wait for the disk). A disk that does not take
//!   them as fast as they come ends the writing down (`BEHIND`).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::Response;

/// A tick whose `same` is the last line's is written all the same when that line is this old.
pub const BEAT_MS: i64 = 10_000;
/// The most lines that wait for the writer (well under a megabyte). The receiver never waits
/// for the writer, and no more is held in memory than this.
const QUEUE_LINES: usize = 4_096;
pub const DAY_MS: i64 = 86_400_000;

/// What differs between the kinds of ticks written down.
pub struct Kind {
    /// The folder under the data root (`["fx", "ticks"]`).
    pub folder: [&'static str; 2],
    /// The instruments that may be asked for, and those taken when none are named.
    pub keys: &'static [&'static str],
    pub default_keys: &'static [&'static str],
    pub max_keys: usize,
    /// The days kept.
    pub max_days: i64,
    pub max_bytes: u64,
    /// The beginning of the error codes (`FX_TICKS` gives `FX_TICKS_GOING`).
    pub code: &'static str,
    /// The beginning of the lines on the standard error (`fx ticks`).
    pub log: &'static str,
    /// The words of the answers: what an instrument is called, an example, and where they
    /// come from.
    pub noun: &'static str,
    pub example: &'static str,
    pub table: &'static str,
}

/// What is being written down, as `capture.json` keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct State {
    pairs: Vec<String>,
    started: i64,
    /// The end of a start of before the ticks rolled (the currency rates', until 2026-12-15):
    /// read, and dropped (it goes on without it).
    #[serde(default, skip_serializing)]
    until: Option<i64>,
    /// Why it ended (`UNTIL` of before, `FULL`, `STOPPED`, `WRITE_FAILED`, `BEHIND`); None while it
    /// goes on.
    stopped: Option<String>,
    stopped_at: Option<i64>,
}

enum Told {
    Line(&'static str, i64, String),
    /// Answered when every line before it is written.
    Flush(SyncSender<()>),
}

struct Going {
    state: State,
    /// The `same` of the last line of each key, and when that tick came.
    last: BTreeMap<&'static str, (String, String, i64)>,
    to_writer: SyncSender<Told>,
}

pub struct Capture {
    kind: &'static Kind,
    dir: PathBuf,
    /// Whether anything is written down now: all the receiver looks at while it is off.
    on: AtomicBool,
    going: Mutex<Option<Going>>,
    bytes: Arc<Mutex<u64>>,
    /// Why the writer takes no more (one of [`WHY`], from 1); 0 while it does.
    over: Arc<AtomicU8>,
    /// The last deleting of the oldest days.
    pruned: Arc<Mutex<Option<Pruned>>>,
}

/// What one deleting of the oldest days did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Pruned {
    pub at: i64,
    pub files: u64,
    pub bytes: u64,
}

/// Why the writer takes no more: the size is reached, or a line could not be written.
const WHY: [&str; 2] = ["FULL", "WRITE_FAILED"];

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Capture {
    /// What `data_root` holds, taken up again unless it was stopped (a Service that is
    /// started again goes on writing). A start of before the ticks rolled (with its days)
    /// goes on without them while they have not passed at `now`; one whose days passed while
    /// the Service was not running is ended then (`UNTIL`), as before: only a person starts it.
    pub fn open(data_root: &Path, kind: &'static Kind, now: i64) -> Capture {
        let dir = data_root.join(kind.folder[0]).join(kind.folder[1]);
        let capture = Capture {
            kind,
            bytes: Arc::new(Mutex::new(held(&dir))),
            dir,
            on: AtomicBool::new(false),
            going: Mutex::new(None),
            over: Arc::new(AtomicU8::new(0)),
            pruned: Arc::new(Mutex::new(None)),
        };
        if let Some(mut state) = capture.kept()
            && state.stopped.is_none()
        {
            match state.until.take() {
                Some(until) if now >= until => {
                    capture.write_state(&State {
                        stopped: Some("UNTIL".to_owned()),
                        stopped_at: Some(now),
                        ..state
                    });
                    return capture;
                }
                Some(_) => capture.write_state(&state),
                None => {}
            }
            capture.begin(state);
        }
        capture
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join("capture.json")
    }

    fn kept(&self) -> Option<State> {
        serde_json::from_slice(&std::fs::read(self.state_path()).ok()?).ok()
    }

    fn write_state(&self, state: &State) {
        let written = std::fs::create_dir_all(&self.dir).and_then(|()| {
            std::fs::write(
                self.state_path(),
                serde_json::to_vec_pretty(state).unwrap_or_default(),
            )
        });
        if let Err(error) = written {
            eprintln!(
                "{}: {}: {error}",
                self.kind.log,
                self.state_path().display()
            );
        }
    }

    fn begin(&self, state: State) {
        let (to_writer, lines) = sync_channel::<Told>(QUEUE_LINES);
        let (dir, bytes, over) = (self.dir.clone(), self.bytes.clone(), self.over.clone());
        let kind = self.kind;
        let (log, max_bytes) = (kind.log, kind.max_bytes);
        let pruned = self.pruned.clone();
        self.over.store(0, Ordering::Relaxed);
        std::thread::spawn(move || {
            // The file of each key stays open until its day (UTC) ends.
            let mut files: BTreeMap<&'static str, (i32, std::fs::File)> = BTreeMap::new();
            // The UTC day the oldest days were last deleted for.
            let mut rolled: Option<i32> = None;
            for told in lines {
                match told {
                    Told::Flush(done) => {
                        let _ = done.send(());
                    }
                    Told::Line(key, received, line) => {
                        if over.load(Ordering::Relaxed) != 0 {
                            continue;
                        }
                        let day = received.div_euclid(DAY_MS) as i32;
                        if rolled != Some(day) {
                            rolled = Some(day);
                            roll(&dir, kind, day, received, &bytes, &pruned);
                        }
                        if files.get(key).is_none_or(|(of, _)| *of != day) {
                            files.remove(key);
                            let folder = dir.join(key);
                            let opened = std::fs::create_dir_all(&folder).and_then(|()| {
                                std::fs::OpenOptions::new()
                                    .create(true)
                                    .append(true)
                                    .open(folder.join(format!("{}.ndjson", qrp_data::Date(day))))
                            });
                            match opened {
                                Ok(file) => {
                                    files.insert(key, (day, file));
                                }
                                Err(error) => eprintln!("{log}: {}: {error}", folder.display()),
                            }
                        }
                        let wrote = match files.get_mut(key) {
                            Some((_, file)) => file.write_all(line.as_bytes()).map_err(|error| {
                                eprintln!("{log}: {key}: {error}");
                            }),
                            None => Err(()),
                        };
                        // No more is tried after either: the receiver ends it at its next tick.
                        if wrote.is_err() {
                            over.store(2, Ordering::Relaxed);
                            continue;
                        }
                        let full = {
                            let mut bytes = lock(&bytes);
                            *bytes += line.len() as u64;
                            *bytes >= max_bytes
                        };
                        // The oldest days are deleted first; full with today alone, it ends.
                        if full && {
                            roll(&dir, kind, day, received, &bytes, &pruned);
                            *lock(&bytes) >= max_bytes
                        } {
                            over.store(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        });
        *lock(&self.going) = Some(Going {
            state,
            last: BTreeMap::new(),
            to_writer,
        });
        self.on.store(true, Ordering::Release);
    }

    fn end(&self, going: &mut Option<Going>, why: &str, now: i64) {
        self.on.store(false, Ordering::Release);
        if let Some(ended) = going.take() {
            self.write_state(&State {
                stopped: Some(why.to_owned()),
                stopped_at: Some(now),
                ..ended.state
            });
        }
    }

    /// Whether anything is written down now (one flag read).
    pub fn on(&self) -> bool {
        self.on.load(Ordering::Acquire)
    }

    /// Whether the ticks of `key` are being written down now.
    pub fn writing(&self, key: &str) -> bool {
        lock(&self.going)
            .as_ref()
            .is_some_and(|g| g.state.pairs.iter().any(|k| k == key))
    }

    /// One tick of `key`, received at `received` (UTC ms by this machine's clock). `same`:
    /// a tick whose `same` is the last line's is not written, unless that line is
    /// [`BEAT_MS`] old (None: every tick is written). `line` makes the line, ending with a
    /// newline; it is called only for a tick that is written. Called by the receiver at every
    /// tick: while nothing is written down it reads one flag.
    pub fn note(
        &self,
        key: &'static str,
        same: Option<(&str, &str)>,
        received: i64,
        line: impl FnOnce() -> String,
    ) {
        if !self.on() {
            return;
        }
        let mut going = lock(&self.going);
        let Some(now_going) = going.as_mut() else {
            return;
        };
        if let Some(why) = WHY.get(usize::from(self.over.load(Ordering::Relaxed)).wrapping_sub(1)) {
            return self.end(&mut going, why, received);
        }
        if !now_going.state.pairs.iter().any(|k| k == key) {
            return;
        }
        if let Some((a, b)) = same {
            if now_going
                .last
                .get(key)
                .is_some_and(|(la, lb, at)| la == a && lb == b && received - at < BEAT_MS)
            {
                return;
            }
            now_going
                .last
                .insert(key, (a.to_owned(), b.to_owned(), received));
        }
        // Never waited for: with the writer this far behind, the writing down ends.
        if let Err(TrySendError::Full(_)) =
            now_going
                .to_writer
                .try_send(Told::Line(key, received, line()))
        {
            self.end(&mut going, "BEHIND", received);
        }
    }

    /// Waits until the lines handed over so far are written.
    pub fn flush(&self) {
        let (done, wait) = sync_channel(1);
        // Not held while the writer writes: the readers of the state (`writing`) do not wait.
        let writer = lock(&self.going).as_ref().map(|g| g.to_writer.clone());
        if let Some(writer) = writer {
            let _ = writer.send(Told::Flush(done));
            let _ = wait.recv();
        }
    }

    /// The state, as `GET …/capture` answers it.
    pub fn said(&self) -> Value {
        let going = lock(&self.going);
        let state = going.as_ref().map(|g| g.state.clone()).or(self.kept());
        json!({
            "capturing": going.is_some(),
            "pairs": state.as_ref().map(|s| s.pairs.clone()),
            "started": state.as_ref().map(|s| s.started),
            "stopped": state.as_ref().and_then(|s| s.stopped.clone()),
            "stopped_at": state.as_ref().and_then(|s| s.stopped_at),
            "bytes": *lock(&self.bytes),
            "max_bytes": self.kind.max_bytes,
            "max_days": self.kind.max_days,
            "max_pairs": self.kind.max_keys,
            "pruned": *lock(&self.pruned),
        })
    }

    /// Starts it with the kind's default keys, unless it goes on already: for a kind that is
    /// written down for as long as its place is there (the made-up currency pair's,
    /// fx_ticks.rs), where turning the place on was the person's word.
    pub fn start(&self, now: i64) {
        let going = lock(&self.going);
        if going.is_some() {
            return;
        }
        let state = State {
            pairs: self
                .kind
                .default_keys
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            started: now,
            until: None,
            stopped: None,
            stopped_at: None,
        };
        self.write_state(&state);
        drop(going);
        self.begin(state);
    }

    /// `PUT …/capture`: `{human_confirmed: true, pairs?}` starts it,
    /// `{human_confirmed: true, stop: true}` ends it. Answers the state.
    pub fn put(&self, body: &Value, now: i64) -> Result<Value, Response> {
        let kind = self.kind;
        let invalid = |message: &str| Response::error(400, "INVALID_REQUEST", message);
        if body["human_confirmed"] != true {
            return Err(Response::error(
                403,
                "HUMAN_CONFIRMATION_REQUIRED",
                "ティックの書き留めは、人が画面で始めたり止めたりします（human_confirmed: true）",
            ));
        }
        if body["stop"] == true {
            // What was handed over is written before it is said to have ended.
            self.flush();
            self.end(&mut lock(&self.going), "STOPPED", now);
            return Ok(self.said());
        }
        let going = lock(&self.going);
        if going.is_some() {
            return Err(Response::error(
                409,
                &format!("{}_GOING", kind.code),
                "ティックの書き留めは、もう始まっています（止めてから始め直します）",
            ));
        }
        let pairs: Vec<String> = match &body["pairs"] {
            Value::Null => kind.default_keys.iter().map(|p| (*p).to_owned()).collect(),
            Value::Array(pairs) => pairs
                .iter()
                .map(|pair| {
                    kind.keys
                        .iter()
                        .find(|known| Some(**known) == pair.as_str())
                        .map(|known| (*known).to_owned())
                })
                .collect::<Option<Vec<String>>>()
                .filter(|pairs| (1..=kind.max_keys).contains(&pairs.len()))
                .ok_or_else(|| {
                    invalid(&format!(
                        "pairs は{}の{}を1〜{}つ（{} の形）です",
                        kind.table, kind.noun, kind.max_keys, kind.example
                    ))
                })?,
            _ => return Err(invalid(&format!("pairs は{}の並びです", kind.noun))),
        };
        if !body["days"].is_null() {
            return Err(invalid(&format!(
                "days はありません（止めるまで続け、{}日より古い日から消します）",
                kind.max_days
            )));
        }
        let state = State {
            pairs,
            started: now,
            until: None,
            stopped: None,
            stopped_at: None,
        };
        self.write_state(&state);
        drop(going);
        self.begin(state);
        Ok(self.said())
    }
}

/// Whether `name` is a day file's (`YYYY-MM-DD.ndjson`); its day, as written.
pub(crate) fn day_of(name: &str) -> Option<&str> {
    let day = name.strip_suffix(".ndjson")?;
    let shape = day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    shape.then_some(day)
}

/// Deletes the oldest days (`today`: the UTC day of the ticks now): the
/// day files older than its days, then, while the files are over its most bytes, those of
/// the oldest day before today. Only `<dir>/<KEY>/<YYYY-MM-DD>.ndjson` are touched, `KEY` one
/// of the kind's keys, folder and file real ones (not links).
fn roll(
    dir: &Path,
    kind: &Kind,
    today: i32,
    now: i64,
    bytes: &Mutex<u64>,
    pruned: &Mutex<Option<Pruned>>,
) {
    // The days written as the files are named sort as the days do.
    let first_kept = qrp_data::Date(today - kind.max_days as i32 + 1).to_string();
    let today = qrp_data::Date(today).to_string();
    let mut days: BTreeMap<String, Vec<(PathBuf, u64)>> = BTreeMap::new();
    // Only the folders of the kind's own keys, and only real folders and files: a link is
    // not followed (what it points to is not this vessel's to delete).
    for key in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = key.file_name();
        let ours = name.to_str().is_some_and(|name| kind.keys.contains(&name));
        if !ours || !key.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        for file in std::fs::read_dir(key.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let Some(day) = name.to_str().and_then(day_of) else {
                continue;
            };
            // DirEntry::metadata does not follow a link either.
            if file.file_type().is_ok_and(|t| t.is_file())
                && let Ok(meta) = file.metadata()
            {
                days.entry(day.to_owned())
                    .or_default()
                    .push((file.path(), meta.len()));
            }
        }
    }
    let mut total: u64 = days.values().flatten().map(|(_, len)| len).sum();
    let mut done = Pruned {
        at: now,
        ..Pruned::default()
    };
    for (day, files) in &days {
        if *day >= today || (*day >= first_kept && total < kind.max_bytes) {
            break;
        }
        for (path, len) in files {
            match std::fs::remove_file(path) {
                Ok(()) => {
                    total -= len;
                    done.files += 1;
                    done.bytes += len;
                }
                Err(error) => eprintln!("{}: {}: {error}", kind.log, path.display()),
            }
        }
    }
    *lock(bytes) = total;
    if done.files > 0 {
        // Counts only (no prices).
        eprintln!(
            "{}: deleted the oldest days: {} files, {} bytes",
            kind.log, done.files, done.bytes
        );
        *lock(pruned) = Some(done);
    }
}

/// The bytes of the days' files under `dir`.
fn held(dir: &Path) -> u64 {
    let files = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect::<Vec<_>>()
    };
    files(dir)
        .iter()
        .filter(|pair| pair.path().is_dir())
        .flat_map(|pair| files(&pair.path()))
        .filter_map(|file| file.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}
