//! The derived store (docs/spec/data.md §4.8): the states of the plan nodes that depend on
//! every day since their start (the prefix functions and `month_start`, [`Plan::stored`])
//! stored at fixed days, so that an evaluation whose first output day comes after such a
//! day starts near it instead of replaying every day from the first day it needs. A
//! history function's state (its input's last cells) is not stored: an evaluation that
//! resumes reads its window again from the Data Plane, from early enough a day
//! ([`crate::eval`]'s `LaneNeeds`).
//!
//! Layout under `<data_root>/derived/` ([`View::derived_root`]):
//!
//! - `write.lock`: held exclusively by the one writer ([`update`]: the daily batch or the
//!   maintenance build). Readers take no lock.
//! - `nodes/<id>/manifest.json`: one Artifact. `<id>` is the node's computation id (the
//!   SHA-256 of its canonical form, [`crate::eval`]'s `Plan`), in hex. The manifest names
//!   the code and Data Plane it was computed with (`code`, `data_format`, `lineage`, `view`),
//!   the calendar's first session (`first_day`), the last day it covers (`valid_through`),
//!   and its boundaries.
//! - `nodes/<id>/<seen>.<unique>.state`: the node's state on every instrument after the
//!   first `seen` observed market days of the calendar (a boundary), written once under a
//!   temporary name and renamed into place, never rewritten. Its last 32 bytes are the
//!   SHA-256 of the rest.
//!
//! A boundary is used only when everything it was computed from is unchanged: the same
//! code tag ([`code_tag`]), Data Plane format and lineage, the same calendar first session
//! and day `seen − 1`, and no publish after the manifest's view rewrote a day up to day
//! `seen − 1` ([`View::rewritten_since`]). Anything else, a file that does not read back
//! (corrupt, truncated, another version), or a view instrument without a state, means the
//! evaluation computes as without the store. The store is never needed for a result: with
//! or without it the values are the same.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use qrp_data::{CalendarColumns, Date, View};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::check::Program;
use crate::eval::{
    Build, EvalError, LaneKind, Plan, Request, Root, StateKind, Targets, WindowOutput, Windows,
    check_build, period_keys, run,
};
use crate::population::Restriction;
use crate::reason::Reason;
use crate::state::{
    BarsSinceState, CumulativeMaxState, CumulativeSumState, MonthStartState, NodeState, Segment,
    SinceState, ValueWhenNthState, ValueWhenState, WilderState,
};

const NODES: &str = "nodes";
const MANIFEST: &str = "manifest.json";
const LOCK: &str = "write.lock";
const MAGIC: &[u8; 8] = b"QRPSTAT4";

/// The lane name of a market state.
const MARKET: &str = "market";

