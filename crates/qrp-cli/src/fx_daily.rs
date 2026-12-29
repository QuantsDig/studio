//! The calls of a Strategy judged on the daily bars of the ECB's reference rates
//! (`ecb.fx.<pair>.d1`, docs/spec/qql.md §2.9g), written down by the Service as the rates
//! come in. **Nothing is ordered**, and nothing here is read by the signals of the currency
//! screen (fx_watch.rs) or by the orders made from them: a record apart, only added to.
//!
//! - `<data_root>/fx/daily/<PAIR>/<Strategy id>.json`: the binding (the version, the spread
//!   the bars are given, whether it is on, since when) and the calls written down (the
//!   newest [`KEEP`]). Bound and unbound only by a person's button (`human_confirmed:
//!   true`); unbinding keeps the file and its calls.
//!
//! The calls are those of `fx_trial` over the reference bars from the moment the record
//! was turned on (the same rules and fills, slippage 0), worked out anew at every look: a
//! call is written once, when it is first seen, with the time it was written and the last
//! rate of the pair the Service had from its provider then (BID, ASK and the rate's own
//! time); an entry or exit decided on the last bar (its fill is the next day's rate) gets
//! its fill when that rate comes. A call written down is never changed or taken away
//! afterwards, also when a later look does not give it again (the record counts those).
//! Times are UTC milliseconds.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::features::Previews;
use crate::fx_live::FxLive;
use crate::fx_watch::Named;
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The calls kept of one Strategy of one pair (the newest).
pub const KEEP: usize = 2_000;
/// The calls a read of the records gives of each (the newest).
const SHOWN: usize = 50;
const MICROS_PER_MS: i64 = 1_000;
const DAY_MS: i64 = 86_400_000;

/// One writer at a time in this process. Not held while the bars are judged.
static WRITING: Mutex<()> = Mutex::new(());

/// A BID and an ASK of the pair's provider, and the time they are of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub bid: f64,
    pub ask: f64,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DailyCall {
    pub strategy: Named,
    pub entry: bool,
    pub side: String,
    /// The day of the reference rate it was decided on (for a stop or a take-profit, the
    /// day it was reached on).
    pub bar: String,
    /// The end of that day's bar as the trial counts it (a day after its rate was set).
    pub decided: i64,
    /// When the rate it is filled at was set; null while that rate is not there.
    pub filled: Option<i64>,
    pub price: Option<f64>,
    pub reason: Option<String>,
    /// The quantity of the lot added or of the part closed (docs/spec/qql.md 2.11d); null
    /// for the entry of a trade and the close that ends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qty: Option<f64>,
    /// When the Service first wrote it down, and the provider's last rate of the pair then
    /// (null when it had none).
    pub recorded: i64,
    pub quote: Option<Quote>,
    /// When the fill was written (the same as `recorded` when it came with the call).
    pub fill_recorded: Option<i64>,
    /// The open of the provider's 1-minute bar that begins at `filled`, once the Data Plane
    /// holds it: what the pair traded at when the reference rate was set.
    pub at_fill: Option<Quote>,
}

/// The record of one Strategy on the reference bars of one pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Daily {
    pub strategy: Named,
    /// The spread the reference bars are given (pips, the BID and the ASK half of it away
    /// from the rate).
    pub spread_pips: f64,
    pub on: bool,
    /// When it was last turned on: a call decided before it is not written.
    pub since: i64,
    pub changed: i64,
    #[serde(default)]
    pub calls: Vec<DailyCall>,
    /// When the bars were last looked at, and the day of the last reference rate then.
    #[serde(default)]
    pub checked: Option<i64>,
    #[serde(default)]
    pub last_bar: Option<String>,
    /// The calls written down since `since` that the last look did not give again.
    #[serde(default)]
    pub not_given_again: usize,
    #[serde(default)]
    pub error: Option<Value>,
}

fn dir(data_root: &Path) -> PathBuf {
    data_root.join("fx").join("daily")
}

fn path(data_root: &Path, pair: &str, id: &str) -> PathBuf {
    dir(data_root).join(pair).join(format!("{id}.json"))
}

fn internal(error: impl std::fmt::Display) -> Response {
    Response::error(500, "FX_DAILY_UNREADABLE", &error.to_string())
}

