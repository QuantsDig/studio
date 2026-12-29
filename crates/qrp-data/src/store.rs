//! Published Data Plane views and their zero-copy read API.
//!
//! Layout under `<data_root>/data-plane/`:
//!
//! - `CURRENT`: the number of the published view, replaced atomically by rename.
//! - `views/<n>.json`: the manifest of view `n` (segment files per relation, the instrument
//!   dictionary file, and the committed length of the change log).
//! - `files/*.arrow`: immutable uncompressed Arrow IPC files, one record batch each. A file is
//!   never modified after it is written; files no longer referenced by the current view are
//!   unlinked after the next ingest's publish ([`DataPlane::relayout`] leaves them).
//!   Segments of the instrument-keyed relations hold one calendar month each (segments that
//!   span months, written before month buckets, are still read).
//! - `change-log.jsonl`: the append-only change log.
//! - `read.lock` / `write.lock`: `flock` files. Readers hold `read.lock` shared while they open
//!   a view; garbage collection holds it exclusively. Writers hold `write.lock` exclusively
//!   for a whole ingest.
//! - `readers/<n>.lock`: a reader of view `n` holds it shared for as long as the [`View`] is
//!   open, because a [`Window`] maps the view's files again later. Garbage collection keeps
//!   the manifest and the files of every older view whose lock it cannot take.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};

use arrow_array::cast::AsArray;
use arrow_array::types::{Date32Type, Int32Type, UInt32Type};
use arrow_array::{Array, ArrayRef, RecordBatch, StringArray};
use arrow_buffer::Buffer;
use arrow_data::UnsafeFlag;
use arrow_ipc::convert::try_fb_to_schema;
use arrow_ipc::reader::{RecordBatchDecoder, read_dictionary_impl, read_footer_length};
use arrow_ipc::{root_as_footer, root_as_message};
use arrow_schema::SchemaRef;
use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::declared::{DECLARATION_SUFFIX, Declared, DeclaredSegments};
use crate::error::{Error, Result};
use crate::fsys::FileExt;
use crate::fsys::Mmap;
pub(crate) use crate::fsys::sync_dir;
use crate::ingest::{Ingest, Publication, Upgrade};
use crate::relation::{
    Calendar, Classification, CryptoBarM1, DailyAdjustment, DailyMarket, DailyValuation,
    DelistingFetches, DelistingNotices, Fins, FxBarM1, FxInstrument, FxInstrumentRegistry,
    FxUsdjpy, IndexBars, IndexTopix, MarginAlert, MarginInterest, Relation, ShortPositions,
    ShortRatio, SourceNullOhlc, SupervisionEvents, crypto_bar_rows, crypto_symbol_code,
    fx_bar_rows, fx_pair_code, instruments_schema,
};
use crate::relation::{Chunk, Chunks};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct SegmentMeta {
    pub file: String,
    pub rows: usize,
    pub min_date: Date,
    pub max_date: Date,
}

/// The layout of the relations that this build writes and reads. A view written with another
/// format is refused with [`Error::Outdated`]; the Data Plane is then fetched again, or a view
/// of [`OLDEST_UPGRADABLE_FORMAT`] or later is upgraded ([`DataPlane::upgrade`]).
/// 2 (2026-10-21): `daily_market.turnover`, `classification.scale_category`,
/// `daily_valuation`, `index_topix`. 3 (2026-10-25): `classification.margin_code`.
/// 4 (2026-10-27): `fins`. 5 (2026-11-05): `fins.eq`, `ta`, `bps`, `roe`, `div`, `f_div`.
/// 6 (2026-11-08): `fins.sched_1q`, `sched_2q`, `sched_3q`, `sched_fy`, `disclosure_row`
/// (`fins/earnings-date`). 7 (2026-11-23): the relation `fx_bar_m1`. 9 (2026-12-06; 8 is
/// the sealed layout of 7): the relations `margin_interest` and `short_ratio`. The relations
/// added since (`short_positions`, `margin_alert`, `index_bars`, 2026-12-07; `crypto_bar_m1`,
/// 2026-12-10) keep the number: a manifest names its relations, a name it lacks reads as
/// empty, and a build that does not know a name hands its segments on. 11 (2026-12-13; 10
/// is the sealed layout of 9): `fins.cfo`, `cfi`, `cff`, `cash_eq`. 13 (2026-12-22; 12 is the
/// sealed layout of 11): `fins.accounting_standard`, `consolidated`, `restated`,
/// `statement_no`.
pub(crate) const FORMAT: u32 = 13;

/// The format of a view whose paid relations are sealed ([`crate::sealed`], 2026-11-28): the
/// layout of [`FORMAT`], with those relations' segment files encrypted. A build from before
/// sealed files refuses it as outdated; a plain view stays of [`FORMAT`], which such a build
/// still reads.
pub(crate) const SEALED_FORMAT: u32 = 14;

/// The oldest format that [`DataPlane::upgrade`] brings to [`FORMAT`] without fetching it
/// all again (2 to 3, then 3 to 4, 4 to 5, 5 to 6, 6 to 7, then 7 to 9 and its sealed
/// layout 8 to 10, then 9 to 11 and its sealed layout 10 to 12, then 11 to 13 and its sealed
/// layout 12 to 14).
pub(crate) const OLDEST_UPGRADABLE_FORMAT: u32 = 2;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(crate) struct Manifest {
    /// Absent (1) in views written before formats were recorded.
    #[serde(default = "first_format")]
    pub format: u32,
    pub view: u64,
    pub change_log_len: u64,
    pub instruments: Option<SegmentFile>,
    /// Segments per relation, ordered by date with disjoint `[min_date, max_date]` ranges.
    /// A month-bucketed relation's segment lies in one calendar month, except segments
    /// written before month buckets.
    pub relations: BTreeMap<String, Vec<SegmentMeta>>,
    /// Names this Data Plane across its views: set by the first publish (or the first
    /// publish of a Data Plane written before lineages were recorded) and kept by every
    /// later one, so that a Data Plane fetched again from nothing (whose view numbers start
    /// over) is not taken for the one that state was stored from.
    #[serde(default)]
    pub lineage: Option<String>,
    /// The publishes that rewrote days already published
    /// ([`crate::Publication::Published::rewritten_from`]): view and earliest rewritten day,
    /// oldest first, at most [`REWRITES_KEPT`].
    #[serde(default)]
    pub rewrites: Vec<Rewrite>,
    /// The first view from which `rewrites` lists every rewriting publish (older entries
    /// are dropped beyond [`REWRITES_KEPT`]; views written before rewrites were recorded
    /// list none). `None` in such views: nothing is known.
    #[serde(default)]
    pub rewrites_complete_from: Option<u64>,
    /// The observation index ([`crate::observed`]); absent in views written before it was
    /// (2026-10-24) and when `daily_market` has no rows.
    #[serde(default)]
    pub observations: Option<SegmentFile>,
    /// Whether the observation index lists the rows without a market capitalization
    /// (written since 2026-10-25; an older index does not answer a plan that reads it).
    #[serde(default)]
    pub observation_caps: bool,
}

/// One publish that rewrote days already published.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rewrite {
    pub view: u64,
    pub from: Date,
}

/// The most rewriting publishes a manifest lists; state stored from a view older than the
/// list covers is not used ([`View::rewritten_since`]).
pub(crate) const REWRITES_KEPT: usize = 256;

impl Manifest {
    /// Records this manifest's publish (its `view` is already the new number): assigns the
    /// lineage when there is none, and the rewritten day when there is one.
    pub(crate) fn record_publish(&mut self, rewritten_from: Option<Date>) {
        if self.lineage.is_none() {
            use std::sync::atomic::{AtomicU64, Ordering};
            use std::time::{SystemTime, UNIX_EPOCH};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            self.lineage = Some(format!("{nanos:x}-{:x}-{unique:x}", std::process::id()));
            // The list is complete from this publish on.
            self.rewrites.clear();
            self.rewrites_complete_from = Some(self.view);
        }
        if let Some(from) = rewritten_from {
            self.rewrites.push(Rewrite {
                view: self.view,
                from,
            });
            if self.rewrites.len() > REWRITES_KEPT {
                let dropped = self.rewrites.remove(0);
                self.rewrites_complete_from = Some(dropped.view + 1);
            }
        }
    }
}

