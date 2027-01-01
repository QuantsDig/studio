//! The signals of the currency screen (design 2026-11-25-minute-view §2d, docs/spec/qql.md
//! §2.9b): the Strategy bound to each pair and whether its signals are on, kept by the
//! Service, and the entries and exits it calls for as new bars come in, written down with the
//! time they were written. **Nothing is ordered**: a signal is a record to read on the screen.
//!
//! - `<data_root>/fx/watch.json`: `{"pairs": {"USD_JPY": {"bindings": [{"strategy": {"id",
//!   "version"}, "signal": bool, "since": ms|null, "changed": ms}, …]}}}`: up to
//!   [`BINDINGS`] Strategies a pair, each judged and written down apart (nothing is merged or
//!   set off against another). Changed only by a person's button (`human_confirmed: true`).
//!   A file of the form before (a pair's one binding in place of `bindings`) is read as that
//!   one binding.
//! - `<data_root>/fx/calls/<PAIR>/<Strategy id>.json`: the calls written down (the newest
//!   [`KEEP`]), when the bars were last looked at, and the last error. Before there is one,
//!   the calls of that Strategy in the file of the form before (`fx/calls/<PAIR>.json`, one
//!   a pair) are read; that file is left as it is.
//!
//! The calls are those of `fx_trial` (the same rules and fills, slippage 0) over the bars from
//! the moment the signals were turned on: a call decided before it is not written. A call is
//! written once, when it is first seen; an entry decided on the last bar (its fill waits for
//! the next bar's open) gets its fill when that bar comes. Times are UTC milliseconds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};

use qrp_data::FX_REAL_PAIRS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::features::Previews;
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The Strategies bound to one pair at most: a judgement's time is that of one times as many.
pub const BINDINGS: usize = 4;
/// The calls kept of one Strategy of one pair (the newest).
pub const KEEP: usize = 2_000;
/// The calls a read of the bindings gives of each pair (the newest).
const SHOWN: usize = 50;
const MICROS_PER_MS: i64 = 1_000;

/// Who writes in this process. A change of the bindings (the screen's buttons: `watch.json`)
/// is alone ([`changing`]); the calls of one Strategy of one pair are written by one at a
/// time ([`Record::of`]), and those of different ones at once: the bars of every pair come
/// in the same minute, and a record written (its file made durable) must not hold up the
/// next pair's calls, nor the orders made from them. Neither is held while the bars are
/// judged (that waits its turn among the heavy jobs).
static WRITING: std::sync::RwLock<()> = std::sync::RwLock::new(());
/// The records being written ([`Record`]), and who waits for one.
static RECORDS: (Mutex<std::collections::BTreeSet<Bound>>, std::sync::Condvar) = (
    Mutex::new(std::collections::BTreeSet::new()),
    std::sync::Condvar::new(),
);

/// Alone: no binding is changed and no record written meanwhile.
fn changing() -> std::sync::RwLockWriteGuard<'static, ()> {
    WRITING.write().unwrap_or_else(|e| e.into_inner())
}

/// The turn to write the record of one Strategy of one pair: the bindings do not change
/// while it is held, and no one else writes that record.
struct Record {
    key: Bound,
    _bindings: std::sync::RwLockReadGuard<'static, ()>,
}

impl Record {
    fn of(data_root: &Path, pair: &str, id: &str) -> Record {
        let bindings = WRITING.read().unwrap_or_else(|e| e.into_inner());
        let key = bound(data_root, pair, id);
        let mut busy = RECORDS.0.lock().unwrap_or_else(|e| e.into_inner());
        while busy.contains(&key) {
            busy = RECORDS.1.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        busy.insert(key.clone());
        Record {
            key,
            _bindings: bindings,
        }
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        RECORDS
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
        RECORDS.1.notify_all();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Named {
    pub id: String,
    pub version: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub strategy: Named,
    pub signal: bool,
    /// When the signals were turned on (the first bar judged begins at or after it).
    pub since: Option<i64>,
    pub changed: i64,
    /// The mark of a binding whose calls are ordered for (fx_auto.rs): set and taken off by
    /// a person's press at this machine's screen only ([`mark`]). None: the calls are
    /// written down and nothing is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<crate::fx_orders::auto::Auto>,
}

/// The Strategies bound to each pair, in the order they were bound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watch {
    pub pairs: BTreeMap<String, Vec<Binding>>,
}

impl Watch {
    fn bindings(&self, pair: &str) -> &[Binding] {
        self.pairs.get(pair).map_or(&[], Vec::as_slice)
    }

    /// The binding of the Strategy `id` to `pair`.
    fn binding(&self, pair: &str, id: &str) -> Option<&Binding> {
        self.bindings(pair).iter().find(|b| b.strategy.id == id)
    }
}

/// `watch.json` as written: a pair's bindings, or (the form before) its one binding.
#[derive(Default, Serialize, Deserialize)]
struct StoredWatch {
    #[serde(default)]
    pairs: BTreeMap<String, StoredPair>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredPair {
    Many { bindings: Vec<Binding> },
    One(Box<Binding>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    pub strategy: Named,
    pub entry: bool,
    pub side: String,
    /// When the bars told it (the end of the bar judged; for a stop or a take-profit, the end
    /// of the bar it was reached in).
    pub decided: i64,
    /// The start of the bar it was filled at; null while that bar is not there.
    pub filled: Option<i64>,
    pub price: Option<f64>,
    pub reason: Option<String>,
    /// For the lots (docs/spec/qql.md 2.11d): the quantity of the lot added or of the part
    /// closed, in firsts of the entry; null for the entry of a trade and the close that ends
    /// it (and for a line written before the lots, which are those).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qty: Option<f64>,
    /// When the Service first wrote it down.
    pub recorded: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Calls {
    pub calls: Vec<Recorded>,
    /// When the bars were last looked at, and the start of the last bar of the Strategy's frame then.
    pub checked: Option<i64>,
    pub last_bar: Option<i64>,
    pub error: Option<Value>,
}

fn watch_path(data_root: &Path) -> PathBuf {
    data_root.join("fx").join("watch.json")
}

fn calls_path(data_root: &Path, pair: &str, id: &str) -> PathBuf {
    data_root
        .join("fx")
        .join("calls")
        .join(pair)
        .join(format!("{id}.json"))
}

/// The calls of every Strategy of a pair in one file: the form before.
fn calls_path_before(data_root: &Path, pair: &str) -> PathBuf {
    data_root
        .join("fx")
        .join("calls")
        .join(format!("{pair}.json"))
}

fn internal(error: impl std::fmt::Display) -> Response {
    Response::error(500, "FX_WATCH_UNREADABLE", &error.to_string())
}

pub fn read_watch(data_root: &Path) -> Result<Watch, Response> {
    let stored = crate::setup::read_json::<StoredWatch>(&watch_path(data_root))
        .map(Option::unwrap_or_default)
        .map_err(internal)?;
    let pairs = stored
        .pairs
        .into_iter()
        .map(|(pair, stored)| match stored {
            StoredPair::Many { bindings } => (pair, bindings),
            StoredPair::One(binding) => (pair, vec![*binding]),
        })
        .filter(|(_, bindings)| !bindings.is_empty())
        .collect();
    Ok(Watch { pairs })
}

fn write_watch(data_root: &Path, watch: &Watch) -> Result<(), Response> {
    let pairs = watch
        .pairs
        .iter()
        .filter(|(_, bindings)| !bindings.is_empty())
        .map(|(pair, bindings)| {
            let bindings = bindings.clone();
            (pair.clone(), StoredPair::Many { bindings })
        })
        .collect();
    write(&watch_path(data_root), &StoredWatch { pairs })
}

/// The bindings as a test sets them.
#[cfg(test)]
pub(crate) fn set_watch(data_root: &Path, watch: &Watch) {
    write_watch(data_root, watch).unwrap_or_else(|_| panic!("the bindings were not written"));
}

/// The calls written down of the Strategy `id` of `pair`. Before its own file is there, those
/// of the pair's file of the form before that name the Strategy (with when that file was
/// last looked at, and its error): the next judgement writes them to the Strategy's own file.
fn read_calls(data_root: &Path, pair: &str, id: &str) -> Result<Calls, Response> {
    let Some(mut calls) = filed_calls(data_root, pair, id)? else {
        let mut before = crate::setup::read_json::<Calls>(&calls_path_before(data_root, pair))
            .map(Option::unwrap_or_default)
            .map_err(internal)?;
        before.calls.retain(|r| r.strategy.id == id);
        return Ok(before);
    };
    // A look since the file was written that found nothing new ([`LOOKED`]). Only over the
    // times of a file that is there: what is kept of a file since taken away says nothing.
    let looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(checked, last_bar)) = looked.get(&bound(data_root, pair, id))
        && calls.checked.is_some_and(|filed| filed <= checked)
    {
        calls.checked = Some(checked);
        calls.last_bar = last_bar;
    }
    Ok(calls)
}

/// The Strategy's own file of calls, when it is there.
fn filed_calls(data_root: &Path, pair: &str, id: &str) -> Result<Option<Calls>, Response> {
    crate::setup::read_json::<Calls>(&calls_path(data_root, pair, id)).map_err(internal)
}

/// When each record was last looked at and the last bar then, of the looks that changed
/// nothing else: kept here and not written to the file. A record's file was written again
/// every minute for these two times alone, each writing two full flushes of the disk on a
/// Mac (about 12 ms alone, and one after another when the pairs of a minute ask at once:
/// 49 ms each the median with eleven, as measured 2026-12-07), at the very moment an order's
/// own line is made durable. The file is written when a call or a fill is added or the error
/// changes, with the times of that look; [`read_calls`] gives the later of the two. After a
/// start the times are the file's until the first look (a minute at most). One entry for
/// each binding looked at, of one data root.
static LOOKED: Mutex<BTreeMap<Bound, (i64, Option<i64>)>> = Mutex::new(BTreeMap::new());

/// Writes the record after a look: to the file when anything but the two times of the look
/// differs from what the file holds (or the Strategy's own file is not there yet), else the
/// times alone to [`LOOKED`].
fn write_looked(data_root: &Path, pair: &str, id: &str, kept: &Calls) -> Result<(), Response> {
    let key = bound(data_root, pair, id);
    let same = filed_calls(data_root, pair, id)
        .ok()
        .flatten()
        .is_some_and(|filed| filed.calls == kept.calls && filed.error == kept.error);
    let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    // One Service has one data root (and the made-up pair's place under it): what was kept
    // for another is not kept on.
    looked.retain(|(root, _, _), _| crate::fx_synthetic::of_one_service(root, data_root));
    match (same, kept.checked) {
        (true, Some(checked)) => {
            looked.insert(key, (checked, kept.last_bar));
            Ok(())
        }
        _ => {
            looked.remove(&key);
            drop(looked);
            write(&calls_path(data_root, pair, id), kept)
        }
    }
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), Response> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(internal)?;
    }
    crate::setup::write_json(path, value).map_err(internal)
}

/// The calls written down of the Strategy `id` of `pair` (the newest [`KEEP`]); none when
/// there is no record or it cannot be read.
pub(crate) fn recorded(data_root: &Path, pair: &str, id: &str) -> Vec<Recorded> {
    read_calls(data_root, pair, id)
        .map(|calls| calls.calls)
        .unwrap_or_default()
}

/// The record of a Strategy's calls as a test sets it.
#[cfg(test)]
pub(crate) fn set_calls(data_root: &Path, pair: &str, id: &str, calls: Vec<Recorded>) {
    let calls = Calls {
        calls,
        ..Calls::default()
    };
    write(&calls_path(data_root, pair, id), &calls)
        .unwrap_or_else(|_| panic!("the calls were not written"));
}

/// The pair a binding under `data_root` is of: the made-up pair under its place, a real pair
/// under any other data root.
fn bound_pair(data_root: &Path, name: &str) -> Result<&'static str, Response> {
    let made_up = crate::fx_synthetic::PAIR;
    if crate::fx_synthetic::definitions_root(data_root) == data_root {
        return crate::fx_view::pair_of(name);
    }
    if name == made_up {
        return Ok(made_up);
    }
    Err(Response::error(
        404,
        "FX_PAIR_NOT_FOUND",
        &format!("通貨ペア `{name}` は架空のペアの置き場にありません（{made_up} だけです）"),
    ))
}

/// `GET /api/fx/watch`: every pair bound, each of its Strategies with its newest calls. With
/// the made-up pair's place beside `data_root`, its bindings too.
pub fn list(data_root: &Path) -> Answer {
    let mut pairs = listed(data_root)?;
    if crate::fx_synthetic::active(data_root) {
        pairs.extend(listed(&crate::fx_synthetic::dir(data_root))?);
    }
    Ok(Response::json(200, &json!({"pairs": pairs})))
}

/// The pairs bound under `data_root`, as [`list`] answers them.
fn listed(data_root: &Path) -> Result<serde_json::Map<String, Value>, Response> {
    let watch = read_watch(data_root)?;
    let mut pairs = serde_json::Map::new();
    for (pair, bindings) in &watch.pairs {
        let mut rows = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let calls = read_calls(data_root, pair, &binding.strategy.id)?;
            let newest: Vec<&Recorded> = calls.calls.iter().rev().take(SHOWN).collect();
            // Whether every side the rules trade leaves a stop (a take-profit) with its
            // entry: what an order sent for a call goes with. Null when the rules cannot be
            // read.
            let sides =
                qrp_strategy::StrategyStore::new(crate::fx_synthetic::definitions_root(data_root))
                    .get(&binding.strategy.id, binding.strategy.version)
                    .ok()
                    .and_then(|saved| qrp_strategy::fx_script::parse(&saved.script).ok())
                    .map(|script| {
                        [script.long, script.short]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                    });
            let every = |has: fn(&qrp_strategy::fx_script::FxSide) -> bool| {
                sides.as_ref().map(|sides| sides.iter().all(has))
            };
            rows.push(json!({
                "strategy": binding.strategy, "signal": binding.signal, "since": binding.since,
                "changed": binding.changed, "auto": binding.auto, "checked": calls.checked, "last_bar": calls.last_bar,
                "has_stop_loss": every(|side| side.stop_loss.is_some()),
                "has_take_profit": every(|side| side.take_profit.is_some()),
                "error": calls.error, "calls": newest, "total_calls": calls.calls.len(),
            }));
        }
        pairs.insert(pair.clone(), json!({"bindings": rows}));
    }
    Ok(pairs)
}