fn read(data_root: &Path, pair: &str, id: &str) -> Result<Option<Daily>, Response> {
    crate::setup::read_json::<Daily>(&path(data_root, pair, id)).map_err(internal)
}

fn write(data_root: &Path, pair: &str, id: &str, daily: &Daily) -> Result<(), Response> {
    let path = path(data_root, pair, id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(internal)?;
    }
    crate::setup::write_json(&path, daily).map_err(internal)
}

/// Every record there is, by pair and Strategy id.
fn records(data_root: &Path) -> Vec<(&'static str, String, Daily)> {
    let mut found = Vec::new();
    for pair in qrp_data::FX_PAIRS {
        let Ok(entries) = std::fs::read_dir(dir(data_root).join(pair)) else {
            continue;
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.strip_suffix(".json").map(str::to_owned)
            })
            .collect();
        ids.sort();
        for id in ids {
            if let Ok(Some(daily)) = read(data_root, pair, &id) {
                found.push((pair, id, daily));
            }
        }
    }
    found
}

/// The asset of the reference bars of `pair`.
fn asset_of(pair: &str) -> String {
    format!("ecb.fx.{}.d1", pair.replace('_', "").to_ascii_lowercase())
}

/// The trial the calls of the record are those of.
fn query_of(pair: &str, daily: &Daily) -> Value {
    json!({
        "kind": "fx_trial",
        "strategy": {"id": daily.strategy.id, "version": daily.strategy.version},
        "asset": asset_of(pair),
        "spread_pips": daily.spread_pips,
        "from": crate::fx_view::jst_minute(daily.since), "to": "9999-01-01",
        "slippage_bps": 0,
    })
}

pub fn route(
    data_root: &Path,
    previews: &Previews,
    live: &FxLive,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    let now = crate::clock::now_millis() as i64;
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", ["check"]) => {
            look_all(data_root, previews, live, Priority::Interactive);
            list(data_root)
        }
        ("PUT", [pair, id]) => put(data_root, previews, live, (pair, id), body, now),
        _ => return None,
    })
}

/// `GET /api/fx/daily`: every record, each with its newest calls.
pub fn list(data_root: &Path) -> Answer {
    let rows: Vec<Value> = records(data_root)
        .into_iter()
        .map(|(pair, _, daily)| {
            let newest: Vec<&DailyCall> = daily.calls.iter().rev().take(SHOWN).collect();
            json!({
                "pair": pair, "asset": asset_of(pair), "strategy": daily.strategy,
                "spread_pips": daily.spread_pips, "on": daily.on, "since": daily.since,
                "changed": daily.changed, "checked": daily.checked, "last_bar": daily.last_bar,
                "not_given_again": daily.not_given_again, "error": daily.error,
                "calls": newest, "total_calls": daily.calls.len(),
            })
        })
        .collect();
    Ok(Response::json(200, &json!({"records": rows})))
}

/// `PUT /api/fx/daily/<pair>/<Strategy id>` `{human_confirmed: true, version: n | null,
/// spread_pips: x}`: turns the record of that version of a saved FX Strategy on the
/// reference bars of the pair on (from now: the calls decided from here on are written), or
/// (`version: null`) off. The calls written down stay. Turning it on looks at the bars at
/// once.
fn put(
    data_root: &Path,
    previews: &Previews,
    live: &FxLive,
    (pair, id): (&str, &str),
    body: &Value,
    now: i64,
) -> Answer {
    let pair = crate::fx_view::pair_of(pair)?;
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(Response::error(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let invalid = |message: &str| Response::error(400, "INVALID_FX_DAILY", message);
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Response::error(
            404,
            "STRATEGY_NOT_FOUND",
            &format!("Strategy {id} はありません"),
        ));
    }
    {
        let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let before = read(data_root, pair, id)?;
        let daily = match &body["version"] {
            Value::Null => {
                let Some(mut daily) = before else {
                    return Err(Response::error(
                        404,
                        "FX_DAILY_NOT_FOUND",
                        &format!("{pair} に Strategy {id} の日足の記録はありません"),
                    ));
                };
                daily.on = false;
                daily.changed = now;
                daily
            }
            version => {
                let version = version
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v >= 1)
                    .ok_or_else(|| {
                        invalid("version は保存した Strategy の版(1以上の整数)か null です")
                    })?;
                let spread_pips = body["spread_pips"]
                    .as_f64()
                    .filter(|pips| pips.is_finite() && *pips >= 0.0)
                    .ok_or_else(|| {
                        invalid("spread_pips(0以上の数。参照レートの足に当てる BID と ASK の幅)が必要です")
                    })?;
                let daily = Daily {
                    strategy: Named {
                        id: id.to_owned(),
                        version,
                    },
                    spread_pips,
                    on: true,
                    since: now,
                    changed: now,
                    calls: before.map(|before| before.calls).unwrap_or_default(),
                    checked: None,
                    last_bar: None,
                    not_given_again: 0,
                    error: None,
                };
                // The rules are read as a look reads them: a Strategy that cannot be judged
                // on these bars is refused here, with the reason.
                crate::qql::fx_trial_query(data_root, &query_of(pair, &daily))
                    .map_err(|e| Response::error(400, e.code, &e.message))?;
                daily
            }
        };
        write(data_root, pair, id, &daily)?;
    }
    look_one(data_root, previews, live, (pair, id), Priority::Interactive);
    list(data_root)
}