fn first_format() -> u32 {
    1
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct SegmentFile {
    pub file: String,
    pub rows: usize,
}

/// The directory under the data root that holds the state derived from the Data Plane
/// (docs/spec/data.md §4.8).
pub const DERIVED_DIR: &str = "derived";

/// The Data Plane under one data root.
#[derive(Clone, Debug)]
pub struct DataPlane {
    dir: PathBuf,
}

impl DataPlane {
    pub fn new(data_root: &Path) -> Self {
        DataPlane {
            dir: data_root.join("data-plane"),
        }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn change_log_path(&self) -> PathBuf {
        self.dir.join("change-log.jsonl")
    }

    pub(crate) fn lock_file(&self, name: &str) -> Result<File> {
        fs::create_dir_all(&self.dir)?;
        Ok(File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(name))?)
    }

    /// Opens the currently published view. An uninitialized Data Plane is an empty view.
    /// The view keeps its files on disk while it is open (`readers/<n>.lock`), so that its
    /// windows ([`View::window`]) can map them.
    pub fn open_view(&self) -> Result<View> {
        self.open(true)
    }

    /// Opens the current view; `reader` takes the view's reader lock. An ingest opens its
    /// base without it: it holds `write.lock`, so no garbage collection but its own (after
    /// its last read) removes the base's files.
    pub(crate) fn open(&self, reader: bool) -> Result<View> {
        let mut view = self.open_unrooted(reader)?;
        view.derived = self.dir.parent().map(|root| root.join(DERIVED_DIR));
        Ok(view)
    }

    fn open_unrooted(&self, reader: bool) -> Result<View> {
        if !self.dir.exists() {
            return Ok(View::empty());
        }
        let lock = self.lock_file("read.lock")?;
        lock.lock_shared()?;
        let Some(manifest) = self.current_manifest()? else {
            return Ok(View::empty());
        };
        let number = manifest.view;
        if manifest.format != FORMAT && manifest.format != SEALED_FORMAT {
            return Err(Error::Outdated);
        }
        // Taken before `read.lock` is released, so that garbage collection (which holds
        // `read.lock` exclusively) sees this reader.
        let reader = if reader {
            let readers = self.dir.join("readers");
            fs::create_dir_all(&readers)?;
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(readers.join(format!("{number}.lock")))?;
            lock.lock_shared()?;
            Some(lock)
        } else {
            None
        };
        let mut view = View::load(&self.dir.join("files"), manifest)?;
        view.reader = reader;
        Ok(view)
    }

    /// The number of the published view ([`View::number`] of the view [`DataPlane::open_view`]
    /// would open now), read without opening it; 0 before the first publish.
    pub fn current_number(&self) -> Result<u64> {
        match fs::read_to_string(self.dir.join("CURRENT")) {
            Ok(text) => text
                .trim()
                .parse()
                .map_err(|_| Error::Corrupt("CURRENT is not a view number".into())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error.into()),
        }
    }

    /// The manifest of the published view in any format; `None` before the first publish.
    pub(crate) fn current_manifest(&self) -> Result<Option<Manifest>> {
        let current = match fs::read_to_string(self.dir.join("CURRENT")) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let number: u64 = current
            .trim()
            .parse()
            .map_err(|_| Error::Corrupt("CURRENT is not a view number".into()))?;
        let manifest: Manifest = serde_json::from_slice(&fs::read(
            self.dir.join("views").join(format!("{number}.json")),
        )?)
        .map_err(|error| Error::Corrupt(format!("manifest of view {number}: {error}")))?;
        if manifest.view != number {
            return Err(Error::Corrupt(format!("manifest is not view {number}")));
        }
        Ok(Some(manifest))
    }

    /// The bytes of the Data Plane's files (`files/`), what the derived store's bound is
    /// measured against (docs/spec/data.md §4.8).
    pub fn stored_bytes(&self) -> io::Result<u64> {
        let mut total = 0;
        match fs::read_dir(self.dir.join("files")) {
            Ok(entries) => {
                for entry in entries {
                    total += entry?.metadata()?.len();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(total)
    }

    /// Starts an ingest on top of the current view. Only one ingest runs at a time; this
    /// blocks until any other ingest has finished.
    pub fn ingest(&self) -> Result<Ingest<'_>> {
        Ingest::begin(self)
    }

    /// Publishes the current view again with the month-bucketed relations laid out as one
    /// segment per calendar month ([`Ingest::relayout`]); `Unchanged` when they already are.
    /// Waits for a running ingest like [`DataPlane::ingest`]; readers keep reading.
    pub fn relayout(&self) -> Result<Publication> {
        self.ingest()?.relayout()
    }

    /// Publishes the current view again with the paid relations sealed (`on`) or plain
    /// ([`Ingest::seal`]). Waits for a running ingest; readers keep reading.
    pub fn seal(&self, on: bool) -> Result<Publication> {
        self.ingest()?.seal(on)
    }

    /// Moves a Data Plane whose sealed files cannot be opened here (its key is not in this
    /// machine's key store, or is not the one they were sealed with: a data root copied from
    /// another machine or user) out of the way, whole, as `data-plane.unreadable-<stamp>`
    /// beside it, so that the data can be fetched again: an ingest builds on the current
    /// view, which cannot be opened, and nothing in the product could get past it. Nothing
    /// is deleted. Returns where it went; `None` (and nothing moved) when the Data Plane
    /// opens, or fails to for any other reason.
    ///
    /// The relations that are not sealed go with it: the view is one, and is not read
    /// without its sealed files.
    pub fn set_aside_unreadable(&self, stamp: &str) -> Result<Option<PathBuf>> {
        // Its view does not open, or (nothing sealed is published yet) the key it names is
        // not here: an ingest would stop at either.
        let unreadable = matches!(
            self.open(false),
            Err(Error::KeyMissing | Error::KeyMismatch)
        ) || matches!(crate::sealed::plane_key(&self.dir), Err(Error::KeyMissing));
        if !unreadable {
            return Ok(None);
        }
        let name = |n: u32| {
            let mut name = self.dir.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".unreadable-{stamp}"));
            if n > 1 {
                name.push(format!("-{n}"));
            }
            self.dir.with_file_name(name)
        };
        let aside = (1..)
            .map(name)
            .find(|path| !path.exists())
            .unwrap_or_else(|| name(1));
        fs::rename(&self.dir, &aside)?;
        Ok(Some(aside))
    }

    /// Whether the paid relations of this Data Plane are written sealed.
    pub fn sealed(&self) -> bool {
        crate::sealed::is_on(&self.dir)
    }

    /// Upgrades a view of an earlier format (from [`OLDEST_UPGRADABLE_FORMAT`]) to [`FORMAT`]
    /// in place of fetching it all again ([`crate::ingest::upgrade`]): `master(day)` answers
    /// the J-Quants `equities/master` body of each day of `classification` (format 2 to 3:
    /// only `classification.margin_code` is added from it), `summary(day)` the `fins/summary`
    /// body and `earnings(day)` the `fins/earnings-date` body of each calendar day through the
    /// last session (3 to 4: `fins`; 4 to 5: its financial position and dividend columns; 5 to
    /// 6: the dates of the quarters' results). Each answers `None` for a day the source does
    /// not serve. A view of format 6 or later is asked nothing
    /// ([`DataPlane::upgrade_asks_sources`]): its `fins` segments are written again with the
    /// cash flow and statement columns unknown, which `quantsdig refetch-fins` then fills.
    /// Waits for a running ingest like [`DataPlane::ingest`].
    pub fn upgrade<E: From<Error>>(
        &self,
        master: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
        summary: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
        earnings: impl FnMut(Date) -> std::result::Result<Option<Vec<u8>>, E>,
    ) -> std::result::Result<Upgrade, E> {
        crate::ingest::upgrade(self, master, summary, earnings)
    }

    /// Whether [`DataPlane::upgrade`] would ask the sources: the view is of a format before
    /// the one whose `fins` is complete. `false` without a view, and for a view that only
    /// needs the relations added since (which begin empty).
    pub fn upgrade_asks_sources(&self) -> Result<bool> {
        Ok(self
            .current_manifest()?
            .is_some_and(|manifest| manifest.format < crate::ingest::FINS_COMPLETE_FORMAT))
    }
}

/// What a view holds of one relation ([`View::relation_coverage`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationCoverage {
    pub relation: &'static str,
    pub rows: usize,
    /// The first and last date; `None` without a row.
    pub range: Option<(Date, Date)>,
}

/// What `daily_market` of a view holds: its first and last session and how many instruments.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DailyMarketCoverage {
    pub first: Date,
    pub last: Date,
    pub instruments: usize,
}

/// The sessions `daily_market` of a view has a row of ([`View::market_days`]).
pub struct MarketDays {
    first: i32,
    last: i32,
    seen: Vec<bool>,
}

impl MarketDays {
    /// Whether `date` is a session nobody has a row of while rows follow it (a session after
    /// the last row is a day not ingested, not one the exchange skipped).
    pub fn nobody_traded(&self, date: Date) -> bool {
        date.0 >= self.first && date.0 <= self.last && !self.seen[(date.0 - self.first) as usize]
    }
}

/// The default of [`View::set_window_bytes`]: what one window of a batch read keeps
/// mapped and buffered at once (docs/spec/verification.md §3.3).
pub const WINDOW_BYTES: usize = 192 << 20;

thread_local! {
    /// The window budget of this thread's reads, in place of the view's ([`with_window_bytes`]).
    static WINDOW_BYTES_HERE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with `bytes` as the window budget of the views read on this thread
/// ([`View::window_bytes`]), in place of each view's own: a read that keeps more per cell,
/// or shares the budget with reads beside it, takes shorter windows. The budget before is
/// back when `f` returns.
pub fn with_window_bytes<T>(bytes: usize, f: impl FnOnce() -> T) -> T {
    struct Back(Option<usize>);
    impl Drop for Back {
        fn drop(&mut self) {
            WINDOW_BYTES_HERE.set(self.0);
        }
    }
    let _back = Back(WINDOW_BYTES_HERE.replace(Some(bytes)));
    f()
}

/// The bytes one instrument-session costs a window, for [`View::window_months`]: the pages
/// of the instrument-keyed relations' columns that an evaluation and a day loop read (about
/// 40 bytes), the evaluator's per-cell buffers of a cross-sectional function and the
/// universe, and the day loop's role and qualification blocks.
pub const WINDOW_BYTES_PER_CELL: usize = 128;

/// The most observed market days of one calendar month (23 on the JPX calendar), for
/// converting a budget of sessions into whole months.
const SESSIONS_PER_MONTH: usize = 23;

/// The most calendar months one window holds (over 5,000 years: a budget this large means
/// one window).
const MAX_WINDOW_MONTHS: u32 = 1 << 16;

/// One relation's segments as one reader mapped them: their manifest entries, the mapped
/// batches and, built on first use, each segment's first row of every instrument (see
/// [`Selection`]).
struct Segments {
    metas: Vec<SegmentMeta>,
    batches: Vec<Segment>,
    runs: Vec<OnceLock<Box<[u32]>>>,
}

impl Segments {
    fn map<R: Relation>(files: &Path, metas: &[SegmentMeta]) -> Result<Segments> {
        let schema = R::schema();
        let mut batches = Vec::with_capacity(metas.len());
        for meta in metas {
            let batch = map_file(&files.join(&meta.file), &schema)?;
            if batch.num_rows() != meta.rows {
                return Err(Error::Corrupt(format!("{} row count", meta.file)));
            }
            batches.push(batch);
        }
        Ok(Segments {
            metas: metas.to_vec(),
            runs: batches.iter().map(|_| OnceLock::new()).collect(),
            batches,
        })
    }

    /// The requested instruments' rows over `from..=to`.
    fn select<'a>(
        &'a self,
        index: &HashMap<String, u32>,
        instrument_ids: &[&str],
        from: Date,
        to: Date,
    ) -> Selection<'a> {
        self.select_with(&self.runs, index, instrument_ids, from, to)
    }

    /// As [`Segments::select`], with the run index of each segment kept in `runs` (the
    /// view's, for a window's segments, so that it is built once per view).
    fn select_with<'a>(
        &'a self,
        runs: &'a [OnceLock<Box<[u32]>>],
        index: &HashMap<String, u32>,
        instrument_ids: &[&str],
        from: Date,
        to: Date,
    ) -> Selection<'a> {
        debug_assert_eq!(runs.len(), self.batches.len());
        let metas = &self.metas[..];
        let first = metas.partition_point(|m| m.max_date < from);
        let last = first + metas[first..].partition_point(|m| m.min_date <= to);
        let count = index.len();
        let span = first..last.max(first);
        let dates = self
            .batches
            .iter()
            .enumerate()
            .map(|(s, batch)| {
                if span.contains(&s) {
                    batch
                        .column(1)
                        .as_primitive::<Date32Type>()
                        .values()
                        .as_ref()
                } else {
                    &[][..]
                }
            })
            .collect();
        let instruments: Vec<u32> = instrument_ids
            .iter()
            .map(|id| {
                // An empty id (an instrument left out of the selection) is not hashed.
                if id.is_empty() {
                    ABSENT
                } else {
                    index.get(*id).copied().unwrap_or(ABSENT)
                }
            })
            .collect();
        let present = instruments.iter().filter(|i| **i != ABSENT).count();
        Selection {
            dates,
            segments: &self.batches,
            metas,
            runs,
            span,
            instruments,
            instrument_count: count,
            // A few instruments are found by binary search; many through the run index,
            // whose one scan of the instrument column costs no more than their searches.
            indexed: present * 32 >= count,
            from: from.0,
            to: to.0,
        }
    }
}