/// The code tag of the stored states: the SHA-256 of the evaluator's source files, so that
/// any change to how values or states are computed invalidates every stored state.
pub fn code_tag() -> &'static str {
    static TAG: OnceLock<String> = OnceLock::new();
    TAG.get_or_init(|| {
        let mut hasher = Sha256::new();
        for source in [
            include_str!("eval.rs"),
            include_str!("eval/fuse.rs"),
            include_str!("state.rs"),
            include_str!("derived.rs"),
            include_str!("population.rs"),
            include_str!("reason.rs"),
            include_str!("check.rs"),
        ] {
            hasher.update((source.len() as u64).to_le_bytes());
            hasher.update(source.as_bytes());
        }
        hex(&hasher.finalize())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Manifest {
    code: String,
    data_format: u32,
    lineage: String,
    /// The Data Plane view the boundaries were last checked against.
    view: u64,
    first_day: Date,
    valid_through: Date,
    /// The node's operation, for people reading the store.
    node: String,
    /// The last [`update`] (seconds since the Unix epoch) that found the node live: a node
    /// no item reaches is removed [`GRACE_SECS`] after it.
    live_at: u64,
    boundaries: Vec<Boundary>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Boundary {
    /// Observed market days of the calendar before the state (its calendar index).
    seen: usize,
    /// The last of those days.
    last_day: Date,
    file: String,
    bytes: u64,
}

fn nodes_dir(root: &Path) -> PathBuf {
    root.join(NODES)
}

fn node_dir(root: &Path, id: &[u8; 32]) -> PathBuf {
    nodes_dir(root).join(hex(id))
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()
}

/// Whether the manifest was computed with this code over this Data Plane and calendar;
/// then the earliest day rewritten since its view (`Some(None)` when none was).
fn current(manifest: &Manifest, view: &View, calendar: &[i32]) -> Option<Option<Date>> {
    if manifest.code != code_tag()
        || manifest.data_format != view.format()
        || Some(manifest.lineage.as_str()) != view.lineage()
        || calendar.first() != Some(&manifest.first_day.0)
    {
        return None;
    }
    view.rewritten_since(manifest.view)
}

/// The manifest's boundaries that are valid for this view and calendar.
fn usable<'m>(manifest: &'m Manifest, view: &View, calendar: &[i32]) -> Vec<&'m Boundary> {
    let Some(rewritten) = current(manifest, view, calendar) else {
        return Vec::new();
    };
    manifest
        .boundaries
        .iter()
        .filter(|b| {
            b.seen >= 1
                && b.seen <= calendar.len()
                && calendar[b.seen - 1] == b.last_day.0
                && rewritten.is_none_or(|day| day > b.last_day)
        })
        .collect()
}

/// The usable boundaries of a plan's stored nodes ([`Plan::stored`]), by slot (none for a
/// node whose state is not stored): their calendar indices and files.
pub(crate) struct Boundaries(Vec<BTreeMap<usize, PathBuf>>);

impl Boundaries {
    /// The latest boundary of the stored node in `slot` with `1 <= seen <= until`.
    pub(crate) fn latest(&self, slot: usize, until: usize) -> Option<usize> {
        if until == 0 {
            return None;
        }
        self.0[slot]
            .range(1..=until)
            .next_back()
            .map(|(seen, _)| *seen)
    }
}

/// The boundaries of every stored node of `plan` that are valid for this view and
/// calendar ([`usable`]).
pub(crate) fn boundaries(root: &Path, view: &View, plan: &Plan, calendar: &[i32]) -> Boundaries {
    let mut out = vec![BTreeMap::new(); plan.stateful().len()];
    for id in plan.stored() {
        let dir = node_dir(root, &plan.ids[id]);
        if let Some(manifest) = read_manifest(&dir) {
            out[plan.slot(id)] = usable(&manifest, view, calendar)
                .into_iter()
                .map(|b| (b.seen, dir.join(&b.file)))
                .collect();
        }
    }
    Boundaries(out)
}

/// The stored states that [`run`] resumes from: per stored node, its state after the
/// boundary chosen for it.
pub(crate) struct Resume {
    /// By slot: the calendar index of the boundary, and an instrument node's states by the
    /// view's instruments, a market node's state, or a group node's states by key.
    states: Vec<(usize, usize, Stored)>,
}

enum Stored {
    /// By lane (the view's instruments, or the market at lane 0).
    Lanes(Vec<Option<NodeState>>),
    /// By group key.
    Keys(HashMap<String, NodeState>),
}

impl Resume {
    /// The slots by the calendar index of their boundary.
    pub(crate) fn begins(&self) -> BTreeMap<usize, Vec<usize>> {
        let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (slot, seen, _) in &self.states {
            out.entry(*seen).or_default().push(*slot);
        }
        out
    }

    /// The states by lane and slot ([`run`]'s carried states) over `lanes` lanes, a group
    /// state at the index of its key among `keys` (the period's keys); `None` when a group
    /// node has no state for one of `keys` (a key first seen after the state was stored).
    pub(crate) fn place(
        self,
        keys: &[String],
        lanes: usize,
        slots: usize,
    ) -> Option<Vec<Vec<Option<NodeState>>>> {
        let mut out = vec![vec![None; slots]; lanes];
        for (slot, _, stored) in self.states {
            match stored {
                Stored::Lanes(states) => {
                    for (lane, state) in states.into_iter().enumerate() {
                        out[lane][slot] = state;
                    }
                }
                Stored::Keys(mut states) => {
                    for (lane, key) in keys.iter().enumerate() {
                        out[lane][slot] = Some(states.remove(key)?);
                    }
                }
            }
        }
        Some(out)
    }
}

/// The SHA-256 of the view's instrument ids, in order: a market or group state was
/// computed over these instruments (an instrument's state names its instrument).
fn instruments_digest(ids: &[&str]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for id in ids {
        hasher.update((id.len() as u64).to_le_bytes());
        hasher.update(id.as_bytes());
    }
    hasher.finalize().into()
}

fn lane_tag(kind: LaneKind) -> u8 {
    match kind {
        LaneKind::Instrument => 1,
        LaneKind::Market => 2,
        LaneKind::Group => 3,
        LaneKind::Scalar => 0,
    }
}

/// The states of `plan`'s stored nodes after the boundaries `begins` (by slot; `None` for
/// a node that does not resume) of `boundaries`, for the instruments `ids` among the
/// view's instruments `all` (the files hold the lanes of `all`); `None` when a file does
/// not read back.
pub(crate) fn read(
    plan: &Plan,
    boundaries: &Boundaries,
    ids: &[&str],
    all: &[&str],
    begins: &[Option<usize>],
) -> Option<Resume> {
    let index: HashMap<&str, usize> = all.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    // Per instrument of `all`, its position among `ids` when they are fewer.
    let kept: Option<Vec<Option<usize>>> = (ids.len() < all.len()).then(|| {
        let wanted: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        all.iter().map(|id| wanted.get(id).copied()).collect()
    });
    let market: HashMap<&str, usize> = HashMap::from([(MARKET, 0)]);
    let digest = instruments_digest(all);
    let mut states = Vec::new();
    for id in plan.stored() {
        let slot = plan.slot(id);
        let Some(seen) = begins[slot] else {
            continue;
        };
        let bytes = fs::read(&boundaries.0[slot][&seen]).ok()?;
        let header = Header {
            id: &plan.ids[id],
            seen,
            lane: plan.lane(id),
            instruments: &digest,
        };
        let kind = plan.state_kind(id);
        let stored = match plan.lane(id) {
            LaneKind::Instrument => Stored::Lanes(decode_lanes(
                &bytes,
                &header,
                kind,
                &index,
                kept.as_deref().map(|k| (k, ids.len())),
            )?),
            LaneKind::Market => Stored::Lanes(decode_lanes(&bytes, &header, kind, &market, None)?),
            _ => Stored::Keys(decode_keys(&bytes, &header, kind)?),
        };
        states.push((slot, seen, stored));
    }
    Some(Resume { states })
}

// --- The boundary file -------------------------------------------------------------

fn reason_byte(reason: Option<Reason>) -> u8 {
    reason.map_or(0, |r| {
        Reason::ALL.iter().position(|x| *x == r).expect("a reason") as u8 + 1
    })
}

fn byte_reason(byte: u8) -> Option<Option<Reason>> {
    match byte {
        0 => Some(None),
        b => Reason::ALL.get(usize::from(b) - 1).map(|r| Some(*r)),
    }
}

fn state_tag(state: &NodeState) -> u8 {
    match state {
        NodeState::Lag(_)
        | NodeState::Difference(_)
        | NodeState::PctChange(_)
        | NodeState::Rolling(_)
        | NodeState::Rci(_) => unreachable!("a history function's state is not stored"),
        NodeState::Wilder(_) => 7,
        NodeState::Ema(_) => 13,
        NodeState::CumulativeMax(_) => 8,
        NodeState::BarsSince(_) => 9,
        NodeState::CumulativeSum(_) => 10,
        NodeState::MonthStart(_) => 11,
        NodeState::ValueWhen(_) => 12,
        NodeState::ValueWhenNth(_) => 15,
        NodeState::Since(_) => 14,
    }
}

fn kind_tag(kind: StateKind) -> u8 {
    match kind {
        StateKind::Wilder => 7,
        StateKind::Ema => 13,
        StateKind::CumulativeMax => 8,
        StateKind::BarsSince => 9,
        StateKind::CumulativeSum => 10,
        StateKind::MonthStart => 11,
        StateKind::ValueWhen => 12,
        StateKind::ValueWhenNth => 15,
        StateKind::Since => 14,
    }
}

/// What a boundary file is of: the node, the days seen, the node's lane kind and the view's
/// instruments ([`instruments_digest`]).
struct Header<'h> {
    id: &'h [u8; 32],
    seen: usize,
    lane: LaneKind,
    instruments: &'h [u8; 32],
}

