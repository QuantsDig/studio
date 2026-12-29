//! The query history (docs/spec/qql.md §5): one JSON line per run, appended to
//! `qql/history.jsonl` in the data root and never rewritten. A line is the run's summary:
//! the result itself is not kept; it is run again from the line.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

/// One run: what was asked, by whom, over which code, data and Settings, and what came of
/// it.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Entry {
    /// When the run finished (UTC, RFC 3339).
    pub at: String,
    /// Who asked: `screen`, `ai` or `cli`.
    pub caller: String,
    /// The query's id (SHA-256 of its canonical form); `None` when it did not check.
    pub query_id: Option<String>,
    /// The id of this run; `None` when it did not succeed.
    pub run_id: Option<String>,
    /// The canonical query, or the request as sent when it did not check.
    pub query: Value,
    /// The evaluator's code tag (`qrp_dsl::derived::code_tag`, the derived store's `code`).
    pub code: String,
    /// The Data Plane view: its number, lineage and format.
    pub view: Value,
    /// The Settings snapshot (null when unset).
    pub settings: Value,
    /// For a `portfolio` query: whether its strategy named a saved version (`true`) or carried
    /// a definition written in the query (`false`, whose `source` is only what the caller
    /// wrote). `None` (not written) for the lines before this field and for the runs of a
    /// line run again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<bool>,
    /// For a `portfolio` query that asked for `deflate`: the daily Sharpe ratio of each run
    /// that had one, `{"sample", "runs": [{"trial", "sharpe_daily"}]}`, so that a later query
    /// of the same Strategy over the same sample can take the variance among tries from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpes: Option<Value>,
    /// What the Strategy of the query read of the series providers declared (`import alt`),
    /// as the run saw it ([`docs/spec/qql.md`] §5): not written (`None`) for a query that
    /// reads none, and for the lines before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_series: Option<Value>,
    /// `OK` or the refusal's code.
    pub outcome: String,
    pub elapsed_ms: u64,
    /// SHA-256 of the result's JSON (`None` for a refusal).
    pub result_digest: Option<String>,
    /// The refusal's error; `None` (not written) for a run that succeeded, whose result is
    /// not kept (docs/spec/qql.md §5: a line holds no rows, so the history stays small
    /// however many runs the AI makes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

/// How much of the file [`History::find_ok`] reads at a time, from the end.
const TAIL_BLOCK: usize = 256 * 1024;

/// Appends are serialized within the process, so lines never interleave.
static APPEND: Mutex<()> = Mutex::new(());

pub struct History {
    path: PathBuf,
}