/// The reference rates' file as it was when the records last looked at it.
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// The data root and the identity of its file of reference rates (None while there is none).
type Seen = (PathBuf, Option<(u64, u64)>);

/// Called every minute: when the file of the reference rates is another than the one last
/// seen (an import replaced it; or nothing was seen yet since the Service started), every
/// record that is on looks at the bars.
pub fn reference_seen(data_root: &Path, previews: &Previews, live: &FxLive) {
    let file = qrp_data::FxReference::path(data_root);
    let now = (
        data_root.to_owned(),
        qrp_data::fsys::file_identity(&file).ok(),
    );
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.as_ref() == Some(&now) {
            return;
        }
        *seen = Some(now);
    }
    look_all(data_root, previews, live, Priority::Batch);
}

fn look_all(data_root: &Path, previews: &Previews, live: &FxLive, priority: Priority) {
    for (pair, id, daily) in records(data_root) {
        if daily.on {
            look_one(data_root, previews, live, (pair, &id), priority);
        }
    }
}

/// Looks at the reference bars with the Strategy of the record and writes down the calls
/// not seen before. Judged without [`WRITING`]; what is written goes to the record read
/// again under it, when it is still the same binding. Errors are written to the record.
fn look_one(
    data_root: &Path,
    previews: &Previews,
    live: &FxLive,
    (pair, id): (&'static str, &str),
    priority: Priority,
) {
    let Ok(Some(daily)) = read(data_root, pair, id) else {
        return;
    };
    if !daily.on {
        return;
    }
    let started = Instant::now();
    let judged = previews.run(priority, Weight::Heavy, |job| {
        let judge = || {
            #[cfg(test)]
            if panics_here(data_root, pair) {
                panic!("a judgement made to panic by a test");
            }
            let trial = crate::qql::fx_trial_query(data_root, &query_of(pair, &daily))?;
            let view = qrp_data::DataPlane::new(data_root)
                .open_view()
                .map_err(|e| qrp_qql::QqlError::new("DATA_PLANE_UNAVAILABLE", e.to_string()))?;
            let found = qrp_qql::fx_trial::calls(&view, &trial)?;
            // What the pair traded at when each fill's rate was set, where the Data Plane
            // holds that minute.
            let at_fill = |filled: i64| {
                let from = filled * MICROS_PER_MS;
                let bars = view.fx_bars(pair, qrp_data::FxFrame::M1, from, from + 60_000_000, 0);
                (bars.open_times.first() == Some(&from)).then(|| Quote {
                    bid: bars.bid[0][0],
                    ask: bars.ask[0][0],
                    at: filled,
                })
            };
            let fills: Vec<(i64, Quote)> = found
                .calls
                .iter()
                .filter_map(|call| call.filled.map(|t| t / MICROS_PER_MS))
                .chain(daily.calls.iter().filter_map(|call| call.filled))
                .filter_map(|filled| at_fill(filled).map(|quote| (filled, quote)))
                .collect();
            Ok::<_, qrp_qql::QqlError>((found, fills))
        };
        // A panic of one record's judgement is that record's error: the records after it are
        // still looked at (this runs in a loop over them, on a thread that ends with it), and
        // the file of the reference rates, seen once, is not looked at again for them.
        let judged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(judge))
            .unwrap_or_else(|panic| {
                let words = panic_words(panic.as_ref());
                crate::fx_view::fx_log(
                    data_root,
                    json!({"event": "fx_daily_panic", "pair": pair,
                        "strategy": format!("{}/{}", daily.strategy.id, daily.strategy.version),
                        "panic": words}),
                );
                Err(qrp_qql::QqlError::new(
                    "SIGNALS_INTERNAL",
                    "判断の途中で内部のエラーが起きました。次に参照レートが入った時にもう一度判断します(ログの fx_daily_panic に記録)",
                ))
            });
        crate::fx_view::fx_log(
            data_root,
            crate::features::job_line(
                "fx_daily",
                started,
                judged.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
                json!({
                    "pair": pair,
                    "strategy": format!("{}/{}", daily.strategy.id, daily.strategy.version),
                    "calls_found": judged.as_ref().map_or(0, |(found, _)| found.calls.len()),
                }),
            ),
        );
        judged
    });
    let now = crate::clock::now_millis() as i64;
    let quote = live
        .last_rate(pair)
        .map(|(bid, ask, at, _)| Quote { bid, ask, at });
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    // A change made meanwhile wins: what was judged is of the binding read before.
    let Ok(Some(mut kept)) = read(data_root, pair, id) else {
        return;
    };
    if !kept.on || kept.strategy != daily.strategy || kept.since != daily.since {
        return;
    }
    kept.checked = Some(now);
    match judged {
        Ok((found, fills)) => {
            kept.error = None;
            kept.last_bar = found
                .last_bar
                .map(|(start, _)| day_of(start / MICROS_PER_MS));
            merge(&mut kept, &found.calls, &fills, (now, quote));
        }
        Err(error) => {
            kept.error = Some(json!({"code": error.code, "message": error.message}));
        }
    }
    let _ = write(data_root, pair, id, &kept);
}