/// `PUT /api/fx/watch/<pair>/<Strategy id>` `{human_confirmed: true, version: n | null,
/// signal: bool}`: binds that version of a saved FX Strategy to the pair beside the others
/// bound ([`BINDINGS`] at most; another version of a Strategy bound takes its place), turns
/// its signals on or off, or (`version: null`) unbinds it. Turning the signals on looks at
/// the bars at once. The calls written down stay.
pub fn put(
    data_root: &Path,
    previews: &Previews,
    (pair, id): (&str, &str),
    body: &Value,
    now: i64,
) -> Answer {
    let pair = bound_pair(data_root, pair)?;
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(Response::error(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let signal = match &body["signal"] {
        Value::Bool(on) => *on,
        Value::Null => false,
        _ => {
            return Err(Response::error(
                400,
                "INVALID_SIGNAL",
                "signal は true か false です",
            ));
        }
    };
    let strategy = match &body["version"] {
        Value::Null => None,
        version => Some(strategy_of(
            data_root,
            pair,
            &json!({"id": id, "version": version}),
        )?),
    };
    let (strategy, lots) = match strategy {
        Some((named, lots)) => (Some(named), lots),
        None => (None, Vec::new()),
    };
    let writing = changing();
    let mut watch = read_watch(data_root)?;
    let bound = watch.pairs.entry(pair.to_owned()).or_default();
    let at = bound.iter().position(|b| b.strategy.id == id);
    let mut look_at = None;
    if let Some(before) = at.map(|at| &bound[at]) {
        // What would end the judging of a binding (off, or unbound), and what would have
        // another rule ordered for under the mark a person set for this one.
        let stops = strategy.is_none() || (before.signal && !signal);
        let other = strategy.as_ref().is_some_and(|s| *s != before.strategy);
        if before.auto.is_some() && (stops || other) {
            return Err(Response::error(
                409,
                "FX_AUTO_MARKED",
                "この結び付けには、合図から注文を出す印が付いています。先に QuantsDig を動かしている機械の画面で印を外します",
            ));
        }
        if stops && crate::fx_orders::auto::holds(data_root, pair, id)? {
            return Err(Response::error(
                409,
                "FX_AUTO_HELD",
                "この結び付けの合図で建てた建玉か、待っている指値があります。合図を止めると規則の手じまいが出なくなるので、建玉が無くなってから止めます",
            ));
        }
    }
    // A mark stays with the binding: the version it is changed to is one the orders follow.
    if at.is_some_and(|at| bound[at].auto.is_some())
        && let Some(named) = &strategy
    {
        refuse_lots_for_orders(&named.id, named.version, &lots)?;
    }
    match (strategy, at) {
        (None, Some(at)) => {
            bound.remove(at);
        }
        (None, None) => {}
        (Some(strategy), at) => {
            let before = at.map(|at| &bound[at]);
            let same = before.is_some_and(|b| b.strategy == strategy);
            let since = match (signal, before) {
                (false, _) => None,
                // Still on with the same version: from when it was turned on.
                (true, Some(b)) if same && b.signal => b.since,
                (true, _) => Some(now),
            };
            let binding = Binding {
                strategy,
                signal,
                since,
                changed: now,
                // The mark stays with the binding: its version is not changed while marked.
                auto: before.and_then(|b| b.auto.clone()),
            };
            if signal {
                look_at = Some(binding.clone());
            }
            match at {
                Some(at) => bound[at] = binding,
                None if bound.len() >= BINDINGS => {
                    return Err(Response::error(
                        400,
                        "FX_WATCH_FULL",
                        &format!(
                            "1つのペアに結び付けられる Strategy は{BINDINGS}本までです。どれかを外してから結び付けます"
                        ),
                    ));
                }
                None => bound.push(binding),
            }
        }
    }
    write_watch(data_root, &watch)?;
    drop(writing);
    if let Some(binding) = look_at {
        look_one(
            data_root,
            previews,
            &Trigger::Button,
            pair,
            &binding,
            &|| now,
        );
    }
    list(data_root)
}

/// `PUT /api/fx/watch/<pair>/<Strategy id>/auto` `{human_confirmed: true, auto: {account,
/// size, cross_pips, spread_pips_most?, rate_age_ms_most?, enter_within_s?, origin?} | null}`:
/// marks the binding as one whose calls are ordered for, changes the mark, or takes it off.
/// Taken at this machine's own screen only (api.rs). The calls decided from now on are
/// ordered for; a position held by an earlier mark is still seen through by its record.
pub fn mark(data_root: &Path, (pair, id): (&str, &str), body: &Value, now: i64) -> Answer {
    let pair = bound_pair(data_root, pair)?;
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(Response::error(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let auto = match &body["auto"] {
        Value::Null => None,
        asked => Some(crate::fx_orders::auto::Auto::of(data_root, asked, now)?),
    };
    let writing = changing();
    let mut watch = read_watch(data_root)?;
    let Some(binding) = watch
        .pairs
        .get_mut(pair)
        .and_then(|bound| bound.iter_mut().find(|b| b.strategy.id == id))
    else {
        return Err(Response::error(
            404,
            "FX_BINDING_NOT_FOUND",
            "その Strategy は、このペアに結び付いていません",
        ));
    };
    if auto.is_some() {
        let named = json!({"id": id, "version": binding.strategy.version});
        let (_, lots) = strategy_of(data_root, pair, &named)?;
        refuse_lots_for_orders(id, binding.strategy.version, &lots)?;
    }
    let before = binding.auto.take();
    binding.auto = auto.clone();
    binding.changed = now;
    let strategy = json!(binding.strategy);
    // The mark taken off while the account's ledger cannot be written to (a ledger that was made and is gone, or one that cannot be
    // read): let through with no line and no letting go, in the file of the watching only, and said in the log. It is the one way to
    // stop the binding before the ledger is made again by the person (a restart would let it order at once). A mark put or changed is
    // refused as before.
    let unwritten = if auto.is_none() {
        before
            .as_ref()
            .and_then(|b| crate::fx_orders::auto::why_not_written(data_root, &b.account))
    } else {
        None
    };
    if let Some(why) = unwritten {
        crate::fx_view::fx_log(
            data_root,
            json!({"event": "fx_auto_mark_off_without_ledger", "why": why, "at": now}),
        );
    } else {
        // The ledger first: a mark is never in force without its line.
        for (account, auto) in [
            before
                .as_ref()
                .filter(|b| auto.as_ref().is_none_or(|a| a.account != b.account))
                .map(|b| (b.account.as_str(), None)),
            auto.as_ref().map(|a| (a.account.as_str(), Some(a))),
        ]
        .into_iter()
        .flatten()
        {
            crate::fx_orders::auto::adopted(data_root, account, (pair, &strategy), auto, now)?;
        }
    }
    write_watch(data_root, &watch)?;
    drop(writing);
    // A mark taken off, or moved to another account, lets go of what the account's ledger holds
    // as sent with no known result (a person at the screen has been told to look at the broker).
    // After the file is written and its lock let go: the worker holds the ledger's, and reads
    // this file.
    if let Some(before) = before
        .as_ref()
        .filter(|_| unwritten.is_none())
        .filter(|b| auto.as_ref().is_none_or(|a| a.account != b.account))
    {
        crate::fx_orders::auto::released(data_root, &before.account, (pair, id), now)?;
    }
    list(data_root)
}

/// The last call written down of the Strategy `id` of `pair` that is not a lot added or a part
/// closed (the entry of the trade held, or the close that ended the last): whether an entry,
/// and when decided.
pub(crate) fn last_call(data_root: &Path, pair: &str, id: &str) -> Option<(bool, i64)> {
    let kept = read_calls(data_root, pair, id).ok()?;
    kept.calls
        .iter()
        .rfind(|r| r.qty.is_none())
        .map(|r| (r.entry, r.decided))
}

/// The saved FX Strategy `named` (`{id, version}`) when it trades `pair`.
///
/// With the statements of the lots it writes (`add`, `scale_out`, …): the watching follows
/// them, an order sent for a mark does not yet ([`refuse_lots_for_orders`]).
fn strategy_of(
    data_root: &Path,
    pair: &str,
    named: &Value,
) -> Result<(Named, Vec<&'static str>), Response> {
    let shape = || {
        Response::error(
            400,
            "INVALID_STRATEGY",
            "version は保存した Strategy の版(1以上の整数)か null です",
        )
    };
    let id = named["id"].as_str().ok_or_else(shape)?;
    let version = named["version"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(shape)?;
    let saved = qrp_strategy::StrategyStore::new(crate::fx_synthetic::definitions_root(data_root))
        .get(id, version)
        .map_err(|_| {
            Response::error(
                404,
                "STRATEGY_NOT_FOUND",
                &format!("Strategy {id} のその版はありません"),
            )
        })?;
    let script = qrp_strategy::fx_script::parse(&saved.script).map_err(|_| {
        Response::error(
            400,
            "STRATEGY_MARKET_JP",
            &format!("Strategy {id} 版{version} は為替のStrategyではありません"),
        )
    })?;
    // A stop moved while the position is held, or a level looked at by a bar's close, is
    // followed by a trial only: the watching would call exits the orders sent do not make
    // (live.md §5, the places B and C are not built). A value carried from bar to bar too:
    // it is counted from the first bar of the series, and the watching reads the bars from
    // a later one. The lots are followed by the watching (docs/spec/qql.md 2.11d).
    let lots = script.watch_statements();
    let trial_only: Vec<&'static str> = script
        .trial_only()
        .into_iter()
        .filter(|name| !lots.contains(name))
        .collect();
    if !trial_only.is_empty() {
        use qrp_strategy::fx_script::{CARRY, INTRABAR};
        let carried = trial_only.contains(&CARRY);
        let stops = trial_only
            .iter()
            .any(|name| !matches!(*name, CARRY | INTRABAR | "entry_limit" | "entry_stop"));
        let orders = trial_only
            .iter()
            .any(|name| matches!(*name, "entry_limit" | "entry_stop"));
        let minutes = trial_only.contains(&INTRABAR);
        let mut reasons: Vec<&str> = Vec::new();
        if stops {
            reasons.push("持っている間に損切りの注文を動かす仕組みがまだ無い");
        }
        if carried {
            reasons.push("足ごとに持ち越す値を見張りが試算と同じ足から数える仕組みがまだ無い");
        }
        if orders {
            reasons.push("待っている指値・逆指値を記録に残して注文にする仕組みがまだ無い");
        }
        if minutes {
            reasons.push("足の途中（1分ごと）の判断を見張りと注文にする仕組みがまだ無い");
        }
        let why = format!("{}ため", reasons.join("・"));
        return Err(Response::error(
            400,
            "STRATEGY_TRIAL_ONLY",
            &format!(
                "Strategy {id} 版{version} は {} を書いています。この文は試算だけで、合図の見張りと自動売買にはまだ結び付けられません（{why}）",
                trial_only.join("・")
            ),
        ));
    }
    // What the calls of a rule judged in the bar being made cannot tell is refused where the
    // Strategy is bound, not at every minute it is judged.
    if script.intrabar {
        let (_, trial) = crate::strategies::fx_compiled(&saved.script)
            .map_err(|found| Response::error(400, found.code, &found.message))?;
        if let Some(refused) = trial.intrabar_refusal() {
            return Err(Response::error(
                400,
                "STRATEGY_TRIAL_ONLY",
                &format!(
                    "Strategy {id} 版{version} は intrabar() を書いています。{}",
                    refused.message
                ),
            ));
        }
    }
    // A script that names no pair is bound to any pair; one that names a pair, to that pair
    // (or to the made-up pair, which any rules are run on: its values are invented).
    if let Some(asset) = script.asset.as_deref().filter(|asset| {
        pair != crate::fx_synthetic::PAIR && qrp_qql::fx::pair_of(asset) != Some(pair)
    }) {
        return Err(Response::error(
            400,
            "STRATEGY_OTHER_PAIR",
            &format!("Strategy {id} 版{version} は {asset} を売買します（{pair} ではありません）"),
        ));
    }
    Ok((
        Named {
            id: id.to_owned(),
            version,
        },
        lots,
    ))
}

/// The orders sent for a mark follow the lots (an add, a part closed: docs/spec/live.md §6),
/// but the way in is shut until the first of them has been seen through at the least quantity
/// (the user's condition, 2026-12-20).
fn refuse_lots_for_orders(id: &str, version: u32, lots: &[&str]) -> Result<(), Response> {
    if lots.is_empty() {
        return Ok(());
    }
    Err(Response::error(
        400,
        "STRATEGY_TRIAL_ONLY",
        &format!(
            "Strategy {id} 版{version} は {} を書いています。この文は試算と合図の見張りだけで、合図から注文を出す印にはまだ付けられません（{}）",
            lots.join("・"),
            if lots.contains(&qrp_strategy::fx_script::INTRABAR) {
                "足の途中の判断から注文を出す仕組みは、最小数量での見届けが済むまで入口を開けません。積み増しと部分決済も、見届けが済むまで入口を閉じています"
            } else {
                "積み増しと部分決済の注文は作りましたが、最小数量での見届けが済むまで入口を開けていません"
            }
        ),
    ))
}

/// New bars of `pair` came in: its signals, when on, look at them, as a job of the heavy kind.
/// `following` (the fetch of every minute, fx_follow.rs): a live job, before the Previews and
/// the batches, so that a call is not late for other work. Else (a period fetched by hand): a
/// batch job. Errors are written to the pair's calls (the screen shows them), not returned.
pub fn bars_arrived(data_root: &Path, previews: &Previews, pair: &str, following: bool) {
    look(
        data_root,
        previews,
        &Trigger::Bars { following },
        (pair, None),
        &|| crate::clock::now_millis() as i64,
    );
}

/// A bar of `pair` made from the live rates is finished: its signals, when on, look at the
/// bars the view holds and, after them, the finished live bars (the source's own bars are the
/// ones that count; the live ones stand in for the minutes not in yet). A live job of the
/// heavy kind. Nothing is ordered. `closing`: how the bar was finished, for the line `fx_path`
/// (the times from the rate that finished it to the calls written down).
pub fn live_bar(
    data_root: &Path,
    previews: &Previews,
    live: &crate::fx_live::FxLive,
    pair: &str,
    closing: Option<crate::fx_live::Closing>,
) {
    let now = || crate::clock::now_millis() as i64;
    look(
        data_root,
        previews,
        &Trigger::Live(live, closing),
        (pair, None),
        &now,
    );
    // The signals of other pairs that waited for this pair's bar only.
    for (waited, id) in waited_for(data_root, Some(pair)) {
        look(
            data_root,
            previews,
            &Trigger::Live(live, None),
            (&waited, Some(&id)),
            &now,
        );
    }
}

/// A minute no pair gets a bar of any more ([`crate::fx_live::FxLive::on_settled`]): the
/// signals that waited for a pair their rules read look again.
pub fn live_settled(data_root: &Path, previews: &Previews, live: &crate::fx_live::FxLive) {
    for (waited, id) in waited_for(data_root, None) {
        look(
            data_root,
            previews,
            &Trigger::Live(live, None),
            (&waited, Some(&id)),
            &|| crate::clock::now_millis() as i64,
        );
    }
}

/// One Strategy bound to one pair of one data root: the data root, the pair, the Strategy's id.
type Bound = (PathBuf, String, String);

fn bound(data_root: &Path, pair: &str, id: &str) -> Bound {
    (data_root.to_path_buf(), pair.to_owned(), id.to_owned())
}

/// The signals that left out live bars at their last look, because a pair their rules read by
/// name could still get a bar of those minutes: by the Strategy bound, the pairs waited for.
static WAITING: Mutex<BTreeMap<Bound, Vec<&'static str>>> = Mutex::new(BTreeMap::new());

/// The signals of `data_root` (the pair and the Strategy's id) that wait no more once
/// `finished` has finished a bar (`None`: once the minute is settled for every pair), taken
/// out of [`WAITING`].
fn waited_for(data_root: &Path, finished: Option<&str>) -> Vec<(String, String)> {
    let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut free = Vec::new();
    waiting.retain(|(root, pair, id), on| {
        if root != data_root {
            return true;
        }
        on.retain(|other| finished.is_some_and(|f| f != *other));
        if on.is_empty() {
            free.push((pair.clone(), id.clone()));
        }
        !on.is_empty()
    });
    free
}

/// How many judgements of bars that have just come run at once. Each reads the bars of its
/// pair (and of the pairs its rules read) anew, about 125 MB while it runs as measured on the
/// Mac (2026-11-30, the Service's RSS over the minute's wave), so every pair at once would be
/// more than a gigabyte; six leave the eleven pairs of a minute in two turns, not four.
const LIVE_JUDGEMENTS: usize = 6;

/// The live judgements running now ([`LIVE_JUDGEMENTS`] at most), and who waits for a turn.
static LIVE_TURNS: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

/// One turn among the live judgements, held until dropped.
struct LiveTurn;

impl LiveTurn {
    fn take() -> LiveTurn {
        let (running, freed) = &LIVE_TURNS;
        let mut running = running.lock().unwrap_or_else(|e| e.into_inner());
        while *running >= LIVE_JUDGEMENTS {
            running = freed.wait(running).unwrap_or_else(|e| e.into_inner());
        }
        *running += 1;
        LiveTurn
    }
}

impl Drop for LiveTurn {
    fn drop(&mut self) {
        let (running, freed) = &LIVE_TURNS;
        *running.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        freed.notify_one();
    }
}

/// What made the signals look at the bars.
enum Trigger<'a> {
    /// The signal turned on at the screen: an interactive job.
    Button,
    /// New bars of the source came in. `following` (the fetch of every minute): a live job,
    /// else a batch job.
    Bars { following: bool },
    /// A bar made from the live rates is finished (and how, for the line `fx_path`): a live
    /// job, the finished live bars after the ones the view holds.
    Live(&'a crate::fx_live::FxLive, Option<crate::fx_live::Closing>),
}

/// Looks at the bars of `pair` with each Strategy bound to it whose signals are on (`only`:
/// with that one alone), one after another, each apart from the others ([`look_one`]).
fn look(
    data_root: &Path,
    previews: &Previews,
    why: &Trigger,
    (pair, only): (&str, Option<&str>),
    now: &dyn Fn() -> i64,
) {
    let_go_of_an_idle_view(crate::clock::now_millis() as i64);
    let Ok(watch) = read_watch(data_root) else {
        return;
    };
    for binding in watch.bindings(pair) {
        if binding.signal && only.is_none_or(|id| id == binding.strategy.id) {
            // One Strategy's judgement that panics (an expression the evaluator does not
            // hold) stops that Strategy's look, not the others bound to the pair, and not
            // the thread the bars came on: it is written to the log, the next bars look
            // again.
            let looked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                look_one(data_root, previews, why, pair, binding, now);
            }));
            if let Err(panic) = looked {
                crate::fx_view::fx_log(
                    data_root,
                    json!({
                        "event": "fx_signals_panic",
                        "pair": pair,
                        "strategy": binding.strategy.id,
                        "panic": panic_words(panic.as_ref()),
                    }),
                );
                note_panic(data_root, pair, binding, now());
            }
        }
    }
}

/// The error a binding shows when its judgement panicked, as one that failed shows its own
/// ([`Calls::error`]): the screen tells the person, and the calls written down stay as they
/// are (no exit comes of a judgement that did not finish: what holds the position meanwhile
/// is the stop at the broker). The panic's words are in the log, not here.
pub(crate) fn panic_error() -> Value {
    json!({"code": "SIGNALS_INTERNAL",
        "message": "判断の途中で内部のエラーが起きました。次の足でもう一度判断します(ログの signals_panic に記録)"})
}

fn note_panic(data_root: &Path, pair: &str, binding: &Binding, now: i64) {
    let id = binding.strategy.id.as_str();
    let _writing = Record::of(data_root, pair, id);
    let Ok(mut kept) = read_calls(data_root, pair, id) else {
        return;
    };
    kept.checked = Some(now);
    kept.error = Some(panic_error());
    if let Err(error) = write_looked(data_root, pair, id, &kept) {
        eprintln!(
            "fx signals of {pair} ({id}): {}",
            String::from_utf8_lossy(&error.body)
        );
    }
}

/// What a panic said (a message, or that it was not one).
pub(crate) fn panic_words(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "a panic without a message".into())
}

/// The data root and the id of the Strategy whose judgement panics (a test's way to make one,
/// so that the rest of what a look does is seen to go on; other tests' data roots are not
/// touched).
#[cfg(test)]
pub(crate) static PANIC_FOR: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// Whether the judgement of the Strategy `id` of `data_root` is the one a test made panic.
#[cfg(test)]
pub(crate) fn panics_here(data_root: &Path, id: &str) -> bool {
    PANIC_FOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|(root, of)| root == data_root && of == id)
}

/// Held by the tests that set [`PANIC_FOR`] and the panic hook, one at a time.
#[cfg(test)]
pub(crate) static PANIC_TEST: Mutex<()> = Mutex::new(());

/// Looks at the bars of `pair` with the Strategy of `binding` (bound to it, its signals on)
/// and writes down the calls not seen before, in that Strategy's own record. The bars are
/// judged as a job of the priority of `why` (the `let` columns run over
/// every bar the view holds): a heavy one, but for the bars that have just come (a live job),
/// which take a turn among themselves instead ([`LIVE_JUDGEMENTS`]). Judged without [`WRITING`]; what is written is checked against the binding
/// read again under it, so a change made meanwhile wins. `now` is read once the bars are
/// judged: the time a new call is written down.
fn look_one(
    data_root: &Path,
    previews: &Previews,
    why: &Trigger,
    pair: &str,
    binding: &Binding,
    now: &dyn Fn() -> i64,
) {
    let (priority, trigger, live, closing) = match *why {
        Trigger::Button => (Priority::Interactive, "button", None, None),
        Trigger::Bars { following: true } => (Priority::Live, "bars", None, None),
        Trigger::Bars { following: false } => (Priority::Batch, "bars", None, None),
        Trigger::Live(live, closing) => (Priority::Live, "live", Some(live), closing),
    };
    let looked = now();
    let reading = Instant::now();
    let id = binding.strategy.id.as_str();
    let Some(since) = binding.since else {
        return;
    };
    // The last call written down for this Strategy that is not a lot added or a part closed
    // (the entry of the trade held, or the close that ended the last): the bars are judged on
    // from it.
    let last = read_calls(data_root, pair, id).ok().and_then(|kept| {
        let written: Vec<qrp_qql::fx_trial::Call> = kept
            .calls
            .iter()
            .filter(|r| r.strategy == binding.strategy && r.qty.is_none())
            .filter_map(|r| {
                qrp_qql::fx_trial::Call::recorded(
                    r.entry,
                    &r.side,
                    r.decided * MICROS_PER_MS,
                    r.filled.map(|t| t * MICROS_PER_MS),
                    r.price,
                    r.reason.as_deref(),
                )
            })
            .collect();
        qrp_qql::fx_trial::resume_point(&written).cloned()
    });
    // Reading the binding and the calls written down, before the judgement.
    let before_ms = reading.elapsed().as_millis() as u64;
    let started = Instant::now();
    let mut turn = (looked, looked);
    let mut hole: Option<HoleNote> = None;
    let mut unchanged = (0usize, 0usize);
    let mut waiting_for_round = false;
    // A judgement for a bar that has just come (a live job) does not stand in the line of the
    // heavy jobs, where three trials at once held it behind them: it takes its turn among the
    // live judgements alone ([`LIVE_JUDGEMENTS`] at once), and then a room as a light job.
    let gate = (priority == Priority::Live).then(LiveTurn::take);
    let gate_ms = started.elapsed().as_millis() as u64;
    let weight = if gate.is_some() {
        Weight::Light
    } else {
        Weight::Heavy
    };
    let judged = previews.run(priority, weight, |job| {
        turn.0 = now();
        let mut tail = (0, 0);
        let mut waits = Vec::new();
        let mut stages = Stages::default();
        let judging = Instant::now();
        let judged = judge(
            data_root,
            &binding.strategy,
            since,
            pair,
            (live, looked),
            last.as_ref(),
            (&mut tail, &mut waits, &mut stages),
        );
        stages.judge_us = judging.elapsed().as_micros() as u64;
        hole = stages.hole;
        unchanged = (stages.unchanged_dropped, stages.unchanged_end);
        waiting_for_round = stages.waiting_for_round;
        let (calls, pending, last_bar, complete) = match &judged {
            Ok(found) => (
                found.calls.len(),
                found.calls.iter().filter(|c| c.filled.is_none()).count(),
                found.last_bar.map(|(t, _)| t / MICROS_PER_MS),
                found.last_bar.map(|(_, complete)| complete),
            ),
            Err(_) => (0, 0, None, None),
        };
        crate::fx_view::fx_log(
            data_root,
            crate::features::job_line(
                "fx_signals",
                started,
                judged.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
                json!({
                    "pair": pair, "trigger": trigger,
                    "before_ms": before_ms, "gate_ms": gate_ms,
                    "strategy": format!("{}/{}", binding.strategy.id, binding.strategy.version),
                    "since": since, "calls_found": calls, "waiting_next_bar": pending,
                    "resumed_from": last.as_ref().map(|c| c.decided / MICROS_PER_MS),
                    "last_bar": last_bar, "last_bar_complete": complete,
                    "tail_bars": tail.0, "tail_gaps": tail.1,
                    "hole": stages.hole.map(|hole| hole.json()),
                    "unchanged_dropped": stages.unchanged_dropped,
                    "unchanged_end": stages.unchanged_end,
                    "unofficial_dropped": stages.unofficial_dropped,
                    "waiting_for_round": stages.waiting_for_round,
                    "waiting_for": waits,
                    "frame_bars": stages.spent.bars,
                    "kept_bars_bytes": qrp_data::fx_bars_kept_bytes(),
                    "carried_bytes": carried_bytes(),
                    "stages_ms": stages.json(),
                }),
            ),
        );
        turn.1 = now();
        if live.is_some() {
            let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            let key = bound(data_root, pair, id);
            if waits.is_empty() {
                waiting.remove(&key);
            } else {
                waiting.insert(key, waits);
            }
        }
        judged
    });
    drop(gate);
    // The live bars begin after a hole the history is to fill: what was judged is the view's
    // bars alone (as a look of the history is), so nothing is armed or handed to the orders'
    // worker from it.
    let live = live.filter(|_| hole.is_none_or(|hole| hole.gave_up) && !waiting_for_round);
    let (began, judged_at) = turn;
    let stamp = now;
    let now = now();
    let _writing = Record::of(data_root, pair, id);
    // Unbound, turned off or changed while it was judged: what was judged is not written.
    let bound_now = read_watch(data_root)
        .ok()
        .and_then(|w| w.binding(pair, id).cloned())
        .filter(|b| b.signal && b.strategy == binding.strategy && b.since == Some(since));
    let still = bound_now.is_some();
    // The mark as it is now, not as it was before the bars were judged: one taken off or
    // changed meanwhile is not ordered for with what it was.
    let auto_now = bound_now.and_then(|b| b.auto);
    if !still {
        crate::fx_view::fx_log(
            data_root,
            json!({"event": "fx_signals_dropped", "pair": pair, "strategy": id,
                "trigger": trigger,
                "why": "the binding changed while the bars were judged"}),
        );
        return;
    }
    let Ok(mut kept) = read_calls(data_root, pair, id) else {
        return;
    };
    kept.checked = Some(now);
    let mut line = json!({"event": "fx_signals_written", "pair": pair, "strategy": id,
        "trigger": trigger, "checked": now});
    match judged {
        Ok(found) => {
            kept.error = None;
            kept.last_bar = found.last_bar.map(|(t, _)| t / MICROS_PER_MS);
            let written = merge(&mut kept, &binding.strategy, &found.calls, since, now);
            // The levels a rate is looked at against until the next bar: only of a judgement
            // that read the live bars (one of the view alone is minutes behind the rates).
            if live.is_some() {
                arm(data_root, pair, &binding.strategy, since, found.held);
            }
            if let Some(live) = live {
                slippage(data_root, pair, live, &written, now);
            }
            // A marked binding: the calls new here are handed to the orders' worker (nothing
            // is asked of the broker on this thread). Only of a judgement of the live bars.
            if let (Some(auto), Some(_)) = (&auto_now, live) {
                let last = found.last_bar.map_or(0, |(t, _)| t / MICROS_PER_MS);
                let (mut held_back, mut held_back_flat) = (0, 0);
                // The rates have not moved for a while (the source repeats its last rate, or has
                // stopped), or the bars given include a run that was left out (the rates after it
                // are to be read against the history, which has not come over it yet): an entry
                // decided then is not handed over either.
                let flat = unchanged.1 >= crate::fx_live::FLAT_HOLD_FROM || unchanged.0 > 0;
                for fresh in &written.fresh {
                    // Judged across a hole the history did not fill (the wait for it ended):
                    // an exit is handed over as before, an entry is not (it was decided from
                    // bars that do not follow one another).
                    if hole.is_some() && fresh.entry {
                        held_back += 1;
                        continue;
                    }
                    if flat && fresh.entry {
                        held_back_flat += 1;
                        continue;
                    }
                    let waits = found
                        .waiting
                        .filter(|w| fresh.entry && fresh.filled.is_none() && w.side == fresh.side);
                    crate::fx_orders::auto::signalled(
                        data_root,
                        auto,
                        crate::fx_orders::auto::Signal {
                            pair: pair.to_owned(),
                            strategy: (binding.strategy.id.clone(), binding.strategy.version),
                            entry: fresh.entry,
                            side: fresh.side.clone(),
                            decided: fresh.decided,
                            bar_ms: (fresh.decided - last).max(60_000),
                            stop: waits.and_then(|w| w.stop),
                            take: waits.and_then(|w| w.take),
                            waiting: waits.is_some(),
                            qty: fresh.qty,
                            reason: fresh.reason.clone(),
                        },
                    );
                }
                if held_back > 0 {
                    line["entries_held_back_for_a_hole"] = json!(held_back);
                }
                if held_back_flat > 0 {
                    line["entries_held_back_for_unchanged_rates"] = json!(held_back_flat);
                }
            } else if binding.auto.is_some() && live.is_some() && !written.fresh.is_empty() {
                // The mark was taken off while the bars were judged: nothing new is ordered
                // for, and the worker looks at what the binding still holds (its exit).
                crate::fx_orders::auto::nudge();
            }
            line["new_calls"] = json!(written.new);
            line["fills_added"] = json!(written.filled);
            // From the end of the bar judged to the time written down, for the calls new here.
            line["decided_to_recorded_ms"] =
                json!({"min": written.delays.iter().min(), "max": written.delays.iter().max()});
            if let Some(last) = kept.last_bar {
                line["last_bar"] = json!(last);
                line["now_minus_last_bar_ms"] = json!(now - last);
            }
            line["kept_calls"] = json!(kept.calls.len());
        }
        Err(error) => {
            line["error"] = json!(error.code);
            kept.error = Some(json!({"code": error.code, "message": error.message}));
        }
    }
    let new_calls = line["new_calls"].clone();
    crate::fx_view::fx_log(data_root, line);
    if let Err(error) = write_looked(data_root, pair, id, &kept) {
        eprintln!(
            "fx signals of {pair} ({id}): {}",
            String::from_utf8_lossy(&error.body)
        );
    }
    // The path of this bar, from the rate that finished it to the calls written down: one
    // line, the times in UTC ms in the order they came.
    if let Some(closing) = closing {
        let written = stamp();
        crate::fx_view::fx_log(
            data_root,
            json!({
                "event": "fx_path", "kind": "signal", "id": format!("{pair}:{}", closing.bar),
                "pair": pair, "strategy": id, "bar": closing.bar,
                "rate_t": closing.rate.map(|(t, _)| t),
                "provider_sent": closing.rate.and_then(|(_, sent)| sent),
                "bar_finished": closing.finished,
                "looked": looked, "job_began": began, "judged": judged_at,
                "recorded": now, "written": written,
                "new_calls": new_calls,
                "rate_to_written_ms": closing.rate.map(|(t, _)| written - t),
            }),
        );
    }
}

/// A position the signals of one Strategy of a pair hold, as the last judgement of the live
/// bars left it: of which version, bound since when, and the prices a rate reaching them ends it at.
struct Armed {
    strategy: Named,
    since: i64,
    held: qrp_qql::fx_trial::Held,
}

/// By the Strategy bound: what every rate of its pair is looked at against ([`rate`]). One
/// for each Strategy of a pair at most; a judgement that finds no position held, or none with
/// a stop or a take-profit a rate can reach, takes that Strategy's out.
static ARMED: Mutex<BTreeMap<Bound, Armed>> = Mutex::new(BTreeMap::new());

fn arm(
    data_root: &Path,
    pair: &str,
    strategy: &Named,
    since: i64,
    held: Option<qrp_qql::fx_trial::Held>,
) {
    let key = bound(data_root, pair, &strategy.id);
    let mut armed = ARMED.lock().unwrap_or_else(|e| e.into_inner());
    match held.filter(|h| h.stop.is_some() || h.take.is_some()) {
        Some(held) => {
            armed.insert(
                key,
                Armed {
                    strategy: strategy.clone(),
                    since,
                    held,
                },
            );
        }
        None => {
            armed.remove(&key);
        }
    }
}