const NO_SEGMENTS: &Segments = &Segments {
    metas: Vec::new(),
    batches: Vec::new(),
    runs: Vec::new(),
};

/// The instrument-keyed relations (bucketed by month) that a [`Window`] maps.
fn monthly_relations() -> [&'static str; 6] {
    [
        DailyMarket::NAME,
        DailyAdjustment::NAME,
        SourceNullOhlc::NAME,
        Classification::NAME,
        DailyValuation::NAME,
        Fins::NAME,
    ]
}

/// One published version of the Data Plane. Every column is memory-mapped; reads return
/// zero-copy slices, so a request reads one consistent view for its whole run even if a new
/// view is published meanwhile.
///
/// A batch read that goes over many months reads them window by window instead
/// ([`View::window`]): each window maps only its months' files and unmaps them when it is
/// dropped, which is what returns their pages (`munmap`; macOS keeps file pages resident
/// after `madvise`). The view's own mappings are then never touched by that read.
pub struct View {
    pub(crate) manifest: Manifest,
    instrument_ids: StringArray,
    instrument_index: HashMap<String, u32>,
    segments: HashMap<&'static str, Segments>,
    /// The relations providers declared ([`crate::declared`]), by name.
    declared: BTreeMap<String, DeclaredSegments>,
    /// `<data-plane>/files`, where windows map the view's files again.
    files: PathBuf,
    /// The view's reader lock (`readers/<n>.lock`), held shared while the view is open.
    reader: Option<File>,
    window_bytes: usize,
    derived: Option<PathBuf>,
    /// The mapped observation index, and its instruments' entries once first asked for.
    observations: Option<(RecordBatch, OnceLock<Box<[crate::observed::Entry]>>)>,
    /// The `delisting_notices` rows of every instrument that has one, read once (by instrument
    /// id): [`crate::DelistingGate::new`] is built for many requests of one view.
    pub(crate) delisting_cache: OnceLock<HashMap<String, Vec<crate::GateNotice>>>,
    /// The `supervision_events` rows of every instrument that has one, read once.
    pub(crate) supervision_cache: OnceLock<HashMap<String, Vec<crate::SupervisionEvent>>>,
    /// The policy rates beside the Data Plane (`series/policy_rate.csv`), read once.
    policy_rates: OnceLock<std::sync::Arc<crate::PolicyRates>>,
    fx_reference: OnceLock<std::sync::Arc<crate::FxReference>>,
    /// The swaps beside the Data Plane (`series/fx_swap.csv`), read once.
    fx_swaps: OnceLock<std::sync::Arc<crate::FxSwaps>>,
    /// The files of the bars made ahead ([`crate::fx_frames`]) of each segment of
    /// `fx_bar_m1`, mapped when first read where they are and held while the view is.
    pub(crate) fx_frames: OnceLock<Box<[crate::fx_frames::Held]>>,
    /// The CFTC's reports beside the Data Plane (`series/cot.csv`), read once.
    cot: OnceLock<std::sync::Arc<crate::Cot>>,
    /// The sessions with a `daily_market` row, read once.
    market_days: OnceLock<std::sync::Arc<MarketDays>>,
}

impl View {
    fn empty() -> View {
        View {
            manifest: Manifest {
                format: FORMAT,
                ..Manifest::default()
            },
            instrument_ids: StringArray::from_iter_values(std::iter::empty::<&str>()),
            instrument_index: HashMap::new(),
            segments: HashMap::new(),
            declared: BTreeMap::new(),
            files: PathBuf::new(),
            reader: None,
            window_bytes: WINDOW_BYTES,
            derived: None,
            observations: None,
            delisting_cache: OnceLock::new(),
            supervision_cache: OnceLock::new(),
            policy_rates: OnceLock::new(),
            fx_reference: OnceLock::new(),
            fx_swaps: OnceLock::new(),
            fx_frames: OnceLock::new(),
            cot: OnceLock::new(),
            market_days: OnceLock::new(),
        }
    }

    /// The central banks' policy rates kept beside the Data Plane
    /// ([`crate::PolicyRates`]), as the file was when the view first read it; none when the
    /// view has no data root or the file is not there. A file that cannot be read is an
    /// error, not an absence.
    pub fn policy_rates(&self) -> Result<&std::sync::Arc<crate::PolicyRates>> {
        if let Some(rates) = self.policy_rates.get() {
            return Ok(rates);
        }
        let rates = match self.derived.as_deref().and_then(Path::parent) {
            Some(root) => match crate::series_declared::view_policy_rates(self, root) {
                Some(held) => Ok(held),
                None => crate::PolicyRates::open(root),
            }
            .map_err(|error| {
                Error::Corrupt(format!(
                    "{}: {error}",
                    crate::PolicyRates::path(root).display()
                ))
            })?,
            None => crate::PolicyRates::default(),
        };
        Ok(self.policy_rates.get_or_init(|| std::sync::Arc::new(rates)))
    }

    /// The ECB's euro reference rates kept beside the Data Plane ([`crate::FxReference`]),
    /// as the file was when the view first read it; none when the view has no data root or
    /// the file is not there. A file that cannot be read is an error, not an absence.
    pub fn fx_reference(&self) -> Result<&std::sync::Arc<crate::FxReference>> {
        if let Some(reference) = self.fx_reference.get() {
            return Ok(reference);
        }
        let reference = match self.derived.as_deref().and_then(Path::parent) {
            Some(root) => match crate::series_declared::view_fx_reference(self, root) {
                Some(held) => Ok(held),
                None => crate::FxReference::open(root),
            }
            .map_err(|error| {
                Error::Corrupt(format!(
                    "{}: {error}",
                    crate::FxReference::path(root).display()
                ))
            })?,
            None => crate::FxReference::default(),
        };
        Ok(self
            .fx_reference
            .get_or_init(|| std::sync::Arc::new(reference)))
    }

    /// The swaps of GMO's 外国為替FX kept beside the Data Plane ([`crate::FxSwaps`]), as
    /// the file was when the view first read it; none when the view has no data root or the
    /// file is not there. A file that cannot be read is an error, not an absence.
    pub fn fx_swaps(&self) -> Result<&std::sync::Arc<crate::FxSwaps>> {
        if let Some(swaps) = self.fx_swaps.get() {
            return Ok(swaps);
        }
        let swaps = match self.derived.as_deref().and_then(Path::parent) {
            Some(root) => crate::FxSwaps::open(root).map_err(|error| {
                Error::Corrupt(format!("{}: {error}", crate::FxSwaps::path(root).display()))
            })?,
            None => crate::FxSwaps::default(),
        };
        Ok(self.fx_swaps.get_or_init(|| std::sync::Arc::new(swaps)))
    }

    /// The CFTC's Commitments of Traders kept beside the Data Plane ([`crate::Cot`]), as the
    /// file was when the view first read it; none when the view has no data root or the
    /// file is not there. A file that cannot be read is an error, not an absence.
    pub fn cot(&self) -> Result<&std::sync::Arc<crate::Cot>> {
        if let Some(cot) = self.cot.get() {
            return Ok(cot);
        }
        let cot = match self.derived.as_deref().and_then(Path::parent) {
            Some(root) => match crate::series_declared::view_cot(self, root) {
                Some(held) => Ok(held),
                None => crate::Cot::open(root),
            }
            .map_err(|error| {
                Error::Corrupt(format!("{}: {error}", crate::Cot::path(root).display()))
            })?,
            None => crate::Cot::default(),
        };
        Ok(self.cot.get_or_init(|| std::sync::Arc::new(cot)))
    }

    pub(crate) fn load(files: &Path, manifest: Manifest) -> Result<View> {
        let mut view = View::empty();
        view.files = files.to_owned();
        if let Some(instruments) = &manifest.instruments {
            let batch = map_file(&files.join(&instruments.file), &instruments_schema())?;
            if batch.num_rows() != instruments.rows {
                return Err(Error::Corrupt(format!("{} row count", instruments.file)));
            }
            view.instrument_ids = batch.column(0).as_string::<i32>().clone();
            view.instrument_index = view
                .instrument_ids
                .iter()
                .enumerate()
                .map(|(i, id)| (id.unwrap_or_default().to_owned(), i as u32))
                .collect();
        }
        view.load_relation::<DailyMarket>(files, &manifest)?;
        view.load_relation::<DailyAdjustment>(files, &manifest)?;
        view.load_relation::<SourceNullOhlc>(files, &manifest)?;
        view.load_relation::<Classification>(files, &manifest)?;
        view.load_relation::<Calendar>(files, &manifest)?;
        view.load_relation::<FxUsdjpy>(files, &manifest)?;
        view.load_relation::<FxBarM1>(files, &manifest)?;
        view.load_relation::<FxInstrumentRegistry>(files, &manifest)?;
        view.load_relation::<CryptoBarM1>(files, &manifest)?;
        view.load_relation::<DailyValuation>(files, &manifest)?;
        view.load_relation::<IndexTopix>(files, &manifest)?;
        view.load_relation::<Fins>(files, &manifest)?;
        view.load_relation::<DelistingNotices>(files, &manifest)?;
        view.load_relation::<DelistingFetches>(files, &manifest)?;
        view.load_relation::<SupervisionEvents>(files, &manifest)?;
        view.load_relation::<MarginInterest>(files, &manifest)?;
        view.load_relation::<ShortRatio>(files, &manifest)?;
        view.load_relation::<ShortPositions>(files, &manifest)?;
        view.load_relation::<MarginAlert>(files, &manifest)?;
        view.load_relation::<IndexBars>(files, &manifest)?;
        for (entry, declaration) in &manifest.relations {
            let (Some(name), Some(declaration)) =
                (entry.strip_suffix(DECLARATION_SUFFIX), declaration.first())
            else {
                continue;
            };
            let bytes = fs::read(files.join(&declaration.file))?;
            let Some(declaration) = DeclaredSegments::declaration(&bytes) else {
                continue;
            };
            let metas = manifest.relations.get(name).map_or(&[][..], Vec::as_slice);
            view.declared.insert(
                name.to_owned(),
                DeclaredSegments::map(files, declaration, metas)?,
            );
        }
        if let Some(index) = &manifest.observations {
            let batch = map_batch(&files.join(&index.file), &crate::observed::schema())?;
            if batch.num_rows() != index.rows {
                return Err(Error::Corrupt(format!("{} row count", index.file)));
            }
            view.observations = Some((batch, OnceLock::new()));
        }
        view.manifest = manifest;
        Ok(view)
    }