/// One node's states after `seen` days, one per lane named in `lanes` (the view's
/// instruments, the market, or the period's group keys).
fn encode(header: &Header<'_>, lanes: &[&str], states: &[&NodeState]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(code_tag().as_bytes());
    out.extend_from_slice(header.id);
    out.extend_from_slice(&(header.seen as u64).to_le_bytes());
    out.push(lane_tag(header.lane));
    out.extend_from_slice(header.instruments);
    out.extend_from_slice(&(lanes.len() as u32).to_le_bytes());
    for (lane, state) in lanes.iter().zip(states) {
        out.extend_from_slice(&(lane.len() as u16).to_le_bytes());
        out.extend_from_slice(lane.as_bytes());
        out.push(state_tag(state));
        match state {
            NodeState::Lag(_)
            | NodeState::Difference(_)
            | NodeState::PctChange(_)
            | NodeState::Rolling(_)
            | NodeState::Rci(_) => unreachable!("a history function's state is not stored"),
            NodeState::Wilder(w) | NodeState::Ema(w) => {
                out.extend_from_slice(&w.count.to_le_bytes());
                out.extend_from_slice(&w.total.to_bits().to_le_bytes());
                out.extend_from_slice(&w.mean.to_bits().to_le_bytes());
            }
            NodeState::CumulativeMax(c) => {
                out.extend_from_slice(&c.max.to_bits().to_le_bytes());
            }
            NodeState::CumulativeSum(c) => {
                out.extend_from_slice(&c.total.to_bits().to_le_bytes());
            }
            NodeState::MonthStart(m) => {
                out.push(u8::from(m.month.is_some()));
                out.extend_from_slice(&i64::from(m.month.unwrap_or(0)).to_le_bytes());
                out.extend_from_slice(&m.current.0.to_bits().to_le_bytes());
                out.push(reason_byte(m.current.1));
                out.push(u8::from(m.last.is_some()));
                let last = m.last.unwrap_or((f64::NAN, None));
                out.extend_from_slice(&last.0.to_bits().to_le_bytes());
                out.push(reason_byte(last.1));
            }
            NodeState::ValueWhen(v) => {
                out.push(u8::from(v.event.is_some()));
                let (value, reason) = v.event.unwrap_or((f64::NAN, None));
                out.extend_from_slice(&value.to_bits().to_le_bytes());
                out.push(reason_byte(reason));
            }
            NodeState::ValueWhenNth(v) => {
                out.push(v.events.len() as u8);
                for (value, reason) in &v.events {
                    out.extend_from_slice(&value.to_bits().to_le_bytes());
                    out.push(reason_byte(*reason));
                }
            }
            NodeState::Since(v) => {
                out.push(u8::from(v.segment.is_some()));
                let segment = v.segment.unwrap_or(Segment {
                    count: 0,
                    sum: f64::NAN,
                    min: f64::NAN,
                    max: f64::NAN,
                    unknown: None,
                });
                out.extend_from_slice(&segment.count.to_le_bytes());
                for value in [segment.sum, segment.min, segment.max] {
                    out.extend_from_slice(&value.to_bits().to_le_bytes());
                }
                out.push(reason_byte(segment.unknown));
            }
            NodeState::BarsSince(b) => {
                out.push(u8::from(b.since_event.is_some()));
                out.extend_from_slice(&b.since_event.unwrap_or(0).to_le_bytes());
            }
        }
    }
    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);
    out
}

struct Reader<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl<'b> Reader<'b> {
    fn take(&mut self, n: usize) -> Option<&'b [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_bits(self.u64()?))
    }
}

/// The states of a boundary file by the lanes of `index` (each present once, and no
/// other); with `kept` (per lane of `index`, its position among the lanes kept, and how
/// many are kept), only the kept lanes' states, by those positions. `None` otherwise or
/// when [`decode`] gives none.
fn decode_lanes(
    bytes: &[u8],
    header: &Header<'_>,
    kind: StateKind,
    index: &HashMap<&str, usize>,
    kept: Option<(&[Option<usize>], usize)>,
) -> Option<Vec<Option<NodeState>>> {
    let mut states: Vec<Option<NodeState>> = vec![None; kept.map_or(index.len(), |(_, n)| n)];
    let lanes = match kept {
        None => decode(bytes, header, kind, &mut |lane, state| {
            let slot = &mut states[*index.get(lane)?];
            slot.replace(state).is_none().then_some(())
        })?,
        Some((at, _)) => {
            let mut seen = vec![false; index.len()];
            decode(bytes, header, kind, &mut |lane, state| {
                let i = *index.get(lane)?;
                if std::mem::replace(&mut seen[i], true) {
                    return None;
                }
                if let Some(k) = at[i] {
                    states[k] = Some(state);
                }
                Some(())
            })?
        }
    };
    (lanes == index.len()).then_some(states)
}