/// A rate of `pair` came (`at`: its own time, UTC ms): when a position the signals of one of
/// its Strategies hold has a stop or a take-profit the rate reaches, the exit is written down now, not at the end of
/// the minute (the user 2026-12-01). It is the call
/// the bars give once the bar the rate is in is there (the same Strategy, side and time
/// decided), so the judgement of that bar finds it written and adds nothing. Looking is a
/// comparison under one lock; the writing is on a thread of its own. Nothing is ordered.
pub fn rate(data_root: &Path, pair: &str, (bid, ask): (f64, f64), at: i64) {
    let reached: Vec<(Armed, qrp_qql::fx_trial::Call)> = {
        let mut armed = ARMED.lock().unwrap_or_else(|e| e.into_inner());
        let hit: Vec<(Bound, qrp_qql::fx_trial::Call)> = armed
            .range(bound(data_root, pair, "")..)
            .take_while(|((root, of, _), _)| root == data_root && of == pair)
            .filter_map(|(key, a)| {
                let call = a.held.reached(bid, ask, at * MICROS_PER_MS)?;
                Some((key.clone(), call))
            })
            .collect();
        // Once: the next judgement of the bars arms it again if a position is held.
        hit.into_iter()
            .filter_map(|(key, call)| Some((armed.remove(&key)?, call)))
            .collect()
    };
    for (reached, call) in reached {
        let (data_root, pair) = (data_root.to_path_buf(), pair.to_owned());
        std::thread::spawn(move || {
            reached_by_rate(&data_root, &pair, &reached, &call, at, &|| {
                crate::clock::now_millis() as i64
            })
        });
    }
}

/// Writes down the exit `call` a rate reached, if the pair is still bound as when it was
/// armed and its record still holds the position (the last call of the Strategy is an entry
/// that was filled).
fn reached_by_rate(
    data_root: &Path,
    pair: &str,
    armed: &Armed,
    call: &qrp_qql::fx_trial::Call,
    rate_at: i64,
    now: &dyn Fn() -> i64,
) {
    let id = armed.strategy.id.as_str();
    let _writing = Record::of(data_root, pair, id);
    let dropped = |why: &str| {
        crate::fx_view::fx_log(
            data_root,
            json!({"event": "fx_rate_exit_dropped", "pair": pair, "strategy": id, "why": why}),
        );
    };
    let still = read_watch(data_root).ok().is_some_and(|w| {
        w.binding(pair, id).is_some_and(|b| {
            b.signal && b.strategy == armed.strategy && b.since == Some(armed.since)
        })
    });
    if !still {
        return dropped("the binding changed");
    }
    let Ok(mut kept) = read_calls(data_root, pair, id) else {
        return;
    };
    let holds = kept
        .calls
        .iter()
        .rfind(|r| r.strategy == armed.strategy)
        .is_some_and(|r| r.entry && r.filled.is_some() && r.side == call.side);
    if !holds {
        return dropped("the record holds no position of that side");
    }
    let recorded = now();
    let written = merge(
        &mut kept,
        &armed.strategy,
        std::slice::from_ref(call),
        armed.since,
        recorded,
    );
    if written.new == 0 {
        return dropped("the call was written down already");
    }
    if let Err(error) = write(&calls_path(data_root, pair, id), &kept) {
        eprintln!(
            "fx signals of {pair} ({id}): {}",
            String::from_utf8_lossy(&error.body)
        );
        return;
    }
    // The record moved on: the orders' worker closes what a marked binding holds.
    crate::fx_orders::auto::nudge();
    // The times only (qql.md 2.9c): no price.
    crate::fx_view::fx_log(
        data_root,
        json!({"event": "fx_rate_exit", "pair": pair,
            "strategy": format!("{}/{}", armed.strategy.id, armed.strategy.version),
            "side": call.side, "reason": call.reason,
            "rate_t": rate_at, "decided": call.decided / MICROS_PER_MS,
            "recorded": recorded, "rate_to_recorded_ms": recorded - rate_at}),
    );
}

/// Where the time of one judgement went, in microseconds (written in ms to the log).
#[derive(Default)]
struct Stages {
    /// Reading the Strategy and checking its rules.
    query_us: u64,
    /// Opening the view, or finding that the one kept is still the published one.
    view_us: u64,
    /// Whether the view was the one kept from a judgement before ([`VIEW`]).
    view_kept: bool,
    /// The whole judgement, what it held let go of too: what the stages below leave of it
    /// went to the last bar's minutes and to letting go.
    judge_us: u64,
    /// Finding the last minute the view holds, and reading the live bars after it.
    tail_us: u64,
    spent: qrp_qql::fx_trial::Spent,
    /// The bytes of the states kept for the binding's next judgement ([`CARRIED`]).
    carried_bytes: usize,
    /// The live bars begin after a hole of the bars the view holds ([`hole_note`]).
    hole: Option<HoleNote>,
    /// Bars of the pair left out because the rates did not move ([`crate::fx_live::Tail`]), and
    /// how long the unchanged run the bars end with is.
    unchanged_dropped: usize,
    unchanged_end: usize,
    /// How many live bars were left out because the source has none for their minute.
    unofficial_dropped: usize,
    /// The live bars were not read: the rates stand still and no round has answered since the
    /// Service started.
    waiting_for_round: bool,
}

/// A hole between the last bar the view holds and the first live bar: the minutes the market
/// was open in it, how long it has been seen, and whether the wait for the history to fill it
/// is over (then the live bars are joined as they are).
#[derive(Clone, Copy, Debug, PartialEq)]
struct HoleNote {
    minutes: i64,
    waited_ms: i64,
    gave_up: bool,
}

impl HoleNote {
    fn json(&self) -> Value {
        json!({"minutes": self.minutes, "waited_ms": self.waited_ms, "gave_up": self.gave_up})
    }
}

/// The least open minutes between the view's last bar and the first live bar that make a
/// hole: twice the frame of the rules, and 30 minutes at least.
fn hole_minutes_from(frame_minutes: i64) -> i64 {
    (2 * frame_minutes).max(30)
}

/// The minutes the market of `pair` was open from the minute after `held` (the last bar the
/// view holds, UTC ms) to `first` (the first live bar's minute, UTC ms): a weekend is not one.
fn open_minutes_between(data_root: &Path, pair: &str, held: i64, first: i64) -> i64 {
    const MINUTE: i64 = 60_000;
    let weekends = crate::fx_live::pair_keeps_weekends(data_root, pair);
    // A minute at a time (the live bars are at most [`crate::fx_live::TAIL_DAYS`] days long).
    (held + MINUTE..first)
        .step_by(MINUTE as usize)
        .filter(|at| !(weekends && crate::fx_live::closed_for_the_weekend(*at)))
        .count() as i64
}

/// The holes first seen: (data root, pair, Strategy) and the time (UTC ms of the process's
/// clock) the live bars of the binding were first found after one. Nothing is written.
static HOLES: Mutex<Vec<(PathBuf, String, String, i64)>> = Mutex::new(Vec::new());

/// What to do with the live bars of a binding that begin `minutes` of open market after the
/// last bar the view holds (旧Issue 1887): they are not joined to the view's bars while the
/// history that fills the hole may still come, because a call judged across it is not the
/// call the whole bars give. The wait ends when a round of the pair's history fetch has ended
/// since the hole was first seen (it is still there: the history has nothing for it, as on a
/// holiday), when that round is overdue, and at once for a pair that is not followed (no
/// history comes). `None`: no hole to wait for.
fn hole_note(
    data_root: &Path,
    pair: &str,
    id: &str,
    minutes: Option<i64>,
    now_ms: i64,
) -> Option<HoleNote> {
    let mut seen = HOLES.lock().unwrap_or_else(|e| e.into_inner());
    let at = |(root, p, i, _): &(PathBuf, String, String, i64)| {
        root == data_root && p == pair && i == id
    };
    let Some(minutes) = minutes else {
        seen.retain(|entry| !at(entry));
        return None;
    };
    let Some((every, ended)) = crate::fx_follow::round_state(data_root, pair) else {
        // No history comes for the pair: nothing to wait for.
        return None;
    };
    let first = match seen.iter().find(|entry| at(entry)) {
        Some(entry) => entry.3,
        None => {
            seen.push((data_root.to_owned(), pair.to_owned(), id.to_owned(), now_ms));
            now_ms
        }
    };
    let waited_ms = now_ms - first;
    // A round ended after the hole was first seen, or none ended in the time a round is
    // owed (every `every` minutes, and the time its batches take).
    let gave_up = ended.is_some_and(|ended| ended > first)
        || waited_ms > every as i64 * 60_000 + HISTORY_ROUND_MS;
    Some(HoleNote {
        minutes,
        waited_ms,
        gave_up,
    })
}

/// How long a round of the history fetch may take beyond its minute, for the wait on a hole.
const HISTORY_ROUND_MS: i64 = 120_000;

impl Stages {
    fn json(&self) -> Value {
        let ms = |us: u64| (us as f64 / 100.0).round() / 10.0;
        json!({
            "query": ms(self.query_us), "view": ms(self.view_us), "view_kept": self.view_kept,
            "tail": ms(self.tail_us), "judge": ms(self.judge_us),
            "bars": ms(self.spent.bars_us), "columns": ms(self.spent.columns_us),
            "rules": ms(self.spent.rules_us), "carried_bytes": self.carried_bytes,
        })
    }
}

/// The rules of each Strategy bound to a pair as last compiled for its signals, by the
/// Strategy bound: the query (it names the version, the pair and from when) and what it
/// compiled to. A saved version is never written again (strategy.md), so the same query
/// compiles to the same rules every minute: read and compiled once, not at every bar (a sixth
/// of a judgement's time as measured 2026-11-30). A Strategy bound anew takes the place of
/// what was kept for it, and what was kept for one no longer bound is let go of, so there is
/// one for each binding of one data root at most ([`BINDINGS`] a pair, 14 pairs).
static COMPILED: Mutex<BTreeMap<Bound, Compiled>> = Mutex::new(BTreeMap::new());

type Compiled = (Value, Arc<qrp_qql::fx_trial::FxTrial>);

fn compiled(
    data_root: &Path,
    pair: &str,
    query: &Value,
) -> Result<Arc<qrp_qql::fx_trial::FxTrial>, qrp_qql::QqlError> {
    let id = query["strategy"]["id"].as_str().unwrap_or_default();
    let key = bound(data_root, pair, id);
    let kept = || COMPILED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, trial)) = kept().get(&key).filter(|(of, _)| of == query) {
        return Ok(trial.clone());
    }
    let trial = Arc::new(crate::qql::fx_trial_query(data_root, query)?);
    let mut kept = kept();
    // One Service has one data root (and the made-up pair's place under it): what was kept
    // for another is not read again.
    kept.retain(|(root, _, _), _| crate::fx_synthetic::of_one_service(root, data_root));
    kept.insert(key, (query.clone(), trial.clone()));
    Ok(trial)
}

/// What the functions since a start (`wilder_mean`, a swing, …) of each binding's rules were
/// at the first bar its last judgement worked out, by the Strategy bound, with the query
/// they are of: the next judgement goes on from them instead of following every bar of the
/// years held again (`qrp_dsl::evaluate_frames_carried`; the cells are the same bit for
/// bit, and a state whose bars have changed since is not used). In memory only: after a
/// restart the first judgement follows every bar once. One for each binding of one data
/// root at most, each no more than [`CARRIED_BYTES`], all of them together no more than
/// [`CARRIED_TOTAL_BYTES`]: when a binding finds no room left, what was kept for the
/// bindings judged longest ago is let go of (those no longer bound go first that way).
static CARRIED: Mutex<BTreeMap<Bound, KeptCarried>> = Mutex::new(BTreeMap::new());

struct KeptCarried {
    query: Value,
    carried: qrp_dsl::Carried,
    /// When a judgement last put it back (the Service's clock, ms).
    used: i64,
}

/// The most one binding's states hold: the cells of the functions' inputs before the bar
/// the states are of, 9 bytes a bar and input (three inputs over 70,000 bars).
const CARRIED_BYTES: usize = 2 << 20;

/// The most the states of every binding hold together.
const CARRIED_TOTAL_BYTES: usize = 32 << 20;

/// The states kept for `key` when they are of `query` (taken out; nothing kept otherwise),
/// and the bytes they may hold from now on ([`CARRIED_BYTES`]), room made for them among
/// the others' within [`CARRIED_TOTAL_BYTES`].
fn carried_of(key: &Bound, query: &Value) -> (qrp_dsl::Carried, usize) {
    let mut kept = CARRIED.lock().unwrap_or_else(|e| e.into_inner());
    // One Service has one data root (and the made-up pair's place under it): what was kept
    // for another is not read again.
    kept.retain(|(root, _, _), _| crate::fx_synthetic::of_one_service(root, &key.0));
    let own = kept
        .remove(key)
        .filter(|own| own.query == *query)
        .map(|own| own.carried);
    let others = |kept: &BTreeMap<Bound, KeptCarried>| -> usize {
        kept.values().map(|other| other.carried.bytes()).sum()
    };
    while others(&kept) + CARRIED_BYTES > CARRIED_TOTAL_BYTES {
        let Some(oldest) = kept
            .iter()
            .min_by_key(|(_, other)| other.used)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        kept.remove(&oldest);
    }
    (
        own.unwrap_or_else(|| qrp_dsl::Carried::new(CARRIED_BYTES)),
        CARRIED_BYTES,
    )
}

fn keep_carried(key: Bound, query: Value, carried: qrp_dsl::Carried) {
    if carried.bytes() > 0 {
        let used = crate::clock::now_millis() as i64;
        CARRIED.lock().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            KeptCarried {
                query,
                carried,
                used,
            },
        );
    }
}

/// The bytes the states of every binding hold ([`CARRIED`]).
fn carried_bytes() -> usize {
    CARRIED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .map(|kept| kept.carried.bytes())
        .sum()
}

/// The view the signals of a data root last judged by, kept open between the judgements:
/// opening one anew for every pair at every bar was a fifth of a judgement's time and more
/// (38 ms the median, 235 ms the 99th percentile, as measured on the Mac 2026-12-04). It is
/// read again only while it is the published one ([`qrp_data::DataPlane::current_number`]),
/// so a judgement reads the view it would have opened. [`VIEWS_KEPT`] views at most, one of
/// the Service's data root and one of the made-up pair's place under it (the signals of the
/// two look in turn, and neither opens its view again for the other's sake), and what a
/// view holds in memory is its manifest (the bars are mapped files); let go of once no
/// signal has looked for [`VIEW_IDLE_MS`], so that the files of a view long replaced are not
/// kept on disk for it.
static VIEW: Mutex<Vec<KeptView>> = Mutex::new(Vec::new());

/// The most views [`VIEW`] keeps.
const VIEWS_KEPT: usize = 2;

struct KeptView {
    data_root: PathBuf,
    view: Arc<qrp_data::View>,
    /// When a judgement last read it (the Service's clock, ms).
    read: i64,
}

/// How long a view of [`VIEW`] is kept after the last judgement that read it.
const VIEW_IDLE_MS: i64 = 180_000;

/// The published view of `data_root`, and whether it was the one kept.
fn view_of(data_root: &Path, now: i64) -> Result<(Arc<qrp_data::View>, bool), qrp_data::Error> {
    let plane = qrp_data::DataPlane::new(data_root);
    let number = plane.current_number()?;
    let mut kept = VIEW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(kept) = kept
        .iter_mut()
        .find(|k| k.data_root == data_root && k.view.number() == number && number > 0)
    {
        kept.read = now;
        return Ok((kept.view.clone(), true));
    }
    // Opened under the lock: the pairs of one minute open it once, not each its own.
    let view = Arc::new(plane.open_view()?);
    // In place of the one kept of this data root; of another Service's, nothing is kept on.
    kept.retain(|k| {
        k.data_root != data_root && crate::fx_synthetic::of_one_service(&k.data_root, data_root)
    });
    kept.truncate(VIEWS_KEPT - 1);
    kept.push(KeptView {
        data_root: data_root.to_path_buf(),
        view: view.clone(),
        read: now,
    });
    Ok((view, false))
}

/// A fetch has published a new view: the view kept for the signals is opened again now, on
/// the fetch's thread, so that the next judgement of a bar that has just come does not open
/// it (41 ms the median on the Mac, 2026-12-07, with the other pairs of the minute waiting
/// for it: the pairs are fetched one after another, each publishing a view, and the last
/// ones were followed by no judgement that would open theirs). Only while a view is kept
/// (a signal has looked lately): nothing is held open for a Service whose signals are off.
/// Whether it opened one.
pub fn view_published(data_root: &Path) -> bool {
    let read = VIEW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|kept| kept.data_root == data_root)
        .map(|kept| kept.read);
    match read {
        // As read as it was: opening ahead is not a judgement's reading, and an idle view
        // is still let go of.
        Some(read) => view_of(data_root, read).is_ok_and(|(_, kept)| !kept),
        None => false,
    }
}

/// Lets go of the views kept that no judgement has read for [`VIEW_IDLE_MS`].
fn let_go_of_an_idle_view(now: i64) {
    VIEW.lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|k| now - k.read <= VIEW_IDLE_MS);
}

/// The trial the signals of `pair` bound to `strategy` since `since` are judged by.
fn query_of(strategy: &Named, since: i64, pair: &str) -> Value {
    json!({
        "kind": "fx_trial",
        "strategy": {"id": strategy.id, "version": strategy.version},
        // The pair bound: the script's own, or the one a script that names no pair is run on.
        "asset": qrp_qql::fx::asset_of(pair),
        "from": crate::fx_view::jst_minute(since), "to": "9999-01-01",
        "slippage_bps": 0,
    })
}

/// At the Service's start: what the first judgement of each Strategy whose signals are on would
/// make and keep is made beforehand (the rules compiled, the view opened, the bars of its
/// frames made of every minute held), one at a time, as a batch job. Without it the first
/// bar after a start was judged half a second late, every pair at once (549 ms the bars of
/// five pairs at 00:34 on 2026-12-05, 2 ms after). Nothing is judged or written but one
/// line of the log; a pair that cannot be read is left to its first judgement, which says
/// why. The pairs read (once for each Strategy), with how many bars of the frame.
pub fn read_ahead(data_root: &Path, previews: &Previews) -> Vec<(String, usize)> {
    let Ok(watch) = read_watch(data_root) else {
        return Vec::new();
    };
    let started = Instant::now();
    let mut read = Vec::new();
    let bindings = watch
        .pairs
        .iter()
        .flat_map(|(pair, bindings)| bindings.iter().map(move |binding| (pair, binding)));
    for (pair, binding) in bindings {
        let (true, Some(since)) = (binding.signal, binding.since) else {
            continue;
        };
        let bars = previews.run(Priority::Batch, Weight::Light, |_| {
            let trial =
                compiled(data_root, pair, &query_of(&binding.strategy, since, pair)).ok()?;
            let (view, _) = view_of(data_root, crate::clock::now_millis() as i64).ok()?;
            qrp_qql::fx_trial::read_ahead(&view, &trial).ok()
        });
        if let Some(bars) = bars {
            read.push((pair.clone(), bars));
        }
    }
    if !read.is_empty() {
        crate::fx_view::fx_log(
            data_root,
            json!({
                "event": "fx_signals_read_ahead", "pairs": read.len(),
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "kept_bars_bytes": qrp_data::fx_bars_kept_bytes(),
            }),
        );
    }
    read
}

/// `tail`: the live bars read after the view's (how many, and how many of them may lack
/// rates), when `live` is given. `stages`: where the time went, as far as it got.
///
/// Rules that read other pairs by name (`eurusd.close`) get those pairs' live bars too, and
/// no minute of any pair is read past the last one none of the pairs read gets a bar of any
/// more ([`crate::fx_live::FxLive::settled_through`]; without `live`, the last minute the
/// view holds of each, as of `now_ms`): a bar of the pair traded is judged once the bars of
/// the same time it reads are there, as a view that holds them all and nothing later would
/// judge it. `waits`: the pairs read whose bar the newest live bar of `pair` was left out for.
fn judge(
    data_root: &Path,
    strategy: &Named,
    since: i64,
    pair: &str,
    (live, now_ms): (Option<&crate::fx_live::FxLive>, i64),
    last: Option<&qrp_qql::fx_trial::Call>,
    (tail, waits, stages): (&mut (usize, usize), &mut Vec<&'static str>, &mut Stages),
) -> Result<qrp_qql::fx_trial::Calls, qrp_qql::QqlError> {
    #[cfg(test)]
    if panics_here(data_root, strategy.id.as_str()) {
        panic!("injected panic in the judgement of {}", strategy.id);
    }
    let began = Instant::now();
    let us = |from: Instant| from.elapsed().as_micros() as u64;
    let query = query_of(strategy, since, pair);
    let trial = compiled(data_root, pair, &query)?;
    stages.query_us = us(began);
    // How far the rounds have asked the source for its bars, read before the view is opened (so
    // that the view holds what they stored): the live bars before it that the source has no
    // bar for are not its (qql.md 2.9b).
    let final_through = |of: &str| crate::fx_follow::round_through(data_root, of);
    let finals: Vec<(String, Option<i64>)> = std::iter::once(pair)
        .chain(trial.pairs_read())
        .map(|of| (of.to_owned(), final_through(of)))
        .collect();
    let opening = Instant::now();
    let (view, kept) = view_of(data_root, crate::clock::now_millis() as i64)
        .map_err(|e| qrp_qql::QqlError::new("DATA_PLANE_UNAVAILABLE", e.to_string()))?;
    let view = &*view;
    stages.view_us = us(opening);
    stages.view_kept = kept;
    let mut resumed = |tails: &qrp_qql::fx_trial::Tails<'_>| {
        // The states of the judgement before of this binding, taken out while it judges
        // (no judgement waits for another's) and put back with what this one kept.
        let key = bound(
            data_root,
            pair,
            query["strategy"]["id"].as_str().unwrap_or_default(),
        );
        let (mut carried, room) = carried_of(&key, &query);
        carried.set_room(room);
        let judged =
            qrp_qql::fx_trial::calls_resumed_carried(view, &trial, tails, last, Some(&mut carried));
        stages.carried_bytes = carried.bytes();
        keep_carried(key, query.clone(), carried);
        let (calls, spent) = judged?;
        stages.spent = spent;
        Ok(calls)
    };
    let joining = Instant::now();
    // The last minute of the source's own bars, looked for in the days the tail may span.
    let back = (live.map_or(now_ms, |live| live.now_ms()) - crate::fx_live::TAIL_DAYS * 86_400_000)
        * MICROS_PER_MS;
    let too_far = |of: &str| {
        let whose = if of == pair {
            String::new()
        } else {
            format!("式が読む {of} の")
        };
        qrp_qql::QqlError::new(
            "FX_LIVE_TOO_FAR",
            format!(
                "{whose}取り込んだ足が{}日より古いので、リアルタイムの足をつなげません。足を取り込んでください",
                crate::fx_live::TAIL_DAYS
            ),
        )
    };
    // (Read where the rows are: the minutes themselves are not needed here.)
    let held = |of: &str| {
        view.fx_bars_m1(of, back, i64::MAX)
            .iter()
            .filter_map(|rows| qrp_data::FxBarColumns::new(rows).open_times.last().copied())
            .max()
            .map(|t| t / MICROS_PER_MS)
            .ok_or_else(|| too_far(of))
    };
    let read: Vec<&'static str> = trial
        .pairs_read()
        .into_iter()
        .filter(|other| *other != pair)
        .collect();
    let end_of = |minute: i64| (minute + 60_000) * MICROS_PER_MS;
    // The view's bars only; of rules that read other pairs, up to the last minute the view
    // holds of each of them.
    let view_only =
        |resumed: &mut dyn FnMut(
            &qrp_qql::fx_trial::Tails<'_>,
        )
            -> Result<qrp_qql::fx_trial::Calls, qrp_qql::QqlError>| {
            let mut through = None;
            for other in &read {
                let known = held(other)?;
                through = Some(through.map_or(known, |t: i64| t.min(known)));
            }
            resumed(&qrp_qql::fx_trial::Tails {
                until: through.map(end_of),
                ..Default::default()
            })
        };
    let Some(live) = live else {
        return view_only(&mut resumed);
    };
    // The minute each pair read is settled through, before any bar is read: every bar up to
    // it is written by then.
    let settled: Vec<i64> = read
        .iter()
        .map(|other| live.settled_through(other))
        .collect();
    let through_of = |of: &str| {
        finals
            .iter()
            .find(|(name, _)| name == of)
            .and_then(|(_, through)| *through)
    };
    let after = |of: &str| {
        let stored = crate::fx_live::stored_end(view, of, back);
        let source = crate::fx_live::Source {
            stored: &stored,
            final_through: through_of(of),
        };
        live.bars_after(of, held(of)?, source)
            .ok_or_else(|| too_far(of))
    };
    let own = after(pair)?;
    stages.unchanged_dropped = own.unchanged_dropped;
    stages.unchanged_end = own.unchanged_end;
    stages.unofficial_dropped = own.unofficial_dropped;
    // Live bars that begin after a hole of the view's bars wait for the history to fill it.
    let minutes = own.bars.first().and_then(|first| {
        let frame = qrp_data::FxFrame::ALL
            .into_iter()
            .find(|f| f.name() == trial.frame())
            .map_or(1, |f| f.minutes());
        // The minutes the source has said it has no bar for (its bars are final before
        // `final_through`) are not a hole the history is to fill.
        let settled = through_of(pair).map_or(i64::MIN, |through| through - 60_000);
        let hole = open_minutes_between(
            data_root,
            pair,
            held(pair).ok()?.max(settled),
            first.open_time / MICROS_PER_MS,
        );
        (hole > hole_minutes_from(frame)).then_some(hole)
    });
    stages.hole = hole_note(
        data_root,
        pair,
        strategy.id.as_str(),
        minutes,
        crate::clock::now_millis() as i64,
    );
    if stages.hole.is_some_and(|hole| !hole.gave_up) {
        return view_only(&mut resumed);
    }
    // The Service was started again while the rates stand still, and no round has said yet how
    // far the source's bars are final (that is in memory only): the live bars are not trusted,
    // and the view's bars alone are judged until it has (as for a hole).
    if crate::fx_follow::round_state(data_root, pair).is_some()
        && through_of(pair).is_none()
        && own.unchanged_end >= crate::fx_live::FLAT_HOLD_FROM
    {
        stages.waiting_for_round = true;
        return view_only(&mut resumed);
    }
    let newest = own.bars.last().map(|bar| bar.open_time / MICROS_PER_MS);
    let mut beside = Vec::new();
    for (other, settled) in read.iter().zip(&settled) {
        if newest.is_some_and(|newest| *settled < newest) {
            waits.push(*other);
        }
        beside.push((*other, after(other)?.bars));
    }
    let until = settled.iter().min().map(|through| end_of(*through));
    *tail = (
        own.bars
            .iter()
            .filter(|bar| until.is_none_or(|until| bar.open_time < until))
            .count(),
        own.gaps,
    );
    let joined = us(joining);
    let calls = resumed(&qrp_qql::fx_trial::Tails {
        own: &own.bars,
        beside: &beside,
        until,
    });
    stages.tail_us = joined;
    calls
}

