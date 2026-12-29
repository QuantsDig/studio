//! The bars of the longer frames made ahead (docs/spec/data.md §4.13): the 5-minute,
//! 15-minute and hourly bars of every pair of one segment file of `fx_bar_m1`, in a file
//! of their own beside the derived store (`<data_root>/derived/fx-frames/`), so that a
//! read of a longer frame reads a fifth to a sixtieth of the rows and makes nothing.
//!
//! They are derived, not data: made of the 1-minute rows alone, by the rule a read makes
//! them with ([`FxBars::add_rows`]), after a publish of 1-minute rows ([`bring_up`]: a
//! file that is not there or would not read back is made again then, a second's worth a
//! publish, the latest months first). A read writes nothing: one that finds no file
//! makes its bars of the rows as before. Removing the directory loses nothing. A segment file is never written
//! again and a month written again is a new file, so a file here is of one segment file
//! for good: it is named after it and states the Data Plane's lineage and the segment's
//! rows, and one that states others is made again.
//!
//! A bar's edges are counted from where the day begins ([`FxFrame::bar_of`]); these are
//! the bars of a day that begins on an edge of the frame (any whole hour does), which are
//! the same bars whichever such beginning. A read with another beginning, and the 4-hour
//! and daily frames, make their bars from the rows as before.
//!
//! A file: `QDSFXFR3`, then as 8-byte little-endian numbers the frame's minutes, the
//! segment's rows, the bytes of the lineage, the lineage (padded to 8 bytes), the pairs
//! and the bars in all; then for each pair its code, the bars before its first and its
//! bars; then pair after pair the columns of the pair's bars, one after another: the
//! opens' times, the four BID prices, the four ASK prices (8 bytes a cell), and the
//! minutes each bar is made of (4 bytes, padded to 8 bytes in all). A pair's bars are in
//! one place of the file, so a read of one pair touches one stretch of it. Written under
//! a temporary name and renamed into place.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use arrow_buffer::ScalarBuffer;

use crate::fx_frame::{FxBars, FxBarsRef, FxFrame};
use crate::relation::{FxBarM1, Relation, fx_bar_rows};
use crate::store::{Segment, SegmentMeta, map_buffer, map_file};
use std::sync::OnceLock;

const MAGIC: &[u8; 8] = b"QDSFXFR3";

/// The directory of the files, under the derived root.
pub(crate) const DIR: &str = "fx-frames";

/// The frames made ahead.
pub(crate) const FRAMES: [FxFrame; 3] = [FxFrame::M5, FxFrame::M15, FxFrame::H1];

/// Whether the bars of `frame`, of days that begin `day_start` after 00:00 UTC, are the
/// ones made ahead.
pub(crate) fn made_ahead(frame: FxFrame, day_start: i64) -> bool {
    FRAMES.contains(&frame) && day_start.rem_euclid(frame.micros()) == 0
}

/// The segment file a file of bars is of.
#[derive(Clone, Copy)]
pub(crate) struct Of<'a> {
    /// The derived root.
    pub derived: &'a Path,
    pub lineage: Option<&'a str>,
    /// The segment file's name and rows.
    pub file: &'a str,
    pub rows: usize,
}

impl Of<'_> {
    fn path(&self, frame: FxFrame) -> PathBuf {
        self.derived
            .join(DIR)
            .join(format!("{}.{}", self.file, frame.name()))
    }

    /// What a file of `frame` begins with, up to the lineage.
    fn head(&self, frame: FxFrame) -> Vec<u8> {
        let lineage = self.lineage.unwrap_or("").as_bytes();
        let mut head = MAGIC.to_vec();
        for number in [
            frame.minutes() as u64,
            self.rows as u64,
            lineage.len() as u64,
        ] {
            head.extend_from_slice(&number.to_le_bytes());
        }
        head.extend_from_slice(lineage);
        head.resize(head.len().next_multiple_of(8), 0);
        head
    }
}

/// The pair codes `segment` holds, in order: the rows are in `(pair, time)` order, so each
/// code is found by a jump over its run.
fn codes_of(segment: &Segment) -> Vec<u32> {
    let pairs = crate::relation::fx_bar_pairs(segment);
    let mut codes = Vec::new();
    let mut at = 0;
    while at < pairs.len() {
        let code = pairs[at];
        codes.push(code);
        at += pairs[at..].partition_point(|p| *p <= code);
    }
    codes
}