/// The states of a boundary file by group key (each key once); `None` otherwise or when
/// [`decode`] gives none.
fn decode_keys(
    bytes: &[u8],
    header: &Header<'_>,
    kind: StateKind,
) -> Option<HashMap<String, NodeState>> {
    let mut states = HashMap::new();
    decode(bytes, header, kind, &mut |lane, state| {
        states
            .insert(lane.to_owned(), state)
            .is_none()
            .then_some(())
    })?;
    Some(states)
}

/// Gives `put` each state of a boundary file with its lane's name, and returns how many;
/// `None` when the file is not the boundary of `header` as this code writes it or `put`
/// refuses a lane (`None`: a name it does not know or was given before).
fn decode(
    bytes: &[u8],
    header: &Header<'_>,
    kind: StateKind,
    put: &mut dyn FnMut(&str, NodeState) -> Option<()>,
) -> Option<usize> {
    let body = bytes.len().checked_sub(32)?;
    if Sha256::digest(&bytes[..body]).as_slice() != &bytes[body..] {
        return None;
    }
    let mut r = Reader {
        bytes: &bytes[..body],
        at: 0,
    };
    if r.take(8)? != MAGIC
        || r.take(code_tag().len())? != code_tag().as_bytes()
        || r.take(32)? != header.id
        || r.u64()? != header.seen as u64
        || r.u8()? != lane_tag(header.lane)
        || r.take(32)? != header.instruments
    {
        return None;
    }
    let lanes = r.u32()? as usize;
    for _ in 0..lanes {
        let length = usize::from(r.u16()?);
        let lane = std::str::from_utf8(r.take(length)?).ok()?;
        let tag = r.u8()?;
        if tag != kind_tag(kind) {
            return None;
        }
        let state = match tag {
            7 | 13 => {
                let state = WilderState {
                    count: r.u64()?,
                    total: r.f64()?,
                    mean: r.f64()?,
                };
                if tag == 7 {
                    NodeState::Wilder(state)
                } else {
                    NodeState::Ema(state)
                }
            }
            8 => NodeState::CumulativeMax(CumulativeMaxState { max: r.f64()? }),
            10 => NodeState::CumulativeSum(CumulativeSumState { total: r.f64()? }),
            11 => {
                let some = |byte: u8| match byte {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
                let has_month = some(r.u8()?)?;
                let month = i32::try_from(r.u64()? as i64).ok()?;
                let current = (r.f64()?, byte_reason(r.u8()?)?);
                let has_last = some(r.u8()?)?;
                let last = (r.f64()?, byte_reason(r.u8()?)?);
                NodeState::MonthStart(MonthStartState {
                    month: has_month.then_some(month),
                    current,
                    last: has_last.then_some(last),
                })
            }
            12 => {
                let some = r.u8()?;
                let event = (r.f64()?, byte_reason(r.u8()?)?);
                NodeState::ValueWhen(ValueWhenState {
                    event: match some {
                        0 => None,
                        1 => Some(event),
                        _ => return None,
                    },
                })
            }
            15 => {
                let count = usize::from(r.u8()?);
                if count > crate::functions::MAX_NTH as usize {
                    return None;
                }
                let mut events = Vec::with_capacity(count);
                for _ in 0..count {
                    events.push((r.f64()?, byte_reason(r.u8()?)?));
                }
                NodeState::ValueWhenNth(ValueWhenNthState { events })
            }
            14 => {
                let some = r.u8()?;
                let count = r.u64()?;
                let (sum, min, max) = (r.f64()?, r.f64()?, r.f64()?);
                let unknown = byte_reason(r.u8()?)?;
                NodeState::Since(SinceState {
                    segment: match some {
                        0 => None,
                        1 => Some(Segment {
                            count,
                            sum,
                            min,
                            max,
                            unknown,
                        }),
                        _ => return None,
                    },
                })
            }
            9 => {
                let some = r.u8()?;
                let since = r.u64()?;
                NodeState::BarsSince(BarsSinceState {
                    since_event: match some {
                        0 => None,
                        1 => Some(since),
                        _ => return None,
                    },
                })
            }
            _ => return None,
        };
        put(lane, state)?;
    }
    (r.at == body).then_some(lanes)
}

// --- Writing ------------------------------------------------------------------------

/// A failure of the store's writer (reading never fails: a state that cannot be read is
/// not used).
#[derive(Debug)]
pub struct DerivedError(pub String);

impl std::fmt::Display for DerivedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DerivedError {}

fn io_error(what: impl std::fmt::Display) -> impl FnOnce(io::Error) -> DerivedError {
    move |error| DerivedError(format!("{what}: {error}"))
}

static UNIQUE: AtomicU64 = AtomicU64::new(0);

fn unique() -> String {
    let n = UNIQUE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}{:x}{n:x}", std::process::id())
}