/// Writes down the calls of `found` decided at or after `since` that are not there yet, and
/// the fill of one that waited for it. Keeps the newest [`KEEP`].
/// What a [`merge`] changed: the calls new to the record, the fills added to calls that waited,
/// and each new call's time from its decision to `now` (ms).
#[derive(Default)]
pub(crate) struct Written {
    new: usize,
    filled: usize,
    delays: Vec<i64>,
    /// The calls new to the record, and those that got their fill, as written.
    fresh: Vec<Recorded>,
    fills: Vec<Recorded>,
}

impl Written {
    /// How many calls were new to the record, and how many that waited got their fill.
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.new, self.filled)
    }
}

/// The rate when a call that waits for its bar was written down, kept until the fill the
/// trial assumes (the next bar's open) is known: [`slippage`] compares the two.
struct Noted {
    bid: f64,
    ask: f64,
    rate_at: i64,
    recorded: i64,
}

type NotedKey = (PathBuf, String, String, u32, bool, String, i64);

static NOTED: Mutex<BTreeMap<NotedKey, Noted>> = Mutex::new(BTreeMap::new());
/// A rate noted this long ago whose fill never came is dropped.
const NOTED_MS: i64 = 86_400_000;

/// How far the rate at the time a call was written down is from the fill the trial assumes,
/// in pips, worse for the position counted positive: a buy (a long's entry, a short's exit)
/// at the ASK above the assumed price, a sell at the BID below it.
fn slip_pips(pair: &str, entry: bool, side: &str, assumed: f64, bid: f64, ask: f64) -> f64 {
    let buys = entry == (side == "long");
    let worse = if buys { ask - assumed } else { assumed - bid };
    worse / qrp_data::fx_pip_size(pair)
}

/// One line `fx_slippage` for each call whose assumed fill and rate at the time written down
/// are both known (qql.md 2.9b): the difference in pips, never a price. A call written with
/// its fill (a stop, a take-profit, or one whose bar was already there) is compared at once;
/// one that waits for the next bar has its rate noted and is compared when the fill comes.
fn slippage(
    data_root: &Path,
    pair: &str,
    live: &crate::fx_live::FxLive,
    written: &Written,
    now: i64,
) {
    let key = |r: &Recorded| -> NotedKey {
        (
            data_root.to_path_buf(),
            pair.to_owned(),
            r.strategy.id.clone(),
            r.strategy.version,
            r.entry,
            r.side.clone(),
            r.decided,
        )
    };
    let line = |r: &Recorded, noted: &Noted| {
        let Some(assumed) = r.price else {
            return;
        };
        let pips = slip_pips(pair, r.entry, &r.side, assumed, noted.bid, noted.ask);
        crate::fx_view::fx_log(
            data_root,
            json!({"event": "fx_slippage", "pair": pair,
                "strategy": format!("{}/{}", r.strategy.id, r.strategy.version),
                "entry": r.entry, "side": r.side, "reason": r.reason,
                "decided": r.decided, "filled": r.filled,
                "recorded_after_ms": noted.recorded - r.decided,
                "rate_age_ms": noted.recorded - noted.rate_at,
                "pips": (pips * 1000.0).round() / 1000.0}),
        );
    };
    let mut kept = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|_, noted| now - noted.recorded < NOTED_MS);
    for filled in &written.fills {
        if let Some(noted) = kept.remove(&key(filled)) {
            line(filled, &noted);
        }
    }
    let Some((bid, ask, rate_at, _)) = live.last_rate(pair) else {
        return;
    };
    for fresh in &written.fresh {
        let noted = Noted {
            bid,
            ask,
            rate_at,
            recorded: now,
        };
        if fresh.price.is_some() {
            line(fresh, &noted);
        } else {
            kept.insert(key(fresh), noted);
        }
    }
}

pub(crate) fn merge(
    kept: &mut Calls,
    strategy: &Named,
    found: &[qrp_qql::fx_trial::Call],
    since: i64,
    now: i64,
) -> Written {
    let mut written = Written::default();
    for call in found {
        let decided = call.decided / MICROS_PER_MS;
        let same = |r: &Recorded| {
            r.strategy == *strategy
                && r.entry == call.entry
                && r.side == call.side
                && r.decided == decided
                && r.qty.is_some() == call.qty.is_some()
        };
        if let Some(seen) = kept.calls.iter_mut().find(|r| same(r)) {
            if seen.filled.is_none() && call.filled.is_some() {
                seen.filled = call.filled.map(|t| t / MICROS_PER_MS);
                seen.price = call.price;
                written.filled += 1;
                written.fills.push(seen.clone());
            }
            continue;
        }
        // Decided before the signals were turned on: only the fill of a call written down.
        if decided < since {
            continue;
        }
        written.new += 1;
        written.delays.push(now - decided);
        let fresh = Recorded {
            strategy: strategy.clone(),
            entry: call.entry,
            side: call.side.to_owned(),
            decided,
            filled: call.filled.map(|t| t / MICROS_PER_MS),
            price: call.price,
            reason: call.reason.map(str::to_owned),
            qty: call.qty,
            recorded: now,
        };
        written.fresh.push(fresh.clone());
        kept.calls.push(fresh);
    }
    kept.calls
        .sort_by_key(|r| (r.decided, r.entry, r.qty.is_none()));
    let over = kept.calls.len().saturating_sub(KEEP);
    kept.calls.drain(..over);
    written
}

/// Every pair the table has (for a pair given by the bars' provider).
pub fn known_pair(symbol: &str) -> Option<&'static str> {
    FX_REAL_PAIRS.iter().copied().find(|p| *p == symbol)
}