/// The most pairs a file of frames may name (a guard against a damaged file; a registry holds
/// far fewer).
const MOST_PAIRS: usize = 4096;

/// The bars of `frame` of every pair `segment` holds (a segment of `fx_bar_m1`), each
/// with its pair's code, in the codes' order: the bars a read makes of every minute the
/// segment holds of the pair, of a day that begins on an edge of the frame.
pub(crate) fn make(segment: &Segment, frame: FxFrame) -> Vec<(u32, FxBars)> {
    codes_of(segment)
        .into_iter()
        .filter_map(|pair| {
            let rows = fx_bar_rows(segment, pair, i64::MIN, i64::MAX);
            if rows.is_empty() {
                return None;
            }
            let mut bars = FxBars::default();
            bars.add_rows(&rows, frame, 0);
            Some((pair, bars))
        })
        .collect()
}

static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// How long [`bring_up`] goes on beginning the files of another segment file.
const MAKE_FOR: Duration = Duration::from_secs(1);

/// How long a name a write was under is left before [`bring_up`] removes it.
const LEFT_AFTER: Duration = Duration::from_secs(3600);

/// Writes the file of `frame` of the segment file `of`: `pairs` as [`make`] gives them.
pub(crate) fn write(of: Of<'_>, frame: FxFrame, pairs: &[(u32, FxBars)]) -> io::Result<()> {
    let bars: usize = pairs.iter().map(|(_, bars)| bars.len()).sum();
    let mut bytes = of.head(frame);
    bytes.reserve(16 + pairs.len() * 24 + bars * 76 + pairs.len() * 4);
    for number in [pairs.len() as u64, bars as u64] {
        bytes.extend_from_slice(&number.to_le_bytes());
    }
    let mut first = 0u64;
    for (pair, bars) in pairs {
        for number in [u64::from(*pair), first, bars.len() as u64] {
            bytes.extend_from_slice(&number.to_le_bytes());
        }
        first += bars.len() as u64;
    }
    for (_, bars) in pairs {
        for time in &bars.open_times {
            bytes.extend_from_slice(&time.to_le_bytes());
        }
        for cells in bars.bid.iter().chain(&bars.ask) {
            for cell in cells {
                bytes.extend_from_slice(&cell.to_le_bytes());
            }
        }
        for minutes in &bars.minutes {
            bytes.extend_from_slice(&minutes.to_le_bytes());
        }
        bytes.resize(bytes.len().next_multiple_of(8), 0);
    }
    let path = of.path(frame);
    let dir = path.parent().unwrap_or(of.derived);
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.{}.{}.{}.tmp",
        of.file,
        frame.name(),
        std::process::id(),
        WRITTEN.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let cell: [u8; 8] = bytes.get(at..at + 8)?.try_into().ok()?;
    usize::try_from(u64::from_le_bytes(cell)).ok()
}

/// Each pair's code, where its columns begin in the file and its bars; and where the
/// last pair's columns end.
type Laid = (Vec<(u32, usize, usize)>, usize);

/// The bytes of the columns of `count` bars of one pair.
fn block(count: usize) -> Option<usize> {
    count
        .checked_mul(72)?
        .checked_add(count.checked_mul(4)?.checked_next_multiple_of(8)?)
}

/// What the file of `frame` of the segment file `of` says it holds, read from where it
/// begins: each pair's code, where its columns begin and its bars, and how long the file
/// is then. `None` when there is no such file or it is not of that segment file.
fn laid(file: &mut File, of: Of<'_>, frame: FxFrame) -> Option<Laid> {
    let head = of.head(frame);
    let mut begins = vec![0u8; head.len() + 16];
    file.read_exact(&mut begins).ok()?;
    if begins[..head.len()] != head[..] {
        return None;
    }
    let pairs = number(&begins, head.len())?;
    let bars = number(&begins, head.len() + 8)?;
    if pairs > MOST_PAIRS {
        return None;
    }
    let mut table = vec![0u8; pairs * 24];
    file.read_exact(&mut table).ok()?;
    places(&table, bars, begins.len() + table.len())
}