/// What a panic said (a message, or that it was not one).
fn panic_words(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_else(|| "a panic without a message".into())
}

/// The data root and the pair whose judgement panics (a test's way to make one, so that the
/// records after it are seen to be looked at).
#[cfg(test)]
static PANIC_FOR: Mutex<Option<(PathBuf, &'static str)>> = Mutex::new(None);

#[cfg(test)]
fn panics_here(data_root: &Path, pair: &str) -> bool {
    PANIC_FOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|(root, made)| root == data_root && *made == pair)
}

/// The day (UTC) of an instant.
fn day_of(ms: i64) -> String {
    qrp_data::Date(ms.div_euclid(DAY_MS) as i32).to_string()
}

/// Writes down the calls of `found` decided at or after the record's `since` that are not
/// there yet (written `now`, with `quote`), and the fill of one that waited for it; notes
/// what the pair traded at each fill (`fills`) where it is known and not noted yet. Keeps
/// the newest [`KEEP`].
fn merge(
    kept: &mut Daily,
    found: &[qrp_qql::fx_trial::Call],
    fills: &[(i64, Quote)],
    (now, quote): (i64, Option<Quote>),
) {
    let strategy = kept.strategy.clone();
    let since = kept.since;
    let same = |r: &DailyCall, c: &qrp_qql::fx_trial::Call| {
        r.strategy == strategy
            && r.entry == c.entry
            && r.side == c.side
            && r.decided == c.decided / MICROS_PER_MS
            && r.qty.is_some() == c.qty.is_some()
    };
    for call in found {
        let decided = call.decided / MICROS_PER_MS;
        if decided < since {
            continue;
        }
        let filled = call.filled.map(|t| t / MICROS_PER_MS);
        match kept.calls.iter_mut().find(|r| same(r, call)) {
            Some(written) => {
                if written.filled.is_none() && filled.is_some() {
                    written.filled = filled;
                    written.price = call.price;
                    written.fill_recorded = Some(now);
                }
            }
            None => kept.calls.push(DailyCall {
                strategy: strategy.clone(),
                entry: call.entry,
                side: call.side.to_owned(),
                bar: day_of(decided - DAY_MS),
                decided,
                filled,
                price: call.price,
                reason: call.reason.map(str::to_owned),
                qty: call.qty,
                recorded: now,
                quote: quote.clone(),
                fill_recorded: filled.map(|_| now),
                at_fill: None,
            }),
        }
    }
    for written in &mut kept.calls {
        if written.at_fill.is_none()
            && let Some(filled) = written.filled
        {
            written.at_fill = fills
                .iter()
                .find(|(at, _)| *at == filled)
                .map(|(_, quote)| quote.clone());
        }
    }
    kept.not_given_again = kept
        .calls
        .iter()
        .filter(|r| r.strategy == strategy && r.decided >= since)
        .filter(|r| !found.iter().any(|c| same(r, c)))
        .count();
    kept.calls.sort_by_key(|r| (r.decided, r.entry));
    let over = kept.calls.len().saturating_sub(KEEP);
    kept.calls.drain(..over);
}