#[cfg(test)]
mod tests {
    /// The tests of this module share what the module keeps for the process: the views kept
    /// ([`VIEW`], two at most), the looks that found nothing new ([`LOOKED`]) which a write
    /// of another data root lets go of, the levels a rate is looked at against, the turns of
    /// the live judgements. A Service has one data root, so there each is its own; here the
    /// tests of one process run together and let go of each other's. Each takes this first (a
    /// test of its own process, as under `cargo nextest`, is not held up by it).
    /// It is the lock of the orders' worker as well: a judgement here that hands a call over
    /// wakes the worker the tests there look at.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        crate::fx_orders::auto::one_worker()
    }

    use super::*;
    use qrp_qql::fx_trial::Call;

    fn named() -> Named {
        Named {
            id: "s1".into(),
            version: 2,
        }
    }

    fn call(entry: bool, decided_ms: i64, filled_ms: Option<i64>) -> Call {
        Call {
            entry,
            side: "long",
            decided: decided_ms * MICROS_PER_MS,
            filled: filled_ms.map(|t| t * MICROS_PER_MS),
            price: filled_ms.map(|_| 150.0),
            reason: (!entry).then_some("EXIT"),
            qty: None,
        }
    }

    /// The calls of lots are written beside the entry and the close that ends the trade: a lot
    /// added and a part closed carry their quantity, tell apart from an entry and a close of
    /// the same moment, and a line written without a quantity reads as an entry or a close.
    #[test]
    fn the_calls_of_lots_are_written_with_their_quantity() {
        let _alone = serial();
        let part = |entry: bool, at: i64, filled: Option<i64>, qty: f64| Call {
            qty: Some(qty),
            ..call(entry, at, filled)
        };
        let mut kept = Calls::default();
        merge(
            &mut kept,
            &named(),
            &[
                call(true, 1_000, Some(1_000)),
                part(true, 2_000, None, 1.0),
                part(false, 3_000, Some(3_000), 0.5),
                call(false, 3_000, Some(3_000)),
            ],
            0,
            9,
        );
        // The add waited for its fill; the next judgement brings it.
        let filled = merge(
            &mut kept,
            &named(),
            &[part(true, 2_000, Some(2_000), 1.0)],
            0,
            10,
        );
        assert_eq!(filled.new, 0);
        assert_eq!(filled.filled, 1);
        let told: Vec<(bool, i64, Option<f64>, bool)> = kept
            .calls
            .iter()
            .map(|r| (r.entry, r.decided, r.qty, r.filled.is_some()))
            .collect();
        assert_eq!(
            told,
            [
                (true, 1_000, None, true),
                (true, 2_000, Some(1.0), true),
                (false, 3_000, Some(0.5), true),
                (false, 3_000, None, true),
            ]
        );
        // Written down and read again: the quantity stays, and a line without it is an entry
        // or a close.
        let text = serde_json::to_string(&kept).unwrap();
        assert_eq!(serde_json::from_str::<Calls>(&text).unwrap(), kept);
        let mut line: Value = serde_json::from_str(&text).unwrap();
        line["calls"][1].as_object_mut().unwrap().remove("qty");
        let old: Calls = serde_json::from_value(line).unwrap();
        assert_eq!(old.calls[1].qty, None);
        assert!(!text.contains("\"qty\":null"));
    }

    /// The records of different Strategies and pairs are written at once, the same one by one
    /// at a time: a pair's calls do not wait for another pair's file.
    #[test]
    fn the_records_of_different_pairs_are_written_at_once_and_one_record_by_one() {
        let _alone = serial();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let held = Record::of(&root, "USD_JPY", "s1");
        // Another pair, and another Strategy of the same pair, do not wait.
        drop(Record::of(&root, "EUR_JPY", "s1"));
        drop(Record::of(&root, "USD_JPY", "s2"));
        // The same record waits until it is let go of.
        let (told, hears) = std::sync::mpsc::channel();
        let other = {
            let root = root.clone();
            std::thread::spawn(move || {
                let _turn = Record::of(&root, "USD_JPY", "s1");
                told.send(()).unwrap();
            })
        };
        assert!(
            hears
                .recv_timeout(std::time::Duration::from_millis(200))
                .is_err()
        );
        drop(held);
        hears
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        other.join().unwrap();
        // A change of the bindings is alone: it has its turn once no record is being written.
        drop(changing());
    }

    /// The view kept is read again while it is the published one, a view published since
    /// takes its place, and it is let go of once no judgement has read it for a while.
    #[test]
    fn the_view_kept_is_the_published_one_and_is_let_go_of_when_idle() {
        let _alone = serial();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let publish = |minute: i64| {
            let plane = qrp_data::DataPlane::new(root);
            let mut ingest = plane.ingest().unwrap();
            let open_time = (20_000 * 1440 + minute) * 60_000_000;
            let bar = qrp_data::FxBar {
                open_time,
                bid: [150.0; 4],
                ask: [150.01; 4],
            };
            ingest.add_fx_bars("USD_JPY", &[bar]).unwrap();
            ingest.publish().unwrap();
        };
        let minutes = |view: &qrp_data::View| {
            view.fx_bars("USD_JPY", qrp_data::FxFrame::M1, i64::MIN, i64::MAX, 0)
                .len()
        };
        let kept_of_root = || {
            let kept = VIEW.lock().unwrap();
            kept.iter().any(|k| k.data_root == root)
        };
        publish(0);
        let (first, kept) = view_of(root, 1_000).unwrap();
        assert!(!kept);
        let (again, kept) = view_of(root, 2_000).unwrap();
        assert!(kept && Arc::ptr_eq(&first, &again));
        assert_eq!(minutes(&again), 1);
        publish(1);
        let (newer, kept) = view_of(root, 3_000).unwrap();
        assert!(!kept && newer.number() > first.number());
        assert_eq!(minutes(&newer), 2);
        assert!(view_of(root, 4_000).unwrap().1);
        let_go_of_an_idle_view(4_000 + VIEW_IDLE_MS);
        assert!(kept_of_root());
        let_go_of_an_idle_view(4_001 + VIEW_IDLE_MS);
        assert!(!kept_of_root());
        let read = 5_000 + VIEW_IDLE_MS;
        assert!(!view_of(root, read).unwrap().1);
        // A fetch that publishes opens the view ahead, and the judgement after it reads the
        // one kept; opening ahead does not count as a reading, so an idle view still goes.
        publish(2);
        assert!(view_published(root));
        assert!(!view_published(root));
        let_go_of_an_idle_view(read + VIEW_IDLE_MS);
        let (ahead, kept) = view_of(root, read + 1).unwrap();
        assert!(kept);
        assert_eq!(minutes(&ahead), 3);
        publish(3);
        assert!(view_published(root));
        let_go_of_an_idle_view(read + 2 + VIEW_IDLE_MS);
        assert!(!kept_of_root());
        // With no view kept (no signal has looked lately), a fetch opens none.
        publish(4);
        assert!(!view_published(root));
        assert!(!kept_of_root());
    }

    #[test]
    fn slippage_is_the_rate_when_written_against_the_assumed_fill_worse_counted_positive() {
        let _alone = serial();
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // A long buys at the ASK: 150.013 against an assumed 150.000 is 1.3 pips worse.
        assert!(close(
            slip_pips("USD_JPY", true, "long", 150.0, 150.009, 150.013),
            1.3
        ));
        // Its exit sells at the BID: 150.009 against 150.000 is 0.9 pips better.
        assert!(close(
            slip_pips("USD_JPY", false, "long", 150.0, 150.009, 150.013),
            -0.9
        ));
        // A short sells first (BID) and buys back (ASK); a pip of EUR/USD is 0.0001.
        assert!(close(
            slip_pips("EUR_USD", true, "short", 1.1, 1.0998, 1.0999),
            2.0
        ));
        assert!(close(
            slip_pips("EUR_USD", false, "short", 1.1, 1.0998, 1.0999),
            -1.0
        ));
        // A call that waits has its rate noted; the line is written when its fill comes, and
        // one written with its fill at once. Neither line holds a price.
        let dir = tempfile::tempdir().unwrap();
        let now = 1_764_064_860_300;
        let live = crate::fx_live::FxLive::with_clock(dir.path(), Box::new(move || now));
        let event = qrp_provider::Event {
            event: "market.quote".into(),
            epoch: "e1".into(),
            seq: 1,
            at: String::new(),
            data: json!({"symbol": "USD_JPY", "bid": "150.009", "ask": "150.013",
                "t": "2025-11-25T10:01:00.100Z"}),
        };
        live.quote("gmo-fx", &event);
        let mut kept = Calls::default();
        let waiting = merge(&mut kept, &named(), &[call(true, now - 300, None)], 0, now);
        slippage(dir.path(), "USD_JPY", &live, &waiting, now);
        let filled = merge(
            &mut kept,
            &named(),
            &[
                call(true, now - 300, Some(now - 300)),
                call(false, now + 60_000, Some(now + 60_000)),
            ],
            0,
            now + 60_300,
        );
        slippage(dir.path(), "USD_JPY", &live, &filled, now + 60_300);
        let log: Vec<Value> = std::fs::read_dir(dir.path().join("fx").join("log"))
            .unwrap()
            .flat_map(|f| {
                std::fs::read_to_string(f.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .filter(|l: &Value| l["event"] == "fx_slippage")
            .collect();
        assert_eq!(log.len(), 2);
        // The entry's assumed fill is 150.0 (`call`): the ASK noted was 1.3 pips above.
        assert_eq!(
            (
                &log[0]["entry"],
                &log[0]["pips"],
                &log[0]["recorded_after_ms"]
            ),
            (&json!(true), &json!(1.3), &json!(300))
        );
        assert_eq!(
            (&log[1]["entry"], &log[1]["pips"]),
            (&json!(false), &json!(-0.9))
        );
        assert!(!log.iter().any(|l| l.to_string().contains("150.")));
    }

    #[test]
    fn a_call_is_written_once_from_when_the_signals_were_turned_on_and_gets_its_fill_later() {
        let _alone = serial();
        let mut kept = Calls::default();
        // Before `since` (1_000): not written.
        merge(
            &mut kept,
            &named(),
            &[call(true, 900, Some(901)), call(true, 2_000, None)],
            1_000,
            5_000,
        );
        assert_eq!(kept.calls.len(), 1);
        // A call written down before the signals were turned on again (`since` 2_500) still
        // gets its fill; nothing else from before is written.
        let mut again = kept.clone();
        merge(
            &mut again,
            &named(),
            &[
                call(true, 2_000, Some(2_000)),
                call(false, 2_400, Some(2_400)),
            ],
            2_500,
            6_000,
        );
        assert_eq!(again.calls.len(), 1);
        assert_eq!(again.calls[0].filled, Some(2_000));
        assert_eq!(
            (kept.calls[0].filled, kept.calls[0].recorded),
            (None, 5_000)
        );
        // The next bar came: the fill is added, the time written stays the first one.
        merge(
            &mut kept,
            &named(),
            &[
                call(true, 2_000, Some(2_000)),
                call(false, 3_000, Some(3_000)),
            ],
            1_000,
            9_000,
        );
        assert_eq!(kept.calls.len(), 2);
        assert_eq!(
            (
                kept.calls[0].filled,
                kept.calls[0].price,
                kept.calls[0].recorded
            ),
            (Some(2_000), Some(150.0), 5_000)
        );
        assert_eq!(
            (kept.calls[1].entry, kept.calls[1].recorded),
            (false, 9_000)
        );
        // Seen again: nothing new.
        merge(
            &mut kept,
            &named(),
            &[call(true, 2_000, Some(2_000))],
            1_000,
            12_000,
        );
        assert_eq!(kept.calls.len(), 2);
    }

    #[test]
    fn only_the_newest_calls_are_kept() {
        let _alone = serial();
        let mut kept = Calls::default();
        let many: Vec<Call> = (0..KEEP as i64 + 5)
            .map(|i| call(true, 10 + i, Some(10 + i)))
            .collect();
        merge(&mut kept, &named(), &many, 0, 1);
        assert_eq!(kept.calls.len(), KEEP);
        assert_eq!(kept.calls[0].decided, 15);
    }

    /// Twelve rising quarter-hours of USD/JPY (2024-03-18 09:00 in Japan) and a Strategy that
    /// buys after a rise and holds two bars.
    fn world() -> (tempfile::TempDir, String, i64) {
        world_of(180)
    }

    /// The minute `m` of the world's bars.
    fn minute_bar(m: i64) -> qrp_data::FxBar {
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let level = 150.0 + m as f64 * 0.001;
        qrp_data::FxBar {
            open_time: first + m * qrp_data::FX_MINUTE_MICROS,
            bid: [level; 4],
            ask: [level + 0.002; 4],
        }
    }

    /// The same, the first `minutes` of the bars.
    fn world_of(minutes: i64) -> (tempfile::TempDir, String, i64) {
        let dir = tempfile::tempdir().unwrap();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bars: Vec<qrp_data::FxBar> = (0..minutes).map(minute_bar).collect();
        let plane = qrp_data::DataPlane::new(dir.path());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let store = qrp_strategy::StrategyStore::new(dir.path());
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nmax_bars(2)";
        let saved = store
            .save(None, "上げのあと", script, "2024-03-01T00:00:00Z")
            .unwrap();
        (dir, saved.strategy_id, first / MICROS_PER_MS)
    }

    fn queue() -> Previews {
        Previews::new(qrp_data::schedule::Scheduler::for_host())
    }

    fn ok(answer: Answer) -> Response {
        answer.unwrap_or_else(|r| panic!("{}", String::from_utf8_lossy(&r.body)))
    }

    fn body(response: Response) -> (u16, Value) {
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// The made-up pair's binding is kept under its place and judged over the place's bars,
    /// by rules saved in the data root (those that name a real pair too); nothing of it is
    /// written beside the real pairs', and neither's view is opened again for the other.
    #[test]
    fn the_made_up_pair_is_judged_under_its_place_by_the_rules_saved_beside_the_real_pairs() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let pair = crate::fx_synthetic::PAIR;
        crate::fx_synthetic::turn_on(root).unwrap();
        let place = crate::fx_synthetic::dir(root);
        let bars: Vec<qrp_data::FxBar> = (0..180).map(minute_bar).collect();
        let plane = qrp_data::DataPlane::new(&place);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars(pair, &bars).unwrap();
        ingest.publish().unwrap();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let calls_of = |answer: &Value, pair: &str| -> Vec<Value> {
            answer["pairs"][pair]["bindings"][0]["calls"]
                .as_array()
                .unwrap_or_else(|| panic!("{answer}"))
                .iter()
                .map(|c| json!([c["entry"], c["side"], c["decided"], c["filled"], c["price"]]))
                .collect()
        };
        let (_, real) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        let (_, made_up) = body(ok(put(&place, &previews, (pair, &id), &on, first)));
        // The same bars, the same rules: the same calls.
        let expected = calls_of(&real, "USD_JPY");
        assert!(!expected.is_empty());
        assert_eq!(calls_of(&made_up, pair), expected);
        assert_eq!(
            made_up["pairs"][pair]["bindings"][0]["error"],
            Value::Null,
            "{made_up}"
        );
        assert!(place.join("fx").join("watch.json").is_file());
        assert!(place.join("fx").join("calls").join(pair).is_dir());
        assert!(!root.join("fx").join("calls").join(pair).exists());
        assert!(!place.join("strategies").exists());
        // The data root's list has both; the place's own, its pair alone.
        let (_, all) = body(ok(list(root)));
        assert_eq!(calls_of(&all, pair), expected);
        assert_eq!(calls_of(&all, "USD_JPY"), expected);
        // No real pair is bound under the place, and the made-up pair nowhere else.
        for (under, name) in [(place.as_path(), "USD_JPY"), (root, pair)] {
            let refused = put(under, &previews, (name, &id), &on, first)
                .err()
                .unwrap();
            assert_eq!(refused.status, 404, "{name}");
        }
        // Each keeps its view open beside the other's.
        let now = first + 1;
        for under in [root, place.as_path(), root, place.as_path()] {
            assert!(view_of(under, now).unwrap().1, "{}", under.display());
        }
        assert_eq!(VIEW.lock().unwrap().len(), VIEWS_KEPT);
    }

    /// Reading ahead reads the bars of the pairs whose signals are on, and writes nothing
    /// but its line of the log: the calls stay as they were.
    #[test]
    fn reading_ahead_reads_the_bars_of_the_pairs_with_signals_on_and_writes_no_call() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        assert_eq!(read_ahead(root, &previews), []);
        let bound = |signal: bool| json!({"human_confirmed": true, "version": 1, "signal": signal});
        ok(put(root, &previews, ("USD_JPY", &id), &bound(true), first));
        let before = std::fs::read(calls_path(root, "USD_JPY", &id)).unwrap();
        let read = read_ahead(root, &previews);
        assert_eq!(read.len(), 1);
        assert!(read[0].0 == "USD_JPY" && read[0].1 > 0, "{read:?}");
        assert_eq!(
            std::fs::read(calls_path(root, "USD_JPY", &id)).unwrap(),
            before
        );
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        assert_eq!(log.matches("fx_signals_read_ahead").count(), 1);
        // Signals off: nothing is read.
        ok(put(root, &previews, ("USD_JPY", &id), &bound(false), first));
        assert_eq!(read_ahead(root, &previews), []);
    }

    /// A look that finds nothing new leaves the record's file as it is and keeps when it
    /// looked: what is read (and shown) has the time of the last look, the file the time of
    /// the last look that wrote it. A change of anything else writes the file again.
    #[test]
    fn a_look_that_finds_nothing_new_keeps_its_time_and_does_not_write_the_file() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, &previews, ("USD_JPY", &id), &on, first));
        let path = calls_path(root, "USD_JPY", &id);
        let looks = |at: i64| {
            look(
                root,
                &previews,
                &Trigger::Bars { following: true },
                ("USD_JPY", None),
                &|| at,
            );
        };
        looks(first + 1);
        let filed = std::fs::read(&path).unwrap();
        let read = read_calls(root, "USD_JPY", &id).ok().unwrap();
        looks(first + 60_000);
        assert_eq!(std::fs::read(&path).unwrap(), filed);
        let again = read_calls(root, "USD_JPY", &id).ok().unwrap();
        assert_eq!(again.checked, Some(first + 60_000));
        assert_eq!((&again.calls, &again.error), (&read.calls, &read.error));
        let (_, shown) = body(ok(list(root)));
        assert_eq!(
            shown["pairs"]["USD_JPY"]["bindings"][0]["checked"],
            json!(first + 60_000)
        );
        // Something else differs from the file (here the error): written, with this look's time.
        let mut other: Calls = serde_json::from_slice(&filed).unwrap();
        other.error = Some(json!({"code": "SOMETHING"}));
        write(&path, &other).unwrap_or_else(|_| panic!("not written"));
        looks(first + 120_000);
        let after: Calls = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((after.checked, after.error), (Some(first + 120_000), None));
        // The file taken away: what was kept of it is not read over the form before.
        looks(first + 180_000);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_calls(root, "USD_JPY", &id).ok().unwrap().checked, None);
    }

    /// Another Strategy saved in the world, holding a position for `bars` bars.
    fn another(root: &Path, bars: u32) -> String {
        let script = format!(
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nmax_bars({bars})"
        );
        qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                &format!("上げのあと {bars}本"),
                &script,
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id
    }

    /// A Strategy whose frame is the minute is judged at every minute: its calls come at
    /// minutes, where the same rule over the 15-minute frame is judged at the quarters only.
    /// (A rule that reads the bar a longer frame is making is judged this often: known-limits
    /// R60.)
    #[test]
    fn a_strategy_of_the_one_minute_frame_is_judged_at_every_minute() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m1)\nentry(m.close > lag(m.close, 1))\nmax_bars(2)";
        let minute = qrp_strategy::StrategyStore::new(root)
            .save(None, "1分足", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let times = |of: &str| -> Vec<i64> {
            let (_, alone) = body(ok(put(root, &previews, ("USD_JPY", of), &on, first)));
            let bindings = alone["pairs"]["USD_JPY"]["bindings"].as_array().unwrap();
            let binding = bindings
                .iter()
                .find(|b| b["strategy"]["id"] == of)
                .expect("bound");
            let mut at: Vec<i64> = binding["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["decided"].as_i64().expect("decided"))
                .collect();
            at.sort_unstable();
            at
        };
        let quarters = times(&id);
        let minutes = times(&minute);
        assert!(!quarters.is_empty() && !minutes.is_empty());
        let gap = |at: &[i64]| at.windows(2).map(|w| w[1] - w[0]).min().expect("two calls");
        // The 15-minute rule never decides closer than a quarter; the minute rule does.
        assert!(gap(&quarters) >= 15 * 60_000, "{quarters:?}");
        assert!(gap(&minutes) < 15 * 60_000, "{minutes:?}");
    }

    /// A Strategy of a longer frame that judges the bar being made (`intrabar()`) is bound to the
    /// watching and decides in the middle of the bars; what its calls cannot tell is refused
    /// where it is bound, and an order is not sent for it yet (docs/spec/qql.md 2.11e).
    #[test]
    fn a_strategy_judged_in_the_bar_being_made_is_watched_and_decides_inside_the_bars() {
        let _alone = serial();
        let (dir, _id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let store = qrp_strategy::StrategyStore::new(root);
        let head = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\n";
        let made = store
            .save(
                None,
                "足の途中",
                &format!("{head}entry(m.close > lag(m.close, 1))\nmax_bars(2)\nintrabar()"),
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let (_, bound) = body(ok(put(root, &previews, ("USD_JPY", &made), &on, first)));
        let binding = bound["pairs"]["USD_JPY"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["strategy"]["id"] == made)
            .expect("bound")
            .clone();
        let decided: Vec<i64> = binding["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["decided"].as_i64().expect("decided"))
            .collect();
        assert!(!decided.is_empty());
        // Decided at minutes inside the quarters, which a rule of the quarter's close never does.
        assert!(
            decided.iter().any(|at| at % (15 * 60_000) != 0),
            "{decided:?}"
        );
        // What reads every bar since a start is refused where it is bound.
        let reading = store
            .save(
                None,
                "ema",
                &format!(
                    "{head}entry(m.close > ema(m.close, 5, start = first))\nmax_bars(2)\nintrabar()"
                ),
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let Err(response) = put(root, &previews, ("USD_JPY", &reading), &on, first) else {
            panic!("a rule that reads every bar was bound");
        };
        let (status, answer) = body(response);
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("STRATEGY_TRIAL_ONLY"))
        );
        // No mark for it yet (no order is sent for a decision inside a bar).
        let asked = json!({"human_confirmed": true, "auto": {"account": account(root), "size": "100", "cross_pips": "0.3"}});
        let Err(response) = mark(root, ("USD_JPY", &made), &asked, first + 1) else {
            panic!("a mark was taken for a rule judged in the bar being made");
        };
        let (status, answer) = body(response);
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("STRATEGY_TRIAL_ONLY"))
        );
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("intrabar")
        );
    }

    /// Two Strategies bound to one pair are each judged by their own rules and written down
    /// in their own record; unbinding one leaves the other as it was. A fifth is refused.
    #[test]
    fn a_pair_takes_several_strategies_each_judged_and_written_down_apart() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let (_, alone) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        let alone = alone["pairs"]["USD_JPY"]["bindings"][0].clone();
        let other = another(root, 3);
        let (_, both) = body(ok(put(root, &previews, ("USD_JPY", &other), &on, first)));
        let bindings = both["pairs"]["USD_JPY"]["bindings"].as_array().unwrap();
        assert_eq!(bindings.len(), 2);
        // The first is as it was alone; the second has the calls of its own rules.
        assert_eq!(bindings[0], alone);
        assert_eq!(bindings[1]["strategy"]["id"], other.as_str());
        let calls = bindings[1]["calls"].as_array().unwrap();
        assert!(!calls.is_empty() && calls != alone["calls"].as_array().unwrap());
        assert!(calls.iter().all(|c| c["strategy"]["id"] == other.as_str()));
        for of in [&id, &other] {
            let kept = read_calls(root, "USD_JPY", of).ok().unwrap();
            assert!(calls_path(root, "USD_JPY", of).exists());
            assert!(kept.calls.iter().all(|r| r.strategy.id == *of));
        }
        // New bars: both look, each at its own record (nothing new here, the time looked at is).
        look(
            root,
            &previews,
            &Trigger::Bars { following: true },
            ("USD_JPY", None),
            &|| first + 1,
        );
        let (_, again) = body(ok(list(root)));
        for (at, before) in bindings.iter().enumerate() {
            let now = &again["pairs"]["USD_JPY"]["bindings"][at];
            assert_eq!(now["checked"], first + 1);
            assert_eq!(now["calls"], before["calls"]);
        }
        // A fifth Strategy is refused, and nothing changes.
        for bars in [4, 5] {
            ok(put(
                root,
                &previews,
                ("USD_JPY", &another(root, bars)),
                &on,
                first,
            ));
        }
        let Err(full) = put(root, &previews, ("USD_JPY", &another(root, 6)), &on, first) else {
            panic!("a fifth was taken");
        };
        assert_eq!(body(full).1["error"]["code"], "FX_WATCH_FULL");
        assert_eq!(
            read_watch(root).ok().unwrap().bindings("USD_JPY").len(),
            BINDINGS
        );
        // Unbinding the first leaves the others, and the calls written down of both.
        let none = json!({"human_confirmed": true, "version": null});
        let (_, left) = body(ok(put(root, &previews, ("USD_JPY", &id), &none, first + 2)));
        let left = left["pairs"]["USD_JPY"]["bindings"].as_array().unwrap();
        assert_eq!(left.len(), BINDINGS - 1);
        assert_eq!(left[0]["strategy"]["id"], other.as_str());
        assert_eq!(left[0]["calls"], bindings[1]["calls"]);
        assert_eq!(
            read_calls(root, "USD_JPY", &id).ok().unwrap().calls.len(),
            7
        );
    }

    /// A Strategy whose judgement panics does not stop the others bound to the pair: its look
    /// is written to the log, the others look as they would, and the next bars look again.
    #[test]
    fn a_panic_in_one_strategys_judgement_does_not_stop_the_others_of_the_pair() {
        let _alone = PANIC_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, &previews, ("USD_JPY", &id), &on, first));
        let other = another(root, 3);
        ok(put(root, &previews, ("USD_JPY", &other), &on, first));
        // What the log says of the looks the bars asked for: the lines of `event` of the
        // Strategy `of` that were made by the bars (not by a person's button).
        let log = || -> Vec<Value> {
            std::fs::read_dir(root.join("fx").join("log"))
                .unwrap()
                .flatten()
                .flat_map(|e| {
                    std::fs::read_to_string(e.path())
                        .unwrap_or_default()
                        .lines()
                        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        let lines = |event: &str, of: &str| {
            log()
                .into_iter()
                .filter(|l| {
                    l["event"] == event
                        && l["strategy"]
                            .as_str()
                            .is_some_and(|s| s.split('/').next() == Some(of))
                        && l.get("trigger").is_none_or(|t| t == "bars")
                })
                .count()
        };
        let looked = |at: i64| {
            look(
                root,
                &previews,
                &Trigger::Bars { following: true },
                ("USD_JPY", None),
                &|| at,
            )
        };
        *PANIC_FOR.lock().unwrap() = Some((root.to_path_buf(), id.clone()));
        // (The panic's message goes to this test's captured output: a hook set here would be the
        // whole process's, and silence the failures of the tests that run beside it.)
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| looked(first + 1)));
        *PANIC_FOR.lock().unwrap() = None;
        assert!(
            result.is_ok(),
            "the look did not return: a Strategy's panic ended it"
        );
        // The panicking one is in the log and was not judged; the other was.
        assert_eq!(lines("fx_signals_panic", &id), 1, "{:?}", log());
        assert_eq!(lines("fx_signals_written", &id), 0);
        assert_eq!(lines("fx_signals_written", &other), 1, "{:?}", log());
        // The binding shows the failure (the screen tells the person); the other shows none.
        let (_, shown) = body(ok(list(root)));
        let errors: Vec<(String, Value)> = shown["pairs"]["USD_JPY"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                (
                    b["strategy"]["id"].as_str().unwrap().to_owned(),
                    b["error"].clone(),
                )
            })
            .collect();
        for (of, error) in &errors {
            if *of == id {
                assert_eq!(error["code"], "SIGNALS_INTERNAL", "{errors:?}");
            } else {
                assert!(error.is_null(), "{errors:?}");
            }
        }
        // The next bars look at both again.
        looked(first + 2);
        assert_eq!(lines("fx_signals_written", &id), 1, "{:?}", log());
        assert_eq!(lines("fx_signals_written", &other), 2, "{:?}", log());
        // The failure is shown no more once the judgement went through.
        let (_, shown) = body(ok(list(root)));
        assert!(
            shown["pairs"]["USD_JPY"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b["error"].is_null()),
            "{shown}"
        );
    }

    /// The files of the form before (one binding a pair, one record a pair) are read as that
    /// one binding and its calls. A judgement writes the Strategy's own record and leaves both
    /// files of the form before as they are; a person's change writes the bindings anew.
    #[test]
    fn the_files_of_the_form_before_are_read_as_one_binding_and_left_as_they_are() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let (_, new) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        // The same state, written as the version before wrote it.
        let mut record: Value =
            serde_json::from_slice(&std::fs::read(calls_path(root, "USD_JPY", &id)).unwrap())
                .unwrap();
        let mut foreign = record["calls"][0].clone();
        foreign["strategy"]["id"] = json!("s-unbound");
        record["calls"].as_array_mut().unwrap().push(foreign);
        std::fs::remove_dir_all(root.join("fx").join("calls").join("USD_JPY")).unwrap();
        let before = calls_path_before(root, "USD_JPY");
        std::fs::write(&before, record.to_string()).unwrap();
        let watch = json!({"pairs": {"USD_JPY": {"strategy": {"id": id, "version": 1},
            "signal": true, "since": first, "changed": first}}});
        std::fs::write(watch_path(root), watch.to_string()).unwrap();
        let files = || {
            (
                std::fs::read(watch_path(root)).unwrap(),
                std::fs::read(&before).unwrap(),
            )
        };
        let written = files();
        // Read as the one binding, with the calls of its Strategy only.
        let (_, read) = body(ok(list(root)));
        assert_eq!(read, new);
        look(
            root,
            &previews,
            &Trigger::Bars { following: true },
            ("USD_JPY", None),
            &|| first + 1,
        );
        let own = read_calls(root, "USD_JPY", &id).ok().unwrap();
        assert!(calls_path(root, "USD_JPY", &id).exists());
        assert_eq!((own.calls.len(), own.checked), (7, Some(first + 1)));
        assert_eq!(files(), written);
        // A person's change: the bindings are written in the form of now, the record stays.
        let off = json!({"human_confirmed": true, "version": 1, "signal": false});
        ok(put(root, &previews, ("USD_JPY", &id), &off, first + 2));
        let stored: Value = serde_json::from_slice(&files().0).unwrap();
        assert_eq!(stored["pairs"]["USD_JPY"]["bindings"][0]["signal"], false);
        assert_eq!(files().1, written.1);
    }

    /// An account of the ordering stage, saved in the world.
    fn account(root: &Path) -> String {
        let draft = qrp_strategy::live::BoundDraft {
            name: "為替".into(),
            provider: "fake".into(),
            account: "FAKE-FX".into(),
            currency: "JPY".into(),
            label: None,
            env: Some("REAL".into()),
            stage: 2,
            budget: None,
            hedging: true,
            ai_trading: false,
            consent_at: "2024-03-01T00:00:00Z".into(),
        };
        qrp_strategy::live::AccountStore::new(root)
            .save(None, &draft, "2024-03-01T00:00:00Z")
            .unwrap()
            .account_id()
            .to_owned()
    }

    fn auto_lines(root: &Path, account: &str) -> Vec<Value> {
        std::fs::read_dir(root.join("fx").join("auto").join(account))
            .into_iter()
            .flatten()
            .flat_map(|f| {
                std::fs::read_to_string(f.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .collect()
    }

    /// The mark that lets a binding's calls be ordered for is a person's press on a binding
    /// that is there, with an account of the ordering stage and a size; it is written to the
    /// account's ledger, stays through the signals going off and on, and is taken off the
    /// same way.
    #[test]
    fn the_mark_of_a_binding_that_orders_is_a_persons_press_and_is_in_the_ledger() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let account = account(root);
        let off = json!({"human_confirmed": true, "version": 1, "signal": false});
        ok(put(root, &previews, ("USD_JPY", &id), &off, first));
        let refused = |strategy: &str, value: Value| {
            let Err(response) = mark(root, ("USD_JPY", strategy), &value, first) else {
                panic!("{value} was taken");
            };
            let (status, answer) = body(response);
            (status, answer["error"]["code"].as_str().unwrap().to_owned())
        };
        let asked = json!({"account": account, "size": "100", "cross_pips": "0.3"});
        assert_eq!(
            refused(&id, json!({"auto": asked})),
            (400, "HUMAN_CONFIRMATION_REQUIRED".into())
        );
        assert_eq!(
            refused("s999", json!({"human_confirmed": true, "auto": asked})),
            (404, "FX_BINDING_NOT_FOUND".into())
        );
        assert_eq!(
            refused(
                &id,
                json!({"human_confirmed": true, "auto": {"account": account, "size": "0"}})
            ),
            (400, "INVALID_FX_AUTO".into())
        );
        // A distance that is not whole tenths of a pip is refused: it would make a price other than the one asked for.
        for off in [
            json!({"account": account, "size": "100", "cross_pips": "0.25"}),
            json!({"account": account, "size": "100", "guard_stop_pips": "12.25"}),
        ] {
            assert_eq!(
                refused(&id, json!({"human_confirmed": true, "auto": off})),
                (400, "INVALID_FX_AUTO".into())
            );
        }
        assert_eq!(
            refused(
                &id,
                json!({"human_confirmed": true, "auto": {"account": "a999", "size": "100"}})
            )
            .0,
            404
        );
        assert!(auto_lines(root, &account).is_empty(), "nothing was written");
        // A width left out (or null, or empty) is refused, and nothing is written: no 0.3 is put in for it.
        for left_out in [
            json!({"account": account, "size": "100"}),
            json!({"account": account, "size": "100", "cross_pips": null}),
            json!({"account": account, "size": "100", "cross_pips": ""}),
        ] {
            assert_eq!(
                refused(&id, json!({"human_confirmed": true, "auto": left_out})),
                (400, "INVALID_FX_AUTO".into())
            );
        }
        assert!(auto_lines(root, &account).is_empty(), "nothing was written");
        let pressed = json!({"human_confirmed": true, "auto": {"account": account,
            "size": "100", "cross_pips": "0.3", "spread_pips_most": "0.5", "origin": " 研究側 "}});
        let (_, answer) = body(ok(mark(root, ("USD_JPY", &id), &pressed, first + 1)));
        let auto = &answer["pairs"]["USD_JPY"]["bindings"][0]["auto"];
        assert_eq!(
            *auto,
            json!({"account": account, "size": "100", "cross_pips": "0.3",
                "spread_pips_most": "0.5", "origin": "研究側", "marked_at": first + 1})
        );
        let lines = auto_lines(root, &account);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["kind"], "adopt");
        assert_eq!(lines[0]["strategy"], json!({"id": id, "version": 1}));
        assert_eq!(lines[0]["auto"], *auto);
        // The signals turned on: the mark stays.
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first + 2)));
        assert_eq!(answer["pairs"]["USD_JPY"]["bindings"][0]["auto"], *auto);
        // Turned on by the button, over the bars of the view: nothing is handed over to be
        // ordered for (only what the live bars decide is).
        assert!(crate::fx_orders::auto::taken().is_empty());
        // While marked, the signals are not turned off and the Strategy is not unbound
        // (this entry is open to the devices the mark's own is not).
        let unbound = json!({"human_confirmed": true, "version": null});
        for asked in [&off, &unbound] {
            let Err(response) = put(root, &previews, ("USD_JPY", &id), asked, first + 2) else {
                panic!("{asked} was taken");
            };
            let (status, answer) = body(response);
            assert_eq!(
                (status, &answer["error"]["code"]),
                (409, &json!("FX_AUTO_MARKED"))
            );
        }
        let (_, answer) = body(ok(list(root)));
        assert_eq!(answer["pairs"]["USD_JPY"]["bindings"][0]["signal"], true);
        // Taken off: the binding stays, and the ledger says so.
        let none = json!({"human_confirmed": true, "auto": null});
        let (_, answer) = body(ok(mark(root, ("USD_JPY", &id), &none, first + 3)));
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["auto"],
            Value::Null
        );
        let lines = auto_lines(root, &account);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["auto"], Value::Null);
        // With no mark and nothing held, the signals go off as before.
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &off, first + 4)));
        assert_eq!(answer["pairs"]["USD_JPY"]["bindings"][0]["signal"], false);
    }

    /// The calls a judgement of the live bars writes down for a marked binding are handed to
    /// the orders' worker: an exit, and the entry that waits for its bar with the distances
    /// its rules give its stop and take-profit. A binding with no mark hands nothing over.
    #[test]
    fn the_calls_of_a_marked_binding_are_handed_over_with_the_levels_of_the_entry() {
        let _alone = serial();
        let (dir, _, first) = world_of(180);
        let root = dir.path();
        let previews = queue();
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nstop_loss(0.002)\ntake_profit(0.05)\nmax_bars(2)";
        let id = qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "上げのあと 損切りつき",
                script,
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, &previews, ("USD_JPY", &id), &on, first));
        // The live bars of minutes 180..210: the bar that ends at 210 leaves the position of
        // the bar before by `max_bars`... and decides the next entry, which waits for its bar.
        let live_bars = |through: i64| {
            let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let lines: String = (180..through)
                .map(|m| {
                    let bar = minute_bar(m);
                    let live = crate::fx_live::Bar {
                        t: bar.open_time / MICROS_PER_MS,
                        bid: bar.bid,
                        ask: bar.ask,
                        ticks: 3,
                        first: 0,
                        last: 0,
                        gap: false,
                        hl_ms: None,
                    };
                    format!("{}\n", serde_json::to_string(&live).unwrap())
                })
                .collect();
            std::fs::write(&file, lines).unwrap();
            let clock = first + through * 60_000 + 500;
            crate::fx_live::FxLive::with_clock(root, Box::new(move || clock))
        };
        // No mark: the calls are written down, and nothing is handed over.
        live_bar(root, &previews, &live_bars(195), "USD_JPY", None);
        assert!(crate::fx_orders::auto::taken().is_empty());
        let account = account(root);
        let pressed = json!({"human_confirmed": true, "auto": {"account": account, "size": "100", "cross_pips": "0.3"}});
        ok(mark(root, ("USD_JPY", &id), &pressed, first + 1));
        live_bar(root, &previews, &live_bars(210), "USD_JPY", None);
        let handed = crate::fx_orders::auto::taken();
        let entries: Vec<_> = handed.iter().filter(|(_, s)| s.entry).collect();
        assert_eq!(entries.len(), 1, "{handed:?}");
        let (auto, entry) = entries[0];
        assert_eq!(
            (auto.account.as_str(), auto.size.as_str()),
            (account.as_str(), "100")
        );
        assert_eq!(entry.strategy, (id.clone(), 1));
        assert_eq!(
            (entry.pair.as_str(), entry.side.as_str()),
            ("USD_JPY", "long")
        );
        assert_eq!(entry.decided, first + 210 * 60_000);
        assert_eq!(entry.bar_ms, 15 * 60_000);
        assert!(entry.waiting);
        assert_eq!((entry.stop, entry.take), (Some(0.002), Some(0.05)));
        // The bindings say what the rules leave with an entry.
        let (_, answer) = body(ok(list(root)));
        let row = &answer["pairs"]["USD_JPY"]["bindings"][0];
        assert_eq!(
            (&row["has_stop_loss"], &row["has_take_profit"]),
            (&json!(true), &json!(true))
        );
        // The same bars again: the calls are written down already, and nothing is handed over.
        live_bar(root, &previews, &live_bars(210), "USD_JPY", None);
        assert!(crate::fx_orders::auto::taken().is_empty());
        assert_eq!(last_call(root, "USD_JPY", &id), Some((true, entry.decided)));
    }

    /// The open minutes of a hole: a weekend is no hole, a Friday's last two hours are.
    #[test]
    fn a_weekend_between_the_last_bar_and_the_first_live_bar_is_no_hole() {
        let root = Path::new("/nonexistent");
        let (closes, length) = qrp_data::Market::Fx.closed_weekly();
        let minute = 60_000;
        // The last minute before the close, and the first live minute at the open.
        assert_eq!(
            open_minutes_between(root, "USD_JPY", closes - minute, closes + length),
            0
        );
        assert_eq!(
            open_minutes_between(
                root,
                "USD_JPY",
                closes - minute,
                closes + length + 5 * minute
            ),
            5
        );
        // A last bar two hours before the close: the hour and more of open market left.
        let held = closes - 120 * minute;
        let open = open_minutes_between(root, "USD_JPY", held, closes + length);
        assert_eq!(open, 119);
        assert!(open > hole_minutes_from(15));
        // The weekend's hours are not kept where the values are invented, nor for DIG/JPY.
        assert_eq!(hole_minutes_from(1), 30);
        assert_eq!(hole_minutes_from(15), 30);
        assert_eq!(hole_minutes_from(60), 120);
    }

    /// The wait for the history to fill a hole: it ends when a round has ended since the
    /// hole was first seen, when the round is overdue, and never starts for a pair that is
    /// not followed.
    #[test]
    fn the_wait_for_the_history_to_fill_a_hole_ends_with_a_round_or_when_it_is_overdue() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let wall = 1_800_000_000_000_i64;
        // Not followed: nothing to wait for, whatever the hole.
        assert_eq!(hole_note(root, "USD_JPY", "s1", Some(500), wall), None);
        crate::fx_follow::following(root, &["USD_JPY"], 15);
        // No hole: nothing, and what was seen is forgotten.
        assert_eq!(hole_note(root, "USD_JPY", "s1", None, wall), None);
        let waiting = hole_note(root, "USD_JPY", "s1", Some(500), wall).unwrap();
        assert_eq!(
            (waiting.minutes, waiting.waited_ms, waiting.gave_up),
            (500, 0, false)
        );
        // Still waiting a few minutes later; each Strategy of the pair is waited for apart.
        let later = hole_note(root, "USD_JPY", "s1", Some(500), wall + 5 * 60_000).unwrap();
        assert_eq!((later.waited_ms, later.gave_up), (5 * 60_000, false));
        let other = hole_note(root, "USD_JPY", "s2", Some(500), wall + 5 * 60_000).unwrap();
        assert_eq!((other.waited_ms, other.gave_up), (0, false));
        // A round that ended before the hole was seen does not end the wait; one after does,
        // whatever it did (it failed, stopped at its batches' limit, had nothing for a holiday).
        crate::fx_follow::round_ended(root, "USD_JPY", wall - 1);
        assert!(
            !hole_note(root, "USD_JPY", "s1", Some(500), wall + 6 * 60_000)
                .unwrap()
                .gave_up
        );
        crate::fx_follow::round_ended(root, "USD_JPY", wall + 7 * 60_000);
        assert!(
            hole_note(root, "USD_JPY", "s1", Some(500), wall + 8 * 60_000)
                .unwrap()
                .gave_up
        );
        // A hole that closed and opens again is waited for anew.
        assert_eq!(
            hole_note(root, "USD_JPY", "s1", None, wall + 9 * 60_000),
            None
        );
        assert!(
            !hole_note(root, "USD_JPY", "s1", Some(500), wall + 10 * 60_000)
                .unwrap()
                .gave_up
        );
        // No round at all (the thread is stuck): given up after one interval and its time.
        crate::fx_follow::following(root, &["EUR_JPY"], 15);
        assert!(
            !hole_note(root, "EUR_JPY", "s1", Some(500), wall)
                .unwrap()
                .gave_up
        );
        assert!(
            !hole_note(
                root,
                "EUR_JPY",
                "s1",
                Some(500),
                wall + (15 * 60_000 + HISTORY_ROUND_MS)
            )
            .unwrap()
            .gave_up
        );
        assert!(
            hole_note(
                root,
                "EUR_JPY",
                "s1",
                Some(500),
                wall + (15 * 60_000 + HISTORY_ROUND_MS + 1)
            )
            .unwrap()
            .gave_up
        );
    }

    /// Live bars that begin after a hole of the stored bars (the feed was down, the history
    /// not yet taken in) wait for the history: they are not joined to the stored bars, so no
    /// call is written from across the hole and nothing is handed to the orders' worker.
    /// When the round that fetches the history has ended and the hole is still there, they
    /// are joined as they are, and an exit is handed over, an entry is not.
    #[test]
    fn live_bars_after_a_hole_wait_for_the_history_and_order_nothing_meanwhile() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        // Rises to minute 180, to 150.5 by 300, falls to 150.25 by 400, then stays at 150.18.
        let level = |m: i64| -> f64 {
            if m < 180 {
                150.0 + m as f64 * 0.001
            } else if m < 300 {
                150.18 + (m - 180) as f64 * 0.0027
            } else if m < 400 {
                150.5 - (m - 300) as f64 * 0.0025
            } else if m < 420 {
                150.18
            } else {
                150.18 + (m - 419) as f64 * 0.001
            }
        };
        let bar = |m: i64| qrp_data::FxBar {
            open_time: first + m * qrp_data::FX_MINUTE_MICROS,
            bid: [level(m); 4],
            ask: [level(m) + 0.002; 4],
        };
        let store = |root: &Path, range: std::ops::Range<i64>| {
            let plane = qrp_data::DataPlane::new(root);
            let mut ingest = plane.ingest().unwrap();
            let bars: Vec<_> = range.map(bar).collect();
            ingest.add_fx_bars("USD_JPY", &bars).unwrap();
            ingest.publish().unwrap();
        };
        let strategy = |root: &Path| {
            let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nmax_bars(1)";
            qrp_strategy::StrategyStore::new(root)
                .save(None, "上げのあと", script, "2024-03-01T00:00:00Z")
                .unwrap()
                .strategy_id
        };
        let live_of = |root: &Path, range: std::ops::Range<i64>| {
            let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let lines: String = range
                .clone()
                .map(|m| {
                    let b = bar(m);
                    let live = crate::fx_live::Bar {
                        t: b.open_time / MICROS_PER_MS,
                        bid: b.bid,
                        ask: b.ask,
                        ticks: 3,
                        first: 0,
                        last: 0,
                        gap: false,
                        hl_ms: None,
                    };
                    format!("{}\n", serde_json::to_string(&live).unwrap())
                })
                .collect();
            std::fs::write(&file, lines).unwrap();
            let clock = first / MICROS_PER_MS + range.end * 60_000 + 500;
            crate::fx_live::FxLive::with_clock(root, Box::new(move || clock))
        };
        let calls_of = |root: &Path| -> Vec<Value> {
            let (_, answer) = body(ok(list(root)));
            answer["pairs"]["USD_JPY"]["bindings"][0]["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| json!([c["entry"], c["decided"], c["filled"], c["reason"]]))
                .collect()
        };
        let hole_lines = |root: &Path| -> Vec<Value> {
            let log: String = std::fs::read_dir(root.join("fx").join("log"))
                .unwrap()
                .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
                .collect();
            log.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
                .map(|l| l["hole"].clone())
                .collect()
        };
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let wall = || crate::clock::now_millis() as i64;

        // The stored bars end at minute 180; the live bars begin at 400, a hole of 220 minutes.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        store(root, 0..180);
        let id = strategy(root);
        ok(put(root, &previews, ("USD_JPY", &id), &on, since));
        let before = calls_of(root);
        let account = account(root);
        let pressed = json!({"human_confirmed": true, "auto": {"account": account, "size": "100", "cross_pips": "0.3"}});
        ok(mark(root, ("USD_JPY", &id), &pressed, since + 1));
        let _ = crate::fx_orders::auto::taken();
        crate::fx_follow::following(root, &["USD_JPY"], 15);
        let live = live_of(root, 400..435);
        live_bar(root, &previews, &live, "USD_JPY", None);
        // Waiting: the calls are those of the stored bars alone, nothing is handed over, and
        // the look says so.
        assert_eq!(calls_of(root), before);
        assert!(crate::fx_orders::auto::taken().is_empty());
        let seen = hole_lines(root);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["gave_up"], false, "{seen:?}");
        assert_eq!(seen[0]["minutes"], 220, "{seen:?}");
        live_bar(root, &previews, &live, "USD_JPY", None);
        assert_eq!(calls_of(root), before);
        assert!(crate::fx_orders::auto::taken().is_empty());
        // The calls of the stored bars written down again (the record was lost): they are new
        // to it, and still nothing is handed over from a look that waited.
        std::fs::remove_file(calls_path(root, "USD_JPY", &id)).unwrap();
        live_bar(root, &previews, &live, "USD_JPY", None);
        assert_eq!(calls_of(root), before);
        assert!(
            crate::fx_orders::auto::taken().is_empty(),
            "a look that waited for the history hands nothing over"
        );
        // A round of the history ended and the hole is still there: the live bars are joined
        // as they are. What it calls is written; an entry is not handed over.
        crate::fx_follow::round_ended(root, "USD_JPY", wall() + 60_000);
        live_bar(root, &previews, &live, "USD_JPY", None);
        let joined = calls_of(root);
        assert_ne!(joined, before, "the live bars are judged now");
        let handed = crate::fx_orders::auto::taken();
        assert!(
            handed.iter().all(|(_, signal)| !signal.entry),
            "no entry from across a hole: {handed:?}"
        );
        let seen = hole_lines(root);
        assert_eq!(seen.last().unwrap()["gave_up"], true, "{seen:?}");
        // The entry the live bars call on their last bar (decided at minute 435) is written
        // down, and it is the entry that is not handed over.
        let at = since + 435 * 60_000;
        assert!(
            joined.contains(&json!([true, at, Value::Null, Value::Null])),
            "{joined:?}"
        );
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        assert!(log.contains("\"entries_held_back_for_a_hole\":1"), "{log}");

        // The history comes: the stored bars reach the live bars, no hole, the calls are those
        // of the whole bars.
        let whole = tempfile::tempdir().unwrap();
        store(whole.path(), 0..435);
        let id2 = strategy(whole.path());
        ok(put(whole.path(), &previews, ("USD_JPY", &id2), &on, since));
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path();
        store(root2, 0..180);
        let id3 = strategy(root2);
        ok(put(root2, &previews, ("USD_JPY", &id3), &on, since));
        crate::fx_follow::following(root2, &["USD_JPY"], 15);
        store(root2, 180..400);
        live_bar(root2, &previews, &live_of(root2, 400..435), "USD_JPY", None);
        assert_eq!(calls_of(root2), calls_of(whole.path()));
        assert_eq!(hole_lines(root2).last().unwrap(), &Value::Null);

        // A pair that is not followed: no history is to come, the live bars are joined at once.
        let dir3 = tempfile::tempdir().unwrap();
        let root3 = dir3.path();
        store(root3, 0..180);
        let id4 = strategy(root3);
        ok(put(root3, &previews, ("USD_JPY", &id4), &on, since));
        live_bar(root3, &previews, &live_of(root3, 400..435), "USD_JPY", None);
        assert_ne!(calls_of(root3), before);
        assert_eq!(hole_lines(root3).last().unwrap(), &Value::Null);
    }

    /// The world of the tests of rates that do not move: stored bars to minute 180 (a wave), then
    /// the rates stay where the last stored bar closed until `flat_to`, then they fall.
    fn unmoving_world(flat_to: i64) -> impl Fn(i64) -> qrp_data::FxBar {
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let wave = |m: i64| 150.0 + ((m as f64) / 11.0).sin() * 0.05 + m as f64 * 0.0003;
        move |m: i64| {
            let level = if m < 180 {
                wave(m)
            } else if m < flat_to {
                wave(179)
            } else {
                wave(179) - (m - flat_to + 1) as f64 * 0.001
            };
            qrp_data::FxBar {
                open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                bid: [level; 4],
                ask: [level + 0.002; 4],
            }
        }
    }

    /// The live bars of the minutes in `range`, written as the receiver writes them, and the
    /// receiver with a clock just after them.
    fn live_minutes(
        root: &Path,
        bar: &impl Fn(i64) -> qrp_data::FxBar,
        range: std::ops::Range<i64>,
    ) -> Arc<crate::fx_live::FxLive> {
        live_minutes_without(root, bar, range, &[])
    }

    /// [`live_minutes`] without the minutes `missing` (a minute no rate came in).
    fn live_minutes_without(
        root: &Path,
        bar: &impl Fn(i64) -> qrp_data::FxBar,
        range: std::ops::Range<i64>,
        missing: &[i64],
    ) -> Arc<crate::fx_live::FxLive> {
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: String = range
            .clone()
            .filter(|m| !missing.contains(m))
            .map(|m| {
                let b = bar(m);
                let live = crate::fx_live::Bar {
                    t: b.open_time / MICROS_PER_MS,
                    bid: b.bid,
                    ask: b.ask,
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: false,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file, lines).unwrap();
        let clock = first / MICROS_PER_MS + range.end * 60_000 + 500;
        crate::fx_live::FxLive::with_clock(root, Box::new(move || clock))
    }

    fn unmoving_strategy(root: &Path, frame: &str) -> String {
        unmoving_strategy_for(root, frame, 2)
    }

    fn unmoving_strategy_for(root: &Path, frame: &str, max_bars: u32) -> String {
        let script = format!(
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = {frame})\nentry(m.close <= rolling_min(m.close, 5))\nmax_bars({max_bars})"
        );
        qrp_strategy::StrategyStore::new(root)
            .save(None, "安値", &script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id
    }

    fn store_minutes(
        root: &Path,
        bar: &impl Fn(i64) -> qrp_data::FxBar,
        ranges: impl IntoIterator<Item = std::ops::Range<i64>>,
    ) {
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        let bars: Vec<_> = ranges.into_iter().flat_map(|r| r.map(bar)).collect();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
    }

    fn calls_in(root: &Path) -> Vec<Value> {
        let (_, answer) = body(ok(list(root)));
        answer["pairs"]["USD_JPY"]["bindings"][0]["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| json!([c["entry"], c["decided"], c["filled"], c["reason"]]))
            .collect()
    }

    fn signal_lines(root: &Path) -> Vec<Value> {
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        log.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect()
    }

    /// Looks every minute over the live bars `from..m` of the world `bar`, the bindings marked
    /// for orders; what is handed to the orders' worker at each look: (look, entry, decided).
    fn per_minute_looks(
        root: &Path,
        previews: &Previews,
        bar: &impl Fn(i64) -> qrp_data::FxBar,
        (from, looks): (i64, std::ops::RangeInclusive<i64>),
        missing: &[i64],
    ) -> Vec<(i64, bool, i64)> {
        let mut handed = Vec::new();
        for m in looks {
            let live = live_minutes_without(root, bar, from..m, missing);
            live_bar(root, previews, &live, "USD_JPY", None);
            for (_, signal) in crate::fx_orders::auto::taken() {
                handed.push((m, signal.entry, signal.decided));
            }
        }
        handed
    }

    fn marked_for_orders(root: &Path, previews: &Previews, id: &str, since: i64, mark: bool) {
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, previews, ("USD_JPY", id), &on, since));
        if mark {
            let pressed = json!({"human_confirmed": true, "auto": {"account": account(root), "size": "100", "cross_pips": "0.3"}});
            ok(super::mark(root, ("USD_JPY", id), &pressed, since + 1));
        }
        let _ = crate::fx_orders::auto::taken();
    }

    /// Rates that do not move (the market closed, the source repeating its last rate; Issue
    /// 旧番号 1907): the bars from the [`crate::fx_live::UNCHANGED_FROM`]th of the run on are not given
    /// to the judgement, so nothing is decided while they go on (an exit by `max_bars` or an entry
    /// alike), the minutes before that are judged as they came (an entry is handed), and when the
    /// rates move again the entries decided are written down and not handed until the history
    /// has come over the run. The looks are those of every minute, as they come.
    #[test]
    fn nothing_is_decided_while_the_rates_do_not_move_and_entries_go_again_after_the_history() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(260);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        store_minutes(root, &bar, std::iter::once(0..180));
        let id = unmoving_strategy(root, "m1");
        let previews = queue();
        let since = first / MICROS_PER_MS;
        marked_for_orders(root, &previews, &id, since, true);
        // The look at the end of minute m has the live bars 180..m: the first of them repeats
        // the last stored bar, so the run is m - 180 bars long at the look.
        let handed = per_minute_looks(root, &previews, &bar, (180, 181..=275), &[]);
        let ten = crate::fx_live::UNCHANGED_FROM as i64;
        let hold = crate::fx_live::FLAT_HOLD_FROM as i64;
        // While the run is short its bars are judged as they came: entries and exits are handed.
        assert!(
            handed.iter().any(|(m, entry, _)| *entry && *m < 180 + hold),
            "{handed:?}"
        );
        assert!(
            handed.iter().any(|(m, entry, _)| !*entry && *m < 180 + ten),
            "{handed:?}"
        );
        // From the look the run is `hold` long no entry is handed (written, not handed); from
        // the look bars are left out nothing is decided, and when the rates move again (from
        // minute 260) the entries are not handed either, the exits are.
        for (m, entry, decided) in &handed {
            assert!(
                (*m < 180 + hold) || (!*entry && (*m < 180 + ten || *m > 260)),
                "a call decided at {decided} was handed over at look {m}: {handed:?}"
            );
        }
        assert!(
            handed.iter().any(|(m, entry, _)| !*entry && *m > 260),
            "{handed:?}"
        );
        // No call of the record is decided in the minutes of the run that were not given.
        let calls = calls_in(root);
        let (kept_to, moved_at) = (since + (180 + ten) * 60_000, since + 260 * 60_000);
        assert!(
            calls
                .iter()
                .all(|c| !(c[1].as_i64().unwrap() > kept_to + 60_000
                    && c[1].as_i64().unwrap() < moved_at)),
            "{calls:?}"
        );
        // The entries decided from minute 260 are written down all the same, and the look says
        // how many it held back.
        assert!(
            calls
                .iter()
                .any(|c| c[0] == json!(true) && c[1].as_i64().unwrap() >= moved_at),
            "{calls:?}"
        );
        let lines = signal_lines(root);
        let held_back: i64 = lines
            .iter()
            .map(|l| {
                l["entries_held_back_for_unchanged_rates"]
                    .as_i64()
                    .unwrap_or(0)
            })
            .sum();
        assert!(held_back > 0);
        let longest = lines
            .iter()
            .filter(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
            .map(|l| {
                (
                    l["unchanged_dropped"].as_u64().unwrap(),
                    l["unchanged_end"].as_u64().unwrap(),
                )
            })
            .max()
            .unwrap();
        // 80 unchanged bars at the longest look: from the 10th the bars are left out.
        assert!(longest.0 >= 60 && longest.1 >= 79, "{longest:?}");
        // The history takes over (the stored bars reach minute 275): the run is behind the stored
        // bars, and the entries the falling rates call are handed again.
        store_minutes(root, &bar, std::iter::once(180..275));
        let _ = crate::fx_orders::auto::taken();
        let handed = per_minute_looks(root, &previews, &bar, (275, 276..=290), &[]);
        assert!(
            handed.iter().any(|(_, entry, _)| *entry),
            "entries are handed again once the history has come over the run: {handed:?}"
        );
    }

    /// A position held through a run of unchanged rates is not ended by `max_bars` while the
    /// rates stand still, and the calls over the run are those of a trial over the bars given
    /// (QV on 旧番号 1908: a real closure, stored bars none for it, `max_bars(30)`): the trial over the
    /// stored bars alone ends it after the closure, and so does the judgement over the live bars.
    #[test]
    fn a_position_held_through_a_closure_is_ended_after_it_as_a_trial_over_the_bars_ends_it() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(400);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let ten = crate::fx_live::UNCHANGED_FROM as i64;
        for (frame, max_bars) in [("m1", 30), ("m1", 2), ("m5", 3)] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            store_minutes(root, &bar, std::iter::once(0..180));
            let id = unmoving_strategy_for(root, frame, max_bars);
            marked_for_orders(root, &previews, &id, since, true);
            // The live bars: the unchanged run from 180 to 400, then the rates fall on; looked at
            // every minute as they come.
            let handed = per_minute_looks(root, &previews, &bar, (180, 181..=430), &[]);
            let judged = calls_in(root);
            // No exit is handed over from the look the run is long to the one the rates move at.
            assert!(
                handed
                    .iter()
                    .all(|(m, entry, _)| *entry || !(180 + ten + 1..=400).contains(m)),
                "{frame} {max_bars}: {handed:?}"
            );
            // The same bars as stored ones: the minutes the judgement was given (the first of the
            // run's bars repeats the last stored one, so 9 of them, 180..189), and then the
            // minutes after the run.
            let whole = tempfile::tempdir().unwrap();
            store_minutes(whole.path(), &bar, [0..179 + ten, 400..430]);
            let id2 = unmoving_strategy_for(whole.path(), frame, max_bars);
            let on = json!({"human_confirmed": true, "version": 1, "signal": true});
            ok(put(whole.path(), &previews, ("USD_JPY", &id2), &on, since));
            assert_eq!(judged, calls_in(whole.path()), "{frame} {max_bars}");
            assert!(judged.len() > 3, "{judged:?}");
            // With `max_bars(30)` the position taken before the run is held through it: its exit
            // is decided after the rates have moved, not in the run.
            if max_bars == 30 {
                let exit = judged
                    .iter()
                    .find(|c| c[0] == json!(false) && c[3] == json!("MAX_BARS"))
                    .unwrap_or_else(|| panic!("{judged:?}"));
                assert!(exit[1].as_i64().unwrap() >= since + 400 * 60_000, "{exit}");
            }
        }
    }

    /// A minute that lacks inside a run does not begin the count again (QV on 旧番号 1908: the exits
    /// handed over went from 20 to 60 with one minute missing): the calls and the calls handed
    /// are those of the run without the missing minute.
    #[test]
    fn a_minute_that_lacks_inside_a_run_of_unchanged_rates_changes_nothing() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(400);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let mut seen = Vec::new();
        for missing in [
            vec![],
            vec![200],
            vec![200, 201],
            vec![190, 195, 230, 231, 300],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            store_minutes(root, &bar, std::iter::once(0..180));
            let id = unmoving_strategy_for(root, "m1", 30);
            marked_for_orders(root, &previews, &id, since, true);
            let handed = per_minute_looks(root, &previews, &bar, (180, 181..=430), &missing);
            let exits = handed.iter().filter(|(_, entry, _)| !*entry).count();
            let entries = handed.iter().filter(|(_, entry, _)| *entry).count();
            // The calls, and the handed ones of the run (the missing minutes' bars are not
            // there, so what is decided there is not either).
            let judged: Vec<Value> = calls_in(root)
                .into_iter()
                .filter(|c| c[1].as_i64().unwrap() > since + 200 * 60_000)
                .collect();
            seen.push((missing, entries, exits, judged));
        }
        let (_, entries, exits, judged) = &seen[0];
        for (missing, entries_n, exits_n, judged_n) in &seen[1..] {
            assert_eq!(
                (entries_n, exits_n),
                (entries, exits),
                "minutes {missing:?} missing"
            );
            assert_eq!(judged_n, judged, "minutes {missing:?} missing");
        }
        assert!(*exits <= 20, "{seen:?}");
    }

    /// The history comes over a part of the run (QV on 旧番号 1908: the stored bars reach into the
    /// run): the run goes on from the stored bars, so the live bars that were left out stay out
    /// and no call of the past is added (the calls are those of a trial over the stored bars and
    /// the bars after the run).
    #[test]
    fn a_history_that_reaches_into_a_run_of_unchanged_rates_leaves_the_rest_of_it_out() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(400);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        store_minutes(root, &bar, std::iter::once(0..180));
        let id = unmoving_strategy_for(root, "m1", 30);
        marked_for_orders(root, &previews, &id, since, true);
        // The run has gone on to minute 300 (and the live bars of the minutes of it are given
        // the first nine), then the history brings the official bars of minutes 180..240.
        let _ = per_minute_looks(root, &previews, &bar, (180, 181..=300), &[]);
        let before = calls_in(root);
        store_minutes(root, &bar, std::iter::once(180..240));
        let handed = per_minute_looks(root, &previews, &bar, (240, 241..=430), &[]);
        let judged = calls_in(root);
        // The stored bars are given as they are (the history is the source's own), and the live
        // bars from 240 on are of the run: none is given. The calls are those of the stored
        // bars 0..240 and the minutes after the run.
        let whole = tempfile::tempdir().unwrap();
        store_minutes(whole.path(), &bar, [0..240, 400..430]);
        let id2 = unmoving_strategy_for(whole.path(), "m1", 30);
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(whole.path(), &previews, ("USD_JPY", &id2), &on, since));
        assert_eq!(judged, calls_in(whole.path()));
        // The calls decided before the history came are still there, and the ones the history
        // brought (the minutes it covers, 180..240) are the trial's over them; nothing is decided
        // in 240..400 (the run's bars that are not given).
        assert!(judged.len() >= before.len());
        assert!(
            judged.iter().all(|c| {
                let at = c[1].as_i64().unwrap();
                !(at > since + 241 * 60_000 && at < since + 400 * 60_000)
            }),
            "{judged:?}"
        );
        // And what the history brought into the past is not handed over as an entry.
        assert!(
            handed
                .iter()
                .all(|(_, entry, decided)| !*entry || *decided >= since + 400 * 60_000),
            "{handed:?}"
        );
    }

    /// A closure the source has no bars for (2026-12-25): the rounds ask for the bars and are
    /// told there are none, and say they are final up to two minutes before now. The live bars of
    /// the minutes before that are not the source's and are left out, so after the first
    /// minutes nothing is decided and nothing handed (the position held waits as it does for a
    /// trial over the source's bars alone), and the minutes after it are judged again.
    #[test]
    fn live_bars_the_source_is_final_past_and_has_none_of_decide_nothing() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(400);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let (hold, ten) = (
            crate::fx_live::FLAT_HOLD_FROM as i64,
            crate::fx_live::UNCHANGED_FROM as i64,
        );
        for (frame, max_bars) in [("m1", 30u32), ("m1", 2), ("m5", 3)] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            store_minutes(root, &bar, std::iter::once(0..180));
            let id = unmoving_strategy_for(root, frame, max_bars);
            marked_for_orders(root, &previews, &id, since, true);
            crate::fx_follow::following(root, &["USD_JPY"], 5);
            let mut handed = Vec::new();
            for m in 181..=430 {
                // The source's bars are final up to two minutes before the look; from minute
                // 400 it has them (the market has opened).
                crate::fx_follow::round_reached(root, "USD_JPY", since + (m - 2) * 60_000);
                if m > 402 {
                    store_minutes(root, &bar, std::iter::once(400..m - 2));
                }
                let live = live_minutes_without(root, &bar, 180..m, &[]);
                live_bar(root, &previews, &live, "USD_JPY", None);
                for (_, signal) in crate::fx_orders::auto::taken() {
                    handed.push((m, signal.entry, signal.decided));
                }
            }
            let judged = calls_in(root);
            let at = |t: i64| (t - since) / 60_000;
            // Entries are handed only before the run is `hold` long (the minutes the rates seem
            // to move), and after the bars are left out, in the closure, nothing is handed.
            for (m, entry, decided) in &handed {
                assert!(
                    (*m < 180 + hold) || !*entry && *m < 180 + ten || *m > 400,
                    "{frame} {max_bars}: a call decided at {} handed at look {m}: {handed:?}",
                    at(*decided)
                );
            }
            // Nothing is decided in the closure after its first minutes.
            assert!(
                judged
                    .iter()
                    .all(|c| !(195..400).contains(&at(c[1].as_i64().unwrap()))),
                "{frame} {max_bars}: {judged:?}"
            );
            // The log says how many bars were not the source's.
            let dropped = signal_lines(root)
                .iter()
                .filter_map(|l| l["unofficial_dropped"].as_u64())
                .max()
                .unwrap();
            assert!(dropped > 100, "{frame} {max_bars}: {dropped}");
            crate::fx_follow::following(root, &[], 5);
        }
    }

    /// The Service is started again in the middle of a closure: what the rounds said of the
    /// source's bars is in memory only, so until the first round has answered the live bars of
    /// the closure are not trusted: the view's bars alone are judged and nothing is handed over
    /// (the first 14 bars of the run would count in `max_bars` again, and an exit decided at a
    /// bar 110 minutes old was handed over).
    #[test]
    fn a_service_started_again_in_a_closure_judges_the_views_bars_alone_until_the_first_round_has_answered()
     {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(1000);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        for (frame, max_bars) in [("m1", 30u32), ("m1", 2), ("m5", 3)] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            store_minutes(root, &bar, std::iter::once(0..180));
            let id = unmoving_strategy_for(root, frame, max_bars);
            marked_for_orders(root, &previews, &id, since, true);
            crate::fx_follow::following(root, &["USD_JPY"], 5);
            for m in 181..=300 {
                crate::fx_follow::round_reached(root, "USD_JPY", since + (m - 2) * 60_000);
                let live = live_minutes_without(root, &bar, 180..m, &[]);
                live_bar(root, &previews, &live, "USD_JPY", None);
            }
            let before = calls_in(root);
            let _ = crate::fx_orders::auto::taken();
            // The Service is started again: the rounds are registered, none has answered.
            crate::fx_follow::following(root, &[], 5);
            crate::fx_follow::following(root, &["USD_JPY"], 5);
            let mut handed = Vec::new();
            for m in 301..=310 {
                let live = live_minutes_without(root, &bar, 180..m, &[]);
                live_bar(root, &previews, &live, "USD_JPY", None);
                for (_, signal) in crate::fx_orders::auto::taken() {
                    handed.push((m, signal.entry, (signal.decided - since) / 60_000));
                }
            }
            let after = calls_in(root);
            assert_eq!(handed, [], "{frame} {max_bars}");
            assert_eq!(before, after, "{frame} {max_bars}");
            let waited = signal_lines(root)
                .iter()
                .filter(|l| l["waiting_for_round"] == json!(true))
                .count();
            assert!(waited >= 10, "{frame} {max_bars}: {waited}");
            // The first round has answered: the source's bars are final to two minutes ago, the
            // closure's bars are left out and what was decided stays as it was.
            crate::fx_follow::round_reached(root, "USD_JPY", since + 308 * 60_000);
            let live = live_minutes_without(root, &bar, 180..311, &[]);
            live_bar(root, &previews, &live, "USD_JPY", None);
            assert!(crate::fx_orders::auto::taken().is_empty());
            assert_eq!(calls_in(root), after, "{frame} {max_bars}");
            crate::fx_follow::following(root, &[], 5);
        }
    }

    /// A run of unchanged rates after a hole of the stored bars: the wait for the history comes
    /// first (nothing is judged from the live bars), and when it is over the bars that are kept
    /// are joined and no entry is handed over.
    #[test]
    fn unchanged_rates_after_a_hole_wait_for_the_history_and_hand_no_entry_over() {
        let _alone = serial();
        let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
        let bar = unmoving_world(500);
        let previews = queue();
        let since = first / MICROS_PER_MS;
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        store_minutes(root, &bar, std::iter::once(0..180));
        let id = unmoving_strategy(root, "m1");
        ok(put(root, &previews, ("USD_JPY", &id), &on, since));
        let before = calls_in(root);
        let pressed = json!({"human_confirmed": true, "auto": {"account": account(root), "size": "100", "cross_pips": "0.3"}});
        ok(mark(root, ("USD_JPY", &id), &pressed, since + 1));
        let _ = crate::fx_orders::auto::taken();
        crate::fx_follow::following(root, &["USD_JPY"], 15);
        // The feed was down to minute 300, then the rates came and did not move.
        let flat = |m: i64| qrp_data::FxBar {
            open_time: first + m * qrp_data::FX_MINUTE_MICROS,
            ..bar(179)
        };
        let live = live_minutes(root, &flat, 300..420);
        live_bar(root, &previews, &live, "USD_JPY", None);
        assert_eq!(calls_in(root), before);
        assert!(crate::fx_orders::auto::taken().is_empty());
        crate::fx_follow::round_ended(root, "USD_JPY", crate::clock::now_millis() as i64 + 60_000);
        live_bar(root, &previews, &live, "USD_JPY", None);
        let handed = crate::fx_orders::auto::taken();
        assert!(
            handed.iter().all(|(_, signal)| !signal.entry),
            "no entry after a hole and from unchanged rates: {handed:?}"
        );
        let lines = signal_lines(root);
        let last = lines
            .iter()
            .rfind(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
            .unwrap();
        assert_eq!(last["hole"]["gave_up"], true, "{last}");
        assert!(last["unchanged_dropped"].as_u64().unwrap() > 0, "{last}");
    }

    /// The bars of a history that is taken in (oldest first, a batch at a time, a look after
    /// each: the rounds of `fx-follow`) give the calls the whole history gives, whatever the
    /// batches, and a look of the history alone hands nothing to the orders' worker (Issue
    /// 旧番号 1887: what a catching-up pair's bars may do to the signals and the orders).
    #[test]
    fn a_history_taken_in_in_batches_gives_the_calls_of_the_whole_and_orders_nothing() {
        let _alone = serial();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let calls_of = |root: &Path| -> Vec<Value> {
            let (_, answer) = body(ok(list(root)));
            answer["pairs"]["USD_JPY"]["bindings"][0]["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    json!([
                        c["entry"],
                        c["side"],
                        c["decided"],
                        c["filled"],
                        c["price"],
                        c["reason"]
                    ])
                })
                .collect()
        };
        let previews = queue();
        let (whole, id, first) = world_of(180);
        ok(put(whole.path(), &previews, ("USD_JPY", &id), &on, first));
        let expected = calls_of(whole.path());
        assert_eq!(expected.len(), 7);
        for stops in [
            vec![1, 16, 17, 30, 31, 45, 60, 100, 179],
            vec![15, 30, 45, 60, 75, 90, 105, 120, 135, 150, 165],
            vec![2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
        ] {
            let (dir, id, first) = world_of(stops[0]);
            let root = dir.path();
            let account = account(root);
            ok(put(root, &previews, ("USD_JPY", &id), &on, first));
            let pressed = json!({"human_confirmed": true, "auto": {"account": account, "size": "100", "cross_pips": "0.3"}});
            ok(mark(root, ("USD_JPY", &id), &pressed, first + 1));
            let _ = crate::fx_orders::auto::taken();
            let mut stored = stops[0];
            for next in stops[1..].iter().copied().chain([180]) {
                let plane = qrp_data::DataPlane::new(root);
                let mut ingest = plane.ingest().unwrap();
                let batch: Vec<_> = (stored..next).map(minute_bar).collect();
                ingest.add_fx_bars("USD_JPY", &batch).unwrap();
                ingest.publish().unwrap();
                stored = next;
                look(
                    root,
                    &previews,
                    &Trigger::Bars { following: true },
                    ("USD_JPY", None),
                    &|| first + 1,
                );
            }
            assert_eq!(calls_of(root), expected, "batches {stops:?}");
            assert!(
                crate::fx_orders::auto::taken().is_empty(),
                "a look of the history alone hands over nothing: {stops:?}"
            );
        }
    }

    /// A mark taken off while the bars were judged (the look still holds the binding as it
    /// was read before): the calls are written down, and nothing is handed to the orders'
    /// worker with the mark that was.
    #[test]
    fn a_mark_taken_off_while_the_bars_were_judged_hands_nothing_over() {
        let _alone = serial();
        let (dir, _, first) = world_of(180);
        let root = dir.path();
        let previews = queue();
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nstop_loss(0.002)\ntake_profit(0.05)\nmax_bars(2)";
        let id = qrp_strategy::StrategyStore::new(root)
            .save(None, "上げのあと 印を外す", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, &previews, ("USD_JPY", &id), &on, first));
        let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: String = (180..210)
            .map(|m| {
                let bar = minute_bar(m);
                let live = crate::fx_live::Bar {
                    t: bar.open_time / MICROS_PER_MS,
                    bid: bar.bid,
                    ask: bar.ask,
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: false,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file, lines).unwrap();
        let clock = first + 210 * 60_000 + 500;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || clock));
        let account = account(root);
        let pressed = json!({"human_confirmed": true, "auto": {"account": account, "size": "100", "cross_pips": "0.3"}});
        ok(mark(root, ("USD_JPY", &id), &pressed, first + 1));
        // The binding as the look read it, with the mark; then the mark is taken off.
        let before = read_watch(root).ok().unwrap();
        let marked = before.binding("USD_JPY", &id).unwrap().clone();
        assert!(marked.auto.is_some());
        let none = json!({"human_confirmed": true, "auto": null});
        ok(mark(root, ("USD_JPY", &id), &none, first + 2));
        look_one(
            root,
            &previews,
            &Trigger::Live(&live, None),
            "USD_JPY",
            &marked,
            &|| clock,
        );
        assert!(crate::fx_orders::auto::taken().is_empty());
        // The calls themselves were written down.
        assert_eq!(
            last_call(root, "USD_JPY", &id),
            Some((true, first + 210 * 60_000))
        );
    }

    #[test]
    fn a_bound_strategy_with_its_signals_on_writes_down_the_calls_from_then_and_nothing_else() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        // Turned on at the start of the bars: every call of them is written down at once.
        let (status, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        assert_eq!(status, 200, "{answer}");
        let pair = &answer["pairs"]["USD_JPY"]["bindings"][0];
        assert_eq!(
            (pair["signal"].clone(), pair["since"].clone()),
            (json!(true), json!(first))
        );
        let calls = pair["calls"].as_array().unwrap();
        // Three trades of two bars, and the entry still held: 3 × 2 + 1, the newest first.
        assert_eq!(calls.len(), 7, "{answer}");
        assert!(
            calls
                .iter()
                .all(|c| c["recorded"] == first && c["strategy"]["id"] == id.as_str())
        );
        assert_eq!(calls[0]["entry"], true);
        // Bar 0 has no bar before it: the first judged is bar 1, filled at the open of bar 2.
        assert_eq!(calls[6]["decided"], first + 30 * 60_000);
        assert_eq!(calls[6]["filled"], first + 30 * 60_000);
        // The judging and the writing are in the minute views' log, with counts, not prices.
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        let lines: Vec<Value> = log
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let judged = lines.iter().find(|l| l["event"] == "fx_signals").unwrap();
        assert_eq!(
            (judged["trigger"].clone(), judged["calls_found"].clone()),
            (json!("button"), json!(7))
        );
        let written = lines
            .iter()
            .find(|l| l["event"] == "fx_signals_written")
            .unwrap();
        assert_eq!(written["new_calls"], 7);
        assert!(!log.contains("150."), "no price in the log");
        // The bars again: nothing new.
        look(
            root,
            &previews,
            &Trigger::Bars { following: true },
            ("USD_JPY", None),
            &|| first + 1,
        );
        let (_, again) = body(ok(list(root)));
        assert_eq!(again["pairs"]["USD_JPY"]["bindings"][0]["total_calls"], 7);
        assert_eq!(
            again["pairs"]["USD_JPY"]["bindings"][0]["checked"],
            first + 1
        );
        // Turned on again after the bars (the calls written down cleared): nothing is
        // written for them.
        let late = first + 3 * 3_600_000;
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, late)));
        // Still on with the same Strategy: it stays on from the first time.
        assert_eq!(answer["pairs"]["USD_JPY"]["bindings"][0]["since"], first);
        let off = json!({"human_confirmed": true, "version": 1, "signal": false});
        ok(put(root, &previews, ("USD_JPY", &id), &off, late));
        std::fs::remove_file(calls_path(root, "USD_JPY", &id)).unwrap();
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, late)));
        assert_eq!(answer["pairs"]["USD_JPY"]["bindings"][0]["since"], late);
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["calls"],
            json!([])
        );
        // Off: the binding stays and looks at nothing; unbound: the pair is gone.
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &off, late)));
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["since"],
            Value::Null
        );
        let none = json!({"human_confirmed": true, "version": null});
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &none, late)));
        assert_eq!(answer["pairs"], json!({}));
    }

    /// The rules are compiled once for the same version, pair and time, and anew for another.
    #[test]
    fn the_rules_of_a_bound_version_are_compiled_once_and_anew_for_another_version() {
        let _alone = serial();
        let (dir, _, _) = world();
        let root = dir.path();
        let store = qrp_strategy::StrategyStore::new(root);
        let script = "market(fx, frame = m15)\nentry(m.close > lag(m.close, 1))\nmax_bars(2)";
        let id = store
            .save(None, "上げのあと", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let longer = script.replace("max_bars(2)", "max_bars(3)");
        store
            .save(Some(&id), "上げのあと", &longer, "2024-03-02T00:00:00Z")
            .unwrap();
        let query = |version: u32, from: &str| {
            json!({"kind": "fx_trial", "strategy": {"id": id, "version": version},
                "asset": qrp_qql::fx::asset_of("USD_JPY"),
                "from": from, "to": "9999-01-01", "slippage_bps": 0})
        };
        let of = |query: &Value| compiled(root, "USD_JPY", query).unwrap();
        let first = of(&query(1, "2024-03-04"));
        assert!(Arc::ptr_eq(&first, &of(&query(1, "2024-03-04"))));
        // Another version, or the same from another time: compiled anew, as that query is.
        let second = of(&query(2, "2024-03-04"));
        assert_eq!(
            second.canonical["long"]["max_bars"], 3,
            "{}",
            second.canonical
        );
        assert!(!Arc::ptr_eq(&first, &of(&query(1, "2024-03-05"))));
        // A version that is not there is an error each time, and nothing is kept of it.
        assert_eq!(
            compiled(root, "USD_JPY", &query(9, "2024-03-04"))
                .err()
                .unwrap()
                .code,
            "STRATEGY_NOT_FOUND"
        );
    }

    #[test]
    fn a_strategy_that_names_no_pair_is_bound_to_each_pair_and_judged_on_that_pair() {
        let _alone = serial();
        let (dir, _, first) = world();
        let root = dir.path();
        // The same minutes for a second pair, at another level.
        let other: Vec<qrp_data::FxBar> = (0..180)
            .map(|m| {
                let mut bar = minute_bar(m);
                bar.bid = bar.bid.map(|v| v + 10.0);
                bar.ask = bar.ask.map(|v| v + 10.0);
                bar
            })
            .collect();
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("EUR_JPY", &other).unwrap();
        ingest.publish().unwrap();
        let store = qrp_strategy::StrategyStore::new(root);
        let script = "market(fx, frame = m15)\nentry(m.close > lag(m.close, 1))\nmax_bars(2)";
        let id = store
            .save(None, "上げのあと(全ペア)", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let mut answer = Value::Null;
        for pair in ["USD_JPY", "EUR_JPY"] {
            let (status, given) = body(ok(put(root, &previews, (pair, &id), &on, first)));
            assert_eq!(status, 200, "{given}");
            answer = given;
        }
        let calls = |pair: &str| {
            answer["pairs"][pair]["bindings"][0]["calls"]
                .as_array()
                .unwrap()
                .clone()
        };
        // The same rule over the same shape of bars: the same calls, each at its pair's price.
        assert_eq!(calls("USD_JPY").len(), 7, "{answer}");
        assert_eq!(calls("EUR_JPY").len(), 7, "{answer}");
        let price = |pair: &str| calls(pair)[6]["price"].as_f64().unwrap();
        assert!((price("EUR_JPY") - price("USD_JPY") - 10.0).abs() < 1e-9);
        for pair in ["USD_JPY", "EUR_JPY"] {
            assert_eq!(
                answer["pairs"][pair]["bindings"][0]["strategy"]["id"],
                id.as_str()
            );
        }
    }

    #[test]
    fn a_judgement_of_bars_that_just_came_does_not_wait_behind_the_heavy_jobs() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let scheduler = qrp_data::schedule::Scheduler::new(8);
        let previews = Previews::new(Arc::clone(&scheduler));
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        ok(put(root, &previews, ("USD_JPY", &id), &on, first));
        let checked = |root: &Path| {
            read_calls(root, "USD_JPY", &id)
                .ok()
                .and_then(|kept| kept.checked)
        };
        let before = checked(root);
        // Every heavy job the scheduler starts at once is running (three trials, say).
        let held: Vec<qrp_data::schedule::Ticket> = (0..qrp_data::schedule::HEAVY_RUNNING)
            .map(|_| scheduler.submit(Priority::Interactive, Weight::Heavy))
            .collect();
        assert_eq!(scheduler.snapshot().running, held.len());
        // The fetch of the minute brought bars: the judgement runs beside them.
        let (done, waited) = std::sync::mpsc::channel();
        let (path, previews) = (root.to_path_buf(), Previews::new(Arc::clone(&scheduler)));
        std::thread::spawn(move || {
            bars_arrived(&path, &previews, "USD_JPY", true);
            done.send(()).ok();
        });
        waited
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the live judgement waited behind the heavy jobs");
        assert!(checked(root) > before);
        drop(held);
        // No more than the turns there are run at once, and a turn given back is taken.
        let turns: Vec<LiveTurn> = (0..LIVE_JUDGEMENTS).map(|_| LiveTurn::take()).collect();
        let (taken, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _turn = LiveTurn::take();
            taken.send(()).ok();
        });
        assert!(
            told.recv_timeout(std::time::Duration::from_millis(200))
                .is_err()
        );
        drop(turns);
        told.recv_timeout(std::time::Duration::from_secs(20))
            .expect("a turn given back is taken");
    }

    #[test]
    fn a_binding_is_a_persons_button_and_a_strategy_of_the_pair() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let refused = |pair: &str, value: Value| {
            let Err(response) = put(root, &previews, (pair, &id), &value, first) else {
                panic!("{pair} {value} was taken");
            };
            let (status, answer) = body(response);
            (status, answer["error"]["code"].as_str().unwrap().to_owned())
        };
        assert_eq!(
            refused("USD_JPY", json!({"version": 1, "signal": true})),
            (400, "HUMAN_CONFIRMATION_REQUIRED".into())
        );
        assert_eq!(
            refused(
                "EUR_JPY",
                json!({"human_confirmed": true, "version": 1, "signal": true})
            ),
            (400, "STRATEGY_OTHER_PAIR".into())
        );
        assert_eq!(
            refused("USD_JPY", json!({"human_confirmed": true, "version": 9})),
            (404, "STRATEGY_NOT_FOUND".into())
        );
        // Rules with a stop moved while the position is held are a trial's only: the
        // watching does not follow them, so they are not bound.
        let moving = qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "追いかける損切り",
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nstop_loss(0.002)\nstop_trail(0.001)",
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let Err(response) = put(
            root,
            &previews,
            ("USD_JPY", &moving),
            &json!({"human_confirmed": true, "version": 1, "signal": true}),
            first,
        ) else {
            panic!("a Strategy with a moving stop was bound");
        };
        let (status, answer) = body(response);
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("STRATEGY_TRIAL_ONLY"))
        );
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("stop_trail")
        );
        // A value carried from bar to bar too.
        let carrying = qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "続いた本数",
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\ncarry n = if(m.close > m.open, prev.n + 1, 0) from 0\nentry(n == 3)\nmax_bars(4)",
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let Err(response) = put(
            root,
            &previews,
            ("USD_JPY", &carrying),
            &json!({"human_confirmed": true, "version": 1, "signal": true}),
            first,
        ) else {
            panic!("a Strategy with a carried value was bound");
        };
        let (status, answer) = body(response);
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("STRATEGY_TRIAL_ONLY"))
        );
        let message = answer["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("carry") && message.contains("持ち越す値"),
            "{message}"
        );
        assert_eq!(
            refused("XXX_JPY", json!({"human_confirmed": true, "version": 1})),
            (404, "FX_PAIR_NOT_FOUND".into())
        );
        assert!(!watch_path(root).exists(), "nothing was written");
    }

    /// The lots (an add, a part closed) are followed by the watching: such a Strategy is bound
    /// and its calls are judged; the mark that has the calls ordered for is refused for it
    /// (no order is sent for an add or a part closed yet), as is changing a marked binding
    /// to a version that writes them.
    #[test]
    fn a_strategy_of_lots_is_watched_and_a_mark_for_orders_is_refused_for_it() {
        let _alone = serial();
        let (dir, id, first) = world();
        let root = dir.path();
        let previews = queue();
        let account = account(root);
        let store = qrp_strategy::StrategyStore::new(root);
        let lots = store
            .save(
                None,
                "積み増しと半分",
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nadd(m.close > lag(m.close, 2), qty = 1, max_lots = 3)\nscale_out(m.close < lag(m.close, 1), qty = 0.5)\nmax_bars(4)",
                "2024-03-01T00:00:00Z",
            )
            .unwrap()
            .strategy_id;
        let off = json!({"human_confirmed": true, "version": 1, "signal": false});
        let (status, _) = body(ok(put(root, &previews, ("USD_JPY", &lots), &off, first)));
        assert_eq!(status, 200, "bound");
        let asked = json!({"human_confirmed": true, "auto": {"account": account, "size": "100", "cross_pips": "0.3"}});
        let Err(response) = mark(root, ("USD_JPY", &lots), &asked, first + 1) else {
            panic!("a mark was taken for lots");
        };
        let (status, answer) = body(response);
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (400, Some("STRATEGY_TRIAL_ONLY"))
        );
        let message = answer["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("add") && message.contains("scale_out"),
            "{message}"
        );
        assert!(auto_lines(root, &account).is_empty(), "nothing was written");
        // A binding that is marked is not changed to a version of lots.
        ok(put(root, &previews, ("USD_JPY", &id), &off, first + 2));
        ok(mark(root, ("USD_JPY", &id), &asked, first + 3));
        let v2 = store
            .save(
                Some(&id),
                "積み増し(版2)",
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\nadd(m.close > lag(m.close, 2))\nmax_bars(4)",
                "2024-03-02T00:00:00Z",
            )
            .unwrap();
        let version = v2.version;
        let Err(response) = put(
            root,
            &previews,
            ("USD_JPY", &id),
            &json!({"human_confirmed": true, "version": version, "signal": false}),
            first + 4,
        ) else {
            panic!("a marked binding was changed to lots");
        };
        let (status, answer) = body(response);
        assert!(
            matches!(
                (status, answer["error"]["code"].as_str()),
                (400, Some("STRATEGY_TRIAL_ONLY")) | (409, Some("FX_AUTO_MARKED"))
            ),
            "{answer}"
        );
    }

    /// A rate that reaches the take-profit of the position held ends it at once: the exit is
    /// written down as the bars will give it (the end of the bar the rate is in), once, and
    /// the judgement of the bars after it adds nothing to it. A rate short of the level, one
    /// after the binding changed, and one when no position is held write nothing.
    #[test]
    fn a_rate_that_reaches_a_level_of_the_position_held_writes_the_exit_down_at_once() {
        let _alone = serial();
        let (dir, _, first) = world_of(180);
        let root = dir.path();
        let store = qrp_strategy::StrategyStore::new(root);
        // The bars rise 0.001 a minute: entered at each rise, out 0.1 % above the entry.
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\ntake_profit(0.001)\nstop_loss(0.01)";
        let id = store
            .save(None, "上げのあと(利確つき)", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let (status, _) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        assert_eq!(status, 200);
        // The live bars of the next minutes: the judgement of them arms the pair.
        let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: String = (180..200)
            .map(|m| {
                let bar = minute_bar(m);
                let live = crate::fx_live::Bar {
                    t: bar.open_time / MICROS_PER_MS,
                    bid: bar.bid,
                    ask: bar.ask,
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: false,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file, lines).unwrap();
        let clock = first + 201 * 60_000;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || clock));
        live_bar(root, &previews, &live, "USD_JPY", None);
        let key = bound(root, "USD_JPY", &id);
        let armed = |key: &Bound| {
            let all = ARMED.lock().unwrap();
            all.get(key).map(|a| (a.held, a.strategy.clone(), a.since))
        };
        let (held, strategy, since) = armed(&key).expect("a position is held");
        assert_eq!(held.side, "long");
        let take = held.take.unwrap();
        let recorded = || read_calls(root, "USD_JPY", &id).ok().unwrap().calls;
        let before = recorded();
        assert!(before.last().unwrap().entry, "{before:?}");

        // Short of the level: nothing. At it: the exit, of the bar the rate is in.
        let at = clock + 20_000;
        assert_eq!(
            held.reached(take - 0.001, take + 0.001, at * MICROS_PER_MS),
            None
        );
        let call = held
            .reached(take, take + 0.002, at * MICROS_PER_MS)
            .unwrap();
        let bar = (at * MICROS_PER_MS).div_euclid(held.bar_micros) * held.bar_micros;
        assert_eq!(
            (
                call.entry,
                call.reason,
                call.price,
                call.filled,
                call.decided
            ),
            (
                false,
                Some("TAKE"),
                Some(take),
                Some(bar),
                bar + held.bar_micros
            )
        );
        let reached = Armed {
            strategy,
            since,
            held,
        };
        let now = || at + 3;
        reached_by_rate(root, "USD_JPY", &reached, &call, at, &now);
        let after = recorded();
        assert_eq!(after.len(), before.len() + 1);
        let exit = after.last().unwrap();
        assert_eq!(
            (
                exit.entry,
                exit.reason.as_deref(),
                exit.price,
                exit.recorded
            ),
            (false, Some("TAKE"), Some(take), at + 3)
        );
        assert_eq!(exit.decided, (bar + held.bar_micros) / MICROS_PER_MS);
        // Again (a second rate beyond the level before the pair was armed anew): nothing.
        reached_by_rate(root, "USD_JPY", &reached, &call, at + 100, &now);
        assert_eq!(recorded(), after);
        // The judgement of the next bar goes on from the exit, flat: it is not written twice.
        live_bar(root, &previews, &live, "USD_JPY", None);
        let exits = |calls: &[Recorded]| calls.iter().filter(|c| !c.entry).count();
        assert_eq!(exits(&recorded()), exits(&after));
        // Turned off: a rate that reaches a level writes nothing.
        let off = json!({"human_confirmed": true, "version": 1, "signal": false});
        let (status, _) = body(ok(put(root, &previews, ("USD_JPY", &id), &off, first)));
        assert_eq!(status, 200);
        let kept = recorded();
        reached_by_rate(root, "USD_JPY", &reached, &call, at + 200, &now);
        assert_eq!(recorded(), kept);
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        let line = log
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|l| l["event"] == "fx_rate_exit")
            .unwrap();
        assert_eq!(line["rate_to_recorded_ms"], 3);
        assert!(line.get("price").is_none(), "{line}");
    }

    /// The binding file cannot be read when the rate reaches the level: the early exit is dropped (and said so in the log). The judgement
    /// of the bars writes the same exit at the end of the bar, once (it is not written twice by a second judgement), and the
    /// early one is not written after it.
    #[test]
    fn a_rate_exit_dropped_for_an_unread_binding_file_is_written_by_the_judgement_of_the_bar_once()
    {
        let _alone = serial();
        let (dir, _, first) = world_of(180);
        let root = dir.path();
        let store = qrp_strategy::StrategyStore::new(root);
        // The bars rise 0.001 a minute: entered at each rise, out 0.1 % above the entry.
        let script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > lag(m.close, 1))\ntake_profit(0.001)\nstop_loss(0.01)";
        let id = store
            .save(None, "上げのあと(利確つき)", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let previews = queue();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let (status, _) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        assert_eq!(status, 200);
        // The live bars of the next minutes: the judgement of them arms the pair.
        let file_of_bars = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
        std::fs::create_dir_all(file_of_bars.parent().unwrap()).unwrap();
        let lines: String = (180..200)
            .map(|m| {
                let bar = minute_bar(m);
                let live = crate::fx_live::Bar {
                    t: bar.open_time / MICROS_PER_MS,
                    bid: bar.bid,
                    ask: bar.ask,
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: false,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file_of_bars, lines).unwrap();
        let clock = first + 201 * 60_000;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || clock));
        live_bar(root, &previews, &live, "USD_JPY", None);
        let key = bound(root, "USD_JPY", &id);
        let armed = |key: &Bound| {
            let all = ARMED.lock().unwrap();
            all.get(key).map(|a| (a.held, a.strategy.clone(), a.since))
        };
        let (held, strategy, since) = armed(&key).expect("a position is held");
        assert_eq!(held.side, "long");
        let take = held.take.unwrap();
        let recorded = || read_calls(root, "USD_JPY", &id).ok().unwrap().calls;
        let before = recorded();
        assert!(before.last().unwrap().entry, "{before:?}");

        // Short of the level: nothing. At it: the exit, of the bar the rate is in.
        let at = clock + 20_000;
        assert_eq!(
            held.reached(take - 0.001, take + 0.001, at * MICROS_PER_MS),
            None
        );
        let call = held
            .reached(take, take + 0.002, at * MICROS_PER_MS)
            .unwrap();
        let bar = (at * MICROS_PER_MS).div_euclid(held.bar_micros) * held.bar_micros;
        assert_eq!(
            (
                call.entry,
                call.reason,
                call.price,
                call.filled,
                call.decided
            ),
            (
                false,
                Some("TAKE"),
                Some(take),
                Some(bar),
                bar + held.bar_micros
            )
        );
        let reached = Armed {
            strategy,
            since,
            held,
        };
        let now = || at + 3;
        let exits = |calls: &[Recorded]| calls.iter().filter(|c| !c.entry).count();
        let exits_before = exits(&before);
        // The binding file is put aside and a directory stands in its place: it cannot be read.
        let file = root.join("fx").join("watch.json");
        let aside = file.with_extension("aside");
        std::fs::rename(&file, &aside).unwrap();
        std::fs::create_dir(&file).unwrap();
        reached_by_rate(root, "USD_JPY", &reached, &call, at, &now);
        assert_eq!(
            exits(&recorded()),
            exits_before,
            "dropped: nothing is written early"
        );
        let log = || -> String {
            std::fs::read_dir(root.join("fx").join("log"))
                .unwrap()
                .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
                .collect()
        };
        assert!(log().contains("fx_rate_exit_dropped"), "said in the log");
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&aside, &file).unwrap();
        // The bars go on: the minute the rate was in and those after it reach the level; the bar ends. The judgement writes the exit.
        let lines: String = (180..235)
            .map(|m| {
                let bar = minute_bar(m);
                let up = m >= 201;
                let live = crate::fx_live::Bar {
                    t: bar.open_time / MICROS_PER_MS,
                    bid: if up { [take; 4] } else { bar.bid },
                    ask: if up { [take + 0.002; 4] } else { bar.ask },
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: false,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file_of_bars, lines).unwrap();
        let later = first + 236 * 60_000;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || later));
        live_bar(root, &previews, &live, "USD_JPY", None);
        let written = recorded();
        assert_eq!(exits(&written), exits_before + 1, "{written:?}");
        let exit = written.iter().rfind(|c| !c.entry).unwrap();
        assert_eq!(exit.reason.as_deref(), Some("TAKE"));
        // Judged again, and the early one tried again: not written twice.
        live_bar(root, &previews, &live, "USD_JPY", None);
        reached_by_rate(root, "USD_JPY", &reached, &call, at + 100, &now);
        assert_eq!(exits(&recorded()), exits_before + 1);
    }

    /// A finished live bar: the calls are those of a view that holds the live bars' minutes
    /// too. The source's own bars are the ones that count where both are there, and bars too
    /// old to join are refused.
    #[test]
    fn the_live_bars_after_the_views_are_judged_as_if_the_view_held_them() {
        let _alone = serial();
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let calls_of = |answer: &Value| -> Vec<Value> {
            answer["pairs"]["USD_JPY"]["bindings"][0]["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    json!([
                        c["entry"],
                        c["side"],
                        c["decided"],
                        c["filled"],
                        c["price"],
                        c["reason"]
                    ])
                })
                .collect()
        };
        // What a view of 215 minutes says.
        let (whole, id, first) = world_of(215);
        let previews = queue();
        let (_, answer) = body(ok(put(
            whole.path(),
            &previews,
            ("USD_JPY", &id),
            &on,
            first,
        )));
        let expected = calls_of(&answer);

        // A view of 180 minutes, and the live bars of minutes 170..215 (the first ten, which
        // the view holds, with other values).
        let (dir, id, first) = world_of(180);
        let root = dir.path();
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        assert!(calls_of(&answer).len() < expected.len());
        let file = root.join("fx/live/USD_JPY/2024-03-18.ndjson");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let lines: String = (170..215)
            .map(|m| {
                let bar = minute_bar(m);
                let wrong = if m < 180 { 5.0 } else { 0.0 };
                let live = crate::fx_live::Bar {
                    t: bar.open_time / MICROS_PER_MS,
                    bid: bar.bid.map(|v| v + wrong),
                    ask: bar.ask.map(|v| v + wrong),
                    ticks: 3,
                    first: 0,
                    last: 0,
                    gap: m == 200,
                    hl_ms: None,
                };
                format!("{}\n", serde_json::to_string(&live).unwrap())
            })
            .collect();
        std::fs::write(&file, lines).unwrap();
        let clock = first + 216 * 60_000;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || clock));
        // Finished by a rate of the next minute, 40 ms old when the provider sent it.
        let closing = crate::fx_live::Closing {
            bar: clock - 60_000,
            rate: Some((clock + 100, Some(clock + 140))),
            finished: clock + 150,
        };
        live_bar(root, &previews, &live, "USD_JPY", Some(closing));
        let (_, answer) = body(ok(list(root)));
        assert_eq!(calls_of(&answer), expected);
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["error"],
            Value::Null
        );
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        let judged: Value = log
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
            .unwrap();
        assert_eq!(
            (
                &judged["tail_bars"],
                &judged["tail_gaps"],
                &judged["priority"]
            ),
            (&json!(35), &json!(1), &json!("live"))
        );
        // The bar's path, one line: the times of the rate that finished it as given, and
        // those of the Service in the order they came.
        let path: Value = log
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|l| l["event"] == "fx_path")
            .unwrap();
        assert_eq!(
            (&path["kind"], &path["id"], &path["bar"]),
            (
                &json!("signal"),
                &json!(format!("USD_JPY:{}", clock - 60_000)),
                &json!(clock - 60_000)
            )
        );
        assert_eq!(
            (
                &path["rate_t"],
                &path["provider_sent"],
                &path["bar_finished"]
            ),
            (
                &json!(clock + 100),
                &json!(clock + 140),
                &json!(clock + 150)
            )
        );
        let at = |key: &str| path[key].as_i64().unwrap();
        assert!(at("looked") <= at("job_began") && at("job_began") <= at("judged"));
        assert!(at("judged") <= at("recorded") && at("recorded") <= at("written"));
        assert_eq!(at("rate_to_written_ms"), at("written") - (clock + 100));
        assert!(path["new_calls"].as_u64().unwrap() > 0);
        // Where the time went, and over how many bars of the frame.
        assert!(judged["frame_bars"].as_u64().unwrap() > 0);
        for stage in ["query", "view", "tail", "bars", "columns", "rules", "judge"] {
            assert!(
                judged["stages_ms"][stage].as_f64().unwrap() >= 0.0,
                "{stage}"
            );
        }

        // Eleven days later: the view's bars are too old to join the live ones to.
        let late = clock + 11 * 86_400_000;
        let live = crate::fx_live::FxLive::with_clock(root, Box::new(move || late));
        live_bar(root, &previews, &live, "USD_JPY", None);
        let (_, answer) = body(ok(list(root)));
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["error"]["code"],
            "FX_LIVE_TOO_FAR"
        );
        assert_eq!(calls_of(&answer), expected, "what was written stays");
    }

    /// Rules that read another pair by name (made-up bars): its live bars are joined too, and
    /// a bar of the pair traded is judged once the other pair's bar of the same minute is
    /// finished, as a view that holds every minute judges it.
    #[test]
    fn rules_that_read_another_pair_wait_for_its_live_bar_of_the_same_minute() {
        let _alone = serial();
        use std::sync::Arc;
        use std::sync::atomic::{AtomicI64, Ordering};
        // EUR/USD is level until the frame's bar 13 (minutes 195..210), a step above.
        let other = |m: i64| {
            let level = 1.1 + 0.001 * (m / 15 - 12).max(0) as f64;
            qrp_data::FxBar {
                open_time: minute_bar(m).open_time,
                bid: [level; 4],
                ask: [level + 0.0001; 4],
            }
        };
        const STEP: &str = "eurusd.close > lag(eurusd.close, 1)";
        let world = |minutes: i64, others: i64, entry: &str| {
            let (dir, _, first) = world_of(minutes);
            let plane = qrp_data::DataPlane::new(dir.path());
            let mut ingest = plane.ingest().unwrap();
            let bars: Vec<qrp_data::FxBar> = (0..others).map(other).collect();
            ingest.add_fx_bars("EUR_USD", &bars).unwrap();
            ingest.publish().unwrap();
            // Saved as any Strategy of the currency market: the other pair is only a name
            // in an expression.
            let script = format!(
                "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry({entry})\nmax_bars(2)"
            );
            let saved = qrp_strategy::StrategyStore::new(dir.path())
                .save(None, "相手の上げのあと", &script, "2024-03-01T00:00:00Z")
                .unwrap();
            (dir, saved.strategy_id, first)
        };
        let on = json!({"human_confirmed": true, "version": 1, "signal": true});
        let calls_of = |answer: &Value| -> Vec<Value> {
            answer["pairs"]["USD_JPY"]["bindings"][0]["calls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| json!([c["entry"], c["side"], c["decided"], c["filled"], c["price"]]))
                .collect()
        };
        let previews = queue();
        // What a view of 210 minutes of both pairs says: bought after bar 13.
        let (whole, id, first) = world(210, 210, STEP);
        let (_, answer) = body(ok(put(
            whole.path(),
            &previews,
            ("USD_JPY", &id),
            &on,
            first,
        )));
        let expected = calls_of(&answer);
        assert_eq!(expected.len(), 1);

        // A view of 180 minutes; the live bars of USD/JPY up to minute 209, those of EUR/USD
        // up to 208, its minute 209 still being made.
        let (dir, id, first) = world(180, 180, STEP);
        let root = dir.path();
        let (_, answer) = body(ok(put(root, &previews, ("USD_JPY", &id), &on, first)));
        assert_eq!(calls_of(&answer), Vec::<Value>::new());
        let write =
            |pair: &str, minutes: std::ops::Range<i64>, of: &dyn Fn(i64) -> qrp_data::FxBar| {
                let file = root.join(format!("fx/live/{pair}/2024-03-18.ndjson"));
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                let lines: String = minutes
                    .map(|m| {
                        let bar = of(m);
                        let live = crate::fx_live::Bar {
                            t: bar.open_time / MICROS_PER_MS,
                            bid: bar.bid,
                            ask: bar.ask,
                            ticks: 3,
                            first: 0,
                            last: 0,
                            gap: false,
                            hl_ms: None,
                        };
                        format!("{}\n", serde_json::to_string(&live).unwrap())
                    })
                    .collect();
                std::fs::write(&file, lines).unwrap();
            };
        write("USD_JPY", 170..210, &minute_bar);
        write("EUR_USD", 170..209, &other);
        let clock = Arc::new(AtomicI64::new(first + 210 * 60_000 + 500));
        let c = Arc::clone(&clock);
        let live =
            crate::fx_live::FxLive::with_clock(root, Box::new(move || c.load(Ordering::SeqCst)));
        let rate = |t: &str| qrp_provider::Event {
            event: "market.quote".into(),
            epoch: "e1".into(),
            seq: 1,
            at: String::new(),
            data: json!({"symbol": "EUR_USD", "bid": "1.101", "ask": "1.1011", "t": t}),
        };
        live.quote("gmo-fx", &rate("2024-03-18T03:29:30Z"));
        let waiting_for = || -> Value {
            let log: String = std::fs::read_dir(root.join("fx").join("log"))
                .unwrap()
                .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
                .collect();
            log.lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap())
                .rfind(|l| l["event"] == "fx_signals" && l["trigger"] == "live")
                .map(|l| l["waiting_for"].clone())
                .unwrap()
        };
        // USD/JPY's bar of minute 209 is finished: bar 13 is whole, but EUR/USD's is not.
        live_bar(root, &previews, &live, "USD_JPY", None);
        let (_, answer) = body(ok(list(root)));
        assert_eq!(
            answer["pairs"]["USD_JPY"]["bindings"][0]["error"],
            Value::Null
        );
        assert_eq!(calls_of(&answer), Vec::<Value>::new());
        assert_eq!(waiting_for(), json!(["EUR_USD"]));
        // The clock alone does not settle the minute while the bar is being made.
        live_settled(root, &previews, &live);
        let (_, answer) = body(ok(list(root)));
        assert_eq!(calls_of(&answer), Vec::<Value>::new());
        // A rate of the next minute finishes EUR/USD's bar: the signals that waited look.
        live.quote("gmo-fx", &rate("2024-03-18T03:30:00.300Z"));
        live_bar(root, &previews, &live, "EUR_USD", None);
        let (_, answer) = body(ok(list(root)));
        assert_eq!(calls_of(&answer), expected);
        assert_eq!(waiting_for(), json!([]));
        assert!(waited_for(root, None).is_empty());

        // Without live bars (the signal turned on, new bars of the source): no minute is
        // read past the last one the view holds of the pair read. USD/JPY rises at every
        // bar; with EUR/USD held 30 minutes less, the calls are those of 30 minutes less.
        let rising = "m.close > lag(m.close, 1) & eurusd.close > 0";
        let calls_in = |minutes: i64, others: i64| {
            let (dir, id, first) = world(minutes, others, rising);
            let answer = put(dir.path(), &previews, ("USD_JPY", &id), &on, first);
            calls_of(&body(ok(answer)).1)
        };
        let short = calls_in(180, 180);
        assert!(short.len() < calls_in(210, 210).len());
        assert_eq!(calls_in(210, 180), short);
    }
}