/// Writes `bytes` to `path` through a temporary file in the same directory and a rename,
/// so that a reader sees the old file or the new one, never a part.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), DerivedError> {
    let dir = path.parent().expect("a file in a directory");
    let tmp = dir.join(format!(".{}.tmp", unique()));
    let written = File::create(&tmp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(io_error(format!("write {}", path.display()))(error));
    }
    qrp_data::fsys::sync_dir(dir).map_err(io_error(format!("sync {}", dir.display())))
}

/// One item of [`update`]: a saved Strategy's roles or a saved Feature's expression, under
/// the name the report gives it.
pub struct Item<'a> {
    pub name: String,
    pub programs: Vec<&'a Program>,
}

/// Where the stored states of a set of items stand ([`standing`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Standing {
    /// The view's last `daily_market` day (`None` without data).
    pub last: Option<Date>,
    /// The items with stored nodes (the others have nothing to store).
    pub with_states: usize,
    /// The names of those whose stored nodes do not all have their state after `last`: an
    /// evaluation of such an item computes the days before its period again.
    pub behind: Vec<String>,
}

/// Reads where the stored states of `items` stand, without evaluating or writing: what the
/// daily batch left, whatever it reported. An item is behind when [`update`] refused it,
/// did not run for the last day, or stored states that can no longer be used.
pub fn standing(view: &View, items: &[Item<'_>]) -> Result<Standing, DerivedError> {
    let root = view
        .derived_root()
        .ok_or_else(|| DerivedError("the view has no derived store".into()))?;
    let calendar = calendar(view);
    let last = view.daily_market_coverage().map(|c| c.last);
    let t = last.and_then(|last| calendar.binary_search(&last.0).ok());
    let mut out = Standing {
        last,
        with_states: 0,
        behind: Vec::new(),
    };
    for item in items {
        let plan = Plan::build_many(&item.programs);
        if plan.stored().is_empty() {
            continue;
        }
        out.with_states += 1;
        if !t.is_some_and(|t| up_to_date(root, view, &calendar, &plan, t)) {
            out.behind.push(item.name.clone());
        }
    }
    Ok(out)
}

/// How long an Artifact that no item reaches any more is kept, from the last [`update`]
/// that found it live (docs/spec/data.md §4.8; user decision 2026-10-22).
pub const GRACE_SECS: u64 = 30 * 86_400;

/// What [`update`] is told about its moment and its disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Options {
    /// Now, in seconds since the Unix epoch: the live Artifacts are marked live at it, and
    /// the others are removed [`GRACE_SECS`] after their mark.
    pub now: u64,
    /// The free bytes of the file system under the data root, and the least of them with
    /// which new states are written: below it no state is computed or written (the items
    /// are `LOW_DISK`), and only the removals and the live marks are done.
    pub free_bytes: u64,
    pub min_free_bytes: u64,
}

/// What [`update`] did with one item.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ItemReport {
    pub name: String,
    /// `BUILT` (from the calendar's first session), `EXTENDED` (from a stored boundary),
    /// `UP_TO_DATE`, or why it is not stored: `NO_STATE` (no stored node: history
    /// functions alone), `NO_DATA`,
    /// `LOW_DISK` (the disk is below [`Options::min_free_bytes`]), or an evaluation's
    /// refusal code. States of market and group lanes are stored too (by lane name:
    /// `market` or the group key).
    pub outcome: String,
    /// The item's stored nodes ([`Plan::stored`]).
    pub nodes: usize,
    /// The day after which it was computed (`None` from the calendar's first session): the
    /// day before the first day a history function reads again, at or before the stored
    /// nodes' boundaries.
    pub resumed_after: Option<Date>,
    pub valid_through: Option<Date>,
    /// The time of the evaluation that computed it, shared with every item computed in the
    /// same plan.
    pub ms: u64,
}

/// What [`update`] did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Report {
    pub items: Vec<ItemReport>,
    /// The store after the update ([`size`]).
    pub size: Size,
    /// Whether the disk was below [`Options::min_free_bytes`], so that nothing was written.
    pub low_disk: bool,
    /// Artifacts and boundary files removed (superseded, cut back, unusable, or not live
    /// for [`GRACE_SECS`]).
    pub removed_nodes: usize,
    pub removed_boundaries: usize,
}

/// The store's bytes and Artifacts.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Size {
    pub bytes: u64,
    pub nodes: usize,
}

/// The size of the store at `root` (`<data_root>/derived`): the bytes of its Artifacts'
/// directories and how many there are (none when it does not exist).
pub fn size(root: &Path) -> io::Result<Size> {
    let mut out = Size::default();
    let entries = match fs::read_dir(nodes_dir(root)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if !is_node_dir(&entry.file_name().to_string_lossy()) {
            continue;
        }
        out.nodes += 1;
        for file in fs::read_dir(entry.path())? {
            out.bytes += file?.metadata()?.len();
        }
    }
    Ok(out)
}