/// [`laid`], of the `table` of the pairs of a file of `bars` bars whose columns begin at
/// `columns`.
fn places(table: &[u8], bars: usize, columns: usize) -> Option<Laid> {
    let (mut at, mut before) = (columns, 0);
    let mut held = Vec::with_capacity(table.len() / 24);
    for entry in 0..table.len() / 24 {
        let (code, first, count) = (
            number(table, entry * 24)?,
            number(table, entry * 24 + 8)?,
            number(table, entry * 24 + 16)?,
        );
        if first != before {
            return None;
        }
        held.push((u32::try_from(code).ok()?, at, count));
        before = before.checked_add(count)?;
        at = at.checked_add(block(count)?)?;
    }
    (before == bars).then_some((held, at))
}

/// The bars of `pair` in the file of `frame` of the segment file `of` (none when the
/// segment holds no minute of the pair). `None` when there is no such file, or it is not
/// of that segment file or is not as long as it says: the bars are made of the rows then.
pub(crate) fn read(of: Of<'_>, frame: FxFrame, pair: u32) -> Option<FxBars> {
    let mut file = File::open(of.path(frame)).ok()?;
    let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
    let (held, long) = laid(&mut file, of, frame)?;
    if length != long {
        return None;
    }
    let Some((_, at, count)) = held.into_iter().find(|(code, _, _)| *code == pair) else {
        return Some(FxBars::default());
    };
    // The pair's columns, in one read.
    let mut cells = vec![0u8; count * 76];
    file.seek(SeekFrom::Start(at as u64)).ok()?;
    file.read_exact(&mut cells).ok()?;
    let column = |which: usize| {
        cells[which * count * 8..(which + 1) * count * 8]
            .as_chunks::<8>()
            .0
    };
    Some(FxBars {
        open_times: column(0)
            .iter()
            .map(|cell| i64::from_le_bytes(*cell))
            .collect(),
        bid: std::array::from_fn(|value| {
            column(1 + value)
                .iter()
                .map(|cell| f64::from_le_bytes(*cell))
                .collect()
        }),
        ask: std::array::from_fn(|value| {
            column(5 + value)
                .iter()
                .map(|cell| f64::from_le_bytes(*cell))
                .collect()
        }),
        minutes: cells[count * 72..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|cell| u32::from_le_bytes(*cell))
            .collect(),
    })
}

/// A file of bars mapped: each pair's columns where the file is.
pub(crate) struct Mapped {
    pairs: Vec<Pair>,
}

struct Pair {
    code: u32,
    open_times: ScalarBuffer<i64>,
    bid: [ScalarBuffer<f64>; 4],
    ask: [ScalarBuffer<f64>; 4],
    minutes: ScalarBuffer<u32>,
}

/// The mapped files of one segment file, one for each of [`FRAMES`], each mapped when it
/// is first asked for (`None`: no file that reads).
pub(crate) type Held = [OnceLock<Option<Mapped>>; 3];

impl Mapped {
    /// The file of `frame` of the segment file `of`, mapped; `None` as [`read`].
    pub(crate) fn of(of: Of<'_>, frame: FxFrame) -> Option<Mapped> {
        let path = of.path(frame);
        let file = File::open(&path).ok()?;
        let (_, buffer) = map_buffer(&path, &file).ok()?;
        let head = of.head(frame);
        let begins = buffer.as_slice();
        if begins.get(..head.len())? != &head[..] {
            return None;
        }
        let pairs = number(begins, head.len())?;
        let bars = number(begins, head.len() + 8)?;
        if pairs > MOST_PAIRS {
            return None;
        }
        let table = head.len() + 16;
        let columns = table + pairs * 24;
        let (pairs, long) = places(begins.get(table..columns)?, bars, columns)?;
        if begins.len() != long {
            return None;
        }
        // (A pair's columns begin on a cell's edge: every part before them is 8 bytes a
        // cell or padded to that.)
        let pairs = pairs
            .into_iter()
            .map(|(code, at, count)| {
                let prices = |which: usize| {
                    ScalarBuffer::<f64>::new(buffer.clone(), at / 8 + which * count, count)
                };
                Pair {
                    code,
                    open_times: ScalarBuffer::new(buffer.clone(), at / 8, count),
                    bid: std::array::from_fn(|value| prices(1 + value)),
                    ask: std::array::from_fn(|value| prices(5 + value)),
                    minutes: ScalarBuffer::new(buffer.clone(), (at + count * 72) / 4, count),
                }
            })
            .collect();
        Some(Mapped { pairs })
    }