    /// The relation a provider declared under `relation` (`<provider>.<dataset>.v<n>`,
    /// docs/spec/data.md §4.23); `None` when the view holds none of that name.
    pub fn declared(&self, relation: &str) -> Option<Declared<'_>> {
        self.declared
            .get(relation)
            .map(|segments| Declared { segments })
    }

    /// Every relation a provider declared, in name order.
    pub fn declared_relations(&self) -> impl Iterator<Item = Declared<'_>> {
        self.declared.values().map(|segments| Declared { segments })
    }

    fn load_relation<R: Relation>(&mut self, files: &Path, manifest: &Manifest) -> Result<()> {
        let metas = manifest
            .relations
            .get(R::NAME)
            .map_or(&[][..], Vec::as_slice);
        self.segments
            .insert(R::NAME, Segments::map::<R>(files, metas)?);
        Ok(())
    }

    /// Sets the window budget in bytes ([`View::window_months`]); the default is
    /// [`WINDOW_BYTES`]. A smaller budget means shorter windows (tests use it to read a
    /// short period in several windows).
    pub fn set_window_bytes(&mut self, bytes: usize) {
        self.window_bytes = bytes;
    }

    /// The window budget in bytes: this thread's ([`with_window_bytes`]) when it has one,
    /// else the view's ([`View::set_window_bytes`]).
    pub fn window_bytes(&self) -> usize {
        WINDOW_BYTES_HERE.get().unwrap_or(self.window_bytes)
    }

    /// How many calendar months one window holds when `instruments` instruments are read:
    /// the window budget over [`WINDOW_BYTES_PER_CELL`] per instrument-session, in whole
    /// months of at most 23 sessions, and at least one month.
    pub fn window_months(&self, instruments: usize) -> u32 {
        let per_month = instruments.max(1) * SESSIONS_PER_MONTH * WINDOW_BYTES_PER_CELL;
        u32::try_from(self.window_bytes() / per_month)
            .unwrap_or(MAX_WINDOW_MONTHS)
            .clamp(1, MAX_WINDOW_MONTHS)
    }

    /// Maps the files of the segments of `relations` that overlap `from..=to`, for
    /// reading those days; dropping the window unmaps them. Its selections are those of
    /// the view restricted to the window's segments.
    pub fn window(&self, from: Date, to: Date, relations: Relations) -> Result<Window<'_>> {
        let mut segments = HashMap::new();
        let names: [(&'static str, bool); 8] = [
            (DailyMarket::NAME, relations.daily_market),
            (DailyAdjustment::NAME, relations.daily_adjustment),
            (Classification::NAME, relations.classification),
            (DailyValuation::NAME, relations.daily_valuation),
            (Fins::NAME, relations.fins),
            (MarginInterest::NAME, relations.margin_interest),
            (MarginAlert::NAME, relations.margin_alert),
            (ShortPositions::NAME, relations.short_positions),
        ];
        for name in names
            .into_iter()
            .filter_map(|(name, wanted)| wanted.then_some(name))
        {
            let metas = self
                .manifest
                .relations
                .get(name)
                .map_or(&[][..], Vec::as_slice);
            let first = metas.partition_point(|m| m.max_date < from);
            let last = first + metas[first..].partition_point(|m| m.min_date <= to);
            let offset = first;
            let metas = &metas[first..last.max(first)];
            let mapped = match name {
                n if n == DailyMarket::NAME => Segments::map::<DailyMarket>(&self.files, metas),
                n if n == DailyAdjustment::NAME => {
                    Segments::map::<DailyAdjustment>(&self.files, metas)
                }
                n if n == Classification::NAME => {
                    Segments::map::<Classification>(&self.files, metas)
                }
                n if n == DailyValuation::NAME => {
                    Segments::map::<DailyValuation>(&self.files, metas)
                }
                n if n == Fins::NAME => Segments::map::<Fins>(&self.files, metas),
                n if n == MarginInterest::NAME => {
                    Segments::map::<MarginInterest>(&self.files, metas)
                }
                n if n == MarginAlert::NAME => Segments::map::<MarginAlert>(&self.files, metas),
                _ => Segments::map::<ShortPositions>(&self.files, metas),
            }?;
            segments.insert(name, (mapped, offset));
        }
        Ok(Window {
            view: self,
            from,
            to,
            segments,
        })
    }

    /// The first and last day of the instrument-keyed relations' segments; `None` when
    /// they are empty.
    pub fn monthly_span(&self) -> Option<(Date, Date)> {
        let metas = monthly_relations()
            .into_iter()
            .flat_map(|name| self.manifest.relations.get(name).into_iter().flatten());
        let (mut first, mut last) = (None::<Date>, None::<Date>);
        for meta in metas {
            first = Some(first.map_or(meta.min_date, |d| d.min(meta.min_date)));
            last = Some(last.map_or(meta.max_date, |d| d.max(meta.max_date)));
        }
        Some((first?, last?))
    }

    /// The published view number; 0 for an empty Data Plane.
    pub fn number(&self) -> u64 {
        self.manifest.view
    }

    /// The layout format of the view's relations.
    pub fn format(&self) -> u32 {
        self.manifest.format
    }

    /// The Data Plane's lineage ([`Manifest::lineage`]); `None` before its first publish by
    /// this build.
    pub fn lineage(&self) -> Option<&str> {
        self.manifest.lineage.as_deref()
    }

    /// The earliest day that a publish after view `view` (up to this view) rewrote:
    /// `Some(None)` when none did, `None` when it is not known (`view` is newer than this
    /// view, or older than the views whose rewrites this view lists).
    pub fn rewritten_since(&self, view: u64) -> Option<Option<Date>> {
        let complete = self.manifest.rewrites_complete_from?;
        if view > self.manifest.view || view + 1 < complete {
            return None;
        }
        Some(
            self.manifest
                .rewrites
                .iter()
                .filter(|r| r.view > view)
                .map(|r| r.from)
                .min(),
        )
    }

    /// Where the state derived from this Data Plane is stored (`<data_root>/derived`, docs/
    /// spec/data.md §4.8): set by [`DataPlane::open_view`]; `None` for a view that reads none
    /// (an empty view, or after [`View::set_derived_root`] with `None`).
    pub fn derived_root(&self) -> Option<&Path> {
        self.derived.as_deref()
    }

    /// Sets or clears [`View::derived_root`] (a test or a bench compares the results with
    /// and without the stored state).
    pub fn set_derived_root(&mut self, root: Option<PathBuf>) {
        self.derived = root;
    }

    /// Every instrument id that appears in this view.
    pub fn instrument_ids(&self) -> impl Iterator<Item = &str> {
        self.instrument_ids.iter().map(Option::unwrap_or_default)
    }

    /// The observation index of the view (per instrument, the sessions that are not
    /// observations); `None` in a view written without one.
    pub fn observations(&self) -> Option<crate::observed::ObservationIndex<'_>> {
        let count = self.instrument_index.len();
        self.observations.as_ref().map(|(batch, entries)| {
            let entries = entries.get_or_init(|| crate::observed::entries(batch, count));
            crate::observed::ObservationIndex::new(batch, entries, self.manifest.observation_caps)
        })
    }

    pub(crate) fn instrument_list(&self) -> Vec<String> {
        self.instrument_ids().map(str::to_owned).collect()
    }

    /// Every segment of the relation as a whole record batch (sealed ones decrypted).
    #[cfg(test)]
    pub(crate) fn batches<R: Relation>(&self) -> Vec<RecordBatch> {
        self.segments::<R>()
            .iter()
            .map(|segment| segment.batch().clone())
            .collect()
    }

    pub(crate) fn segments<R: Relation>(&self) -> &[Segment] {
        self.segments.get(R::NAME).map_or(&[], |s| &s.batches[..])
    }

    fn select<R: Relation>(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.segments.get(R::NAME).unwrap_or(NO_SEGMENTS).select(
            &self.instrument_index,
            instrument_ids,
            from,
            to,
        )
    }

    /// `daily_market` rows (see [`crate::BarColumns`]) per requested instrument.
    pub fn daily_market(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyMarket>(instrument_ids, from, to)
    }

    /// `daily_adjustment` rows (see [`crate::FactorColumns`]) per requested instrument.
    pub fn daily_adjustment(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyAdjustment>(instrument_ids, from, to)
    }

    /// `source_null_ohlc` rows (`instrument`, `session_date`) per requested instrument.
    pub fn source_null_ohlc(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<SourceNullOhlc>(instrument_ids, from, to)
    }

    /// `classification` rows by `effective_from` per requested instrument. Text columns are
    /// dictionary-encoded (`Dictionary<Int32, Utf8>`).
    pub fn classification(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<Classification>(instrument_ids, from, to)
    }

    /// `daily_valuation` rows (see [`crate::ValuationColumns`]) per requested instrument.
    pub fn daily_valuation(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyValuation>(instrument_ids, from, to)
    }

    /// `index_topix` rows (see [`crate::TopixColumns`]).
    /// The `fins` rows (keyed by the session from which each is in effect) of
    /// `instrument_ids` dated `from..=to`.
    pub fn fins(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<Fins>(instrument_ids, from, to)
    }

    pub fn index_topix(&self, from: Date, to: Date) -> Chunks<'_> {
        self.select_dates::<IndexTopix>(from, to)
    }

    /// `calendar` rows (`session_date`, `division` as UInt8) from the first day with a
    /// `daily_market` row on: the days before it were fetched as calendar but not observed
    /// (docs/spec/data.md §4.4). Empty while `daily_market` is.
    pub fn calendar(&self, from: Date, to: Date) -> Chunks<'_> {
        let Some(first) = self.metas::<DailyMarket>().iter().map(|m| m.min_date).min() else {
            return Chunks::new();
        };
        self.select_dates::<Calendar>(from.max(first), to)
    }

    /// The `delisting_notices` rows (keyed by the session from which each is usable;
    /// docs/spec/data.md §4.11) of the requested instruments over `from..=to`. A Data Plane
    /// written before the relation has none.
    pub fn delisting_notices(
        &self,
        instrument_ids: &[&str],
        from: Date,
        to: Date,
    ) -> Selection<'_> {
        self.select::<DelistingNotices>(instrument_ids, from, to)
    }

    /// The `supervision_events` rows (keyed by the session from which each is usable;
    /// docs/spec/data.md §4.11) of the requested instruments over `from..=to`. A Data Plane
    /// written before the relation has none.
    pub fn supervision_events(
        &self,
        instrument_ids: &[&str],
        from: Date,
        to: Date,
    ) -> Selection<'_> {
        self.select::<SupervisionEvents>(instrument_ids, from, to)
    }

    /// `margin_interest` rows (see [`crate::MarginColumns`]) per requested instrument, by
    /// the day published (`from..=to`): a decision of a session reads the rows published
    /// before it.
    pub fn margin_interest(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<MarginInterest>(instrument_ids, from, to)
    }

    /// `short_ratio` rows (see [`crate::ShortRatioColumns`]) of the days `from..=to`, by
    /// day and then by sector.
    pub fn short_ratio(&self, from: Date, to: Date) -> Chunks<'_> {
        self.select_dates::<ShortRatio>(from, to)
    }

    /// `short_positions` rows (see [`crate::ShortPositionColumns`]) per requested
    /// instrument, by the day published (`from..=to`), then by reporter and by the day the
    /// position is of.
    pub fn short_positions(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<ShortPositions>(instrument_ids, from, to)
    }

    /// `margin_alert` rows (see [`crate::MarginAlertColumns`]) per requested instrument, by
    /// the day published (`from..=to`), then by the day the balance is of.
    pub fn margin_alert(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<MarginAlert>(instrument_ids, from, to)
    }

    /// `index_bars` rows (see [`crate::IndexBarColumns`]) of the days `from..=to`, by day
    /// and then by index.
    pub fn index_bars(&self, from: Date, to: Date) -> Chunks<'_> {
        self.select_dates::<IndexBars>(from, to)
    }

    /// The days of `from..=to` on which the JPX pages were fetched, with the rows each page
    /// gave (`None`: the page was not fetched or was rejected that day).
    pub fn delisting_fetches(&self, from: Date, to: Date) -> Vec<(Date, Option<i32>, Option<i32>)> {
        self.select_dates::<DelistingFetches>(from, to)
            .into_iter()
            .flat_map(|chunk| {
                let batch = chunk.segment();
                let get = |c: usize, i: usize| {
                    let array = batch.column(c).as_primitive::<Int32Type>();
                    array.is_valid(i).then(|| array.value(i))
                };
                chunk
                    .rows()
                    .map(|i| {
                        let day = batch.column(0).as_primitive::<Date32Type>().value(i);
                        (Date(day), get(1, i), get(2, i))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// `fx_usdjpy` rows (`date`, nullable `value`).
    pub fn fx_usdjpy(&self, from: Date, to: Date) -> Chunks<'_> {
        self.select_dates::<FxUsdjpy>(from, to)
    }

    /// The pairs providers declared and this view registered, with their codes, in code order.
    pub fn fx_instruments(&self) -> Vec<(u32, FxInstrument)> {
        let mut out: Vec<(u32, FxInstrument)> = self
            .segments::<FxInstrumentRegistry>()
            .iter()
            .flat_map(|segment| FxInstrumentRegistry::rows(segment.batch()))
            .map(|((_, code), row)| (code, row))
            .collect();
        out.sort_by_key(|(code, _)| *code);
        out
    }

    /// The highest pair code any row of `fx_bar_m1` holds (the rows of a segment are in
    /// `(pair, time)` order, so it is the last one), whether or not the registry names it.
    pub fn fx_highest_code(&self) -> Option<u32> {
        self.segments::<FxBarM1>()
            .iter()
            .filter_map(|segment| crate::relation::fx_bar_pairs(segment).last().copied())
            .max()
    }

    /// The code of `pair` in this view: a name of [`crate::FX_PAIRS`], else the key of a
    /// registered pair (`key`, or `provider:key` when two providers declared the same key).
    pub fn fx_code_of(&self, pair: &str) -> Option<u32> {
        if let Some(code) = fx_pair_code(pair) {
            return Some(code);
        }
        let registered = self.fx_instruments();
        let mut found = registered
            .iter()
            .filter(|(_, row)| row.key == pair || format!("{}:{}", row.provider, row.key) == pair);
        match (found.next(), found.next()) {
            (Some((code, _)), None) => Some(*code),
            _ => None,
        }
    }

    /// The `fx_bar_m1` rows of the currency pair `pair` (a name of [`crate::FX_PAIRS`]) whose
    /// minute begins in `from..to` (UTC, microseconds since 1970-01-01), in time order; see
    /// [`crate::FxBarColumns`]. A minute without a quote has no row. Empty for a pair that
    /// is not known.
    pub fn fx_bars_m1(&self, pair: &str, from: i64, to: i64) -> Chunks<'_> {
        let Some(pair) = self.fx_code_of(pair) else {
            return Chunks::new();
        };
        if from >= to {
            return Chunks::new();
        }
        let (first, last) = (FxBarM1::day(from), FxBarM1::day(to - 1));
        self.metas::<FxBarM1>()
            .iter()
            .zip(self.segments::<FxBarM1>())
            .filter(|(meta, _)| meta.min_date.0 <= last && first <= meta.max_date.0)
            .map(|(_, segment)| fx_bar_rows(segment, pair, from, to))
            .filter(|chunk| !chunk.is_empty())
            .collect()
    }

    /// The rows of `fx_bar_m1` (all pairs) and the first and last UTC day with a row; `None`
    /// when it is empty. Read from the manifest's segment ranges.
    pub fn fx_bar_m1_coverage(&self) -> Option<(usize, Date, Date)> {
        let metas = self.metas::<FxBarM1>();
        let first = metas.iter().map(|m| m.min_date).min()?;
        let last = metas.iter().map(|m| m.max_date).max()?;
        Some((metas.iter().map(|m| m.rows).sum(), first, last))
    }

    /// The `crypto_bar_m1` rows of the crypto asset `symbol` (a name of
    /// [`crate::CRYPTO_SYMBOLS`]) whose minute begins in `from..to` (UTC, microseconds since
    /// 1970-01-01), in time order; see [`crate::CryptoBarColumns`]. A minute the source has
    /// no bar of has no row. Empty for a symbol that is not known.
    pub fn crypto_bars_m1(&self, symbol: &str, from: i64, to: i64) -> Chunks<'_> {
        let Some(symbol) = crypto_symbol_code(symbol) else {
            return Chunks::new();
        };
        if from >= to {
            return Chunks::new();
        }
        let (first, last) = (FxBarM1::day(from), FxBarM1::day(to - 1));
        self.metas::<CryptoBarM1>()
            .iter()
            .zip(self.segments::<CryptoBarM1>())
            .filter(|(meta, _)| meta.min_date.0 <= last && first <= meta.max_date.0)
            .map(|(_, segment)| crypto_bar_rows(segment, symbol, from, to))
            .filter(|chunk| !chunk.is_empty())
            .collect()
    }

    /// The rows of `crypto_bar_m1` (all symbols) and the first and last UTC day with a row;
    /// `None` when it is empty. Read from the manifest's segment ranges.
    pub fn crypto_bar_m1_coverage(&self) -> Option<(usize, Date, Date)> {
        let metas = self.metas::<CryptoBarM1>();
        let first = metas.iter().map(|m| m.min_date).min()?;
        let last = metas.iter().map(|m| m.max_date).max()?;
        Some((metas.iter().map(|m| m.rows).sum(), first, last))
    }

    /// The first and last `session_date` of `daily_market` and the number of instruments with
    /// at least one row there; `None` when `daily_market` is empty. Reads the manifest's
    /// segment ranges and scans only the mapped instrument column.
    pub fn daily_market_coverage(&self) -> Option<DailyMarketCoverage> {
        let metas = self.metas::<DailyMarket>();
        let first = metas.iter().map(|m| m.min_date).min()?;
        let last = metas.iter().map(|m| m.max_date).max()?;
        let mut seen = vec![false; self.instrument_index.len()];
        for batch in self.segments::<DailyMarket>() {
            for &i in batch.column(0).as_primitive::<UInt32Type>().values() {
                seen[i as usize] = true;
            }
        }
        Some(DailyMarketCoverage {
            first,
            last,
            instruments: seen.iter().filter(|&&s| s).count(),
        })
    }

    /// The sessions `daily_market` has a row of (any instrument), to tell a session nobody
    /// traded on (the exchange traded nothing: known-limits K37) from one an instrument was
    /// not traded on. Scans the session column only.
    pub fn market_days(&self) -> std::sync::Arc<MarketDays> {
        std::sync::Arc::clone(
            self.market_days
                .get_or_init(|| std::sync::Arc::new(self.read_market_days())),
        )
    }

    fn read_market_days(&self) -> MarketDays {
        let metas = self.metas::<DailyMarket>();
        let (Some(first), Some(last)) = (
            metas.iter().map(|m| m.min_date).min(),
            metas.iter().map(|m| m.max_date).max(),
        ) else {
            return MarketDays {
                first: 0,
                last: i32::MIN,
                seen: Vec::new(),
            };
        };
        let mut seen = vec![false; (last.0 - first.0) as usize + 1];
        for batch in self.segments::<DailyMarket>() {
            for &d in batch.column(1).as_primitive::<Date32Type>().values() {
                if let Some(at) = seen.get_mut((d - first.0) as usize) {
                    *at = true;
                }
            }
        }
        MarketDays {
            first: first.0,
            last: last.0,
            seen,
        }
    }

    /// The rows and the first and last date of each relation a Strategy's evaluation or a
    /// run reads, from the manifest's segment ranges (nothing is scanned); a relation the view
    /// has no row of is listed with `None`. The date of an instrument-keyed relation is the
    /// session from which the row is in effect.
    pub fn relation_coverage(&self) -> Vec<RelationCoverage> {
        fn of<R: Relation>(view: &View) -> RelationCoverage {
            let metas = view.metas::<R>();
            RelationCoverage {
                relation: R::NAME,
                rows: metas.iter().map(|m| m.rows).sum(),
                range: metas
                    .iter()
                    .map(|m| m.min_date)
                    .min()
                    .zip(metas.iter().map(|m| m.max_date).max()),
            }
        }
        vec![
            of::<DailyMarket>(self),
            of::<DailyValuation>(self),
            of::<Classification>(self),
            of::<Fins>(self),
            of::<IndexTopix>(self),
            of::<Calendar>(self),
            of::<FxUsdjpy>(self),
            of::<DelistingNotices>(self),
            of::<SupervisionEvents>(self),
            of::<MarginInterest>(self),
            of::<ShortRatio>(self),
            of::<ShortPositions>(self),
            of::<MarginAlert>(self),
            of::<IndexBars>(self),
        ]
    }

    /// The first and last `date` of `fx_usdjpy`; `None` when it is empty.
    pub fn fx_usdjpy_range(&self) -> Option<(Date, Date)> {
        let metas = self.metas::<FxUsdjpy>();
        let first = metas.iter().map(|m| m.min_date).min()?;
        let last = metas.iter().map(|m| m.max_date).max()?;
        Some((first, last))
    }

    fn select_dates<R: Relation>(&self, from: Date, to: Date) -> Chunks<'_> {
        self.segments::<R>()
            .iter()
            .filter_map(|batch| {
                let dates = batch.column(0).as_primitive::<Date32Type>().values();
                let lo = dates.partition_point(|&d| d < from.0);
                let hi = dates.partition_point(|&d| d <= to.0);
                (lo < hi).then(|| Chunk::new(batch, lo, hi - lo))
            })
            .collect()
    }

    /// One of the view's segment files opened again on its own, for a reader that goes
    /// through every segment once (writing each again): what it reads of the file (the
    /// mapped pages of a plain one, the decrypted columns of a sealed one) is let go when
    /// this is dropped, where the view's own segments would hold it until the view's end.
    pub(crate) fn segment_alone(&self, file: &str, schema: &SchemaRef) -> Result<Segment> {
        map_file(&self.files.join(file), schema)
    }

    /// `<data-plane>/files`, where the view's segment files are.
    pub(crate) fn files_dir(&self) -> &Path {
        &self.files
    }

    /// The file of one segment mapped again, for a read that drops the mapping when it has
    /// copied its rows (`munmap` returns the pages; those read through the view's mapping
    /// stay for as long as the view). For a plain file; None when it cannot be mapped
    /// (the view's segment is read then).
    pub(crate) fn mapped_again<R: Relation>(&self, meta: &SegmentMeta) -> Option<Segment> {
        match map_file(&self.files.join(&meta.file), &R::schema()) {
            Ok(Segment::Plain(batch)) if batch.num_rows() == meta.rows => {
                Some(Segment::Plain(batch))
            }
            _ => None,
        }
    }

    pub(crate) fn metas<R: Relation>(&self) -> &[SegmentMeta] {
        self.manifest
            .relations
            .get(R::NAME)
            .map_or(&[], Vec::as_slice)
    }
}