#[cfg(test)]
mod tests {
    /// The tests share what the module keeps for the process ([`SEEN`] holds one data root's file
    /// of reference rates, and a test of another root lets go of it; [`PANIC_FOR`]). A Service has
    /// one data root; the tests of a process run together, so each takes this first.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    use super::*;
    use qrp_data::{FxReference, RatesKnown};

    /// One euro in dollars (2 every day) and in yen. USD/JPY: 100 … 104 on days long past,
    /// then (days far ahead of any clock the tests run by) 100, 101, 103, 102.
    const PAST: &str = "2024-01-09,2,208,\n2024-01-08,2,198,\n2024-01-05,2,204,\n2024-01-04,2,206,\n2024-01-03,2,202,\n2024-01-02,2,200,\n";
    const AHEAD: [&str; 4] = [
        "2090-01-02,2,200,\n",
        "2090-01-03,2,202,\n",
        "2090-01-04,2,206,\n",
        "2090-01-05,2,204,\n",
    ];

    /// Writes the reference rates of the past days and the first `ahead` of the days ahead.
    fn rates(root: &Path, ahead: usize) {
        let newest: String = AHEAD[..ahead].iter().rev().copied().collect();
        let mut reference = FxReference::default();
        reference
            .import(
                &format!("Date,USD,JPY,\n{newest}{PAST}"),
                RatesKnown::NextDay,
            )
            .unwrap();
        reference.write(root).unwrap();
    }