    /// The bars of `pair` where the file is (none when the segment holds no minute of it).
    pub(crate) fn bars(&self, pair: u32) -> FxBarsRef<'_> {
        match self.pairs.iter().find(|held| held.code == pair) {
            Some(held) => FxBarsRef {
                open_times: &held.open_times,
                bid: std::array::from_fn(|value| &held.bid[value][..]),
                ask: std::array::from_fn(|value| &held.ask[value][..]),
                minutes: &held.minutes,
            },
            None => FxBarsRef {
                open_times: &[],
                bid: [&[]; 4],
                ask: [&[]; 4],
                minutes: &[],
            },
        }
    }
}

/// Whether the file of `frame` of the segment file `of` is there, of it and as long as
/// it says (its columns are not read).
fn there(of: Of<'_>, frame: FxFrame) -> bool {
    let Ok(mut file) = File::open(of.path(frame)) else {
        return false;
    };
    let long = laid(&mut file, of, frame).and_then(|(_, long)| u64::try_from(long).ok());
    long.is_some() && file.metadata().is_ok_and(|meta| Some(meta.len()) == long)
}

/// Brings the files up to the segments `metas` of `fx_bar_m1` (those of a view just
/// published, their files in `files`): makes the files of the segment files that have
/// none, each from a mapping of its own that is dropped when they are written, and
/// removes the files of segment files the view does not have (a month written again)
/// and the names writes that never ended were under (a process that stopped in one).
/// How many files were written. No new segment file is begun once [`MAKE_FOR`] has gone
/// by (a write waits on the disk, and a home that has none of the files yet has every
/// month to make): the latest months come first and the rest follow the next publishes.
/// Nothing here is needed for a result: a read that finds no file makes its bars of the
/// rows.
pub(crate) fn bring_up(
    derived: &Path,
    lineage: Option<&str>,
    files: &Path,
    metas: &[SegmentMeta],
) -> usize {
    let mut written = 0;
    if lineage.is_none() {
        return written;
    }
    let begun = Instant::now();
    let mut latest: Vec<&SegmentMeta> = metas.iter().collect();
    latest.sort_by_key(|meta| std::cmp::Reverse(meta.max_date));
    for meta in latest {
        if begun.elapsed() >= MAKE_FOR {
            break;
        }
        let of = Of {
            derived,
            lineage,
            file: &meta.file,
            rows: meta.rows,
        };
        let missing: Vec<FxFrame> = FRAMES
            .into_iter()
            .filter(|frame| !there(of, *frame))
            .collect();
        if missing.is_empty() {
            continue;
        }
        // (A sealed file is not read here: `fx_bar_m1` is never sealed.)
        let Ok(segment @ Segment::Plain(_)) = map_file(&files.join(&meta.file), &FxBarM1::schema())
        else {
            continue;
        };
        for frame in missing {
            written += usize::from(write(of, frame, &make(&segment, frame)).is_ok());
        }
    }
    let held: BTreeSet<String> = metas
        .iter()
        .flat_map(|meta| FRAMES.map(|frame| format!("{}.{}", meta.file, frame.name())))
        .collect();
    if let Ok(entries) = fs::read_dir(derived.join(DIR)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            // A name a write was under when its process stopped: left alone for an hour,
            // as a write of another process may be under it now.
            let left = || {
                entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|at| at.elapsed().ok())
                    .is_some_and(|age| age >= LEFT_AFTER)
            };
            let gone = name.to_str().is_some_and(|name| {
                if name.starts_with('.') && name.ends_with(".tmp") {
                    return left();
                }
                !held.contains(name) && FRAMES.iter().any(|frame| name.ends_with(frame.name()))
            });
            if gone {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn a_name_a_write_that_never_ended_was_under_is_removed_after_an_hour() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(DIR);
        fs::create_dir_all(&dir).unwrap();
        let (old, new, other) = (
            dir.join(".seg.m5.1.0.tmp"),
            dir.join(".seg.h1.1.1.tmp"),
            dir.join("notes.txt"),
        );
        for path in [&old, &new, &other] {
            fs::write(path, b"x").unwrap();
        }
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::now() - LEFT_AFTER - Duration::from_secs(60))
            .unwrap();
        assert_eq!(bring_up(root.path(), Some("lineage"), root.path(), &[]), 0);
        assert!(!old.exists());
        assert!(new.exists());
        assert!(other.exists());
    }
}