/// Which instrument-keyed relations a [`Window`] maps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Relations {
    pub daily_market: bool,
    pub daily_adjustment: bool,
    pub classification: bool,
    pub daily_valuation: bool,
    pub fins: bool,
    pub margin_interest: bool,
    pub margin_alert: bool,
    pub short_positions: bool,
}

impl Relations {
    pub const ALL: Relations = Relations {
        daily_market: true,
        daily_adjustment: true,
        classification: true,
        daily_valuation: true,
        fins: true,
        margin_interest: true,
        margin_alert: true,
        short_positions: true,
    };
}

/// The files of a [`View`]'s instrument-keyed relations over some days, mapped for as long
/// as the window lives ([`View::window`]). Selections of the window read only its
/// segments; dropping the window unmaps them. A relation the window does not map
/// ([`Relations`]) must not be read from it.
pub struct Window<'v> {
    view: &'v View,
    from: Date,
    to: Date,
    /// Per relation: its segments over the window and the index of the first in the view.
    segments: HashMap<&'static str, (Segments, usize)>,
}

impl Window<'_> {
    /// The first and last day the window was opened for.
    pub fn span(&self) -> (Date, Date) {
        (self.from, self.to)
    }

    /// The rows of a relation the window maps; a relation it does not map can only be
    /// selected for no instruments.
    fn select<R: Relation>(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        let index = &self.view.instrument_index;
        let Some((segments, offset)) = self.segments.get(R::NAME) else {
            assert!(
                instrument_ids.is_empty(),
                "{} is not mapped by the window",
                R::NAME
            );
            return NO_SEGMENTS.select(index, instrument_ids, from, to);
        };
        // The run index of a segment is the view's, built once however many windows map
        // the segment.
        let range = *offset..offset + segments.batches.len();
        match self.view.segments.get(R::NAME) {
            Some(view) if view.runs.len() >= range.end => {
                segments.select_with(&view.runs[range], index, instrument_ids, from, to)
            }
            _ => segments.select(index, instrument_ids, from, to),
        }
    }

    /// As [`View::daily_market`], over the window's segments.
    pub fn daily_market(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyMarket>(instrument_ids, from, to)
    }

    /// As [`View::daily_adjustment`], over the window's segments.
    pub fn daily_adjustment(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyAdjustment>(instrument_ids, from, to)
    }

    /// As [`View::classification`], over the window's segments.
    pub fn classification(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<Classification>(instrument_ids, from, to)
    }

    /// As [`View::daily_valuation`], over the window's segments.
    pub fn daily_valuation(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<DailyValuation>(instrument_ids, from, to)
    }

    /// As [`View::fins`], over the window's segments.
    pub fn fins(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<Fins>(instrument_ids, from, to)
    }

    /// As [`View::margin_interest`], over the window's segments.
    pub fn margin_interest(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<MarginInterest>(instrument_ids, from, to)
    }

    /// As [`View::margin_alert`], over the window's segments.
    pub fn margin_alert(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<MarginAlert>(instrument_ids, from, to)
    }

    /// As [`View::short_positions`], over the window's segments.
    pub fn short_positions(&self, instrument_ids: &[&str], from: Date, to: Date) -> Selection<'_> {
        self.select::<ShortPositions>(instrument_ids, from, to)
    }
}