/// Brings the stored states of `items` up to the view's last `daily_market` day, then
/// removes what no item reaches after [`GRACE_SECS`] and what cannot be used. Waits for
/// another writer.
///
/// Every item's stored nodes are live: they are kept whatever the store's size. The items
/// to compute that have one population (the `universe(…)` and the primary import's
/// restriction, [`population_of`]) are evaluated as one plan ([`Targets::Every`]): a node
/// with the same canonical form is computed once per lane and day for all of them, and its
/// state is stored once. Items of another population are another plan, since an evaluation
/// has one population (`DSL_RESTRICTION_MIXED`). Of a population, the items whose stored
/// nodes all have a valid boundary are evaluated in one plan that resumes from them, the
/// others in one plan from the calendar's first session
/// (the daily batch's items all resume). An item the evaluation refuses ([`check_build`])
/// is left out of the plan and reported.
///
/// Every stored node's state is stored after the first session of every calendar month,
/// after the day before the last day, and after the last day. A plan that resumes takes
/// each node's latest boundary from which the history functions that read it can be
/// computed again (a re-received day cuts the boundaries from that day on).
pub fn update(view: &View, items: &[Item<'_>], options: &Options) -> Result<Report, DerivedError> {
    let root = view
        .derived_root()
        .ok_or_else(|| DerivedError("the view has no derived store".into()))?
        .to_owned();
    fs::create_dir_all(nodes_dir(&root)).map_err(io_error(format!("create {}", root.display())))?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(LOCK))
        .map_err(io_error("open the derived store's lock"))?;
    lock.lock().map_err(io_error("lock the derived store"))?;
    let low_disk = options.free_bytes < options.min_free_bytes;
    let calendar = calendar(view);
    let ids: Vec<&str> = view.instrument_ids().collect();
    let last = view.daily_market_coverage().map(|c| c.last);
    let t = last.and_then(|last| calendar.binary_search(&last.0).ok());
    let mut reports: Vec<ItemReport> = Vec::with_capacity(items.len());
    let mut live: BTreeSet<[u8; 32]> = BTreeSet::new();
    // The group keys of the period, read once for the items with states on group lanes.
    let mut keys: Option<Option<Vec<String>>> = None;
    // The items to compute, by whether their nodes resume from stored states and by their
    // population (an index of `populations`): an evaluation has one population.
    let mut pending: BTreeMap<(bool, usize), Vec<usize>> = BTreeMap::new();
    let mut populations: Vec<Option<PopulationOf>> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let plan = Plan::build_many(&item.programs);
        let stored = plan.stored();
        live.extend(stored.iter().map(|&id| plan.ids[id]));
        let mut report = ItemReport {
            name: item.name.clone(),
            outcome: String::new(),
            nodes: stored.len(),
            resumed_after: None,
            valid_through: None,
            ms: 0,
        };
        let outcome = if stored.is_empty() {
            Some("NO_STATE")
        } else if !plan.roots_have_lanes() {
            Some("DSL_OUTPUT_SCOPE_MISMATCH")
        } else if let Some(last) = last {
            match (check_build(view, &plan, last), t) {
                (Err(EvalError { code, .. }), _) => Some(code),
                (Ok(()), None) => Some("DSL_UNRESOLVED_CALENDAR"),
                (Ok(()), Some(t)) if up_to_date(&root, view, &calendar, &plan, t) => {
                    report.valid_through = Some(last);
                    Some("UP_TO_DATE")
                }
                (Ok(()), Some(_)) if low_disk => Some("LOW_DISK"),
                (Ok(()), Some(t)) => {
                    let on_groups = stored.iter().any(|&id| plan.lane(id) == LaneKind::Group);
                    let keys = match on_groups {
                        // The plan reads the keys, so that [`period_keys`] gives them.
                        true => keys.get_or_insert_with(|| period_keys(view, &plan, last).ok()),
                        false => &None,
                    };
                    let resumes = resumable(&root, view, &plan, &calendar, &ids, t, keys);
                    let population = population_of(&item.programs);
                    // An item whose own expressions differ is evaluated alone.
                    let group = population
                        .as_ref()
                        .and_then(|p| populations.iter().position(|q| q.as_ref() == Some(p)))
                        .unwrap_or_else(|| {
                            populations.push(population);
                            populations.len() - 1
                        });
                    pending.entry((resumes, group)).or_default().push(k);
                    None
                }
            }
        } else {
            Some("NO_DATA")
        };
        if let Some(outcome) = outcome {
            report.outcome = outcome.to_owned();
        }
        reports.push(report);
    }
    // The boundaries written, by node.
    let mut written: BTreeMap<[u8; 32], Written> = BTreeMap::new();
    if let (Some(last), Some(t)) = (last, t) {
        for members in pending.values().rev() {
            let started = Instant::now();
            let programs: Vec<&Program> = members
                .iter()
                .flat_map(|&k| items[k].programs.iter().copied())
                .collect();
            let outcome = compute(
                &root,
                view,
                &calendar,
                &ids,
                last,
                t,
                &programs,
                &mut written,
            )?;
            let ms = started.elapsed().as_millis() as u64;
            for &k in members {
                let report = &mut reports[k];
                report.ms = ms;
                match outcome {
                    Ok(resumed) => {
                        report.outcome = if resumed > 0 { "EXTENDED" } else { "BUILT" }.into();
                        report.resumed_after = (resumed > 0).then(|| Date(calendar[resumed - 1]));
                        report.valid_through = Some(last);
                    }
                    Err(code) => report.outcome = code.to_owned(),
                }
            }
        }
    }
    let mut removed_boundaries = 0;
    if let Some(last) = last {
        for (id, node) in written {
            let dir = node_dir(&root, &id);
            let mut boundaries: BTreeMap<usize, Boundary> = read_manifest(&dir)
                .map(|old| {
                    usable(&old, view, &calendar)
                        .into_iter()
                        .map(|b| (b.seen, b.clone()))
                        .collect()
                })
                .unwrap_or_default();
            boundaries.extend(node.boundaries.into_iter().map(|b| (b.seen, b)));
            // A month's boundary, and the two after the last days, are kept.
            let t = t.expect("computed for the last day");
            boundaries.retain(|seen, _| month_start(&calendar, *seen) || *seen >= t);
            let manifest = Manifest {
                code: code_tag().to_owned(),
                data_format: view.format(),
                lineage: view.lineage().unwrap_or_default().to_owned(),
                view: view.number(),
                first_day: Date(calendar[0]),
                valid_through: last,
                node: node.describe,
                live_at: options.now,
                boundaries: boundaries.into_values().collect(),
            };
            write_manifest(&dir, &manifest)?;
            removed_boundaries += remove_unreferenced(&dir, &manifest)?;
        }
    }
    let (size, removed_nodes, removed) = prune(&root, view, &calendar, &live, options.now)?;
    Ok(Report {
        items: reports,
        size,
        low_disk,
        removed_nodes,
        removed_boundaries: removed_boundaries + removed,
    })
}