impl History {
    pub fn new(data_root: &Path) -> History {
        History {
            path: data_root.join("qql").join("history.jsonl"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one entry as one line.
    pub fn append(&self, entry: &Entry) -> io::Result<()> {
        let mut line = serde_json::to_vec(entry).map_err(io::Error::other)?;
        line.push(b'\n');
        let _guard = APPEND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&line)?;
        file.sync_data()
    }

    /// The newest successful line that contains `needle` (a run id or a query id) in the key
    /// `key` (`run_id` or `query_id`) equal to it, or `None`. The file is read from its end,
    /// [`TAIL_BLOCK`] at a time, and no further back than the line found: the newest lines
    /// are the ones asked for, and the file only grows (what is held is one block and the
    /// one line that goes on into it).
    pub fn find_ok(&self, key: &str, needle: &str) -> io::Result<Option<Value>> {
        self.find_ok_by(key, needle, TAIL_BLOCK)
    }

    fn find_ok_by(&self, key: &str, needle: &str, block: usize) -> io::Result<Option<Value>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // Most lines are not the one: parse only those that name the id.
        let found = |line: &[u8]| {
            let line = std::str::from_utf8(line).ok()?;
            if !line.contains(needle) {
                return None;
            }
            let value = serde_json::from_str::<Value>(line).ok()?;
            (value["outcome"] == "OK" && value[key] == needle).then_some(value)
        };
        // The bytes from `end` on are read. `rest` is the beginning of the read part: a line
        // whose own beginning is before `end`.
        let mut end = file.metadata()?.len();
        let mut rest: Vec<u8> = Vec::new();
        while end > 0 {
            let take = (block as u64).min(end);
            end -= take;
            file.seek(SeekFrom::Start(end))?;
            let mut read = vec![0; take as usize];
            file.read_exact(&mut read)?;
            read.extend_from_slice(&rest);
            // Up to the first line break the bytes go on from before `end`, unless this is
            // the file's beginning.
            let whole = match (end, read.iter().position(|byte| *byte == b'\n')) {
                (0, _) => 0,
                (_, Some(at)) => at + 1,
                (_, None) => {
                    rest = read;
                    continue;
                }
            };
            if let Some(value) = read[whole..].rsplit(|byte| *byte == b'\n').find_map(found) {
                return Ok(Some(value));
            }
            read.truncate(whole);
            rest = read;
        }
        Ok(None)
    }

    /// The newest entries that `keep` takes, newest first, at most `limit` of them, read from
    /// the file's end [`TAIL_BLOCK`] at a time and no further back than `within` bytes (what
    /// is held is one block, the line that goes on into it, and the kept entries). The flag
    /// says whether the whole file was looked at (false: older entries were not).
    pub fn newest(
        &self,
        limit: usize,
        within: u64,
        keep: &dyn Fn(&Value) -> bool,
    ) -> io::Result<(Vec<Value>, bool)> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), true)),
            Err(e) => return Err(e),
        };
        let size = file.metadata()?.len();
        let mut end = size;
        let mut rest: Vec<u8> = Vec::new();
        let mut kept = Vec::new();
        while end > 0 && kept.len() < limit && size - end < within {
            let take = (TAIL_BLOCK as u64).min(end);
            end -= take;
            file.seek(SeekFrom::Start(end))?;
            let mut read = vec![0; take as usize];
            file.read_exact(&mut read)?;
            read.extend_from_slice(&rest);
            let whole = match (end, read.iter().position(|byte| *byte == b'\n')) {
                (0, _) => 0,
                (_, Some(at)) => at + 1,
                (_, None) => {
                    rest = read;
                    continue;
                }
            };
            let room = limit - kept.len();
            kept.extend(
                read[whole..]
                    .rsplit(|byte| *byte == b'\n')
                    .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
                    .filter(|entry| keep(entry))
                    .take(room),
            );
            read.truncate(whole);
            rest = read;
        }
        let all = end == 0 && kept.len() < limit;
        Ok((kept, all))
    }

    /// Gives `each` the entries whose line contains `needle`, oldest first, one line held at a
    /// time (the file is not read into memory, and the other lines are not parsed), until
    /// `each` says to stop. Returns how many of the lines that contain `needle` did not parse.
    /// A file that cannot be read is an error; one that does not exist is an empty history.
    pub fn each_with(
        &self,
        needle: &str,
        each: &mut dyn FnMut(Value) -> std::ops::ControlFlow<()>,
    ) -> io::Result<usize> {
        self.scan(needle, false, each)
    }

    /// [`History::each_with`], and every other line is checked to be JSON too (without
    /// keeping it): the count returned is of all the non-empty lines that did not parse, up
    /// to where `each` stopped. For a reader to whom a torn line may have been an entry of
    /// its kind.
    pub fn each_with_checking_all(
        &self,
        needle: &str,
        each: &mut dyn FnMut(Value) -> std::ops::ControlFlow<()>,
    ) -> io::Result<usize> {
        self.scan(needle, true, each)
    }

    fn scan(
        &self,
        needle: &str,
        all: bool,
        each: &mut dyn FnMut(Value) -> std::ops::ControlFlow<()>,
    ) -> io::Result<usize> {
        use std::io::BufRead;
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut skipped = 0;
        for line in io::BufReader::new(file).lines() {
            let line = line?;
            if !line.contains(needle) {
                if all
                    && !line.trim().is_empty()
                    && serde_json::from_str::<serde::de::IgnoredAny>(&line).is_err()
                {
                    skipped += 1;
                }
                continue;
            }
            match serde_json::from_str(&line) {
                Ok(value) => {
                    if each(value).is_break() {
                        break;
                    }
                }
                Err(_) => skipped += 1,
            }
        }
        Ok(skipped)
    }

    /// Every entry, oldest first (a line that does not parse is skipped).
    pub fn read(&self) -> io::Result<Vec<Value>> {
        self.read_counting().map(|(entries, _)| entries)
    }

    /// Every entry, oldest first, and how many non-empty lines did not parse (and are not
    /// among the entries). A file that cannot be read (not valid UTF-8, no permission) is an
    /// error; one that does not exist is an empty history.
    pub fn read_counting(&self) -> io::Result<(Vec<Value>, usize)> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(e) => return Err(e),
        };
        let mut skipped = 0;
        let mut entries = Vec::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(value) => entries.push(value),
                Err(_) => skipped += 1,
            }
        }
        Ok((entries, skipped))
    }
}

#[cfg(test)]
mod tests {
    use std::ops::ControlFlow;

    use super::*;