/// The calendar days of the window that holds `day` when windows are groups of `months`
/// calendar months, counted from month 0 (year 0, January), so that where a range starts
/// does not move the windows: the first day of the group's first month and the last day of
/// its last month.
pub fn window_span(day: Date, months: u32) -> (Date, Date) {
    let months = months.clamp(1, MAX_WINDOW_MONTHS) as i32;
    let group = day.month().div_euclid(months);
    let first = Date::first_of_month(group * months);
    let next = Date::first_of_month((group + 1) * months);
    (first, Date(next.0 - 1))
}

/// Splits ascending observation days (Date32) into the runs that fall in one window
/// ([`window_span`]) each. Days that span at most `months` calendar months are one window
/// wherever they start, so that a short period is not split at a window boundary.
pub fn month_windows(days: &[i32], months: u32) -> Vec<Range<usize>> {
    let months = months.clamp(1, MAX_WINDOW_MONTHS) as i32;
    if let (Some(first), Some(last)) = (days.first(), days.last())
        && Date(*last).month() - Date(*first).month() < months
    {
        return std::iter::once(0..days.len()).collect();
    }
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut current = None;
    for (t, day) in days.iter().enumerate() {
        let group = Date(*day).month().div_euclid(months);
        match out.last_mut() {
            Some(last) if current == Some(group) => last.end = t + 1,
            _ => {
                out.push(t..t + 1);
                current = Some(group);
            }
        }
    }
    out
}

/// A requested instrument that is not in the view.
const ABSENT: u32 = u32::MAX;

/// One instrument-keyed relation's rows of the requested instruments over a date range. It
/// holds no chunk list: [`Selection::chunks`] finds instrument `i`'s rows in each segment
/// of the range when asked, from a per-segment index of each instrument's first row that
/// the view builds once (or by binary search when few instruments are requested). So a
/// selection's memory does not grow with the number of segments (months) it spans.
#[derive(Clone, Debug)]
pub struct Selection<'v> {
    segments: &'v [Segment],
    metas: &'v [SegmentMeta],
    runs: &'v [OnceLock<Box<[u32]>>],
    /// The segments that overlap `from..=to`.
    span: Range<usize>,
    instruments: Vec<u32>,
    instrument_count: usize,
    indexed: bool,
    from: i32,
    to: i32,
    /// Per segment of the relation: its date column (indexed like `segments`; empty
    /// outside `span`).
    dates: Vec<&'v [i32]>,
}

impl<'v> Selection<'v> {
    /// The number of requested instruments.
    pub fn len(&self) -> usize {
        self.instruments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instruments.is_empty()
    }

    /// Requested instrument `i`'s rows, in ascending key order.
    pub fn chunks(&self, i: usize) -> impl DoubleEndedIterator<Item = Chunk<'v>> + Clone + '_ {
        let instrument = self.instruments[i];
        let span = if instrument == ABSENT {
            0..0
        } else {
            self.span.clone()
        };
        span.filter_map(move |s| self.chunk(s, instrument, self.from))
    }

    /// Instrument `i`'s rows from its last row on or before `day` (from its first row when
    /// it has none) to the end of the range; the rows before that are not read.
    pub fn chunks_from(&self, i: usize, day: Date) -> impl Iterator<Item = Chunk<'v>> + '_ {
        let instrument = self.instruments[i];
        let mut start = (self.span.start, self.from);
        if instrument != ABSENT && !self.span.is_empty() {
            let at = self.span.start
                + self.metas[self.span.clone()].partition_point(|m| m.max_date < day);
            for s in (self.span.start..=at.min(self.span.end - 1)).rev() {
                let Some(chunk) = self.chunk(s, instrument, self.from) else {
                    continue;
                };
                let dates = chunk_dates(&chunk);
                let k = dates.partition_point(|d| *d <= day.0);
                if k > 0 {
                    start = (s, dates[k - 1]);
                    break;
                }
            }
        }
        let span = if instrument == ABSENT {
            0..0
        } else {
            start.0..self.span.end
        };
        span.filter_map(move |s| {
            let from = if s == start.0 { start.1 } else { self.from };
            self.chunk(s, instrument, from)
        })
    }

    /// The segment holding `day`, prepared for looking up many instruments' rows of that day
    /// ([`DayRows::row`]); `None` when no segment of the range holds it.
    pub fn on_day(&self, day: Date) -> Option<DayRows<'_, 'v>> {
        if day.0 < self.from || day.0 > self.to {
            return None;
        }
        let s =
            self.span.start + self.metas[self.span.clone()].partition_point(|m| m.max_date < day);
        if s >= self.span.end || self.metas[s].min_date > day {
            return None;
        }
        let starts = self.indexed.then(|| {
            &self.runs[s].get_or_init(|| run_starts(&self.segments[s], self.instrument_count))[..]
        });
        let dates = self.dates[s];
        // The day's position in the longest run (an instrument with a row on every day).
        let hint = starts.map_or(0, |starts| {
            let longest = &starts[self.instrument_count + 1..];
            match dates[longest[0] as usize..longest[1] as usize].binary_search(&day.0) {
                Ok(k) | Err(k) => k,
            }
        });
        Some(DayRows {
            selection: self,
            segment: s,
            day: day.0,
            starts,
            dates,
            hint,
        })
    }