    /// A Data Plane with no bar of a provider, the past reference rates and a saved FX
    /// Strategy that names no pair: it buys after a rate above the one before and holds
    /// for one bar.
    fn world() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let plane = qrp_data::DataPlane::new(dir.path());
        plane.ingest().unwrap().publish().unwrap();
        rates(dir.path(), 0);
        let script = "market(fx, frame = d1)\nentry(m.close > lag(m.close, 1))\nmax_bars(1)";
        let saved = qrp_strategy::StrategyStore::new(dir.path())
            .save(None, "上げのあと", script, "2024-03-01T00:00:00Z")
            .unwrap();
        (dir, saved.strategy_id)
    }

    fn queue() -> Previews {
        Previews::new(qrp_data::schedule::Scheduler::for_host())
    }

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|response| response);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// The judgement of one record panics: that record shows an error and the others are looked
    /// at all the same (the records of the file of reference rates are looked at in turn, once
    /// for each file seen), and a look that follows judges the one that panicked again.
    #[test]
    fn a_panic_in_one_records_judgement_does_not_stop_the_records_after_it() {
        let _alone = serial();
        let (home, id) = world();
        let root = home.path();
        let previews = queue();
        let live = FxLive::with_clock(root, Box::new(|| 1_764_064_860_300));
        let on = json!({"human_confirmed": true, "version": 1, "spread_pips": 2});
        for pair in ["USD_JPY", "EUR_JPY"] {
            let (status, answer) =
                body(route(root, &previews, &live, "PUT", &[pair, &id], &on).expect("a route"));
            assert_eq!(status, 200, "{answer}");
        }
        let of = |pair: &str| read(root, pair, &id).ok().unwrap().unwrap();
        // Whichever of the two is looked at first panics, and the other is judged.
        for (bad, good) in [("USD_JPY", "EUR_JPY"), ("EUR_JPY", "USD_JPY")] {
            *PANIC_FOR.lock().unwrap() = Some((root.to_path_buf(), bad));
            let checked = of(good).checked;
            rates(root, 2 + usize::from(bad == "EUR_JPY"));
            reference_seen(root, &previews, &live);
            *PANIC_FOR.lock().unwrap() = None;
            let shown = of(bad);
            let error = shown.error.expect("the panic is shown on its record");
            assert_eq!(error["code"], "SIGNALS_INTERNAL", "{error}");
            let other = of(good);
            assert_eq!(other.error, None, "{bad} panicked, {good}");
            assert_ne!(other.checked, checked, "{good} was looked at after {bad}");
            // The look after it judges it again, and its error is gone.
            look_all(root, &previews, &live, Priority::Interactive);
            assert_eq!(of(bad).error, None, "{bad}");
        }
    }

    fn kept(root: &Path, id: &str) -> Daily {
        read(root, "USD_JPY", id).ok().unwrap().unwrap()
    }

    /// A record is turned on by a person's button with the spread its bars are given, and
    /// from then on each look writes down the calls not seen before: an entry when the bar
    /// that decides it is there (its fill waits for the next rate), the fill when that rate
    /// comes. A call is written once, with the provider's last rate then. Turning the
    /// record off keeps its calls, and nothing but the record and the log is written.
    #[test]
    fn a_record_is_only_added_to_as_the_rates_come_and_orders_nothing() {
        let _alone = serial();
        let (home, id) = world();
        let root = home.path();
        let previews = queue();
        let live = FxLive::with_clock(root, Box::new(|| 1_764_064_860_300));
        let event = qrp_provider::Event {
            event: "market.quote".into(),
            epoch: "e1".into(),
            seq: 1,
            at: String::new(),
            data: json!({"symbol": "USD_JPY", "bid": "150.009", "ask": "150.013",
                "t": "2025-11-25T10:01:00.100Z"}),
        };
        live.quote("gmo-fx", &event);
        let call = |method: &str, segments: &[&str], body_of: Value| {
            body(route(root, &previews, &live, method, segments, &body_of).expect("a route"))
        };
        let on = json!({"human_confirmed": true, "version": 1, "spread_pips": 2});
        // Not without a person's button, a spread, or a Strategy that is there.
        let refused = |segments: &[&str], body_of: Value, code: &str| {
            let (status, answer) = call("PUT", segments, body_of);
            assert!(status >= 400 && answer["error"]["code"] == code, "{answer}");
        };
        refused(
            &["USD_JPY", &id],
            json!({"version": 1, "spread_pips": 2}),
            "HUMAN_CONFIRMATION_REQUIRED",
        );
        refused(
            &["USD_JPY", &id],
            json!({"human_confirmed": true, "version": 1}),
            "INVALID_FX_DAILY",
        );
        refused(&["USD_JPY", "s999"], on.clone(), "STRATEGY_NOT_FOUND");
        refused(
            &["USD_JPY", &id],
            json!({"human_confirmed": true, "version": null}),
            "FX_DAILY_NOT_FOUND",
        );
        assert!(!dir(root).exists());

        // Turned on: the rates there were all set before, so nothing is called yet.
        let (status, answer) = call("PUT", &["USD_JPY", &id], on);
        assert_eq!(status, 200, "{answer}");
        let record = &answer["records"][0];
        assert_eq!(record["asset"], "ecb.fx.usdjpy.d1");
        assert_eq!(record["on"], true);
        assert_eq!(record["total_calls"], 0);
        assert_eq!(record["error"], Value::Null);

        // 100 then 101: the second day's bar decides an entry, filled at the next rate.
        rates(root, 2);
        reference_seen(root, &previews, &live);
        let waiting = kept(root, &id);
        assert_eq!(waiting.error, None);
        assert_eq!(waiting.last_bar.as_deref(), Some("2090-01-03"));
        assert_eq!(waiting.calls.len(), 1, "{:?}", waiting.calls);
        let first = waiting.calls[0].clone();
        assert!(first.entry && first.side == "long" && first.bar == "2090-01-03");
        assert_eq!(
            (first.filled, first.price, first.fill_recorded),
            (None, None, None)
        );
        assert_eq!(
            first.quote,
            Some(Quote {
                bid: 150.009,
                ask: 150.013,
                at: 1_764_064_860_100
            })
        );
        // The same file seen again is not looked at again.
        reference_seen(root, &previews, &live);
        assert_eq!(kept(root, &id).checked, waiting.checked);

        // 103 comes: the entry is filled at its ASK (half of 2 pips above), written to the
        // call that waited, whose first writing stays; the bar held for decides the exit,
        // which waits for the next rate in its turn.
        rates(root, 3);
        let (_, answer) = call("POST", &["check"], Value::Null);
        assert_eq!(answer["records"][0]["total_calls"], 2, "{answer}");
        let filled = kept(root, &id);
        let entry = &filled.calls[0];
        assert_eq!(entry.price, Some(103.0 + 0.01));
        assert!(entry.filled.is_some() && entry.fill_recorded >= Some(first.recorded));
        assert_eq!(
            (entry.recorded, &entry.quote),
            (first.recorded, &first.quote)
        );
        // No minute of a provider is held at that instant: nothing is noted of it.
        assert_eq!(entry.at_fill, None);
        let exit = &filled.calls[1];
        assert!(!exit.entry && exit.reason.as_deref() == Some("MAX_BARS"));
        assert!(exit.bar == "2090-01-04" && exit.filled.is_none());
        assert_eq!(filled.not_given_again, 0);

        // Looked at again with nothing new: the calls are as they were.
        call("POST", &["check"], Value::Null);
        assert_eq!(kept(root, &id).calls, filled.calls);

        // Turned off: the calls stay, and a later rate adds nothing.
        let off = json!({"human_confirmed": true, "version": null});
        let (status, answer) = call("PUT", &["USD_JPY", &id], off);
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["records"][0]["on"], false);
        rates(root, 4);
        call("POST", &["check"], Value::Null);
        reference_seen(root, &previews, &live);
        assert_eq!(kept(root, &id).calls, filled.calls);

        // Nothing of the currency screen's signals or orders is written: under fx/ there
        // is the record and the log (and what the live rates keep of their own).
        let written: Vec<String> = std::fs::read_dir(root.join("fx"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !matches!(name.as_str(), "daily" | "log" | "live"))
            .collect();
        assert_eq!(written, Vec::<String>::new());
        // The log tells counts, never a rate (103 is one). The clock and what the machine
        // measured (`at`, `…_ms`, `…_bytes`) are left out of the look: their digits are not
        // the rates', and hold a 103 now and then.
        let log: String = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .filter(|text| text.contains("fx_daily"))
            .collect();
        let measured = |key: &str| {
            key == "at"
                || ["_ms", "_us", "_bytes"]
                    .iter()
                    .any(|end| key.ends_with(end))
        };
        let told: String = log
            .lines()
            .map(|line| {
                let mut line: Value = serde_json::from_str(line).unwrap();
                line.as_object_mut()
                    .unwrap()
                    .retain(|key, _| !measured(key));
                line.to_string()
            })
            .collect();
        assert!(
            log.contains("calls_found") && !told.contains("103"),
            "{told}"
        );
    }

    /// A call a later look does not give again stays as written and is counted; one decided
    /// before the record was turned on is not written.
    #[test]
    fn a_call_written_stays_when_a_later_look_does_not_give_it() {
        let _alone = serial();
        let named = Named {
            id: "s1".into(),
            version: 1,
        };
        let mut record = Daily {
            strategy: named,
            spread_pips: 2.0,
            on: true,
            since: 10 * DAY_MS,
            changed: 0,
            calls: Vec::new(),
            checked: None,
            last_bar: None,
            not_given_again: 0,
            error: None,
        };
        let found = |decided_days: i64| qrp_qql::fx_trial::Call {
            entry: true,
            side: "long",
            decided: decided_days * DAY_MS * MICROS_PER_MS,
            filled: None,
            price: None,
            reason: None,
            qty: None,
        };
        merge(&mut record, &[found(9), found(12)], &[], (1, None));
        assert_eq!(record.calls.len(), 1);
        assert_eq!(record.calls[0].bar, "1970-01-12");
        let written = record.calls.clone();
        merge(&mut record, &[found(13)], &[], (2, None));
        assert_eq!(record.calls[0], written[0]);
        assert_eq!((record.calls.len(), record.not_given_again), (2, 1));
    }
}