    /// `each_with` gives the lines that contain the needle, in order, until told to stop;
    /// the other lines are not read as JSON, and a missing file is an empty history.
    #[test]
    fn each_with_reads_only_the_lines_that_contain_the_needle() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path());
        assert_eq!(history.each_with("x", &mut |_| unreachable!()).unwrap(), 0);
        fs::create_dir_all(history.path().parent().unwrap()).unwrap();
        fs::write(
            history.path(),
            concat!(
                "{\"n\":1,\"kind\":\"vary\"}\n",
                "not json at all\n",
                "{\"n\":2,\"kind\":\"other\"}\n",
                "{\"kind\":\"vary\", broken\n",
                "\n",
                "{\"n\":3,\"kind\":\"vary\"}\n",
                "{\"n\":4,\"kind\":\"vary\"}\n",
            ),
        )
        .unwrap();
        let mut seen = Vec::new();
        let skipped = history
            .each_with("vary", &mut |line| {
                seen.push(line["n"].as_u64().unwrap());
                ControlFlow::Continue(())
            })
            .unwrap();
        assert_eq!((seen, skipped), (vec![1, 3, 4], 1));
        // Checking all, the line that is not JSON is counted too (the empty one is not).
        let all = history
            .each_with_checking_all("vary", &mut |_| ControlFlow::Continue(()))
            .unwrap();
        assert_eq!(all, 2);
        let mut first = Vec::new();
        history
            .each_with("vary", &mut |line| {
                first.push(line["n"].as_u64().unwrap());
                ControlFlow::Break(())
            })
            .unwrap();
        assert_eq!(first, [1]);
    }

    /// `find_ok` gives the newest successful line of the id, whatever the size of the blocks
    /// it reads the file by from its end: a line that goes over several blocks, a file with
    /// no line break at its end, a torn line and a line that is not text are passed.
    #[test]
    fn newest_gives_the_last_entries_first_and_stops_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path());
        assert_eq!(
            history.newest(3, u64::MAX, &|_| true).unwrap(),
            (vec![], true)
        );
        fs::create_dir_all(history.path().parent().unwrap()).unwrap();
        let pad = "x".repeat(TAIL_BLOCK / 2);
        let mut text = String::new();
        for n in 1..=5 {
            text.push_str(&format!("{{\"n\":{n},\"pad\":\"{pad}\"}}\n"));
        }
        text.push_str("torn\n");
        fs::write(history.path(), text).unwrap();
        let numbers = |found: (Vec<Value>, bool)| {
            (
                found
                    .0
                    .iter()
                    .map(|e| e["n"].as_u64().unwrap())
                    .collect::<Vec<_>>(),
                found.1,
            )
        };
        assert_eq!(
            numbers(history.newest(2, u64::MAX, &|_| true).unwrap()),
            (vec![5, 4], false)
        );
        assert_eq!(
            numbers(history.newest(9, u64::MAX, &|_| true).unwrap()),
            (vec![5, 4, 3, 2, 1], true)
        );
        assert_eq!(
            numbers(
                history
                    .newest(9, u64::MAX, &|e| e["n"].as_u64().unwrap() % 2 == 0)
                    .unwrap()
            ),
            (vec![4, 2], true)
        );
        // No further back than asked: one block from the end.
        let (some, all) = numbers(history.newest(9, 1, &|_| true).unwrap());
        assert!(
            !all && !some.is_empty() && some.len() < 5 && some[0] == 5,
            "{some:?}"
        );
    }

    #[test]
    fn find_ok_reads_from_the_end_and_gives_the_newest_successful_line() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path());
        assert_eq!(history.find_ok("run_id", "r1").unwrap(), None);
        fs::create_dir_all(history.path().parent().unwrap()).unwrap();
        let long = "x".repeat(300);
        let mut text = Vec::new();
        for line in [
            r#"{"n":1,"run_id":"r1","query_id":"q1","outcome":"OK"}"#.to_string(),
            format!(r#"{{"n":2,"run_id":"r2","query_id":"q1","outcome":"OK","pad":"{long}"}}"#),
            r#"{"n":3,"run_id":null,"query_id":"q1","outcome":"QQL_REFUSED"}"#.to_string(),
            r#"{"n":4,"run_id":"r4","query_id":"q2","outcome":"OK","note":"q1"}"#.to_string(),
            r#"{"n":5,"run_id":"r5","query_id":"q1", torn"#.to_string(),
        ] {
            text.extend_from_slice(line.as_bytes());
            text.push(b'\n');
        }
        text.extend_from_slice(b"\xff\xfe q1 not text\n");
        text.extend_from_slice(br#"{"n":7,"run_id":"r7","query_id":"q3","outcome":"OK"}"#);
        fs::write(history.path(), &text).unwrap();
        for block in [1, 2, 7, 64, 299, 300, 301, 4096, TAIL_BLOCK] {
            let n = |key: &str, id: &str| {
                history
                    .find_ok_by(key, id, block)
                    .unwrap()
                    .map(|line| line["n"].as_u64().unwrap())
            };
            assert_eq!(n("query_id", "q1"), Some(2), "block {block}");
            assert_eq!(n("run_id", "r1"), Some(1), "block {block}");
            assert_eq!(n("query_id", "q3"), Some(7), "block {block}");
            assert_eq!(n("run_id", "r5"), None, "block {block}");
            assert_eq!(n("run_id", "q1"), None, "block {block}");
        }
    }
}