    /// All rows of segment `s` of the relation (every instrument and day), for column views.
    pub fn segment(&self, s: usize) -> Chunk<'v> {
        let batch = &self.segments[s];
        Chunk::new(batch, 0, batch.num_rows())
    }

    /// The number of segments of the relation ([`DayRows::segment`] indexes them).
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Instrument `i`'s chunks as a list.
    pub fn to_vec(&self, i: usize) -> Chunks<'v> {
        self.chunks(i).collect()
    }

    /// Every requested instrument's chunks as lists (one list per instrument; for tests and
    /// small selections).
    pub fn to_vecs(&self) -> Vec<Chunks<'v>> {
        (0..self.len()).map(|i| self.to_vec(i)).collect()
    }

    /// The rows of `instrument` in segment `s`.
    fn run(&self, s: usize, instrument: u32) -> Range<usize> {
        let batch = &self.segments[s];
        if self.indexed {
            let starts = self.runs[s].get_or_init(|| run_starts(batch, self.instrument_count));
            let i = instrument as usize;
            return starts[i] as usize..starts[i + 1] as usize;
        }
        let instruments = batch.column(0).as_primitive::<UInt32Type>().values();
        instruments.partition_point(|&i| i < instrument)
            ..instruments.partition_point(|&i| i <= instrument)
    }

    /// The rows of `instrument` in segment `s` dated `from..=self.to`.
    /// The date of instrument `i`'s `n`-th row (`n` ≥ 1) before `before`, newest first,
    /// within the selection's days, from the date column alone; when it has fewer, `Err`
    /// with its earliest row's date (`None` without one).
    pub fn nth_before(&self, i: usize, before: Date, n: usize) -> Result<Date, Option<Date>> {
        let instrument = self.instruments[i];
        let mut earliest = None;
        if instrument == ABSENT || n == 0 {
            return Err(earliest);
        }
        let before = before.0.min(self.to + 1);
        let mut left = n;
        for s in self.span.clone().rev() {
            let meta = &self.metas[s];
            if meta.min_date.0 >= before {
                continue;
            }
            let dates = &self.dates[s][self.run(s, instrument)];
            let (lo, hi) = (
                dates.partition_point(|d| *d < self.from),
                dates.partition_point(|d| *d < before),
            );
            if hi - lo >= left {
                return Ok(Date(dates[hi - left]));
            }
            left -= hi - lo;
            if hi > lo {
                earliest = Some(Date(dates[lo]));
            }
            if meta.min_date.0 < self.from {
                break;
            }
        }
        Err(earliest)
    }

    fn chunk(&self, s: usize, instrument: u32, from: i32) -> Option<Chunk<'v>> {
        let run = self.run(s, instrument);
        if run.is_empty() {
            return None;
        }
        let batch = &self.segments[s];
        let meta = &self.metas[s];
        let (lo, hi) = if meta.min_date.0 >= from && meta.max_date.0 <= self.to {
            (run.start, run.end)
        } else {
            let dates = &self.dates[s][run.clone()];
            (
                run.start + dates.partition_point(|&d| d < from),
                run.start + dates.partition_point(|&d| d <= self.to),
            )
        };
        (lo < hi).then(|| Chunk::new(batch, lo, hi - lo))
    }
}

/// One segment of a [`Selection`] and one day in it ([`Selection::on_day`]).
#[derive(Clone, Copy, Debug)]
pub struct DayRows<'s, 'v> {
    selection: &'s Selection<'v>,
    segment: usize,
    day: i32,
    starts: Option<&'v [u32]>,
    dates: &'v [i32],
    /// The day's position in an instrument's rows when it has a row on every day of the
    /// segment before it (tried before the binary search).
    hint: usize,
}

impl DayRows<'_, '_> {
    /// The segment ([`Selection::segment`]) that holds the day.
    pub fn segment(&self) -> usize {
        self.segment
    }

    /// Requested instrument `i`'s row of the day in the segment.
    #[inline]
    pub fn row(&self, i: usize) -> Option<usize> {
        let run = self.run(i);
        let dates = &self.dates[run.clone()];
        if dates.get(self.hint) == Some(&self.day) {
            return Some(run.start + self.hint);
        }
        let k = dates.binary_search(&self.day).ok()?;
        Some(run.start + k)
    }

    /// The row requested instrument `i` most likely has on the day (its run's row at the
    /// day's position in the longest run, which [`DayRows::row`] tries first), for asking
    /// for that row's cache lines ahead of reading it; `None` when it has no row in the
    /// segment. A hint only: [`DayRows::row`] decides.
    #[inline]
    pub fn likely_row(&self, i: usize) -> Option<usize> {
        let run = self.run(i);
        (!run.is_empty()).then(|| (run.start + self.hint).min(run.end - 1))
    }

    /// Requested instrument `i`'s rows in the segment (every day of it, in date order;
    /// empty when it has none), for a caller that walks the days in order instead of
    /// looking each day up.
    #[inline]
    pub fn run(&self, i: usize) -> Range<usize> {
        let instrument = self.selection.instruments[i];
        if instrument == ABSENT {
            return 0..0;
        }
        match self.starts {
            Some(starts) => {
                starts[instrument as usize] as usize..starts[instrument as usize + 1] as usize
            }
            None => self.selection.run(self.segment, instrument),
        }
    }
}

fn chunk_dates<'v>(chunk: &Chunk<'v>) -> &'v [i32] {
    &chunk
        .segment()
        .column(1)
        .as_primitive::<Date32Type>()
        .values()[chunk.rows()]
}

/// The first row of each instrument `0..=count` in a segment sorted by instrument (`count`
/// gives the end of the last one), then the first and the end row of the longest run.
fn run_starts(batch: &Segment, count: usize) -> Box<[u32]> {
    let instruments = batch.column(0).as_primitive::<UInt32Type>().values();
    let mut starts = Vec::with_capacity(count + 3);
    let (mut row, mut width) = (0, 1);
    let mut longest = 0..0;
    while row < instruments.len() {
        let instrument = instruments[row];
        while starts.len() <= instrument as usize {
            starts.push(row as u32);
        }
        // The run's end: where the previous run's width ends it, or else searched.
        let guess = row + width;
        let ends_there = guess <= instruments.len()
            && instruments[guess - 1] == instrument
            && instruments.get(guess) != Some(&instrument);
        let end = if ends_there {
            guess
        } else {
            row + instruments[row..].partition_point(|&x| x == instrument)
        };
        width = end - row;
        if width > longest.len() {
            longest = row..end;
        }
        row = end;
    }
    starts.resize(count + 1, instruments.len() as u32);
    starts.extend([longest.start as u32, longest.end as u32]);
    starts.into_boxed_slice()
}

/// Memory-maps one Arrow IPC file written by this crate and decodes its single record batch
/// without copying column data.
pub(crate) fn map_file(path: &Path, schema: &SchemaRef) -> Result<Segment> {
    let file = File::open(path)?;
    if crate::sealed::is_sealed(&file)? {
        // The Data Plane directory holds `files/`, and names the key.
        let dir = path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| Error::Corrupt(format!("{}: no data plane", path.display())))?;
        let key = crate::sealed::plane_key(dir)?.ok_or(Error::KeyMissing)?;
        let sealed = crate::sealed::Sealed::open(path, file, schema, &key)?;
        return Ok(Segment::Sealed(Box::new(sealed)));
    }
    let (mmap, buffer) = map_buffer(path, &file)?;
    let batch = decode(path, Some(&file), &buffer, schema)?;
    separate_columns(&mmap, &batch);
    Ok(Segment::Plain(batch))
}

/// The whole of one file as a record batch (a sealed file decrypted).
pub(crate) fn map_batch(path: &Path, schema: &SchemaRef) -> Result<RecordBatch> {
    Ok(map_file(path, schema)?.batch().clone())
}

/// One segment of a relation as a reader holds it: a mapped plain file, whose columns point
/// into the mapping, or a sealed file ([`crate::sealed`]), whose columns are decrypted when
/// first read.
pub(crate) enum Segment {
    Plain(RecordBatch),
    Sealed(Box<crate::sealed::Sealed>),
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Segment::Plain(batch) => batch.fmt(f),
            Segment::Sealed(_) => f.write_str("sealed segment"),
        }
    }
}

impl Segment {
    pub(crate) fn num_rows(&self) -> usize {
        match self {
            Segment::Plain(batch) => batch.num_rows(),
            Segment::Sealed(sealed) => sealed.num_rows(),
        }
    }

    pub(crate) fn column(&self, c: usize) -> &ArrayRef {
        match self {
            Segment::Plain(batch) => batch.column(c),
            Segment::Sealed(sealed) => sealed.column(c),
        }
    }

    /// Every column as a record batch (a sealed segment decrypts them all).
    pub(crate) fn batch(&self) -> &RecordBatch {
        match self {
            Segment::Plain(batch) => batch,
            Segment::Sealed(sealed) => sealed.batch(),
        }
    }
}

pub(crate) fn map_buffer(path: &Path, file: &File) -> Result<(Arc<Mmap>, Buffer)> {
    // SAFETY: published files are never written after publish; garbage collection only
    // unlinks them, which keeps existing mappings valid.
    let mmap = Arc::new(unsafe { Mmap::map(file)? });
    let len = mmap.len();
    let ptr = NonNull::new(mmap.as_ptr().cast_mut())
        .ok_or_else(|| Error::Corrupt(format!("{}: null mapping", path.display())))?;
    // SAFETY: `ptr` points to `len` readable bytes owned by `mmap`, which the buffer keeps alive.
    let buffer = unsafe { Buffer::from_custom_allocation(ptr, len, mmap.clone()) };
    Ok((mmap, buffer))
}

/// Puts every other column buffer of the batch (in file order) in a mapping region of its
/// own, by giving it a different `madvise` flag (`MADV_DONTDUMP`, which only leaves it out of
/// core dumps). Linux maps the cached pages around a faulting page ("fault-around", 64KB)
/// but not across regions, so reading one column no longer makes its neighbours' pages
/// resident. A failure only loses that effect.
#[cfg(target_os = "linux")]
fn separate_columns(mmap: &Mmap, batch: &RecordBatch) {
    let base = mmap.as_ptr() as usize;
    let mut regions: Vec<(usize, usize)> = batch
        .columns()
        .iter()
        .flat_map(|column| {
            let data = column.to_data();
            let nulls = data.nulls().map(|n| n.buffer().clone());
            data.buffers()
                .iter()
                .cloned()
                .chain(nulls)
                .collect::<Vec<_>>()
        })
        .map(|buffer| (buffer.as_ptr() as usize, buffer.len()))
        .filter(|&(ptr, len)| len > 0 && ptr >= base && ptr + len <= base + mmap.len())
        .map(|(ptr, len)| (ptr - base, len))
        .collect();
    regions.sort_unstable();
    regions.dedup_by_key(|r| r.0);
    for (offset, len) in regions.into_iter().skip(1).step_by(2) {
        let _ = mmap.advise_range(memmap2::Advice::DontDump, offset, len);
    }
}