/// The calendar's observed market days.
fn calendar(view: &View) -> Vec<i32> {
    let mut out = Vec::new();
    for chunk in view.calendar(Date(i32::MIN), Date(i32::MAX)) {
        let columns = CalendarColumns::new(&chunk);
        out.extend(
            columns
                .session_dates
                .iter()
                .zip(columns.division)
                .filter(|(_, d)| **d == 1 || **d == 2)
                .map(|(d, _)| *d),
        );
    }
    out
}

/// Whether the state after `seen` days is a month's: day `seen` is the first session of a
/// calendar month.
fn month_start(calendar: &[i32], seen: usize) -> bool {
    seen >= 1
        && seen < calendar.len()
        && Date(calendar[seen]).month() != Date(calendar[seen - 1]).month()
}

/// The boundaries one [`update`] wrote for a node, and its description.
struct Written {
    describe: String,
    boundaries: Vec<Boundary>,
}

/// Whether every stored node of `plan` has its state after the last day (calendar index
/// `t`).
fn up_to_date(root: &Path, view: &View, calendar: &[i32], plan: &Plan, t: usize) -> bool {
    plan.stored().iter().all(|&id| {
        read_manifest(&node_dir(root, &plan.ids[id]))
            .is_some_and(|m| usable(&m, view, calendar).iter().any(|b| b.seen == t + 1))
    })
}

/// Whether an evaluation of `plan` for the last day (calendar index `t`) can resume from
/// stored states ([`run`]): every stored node has a boundary up to `t`, and the latest
/// boundary of each state on group lanes has every group key of the period (`keys`).
fn resumable(
    root: &Path,
    view: &View,
    plan: &Plan,
    calendar: &[i32],
    ids: &[&str],
    t: usize,
    keys: &Option<Vec<String>>,
) -> bool {
    let boundaries = boundaries(root, view, plan, calendar);
    let digest = instruments_digest(ids);
    plan.stored().into_iter().all(|id| {
        let slot = plan.slot(id);
        let Some(seen) = boundaries.latest(slot, t) else {
            return false;
        };
        if plan.lane(id) != LaneKind::Group {
            return true;
        }
        let header = Header {
            id: &plan.ids[id],
            seen,
            lane: LaneKind::Group,
            instruments: &digest,
        };
        keys.as_ref().is_some_and(|keys| {
            fs::read(&boundaries.0[slot][&seen])
                .ok()
                .and_then(|bytes| decode_keys(&bytes, &header, plan.state_kind(id)))
                .is_some_and(|states| keys.iter().all(|key| states.contains_key(key)))
        })
    })
}

/// The dynamic population (`universe(…)`) and the primary import's restriction of an
/// expression: the expressions of one evaluation agree on both ([`run`]).
type PopulationOf = (Option<String>, Restriction);

/// The population every one of `programs` has (`None` when they differ).
fn population_of(programs: &[&Program]) -> Option<PopulationOf> {
    let of = |p: &Program| (p.population_digest(), p.restriction());
    let first = of(programs.first()?);
    programs[1..]
        .iter()
        .all(|p| of(p) == first)
        .then_some(first)
}

/// Evaluates `programs` as one plan for the last day (calendar index `t`) from the
/// calendar's first session or a stored boundary, and adds the states it stores to
/// `written`. Returns the calendar index it resumed from (0 without stored states), or the
/// evaluation's refusal code.
#[allow(clippy::too_many_arguments)]
fn compute(
    root: &Path,
    view: &View,
    calendar: &[i32],
    ids: &[&str],
    last: Date,
    t: usize,
    programs: &[&Program],
    written: &mut BTreeMap<[u8; 32], Written>,
) -> Result<Result<usize, &'static str>, DerivedError> {
    // The plan [`run`] builds from the same programs: the same nodes in the same slots.
    let plan = Plan::build_many(programs);
    let stored = plan.stored();
    let mut captures: BTreeSet<usize> = (1..=t).filter(|s| month_start(calendar, *s)).collect();
    captures.extend([t, t + 1]);
    captures.remove(&0);
    // The boundaries written by this evaluation, by stored node.
    let mut new: Vec<Vec<Boundary>> = vec![Vec::new(); stored.len()];
    let mut failure: Option<DerivedError> = None;
    let digest = instruments_digest(ids);
    let mut on_capture =
        |seen: usize, states: &[Vec<Option<NodeState>>], complete: &[bool], keys: &[String]| {
            for (k, &node) in stored.iter().enumerate() {
                let (id, slot, lane) = (&plan.ids[node], plan.slot(node), plan.lane(node));
                let names: Vec<&str> = match lane {
                    LaneKind::Instrument => ids.to_vec(),
                    LaneKind::Market => vec![MARKET],
                    _ => keys.iter().map(String::as_str).collect(),
                };
                let lanes: Option<Vec<&NodeState>> = states[..names.len()]
                    .iter()
                    .map(|s| s[slot].as_ref())
                    .collect();
                let (true, Some(lanes)) = (complete[slot], lanes) else {
                    continue;
                };
                let dir = node_dir(root, id);
                let file = format!("{seen}.{}.state", unique());
                let header = Header {
                    id,
                    seen,
                    lane,
                    instruments: &digest,
                };
                let bytes = encode(&header, &names, &lanes);
                let result = fs::create_dir_all(&dir)
                    .map_err(io_error(format!("create {}", dir.display())))
                    .and_then(|()| write_atomically(&dir.join(&file), &bytes));
                if let Err(error) = result {
                    failure.get_or_insert(error);
                    continue;
                }
                new[k].push(Boundary {
                    seen,
                    last_day: Date(calendar[seen - 1]),
                    file,
                    bytes: bytes.len() as u64,
                });
            }
            Ok(())
        };
    let mut build = Build {
        captures,
        on_capture: &mut on_capture,
        resumed_from: 0,
    };
    let roots: Vec<Root<'_>> = programs
        .iter()
        .map(|program| Root {
            program,
            primary_admission: false,
        })
        .collect();
    let request = Request {
        from: last,
        to: last,
        targets: Targets::Every,
        primary_admission: false,
    };
    let evaluated = run(
        &roots,
        view,
        &request,
        |_, _| {},
        Windows::all(|_: &WindowOutput<'_>| {}),
        Some(&mut build),
        None,
        None,
    );
    let resumed = build.resumed_from;
    drop(build);
    if let Some(error) = failure {
        return Err(error);
    }
    if let Err(EvalError { code, .. }) = evaluated {
        // What this evaluation wrote is not referenced; the prune removes it.
        return Ok(Err(code));
    }
    for (k, &id) in stored.iter().enumerate() {
        let node = written.entry(plan.ids[id]).or_insert_with(|| Written {
            describe: plan.describe(id),
            boundaries: Vec::new(),
        });
        // A node of two plans has the same states in both; the later replaces the earlier.
        node.boundaries.append(&mut new[k]);
    }
    Ok(Ok(resumed))
}