#[cfg(not(target_os = "linux"))]
fn separate_columns(_mmap: &Mmap, _batch: &RecordBatch) {}

/// Reads `len` bytes at `offset` of the file (not through the mapping).
fn read_at(file: &File, offset: usize, len: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    file.read_exact_at(&mut bytes, offset as u64)?;
    Ok(bytes)
}

/// Decodes the file's record batch with its column buffers pointing into `buffer` (the
/// file's mapping). The footer and the message headers are read with `pread` instead of
/// through the mapping: touching them would fault in, around them, pages of the mapping
/// that no read needs (most of all at the ends of a small file), which stay resident.
/// Opening a view then makes no page of its mappings resident.
pub(crate) fn decode(
    path: &Path,
    file: Option<&File>,
    buffer: &Buffer,
    schema: &SchemaRef,
) -> Result<RecordBatch> {
    // The footer and the message headers are read from the file when there is one (not
    // through the mapping, whose pages would stay resident), else copied from the buffer.
    let read_at = |_: (), offset: usize, len: usize| -> io::Result<Vec<u8>> {
        match file {
            Some(file) => read_at(file, offset, len),
            None => buffer
                .as_slice()
                .get(offset..offset + len)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| io::ErrorKind::UnexpectedEof.into()),
        }
    };
    let file = ();
    let corrupt = |what: &str| Error::Corrupt(format!("{}: {what}", path.display()));
    let len = buffer.len();
    if len < 10 {
        return Err(corrupt("too short"));
    }
    let trailer_start = len - 10;
    let trailer: [u8; 10] = read_at(file, trailer_start, 10)?
        .try_into()
        .expect("10 bytes");
    let footer_len = read_footer_length(trailer)?;
    let footer_start = trailer_start
        .checked_sub(footer_len)
        .ok_or_else(|| corrupt("footer length"))?;
    let footer_bytes = read_at(file, footer_start, footer_len)?;
    let footer = root_as_footer(&footer_bytes).map_err(|error| corrupt(&error.to_string()))?;
    let file_schema = try_fb_to_schema(footer.schema().ok_or_else(|| corrupt("no schema"))?)?;
    if file_schema.fields() != schema.fields() {
        return Err(corrupt("schema mismatch"));
    }
    let file_schema = Arc::new(file_schema);
    let mut skip_validation = UnsafeFlag::new();
    // SAFETY: the files of a published view were validated and written by this crate at
    // publish; the spec has readers trust the published view instead of re-checking rows.
    unsafe { skip_validation.set(true) };
    // A block's message header, read from the file, and its body in the mapping.
    let message_header = |block: &arrow_ipc::Block| -> Result<(Vec<u8>, Buffer)> {
        let (offset, header_len) = (block.offset() as usize, block.metaDataLength() as usize);
        if offset + header_len + block.bodyLength() as usize > footer_start || header_len < 8 {
            return Err(corrupt("block bounds"));
        }
        let header = read_at(file, offset, header_len)?;
        let body = buffer.slice_with_length(offset + header_len, block.bodyLength() as usize);
        Ok((header, body))
    };
    let mut dictionaries = HashMap::new();
    for block in footer.dictionaries().iter().flatten() {
        let (header, body) = message_header(block)?;
        let message = parse_message(path, &header)?;
        let batch = message
            .header_as_dictionary_batch()
            .ok_or_else(|| corrupt("expected a dictionary batch"))?;
        read_dictionary_impl(
            &body,
            batch,
            &file_schema,
            &mut dictionaries,
            &message.version(),
            true,
            skip_validation.clone(),
        )?;
    }
    let blocks = footer
        .recordBatches()
        .ok_or_else(|| corrupt("no record batch"))?;
    if blocks.len() != 1 {
        return Err(corrupt("expected one record batch"));
    }
    let (header, body) = message_header(blocks.get(0))?;
    let message = parse_message(path, &header)?;
    let batch = message
        .header_as_record_batch()
        .ok_or_else(|| corrupt("expected a record batch"))?;
    Ok(
        RecordBatchDecoder::try_new(&body, batch, file_schema, &dictionaries, &message.version())?
            .with_require_alignment(true)
            .with_skip_validation(skip_validation)
            .read_record_batch()?,
    )
}

/// An IPC message header: the continuation marker (0xFFFFFFFF) and the length, then the
/// flatbuffer.
fn parse_message<'a>(path: &Path, header: &'a [u8]) -> Result<arrow_ipc::Message<'a>> {
    let start = if header[..4] == [0xff; 4] { 8 } else { 4 };
    root_as_message(&header[start..])
        .map_err(|error| Error::Corrupt(format!("{}: {error}", path.display())))
}

/// Writes `bytes` to `path` via a synced temporary file and an atomic rename.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    sync_dir(path.parent().expect("file in a directory"))
}

#[cfg(test)]
mod tests {
    use arrow_array::Array;
    use arrow_array::types::Float64Type;

    use super::*;
    use crate::relation::{Bar, DailyMarket, Relation};

    /// Every day of `from..=to` (weekdays) for three instruments; JP_6758 skips every third.
    fn month_plane(root: &Path) -> (DataPlane, Vec<(usize, i32)>) {
        let plane = DataPlane::new(root);
        let (from, to) = (
            Date::parse("2024-01-20").unwrap(),
            Date::parse("2024-03-10").unwrap(),
        );
        let mut rows = Vec::new();
        let mut expected = Vec::new();
        for day in (from.0..=to.0).filter(|d| (d + 3).rem_euclid(7) < 5) {
            for (i, code) in ["13010", "67580", "72030"].iter().enumerate() {
                if i == 1 && day % 3 == 0 {
                    continue;
                }
                expected.push((i, day));
                rows.push(serde_json::json!({
                    "Date": Date(day).to_string(), "Code": code, "O": 1.0, "H": 1.0, "L": 1.0,
                    "C": f64::from(day), "Vo": 1.0, "AdjFactor": 1.0,
                }));
            }
        }
        let mut ingest = plane.ingest().unwrap();
        let body = serde_json::json!({ "data": rows }).to_string();
        ingest.add_daily_bars(body.as_bytes()).unwrap();
        ingest.publish().unwrap();
        (plane, expected)
    }

    #[test]
    fn a_selection_finds_rows_across_month_segments() {
        let root = tempfile::tempdir().unwrap();
        let (plane, expected) = month_plane(root.path());
        let view = plane.open_view().unwrap();
        assert_eq!(view.metas::<DailyMarket>().len(), 3);
        let ids = ["JP_1301", "JP_6758", "JP_7203", "JP_9999"];
        let dates = |chunks: Vec<Chunk<'_>>| -> Vec<i32> {
            chunks
                .iter()
                .flat_map(|c| crate::BarColumns::new(c).session_dates.to_vec())
                .collect()
        };
        for (from, to) in [
            ("2024-01-01", "2024-12-31"),
            ("2024-01-25", "2024-02-05"),
            ("2024-02-29", "2024-03-01"),
            ("2024-02-10", "2024-02-11"),
        ] {
            let (from, to) = (Date::parse(from).unwrap(), Date::parse(to).unwrap());
            let mut selection = view.daily_market(&ids, from, to);
            for indexed in [true, false] {
                selection.indexed = indexed;
                for (i, id) in ids.iter().enumerate() {
                    let want: Vec<i32> = expected
                        .iter()
                        .filter(|(k, d)| ids.get(*k) == Some(id) && *d >= from.0 && *d <= to.0)
                        .map(|(_, d)| *d)
                        .collect();
                    assert_eq!(dates(selection.to_vec(i)), want, "{id} {from}..{to}");
                    for day in from.0..=to.0.min(from.0 + 40) {
                        let on_day = selection.on_day(Date(day));
                        let row = on_day.and_then(|d| d.row(i)).map(|k| {
                            let batch = selection.segments[on_day.unwrap().segment()]
                                .batch()
                                .clone();
                            batch.column(1).as_primitive::<Date32Type>().value(k)
                        });
                        assert_eq!(row, want.contains(&day).then_some(day), "{id} {day}");
                        // From the last row on or before `day`.
                        let from_day = dates(selection.chunks_from(i, Date(day)).collect());
                        let last = want.iter().rev().find(|d| **d <= day).copied();
                        let start = last.unwrap_or(*want.first().unwrap_or(&i32::MAX));
                        let rest: Vec<i32> = want.iter().copied().filter(|d| *d >= start).collect();
                        assert_eq!(from_day, rest, "{id} from {day}");
                    }
                }
            }
        }
    }

    #[test]
    fn decoded_columns_point_into_the_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bars.arrow");
        let rows: Vec<_> = (0..1000)
            .map(|i| {
                let bar = Bar {
                    open: f64::from(i),
                    high: f64::from(i),
                    low: f64::from(i),
                    close: f64::from(i),
                    volume: (i % 3 != 0).then_some(1.0),
                    turnover: (i % 2 == 0).then_some(2.0),
                };
                ((i as u32 / 10, i % 10), bar)
            })
            .collect();
        let batch = DailyMarket::to_batch(&rows).unwrap();
        let mut writer = arrow_ipc::writer::FileWriter::try_new(
            File::create(&path).unwrap(),
            &DailyMarket::schema(),
        )
        .unwrap();
        writer.write(&batch).unwrap();
        writer.finish().unwrap();
        drop(writer);

        let file = File::open(&path).unwrap();
        let (_mmap, buffer) = map_buffer(&path, &file).unwrap();
        let mapped = buffer.as_ptr() as usize..buffer.as_ptr() as usize + buffer.len();
        let decoded = decode(&path, Some(&file), &buffer, &DailyMarket::schema()).unwrap();
        assert_eq!(decoded, batch);
        let close = decoded.column(5).as_primitive::<Float64Type>().values();
        assert!(mapped.contains(&(close.as_ptr() as usize)));
        let volume_nulls = decoded.column(6).nulls().unwrap().validity();
        assert!(mapped.contains(&(volume_nulls.as_ptr() as usize)));
    }
}