/// Removes the files of an Artifact's directory that its manifest does not reference
/// (superseded or cut-back boundaries, and temporary files of an interrupted write).
fn remove_unreferenced(dir: &Path, manifest: &Manifest) -> Result<usize, DerivedError> {
    let referenced: BTreeSet<&str> = manifest
        .boundaries
        .iter()
        .map(|b| b.file.as_str())
        .chain([MANIFEST])
        .collect();
    let mut removed = 0;
    for entry in fs::read_dir(dir).map_err(io_error(format!("read {}", dir.display())))? {
        let entry = entry.map_err(io_error(format!("read {}", dir.display())))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !referenced.contains(name.as_str()) {
            fs::remove_file(entry.path())
                .map_err(io_error(format!("remove {}", entry.path().display())))?;
            removed += usize::from(name.ends_with(".state"));
        }
    }
    Ok(removed)
}

fn is_node_dir(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Keeps the live Artifacts (marked live at `now`) and the others for [`GRACE_SECS`] after
/// their mark, and removes the rest, the Artifacts this code cannot use (another code,
/// Data Plane format, lineage or calendar), the boundaries no longer valid and the files
/// the manifests do not reference. Only `nodes/<id>` directories (64 lowercase hex digits)
/// are touched. Returns the store's size and what was removed.
fn prune(
    root: &Path,
    view: &View,
    calendar: &[i32],
    live: &BTreeSet<[u8; 32]>,
    now: u64,
) -> Result<(Size, usize, usize), DerivedError> {
    let nodes = nodes_dir(root);
    let live: BTreeSet<String> = live.iter().map(|id| hex(id)).collect();
    let mut size = Size::default();
    let mut removed_nodes = 0;
    let mut removed = 0;
    for entry in fs::read_dir(&nodes).map_err(io_error(format!("read {}", nodes.display())))? {
        let entry = entry.map_err(io_error(format!("read {}", nodes.display())))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_node_dir(&name) {
            continue;
        }
        let dir = entry.path();
        let is_live = live.contains(&name);
        let manifest = read_manifest(&dir)
            .filter(|m| current(m, view, calendar).is_some())
            .filter(|m| is_live || now.saturating_sub(m.live_at) <= GRACE_SECS);
        let Some(mut manifest) = manifest else {
            fs::remove_dir_all(&dir).map_err(io_error(format!("remove {}", dir.display())))?;
            removed_nodes += 1;
            continue;
        };
        // Boundaries no longer valid (cut back by a re-received day) are dropped.
        let valid: Vec<Boundary> = usable(&manifest, view, calendar)
            .into_iter()
            .cloned()
            .collect();
        let mut changed = valid.len() != manifest.boundaries.len();
        manifest.boundaries = valid;
        if is_live && manifest.live_at != now {
            manifest.live_at = now;
            changed = true;
        }
        if changed {
            write_manifest(&dir, &manifest)?;
        }
        removed += remove_unreferenced(&dir, &manifest)?;
        size.nodes += 1;
        size.bytes += dir_bytes(&dir)?;
    }
    Ok((size, removed_nodes, removed))
}

fn write_manifest(dir: &Path, manifest: &Manifest) -> Result<(), DerivedError> {
    let text = serde_json::to_vec_pretty(manifest)
        .map_err(|e| DerivedError(format!("encode a manifest: {e}")))?;
    write_atomically(&dir.join(MANIFEST), &text)
}

fn dir_bytes(dir: &Path) -> Result<u64, DerivedError> {
    let mut total = 0;
    for entry in fs::read_dir(dir).map_err(io_error(format!("read {}", dir.display())))? {
        let entry = entry.map_err(io_error(format!("read {}", dir.display())))?;
        total += entry
            .metadata()
            .map_err(io_error(format!("read {}", dir.display())))?
            .len();
    }
    Ok(total)
}
