//! The signals of the crypto screen (design 2026-12-17-crypto-signals §3, docs/spec/qql.md
//! §2.9i; the user's decision of 2026-12-17): the saved Strategies bound
//! to each crypto symbol and whether their signals are on, and the entries and exits they call
//! for as new bars come in. **Nothing is ordered, and nothing here can be**: there is no mark,
//! no size and no account; a call is a record to read on the screen.
//!
//! - `<data_root>/crypto/watch.json`: `{"pairs": {"BTC_JPY": {"bindings": [{"strategy": {"id",
//!   "version"}, "signal": bool, "since": ms|null, "changed": ms, "spread_bps",
//!   "carry_bps_per_day"}, …]}}}`: the form of the currency pairs' (fx_watch.rs) with what
//!   the judgement assumes of the symbol, as a trial of it must be told (`fx_trial`). Changed
//!   only by a person's button (`human_confirmed: true`); the request came through this machine (its own screen, or the proxy of `public-origin`), not from a LAN peer (the user 2026-12-19: every device that reaches the Service).
//! - `<data_root>/crypto/calls/<SYMBOL>/<Strategy id>.json`: the calls written down (the
//!   newest [`KEEP`]), when the bars were last looked at, and the last error: the form of
//!   the currency pairs' record.
//!
//! The calls are those of `fx_trial` over the symbol's bars (the same rules and fills,
//! slippage 0) from the moment the signals were turned on, judged when bars of the symbol are
//! taken in and when the signals are turned on. A call's price is the trial's: the bar's
//! trade price with half the assumed spread on the side traded, not a trade's own price.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::features::Previews;
use crate::fx_watch::{BINDINGS, Calls, KEEP, Named, Recorded};
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The calls a read of the bindings gives of each Strategy (the newest).
const SHOWN: usize = 50;
const MICROS_PER_MS: i64 = 1_000;

/// One at a time changes the bindings.
static CHANGING: Mutex<()> = Mutex::new(());
/// One at a time judges and writes a record: the bars of the symbols come in minutes apart,
/// and no order waits for a call here.
static JUDGING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub strategy: Named,
    pub signal: bool,
    /// When the signals were turned on (the first bar judged begins at or after it).
    pub since: Option<i64>,
    pub changed: i64,
    /// What the judgement assumes of the symbol, as the trial of it does.
    pub spread_bps: f64,
    pub carry_bps_per_day: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct Bound {
    bindings: Vec<Binding>,
}

/// `watch.json`: the Strategies bound to each symbol, in the order they were bound.
#[derive(Default, Serialize, Deserialize)]
struct Watch {
    #[serde(default)]
    pairs: BTreeMap<String, Bound>,
}

fn watch_path(data_root: &Path) -> PathBuf {
    data_root.join("crypto").join("watch.json")
}

fn calls_path(data_root: &Path, symbol: &str, id: &str) -> PathBuf {
    data_root
        .join("crypto")
        .join("calls")
        .join(symbol)
        .join(format!("{id}.json"))
}

fn internal(error: impl std::fmt::Display) -> Response {
    Response::error(500, "CRYPTO_WATCH_UNREADABLE", &error.to_string())
}

fn read_watch(data_root: &Path) -> Result<Watch, Response> {
    crate::setup::read_json::<Watch>(&watch_path(data_root))
        .map(Option::unwrap_or_default)
        .map_err(internal)
}

fn read_calls(data_root: &Path, symbol: &str, id: &str) -> Result<Calls, Response> {
    crate::setup::read_json::<Calls>(&calls_path(data_root, symbol, id))
        .map(Option::unwrap_or_default)
        .map_err(internal)
}

fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), Response> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(internal)?;
    }
    crate::setup::write_json(path, value).map_err(internal)
}

fn lock(of: &'static Mutex<()>) -> std::sync::MutexGuard<'static, ()> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// `GET /api/crypto/watch`: every symbol bound, each of its Strategies with what its
/// judgement assumes and its newest calls (the rows of `GET /api/fx/watch` without the mark
/// and the stops an order would go with: nothing is ordered here).
pub fn list(data_root: &Path) -> Answer {
    let watch = read_watch(data_root)?;
    let mut pairs = serde_json::Map::new();
    for (symbol, bound) in watch.pairs.iter().filter(|(_, b)| !b.bindings.is_empty()) {
        let mut rows = Vec::with_capacity(bound.bindings.len());
        for binding in &bound.bindings {
            let calls = read_calls(data_root, symbol, &binding.strategy.id)?;
            let newest: Vec<&Recorded> = calls.calls.iter().rev().take(SHOWN).collect();
            rows.push(json!({
                "strategy": binding.strategy, "signal": binding.signal, "since": binding.since,
                "changed": binding.changed, "spread_bps": binding.spread_bps,
                "carry_bps_per_day": binding.carry_bps_per_day,
                "checked": calls.checked, "last_bar": calls.last_bar, "error": calls.error,
                "calls": newest, "total_calls": calls.calls.len(),
            }));
        }
        pairs.insert(symbol.clone(), json!({"bindings": rows}));
    }
    Ok(Response::json(200, &json!({"pairs": pairs})))
}

/// The version of a saved Strategy to bind to a symbol: one of the currency market's script
/// that names no pair (its rules are run on the symbol; one that names a pair is that pair's).
fn strategy_of(data_root: &Path, id: &str, version: &Value) -> Result<Named, Response> {
    let version = version
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(|| {
            Response::error(
                400,
                "INVALID_STRATEGY",
                "version は保存した Strategy の版(1以上の整数)か null です",
            )
        })?;
    let saved = qrp_strategy::StrategyStore::new(data_root)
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
            &format!("Strategy {id} 版{version} は為替の形のStrategyではありません"),
        )
    })?;
    if let Some(asset) = script.asset.as_deref() {
        return Err(Response::error(
            400,
            "STRATEGY_OTHER_PAIR",
            &format!(
                "Strategy {id} 版{version} は {asset} を売買します。暗号資産には、ペアを決めていない Strategy を結び付けます"
            ),
        ));
    }
    Ok(Named {
        id: id.to_owned(),
        version,
    })
}

/// A number of basis points a judgement assumes: finite and not negative.
fn bps(body: &Value, key: &str) -> Result<f64, Response> {
    body[key]
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| {
            Response::error(
                400,
                "QQL_INVALID_QUERY",
                &format!(
                    "{key} が要ります（0以上の数。暗号資産の足は約定の値だけなので、判断が仮定するスプレッドと1日の持ち越しの費用を書きます）"
                ),
            )
        })
}

/// `PUT /api/crypto/watch/<symbol>/<Strategy id>` `{human_confirmed: true, version: n | null,
/// signal: bool, spread_bps, carry_bps_per_day}`: binds that version of a saved Strategy to
/// the symbol beside the others bound ([`BINDINGS`] at most; another version of a Strategy
/// bound takes its place), turns its signals on or off, or (`version: null`) unbinds it.
/// Turning the signals on looks at the bars at once. The calls written down stay.
pub fn put(
    data_root: &Path,
    previews: &Previews,
    (symbol, id): (&str, &str),
    body: &Value,
    now: i64,
) -> Answer {
    let symbol = crate::crypto_view::symbol_of(symbol)?;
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
    let bound_to = match &body["version"] {
        Value::Null => None,
        version => Some((
            strategy_of(data_root, id, version)?,
            bps(body, "spread_bps")?,
            bps(body, "carry_bps_per_day")?,
        )),
    };
    let changing = lock(&CHANGING);
    let mut watch = read_watch(data_root)?;
    let bound = &mut watch.pairs.entry(symbol.to_owned()).or_default().bindings;
    let at = bound.iter().position(|b| b.strategy.id == id);
    let mut look_at = None;
    match (bound_to, at) {
        (None, Some(at)) => {
            bound.remove(at);
        }
        (None, None) => {}
        (Some((strategy, spread_bps, carry_bps_per_day)), at) => {
            let before = at.map(|at| &bound[at]);
            // Still on with the same version and the same assumptions: from when it was turned on.
            let same = before.is_some_and(|b| {
                b.strategy == strategy
                    && b.spread_bps == spread_bps
                    && b.carry_bps_per_day == carry_bps_per_day
            });
            let since = match (signal, before) {
                (false, _) => None,
                (true, Some(b)) if same && b.signal => b.since,
                (true, _) => Some(now),
            };
            let binding = Binding {
                strategy,
                signal,
                since,
                changed: now,
                spread_bps,
                carry_bps_per_day,
            };
            if signal {
                look_at = Some(binding.clone());
            }
            match at {
                Some(at) => bound[at] = binding,
                None if bound.len() >= BINDINGS => {
                    return Err(Response::error(
                        400,
                        "CRYPTO_WATCH_FULL",
                        &format!(
                            "1つの銘柄に結び付けられる Strategy は{BINDINGS}本までです。どれかを外してから結び付けます"
                        ),
                    ));
                }
                None => bound.push(binding),
            }
        }
    }
    watch.pairs.retain(|_, bound| !bound.bindings.is_empty());
    write(&watch_path(data_root), &watch)?;
    drop(changing);
    if let Some(binding) = look_at {
        look(
            data_root,
            previews,
            ("button", Priority::Interactive),
            symbol,
            &binding,
            now,
        );
    }
    list(data_root)
}

/// Bars of `symbol` were taken in: its signals, when on, look at them, each as a batch job of
/// the heavy kind. Errors are written to the Strategy's calls (the screen shows them), not
/// returned. Nothing is ordered.
pub fn bars_arrived(data_root: &Path, previews: &Previews, symbol: &str) {
    let Ok(watch) = read_watch(data_root) else {
        return;
    };
    let Some(bound) = watch.pairs.get(symbol) else {
        return;
    };
    for binding in bound.bindings.iter().filter(|b| b.signal) {
        // One Strategy's judgement that panics stops that Strategy's look, not the others
        // bound to the symbol and not the thread the bars came on (as `fx_watch::look`).
        let looked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            look(
                data_root,
                previews,
                ("bars", Priority::Batch),
                symbol,
                binding,
                crate::clock::now_millis() as i64,
            );
        }));
        if let Err(panic) = looked {
            crate::fx_view::fx_log(
                data_root,
                json!({
                    "event": "crypto_signals_panic",
                    "pair": symbol,
                    "strategy": binding.strategy.id,
                    "panic": crate::fx_watch::panic_words(panic.as_ref()),
                }),
            );
            // The binding shows the failure; the calls written down stay as they are.
            let id = binding.strategy.id.as_str();
            let judging = lock(&JUDGING);
            if let Ok(mut kept) = read_calls(data_root, symbol, id) {
                kept.checked = Some(crate::clock::now_millis() as i64);
                kept.error = Some(crate::fx_watch::panic_error());
                if let Err(error) = write(&calls_path(data_root, symbol, id), &kept) {
                    eprintln!(
                        "crypto signals of {symbol} ({id}): {}",
                        String::from_utf8_lossy(&error.body)
                    );
                }
            }
            drop(judging);
        }
    }
}

/// Every symbol the table has (for a symbol given by the bars' provider).
pub fn known_symbol(symbol: &str) -> Option<&'static str> {
    qrp_data::CRYPTO_SYMBOLS
        .iter()
        .copied()
        .find(|known| *known == symbol)
}

fn query_of(binding: &Binding, since: i64, symbol: &str) -> Value {
    json!({
        "kind": "fx_trial",
        "strategy": {"id": binding.strategy.id, "version": binding.strategy.version},
        "asset": qrp_qql::fx::crypto_asset_of(symbol),
        "spread_bps": binding.spread_bps, "carry_bps_per_day": binding.carry_bps_per_day,
        "from": crate::fx_view::jst_minute(since), "to": "9999-01-01",
        "slippage_bps": 0,
    })
}

/// One binding's judgement: the bars are judged on from the last call written down for the
/// Strategy, what is new is written down, and one line `crypto_signals` goes to the log (the
/// counts and the times; never a price).
fn look(
    data_root: &Path,
    previews: &Previews,
    (trigger, priority): (&str, Priority),
    symbol: &str,
    binding: &Binding,
    now: i64,
) {
    let Some(since) = binding.since else {
        return;
    };
    let id = binding.strategy.id.as_str();
    #[cfg(test)]
    if crate::fx_watch::panics_here(data_root, id) {
        panic!("injected panic in the judgement of {id}");
    }
    let judging = lock(&JUDGING);
    let mut kept = read_calls(data_root, symbol, id).unwrap_or_default();
    // The call the bars are judged on from: the first entry of the trade held, or the close that
    // ended the last (a call that adds or closes a part is not a place to go on from), and for a
    // position turned over, its close, which waits for the next bar together with the entry the
    // other way ([`qrp_qql::fx_trial::resume_point`]; as `fx_watch::look_one` does).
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
    let last = qrp_qql::fx_trial::resume_point(&written).cloned();
    let started = Instant::now();
    let query = query_of(binding, since, symbol);
    let (judged, mut line) = previews.run(priority, Weight::Heavy, |job| {
        let judged = crate::qql::fx_trial_query(data_root, &query).and_then(|trial| {
            let view = qrp_data::DataPlane::new(data_root)
                .open_view()
                .map_err(|e| qrp_qql::QqlError::new("DATA_PLANE_UNAVAILABLE", e.to_string()))?;
            qrp_qql::fx_trial::calls_resumed(&view, &trial, &[], last.as_ref())
        });
        let line = crate::features::job_line(
            "crypto_signals",
            started,
            judged.as_ref().map_or_else(|e| e.code, |_| "OK"),
            job,
            json!({"pair": symbol, "strategy": binding.strategy, "trigger": trigger}),
        );
        (judged, line)
    });
    kept.checked = Some(now);
    match judged {
        Ok(calls) => {
            kept.last_bar = calls.last_bar.map(|(t, _)| t / MICROS_PER_MS);
            let written =
                crate::fx_watch::merge(&mut kept, &binding.strategy, &calls.calls, since, now);
            let (new, filled) = written.counts();
            line["new_calls"] = json!(new);
            line["filled"] = json!(filled);
            kept.error = None;
        }
        Err(error) => {
            kept.error = Some(json!({"code": error.code, "message": error.message}));
        }
    }
    debug_assert!(kept.calls.len() <= KEEP);
    crate::fx_view::fx_log(data_root, line);
    if let Err(error) = write(&calls_path(data_root, symbol, id), &kept) {
        eprintln!(
            "crypto signals of {symbol} ({id}): {}",
            String::from_utf8_lossy(&error.body)
        );
    }
    drop(judging);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A script of rules that names no pair (synthetic values only): long whenever the close
    /// is above the one before, held three bars.
    const SCRIPT: &str = "market(fx, frame = m5)
up = m.close > lag(m.close, 1)
entry(up)
max_bars(3)
";

    fn bars(from: i64, minutes: i64) -> Vec<qrp_data::CryptoBar> {
        (from..from + minutes)
            .map(|m| qrp_data::CryptoBar {
                open_time: (19_800 * 1440 + m) * qrp_data::FX_MINUTE_MICROS,
                // Up three minutes, down two: both an entry and its end come.
                prices: [10_000_000.0 + ((m % 5) as f64 - 2.0).abs() * 1_000.0 + m as f64; 4],
                volume: 0.5,
            })
            .collect()
    }

    fn take_in(root: &Path, bars: &[qrp_data::CryptoBar]) {
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_crypto_bars("BTC_JPY", bars).unwrap();
        ingest.publish().unwrap();
    }

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|refused| refused);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// A Strategy whose judgement panics does not stop the others bound to the symbol.
    #[test]
    fn a_panic_in_one_strategys_judgement_does_not_stop_the_others_of_the_symbol() {
        let _alone = crate::fx_watch::PANIC_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previews = Previews::new(qrp_data::schedule::Scheduler::for_host());
        take_in(root, &bars(0, 60));
        let store = qrp_strategy::StrategyStore::new(root);
        let saved = |name: &str| {
            store
                .save(None, name, SCRIPT, "2024-03-01T00:00:00Z")
                .unwrap()
                .strategy_id
        };
        let (one, two) = (saved("一つ目"), saved("二つ目"));
        let first = 19_800 * 1440 * 60_000_i64;
        let on = first + 10 * 60_000;
        let asked = json!({"human_confirmed": true, "version": 1, "signal": true,
            "spread_bps": 2, "carry_bps_per_day": 4});
        for id in [&one, &two] {
            let (status, answer) = body(put(root, &previews, ("BTC_JPY", id), &asked, on));
            assert_eq!(status, 200, "{answer}");
        }
        let calls = |id: &str| {
            read_calls(root, "BTC_JPY", id)
                .unwrap_or_default()
                .calls
                .len()
        };
        let before = (calls(&one), calls(&two));
        assert!(before.0 > 0 && before.1 > 0);
        take_in(root, &bars(60, 60));
        *crate::fx_watch::PANIC_FOR.lock().unwrap() = Some((root.to_path_buf(), one.clone()));
        // (The panic's message goes to this test's captured output: a hook set here would be the
        // whole process's, and silence the failures of the tests that run beside it.)
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bars_arrived(root, &previews, "BTC_JPY");
        }));
        *crate::fx_watch::PANIC_FOR.lock().unwrap() = None;
        assert!(
            result.is_ok(),
            "the look did not return: a Strategy's panic ended it"
        );
        // The panicking one kept what it had; the other wrote the new calls.
        assert_eq!(calls(&one), before.0);
        assert!(calls(&two) > before.1);
        // The binding shows the failure; the other shows none.
        let shown = body(list(root)).1;
        for row in shown["pairs"]["BTC_JPY"]["bindings"].as_array().unwrap() {
            if row["strategy"]["id"] == one.as_str() {
                assert_eq!(row["error"]["code"], "SIGNALS_INTERNAL", "{row}");
            } else {
                assert!(row["error"].is_null(), "{row}");
            }
        }
        // The next bars look at both again, and the failure is shown no more.
        bars_arrived(root, &previews, "BTC_JPY");
        assert!(calls(&one) > before.0);
        let shown = body(list(root)).1;
        assert!(
            shown["pairs"]["BTC_JPY"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["error"].is_null()),
            "{shown}"
        );
    }

    #[test]
    fn a_strategy_bound_to_a_symbol_has_its_calls_written_down_as_bars_come_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previews = Previews::new(qrp_data::schedule::Scheduler::for_host());
        take_in(root, &bars(0, 60));
        let store = qrp_strategy::StrategyStore::new(root);
        let saved = |name: &str, script: &str| {
            store
                .save(None, name, script, "2024-03-01T00:00:00Z")
                .unwrap()
                .strategy_id
        };
        let id = saved("どれでも", SCRIPT);
        let named = saved(
            "ドル円",
            &SCRIPT.replace("frame = m5", "asset = gmo.fx.usdjpy.m1, frame = m5"),
        );
        let first = 19_800 * 1440 * 60_000_i64;
        let put = |id: &str, change: &dyn Fn(&mut Value), now: i64| {
            let mut asked = json!({
                "human_confirmed": true, "version": 1, "signal": true,
                "spread_bps": 2, "carry_bps_per_day": 4,
            });
            change(&mut asked);
            body(put(root, &previews, ("BTC_JPY", id), &asked, now))
        };
        // What is refused: no person, an unknown symbol, a Strategy of a pair, no assumption.
        let refused = |answer: (u16, Value), code: &str| {
            assert_eq!(answer.1["error"]["code"], code, "{answer:?}");
            assert!(answer.0 >= 400);
        };
        refused(
            put(&id, &|b| b["human_confirmed"] = json!(false), first),
            "HUMAN_CONFIRMATION_REQUIRED",
        );
        refused(put(&named, &|_| {}, first), "STRATEGY_OTHER_PAIR");
        for key in ["spread_bps", "carry_bps_per_day"] {
            refused(
                put(&id, &|b| b[key] = Value::Null, first),
                "QQL_INVALID_QUERY",
            );
            refused(
                put(&id, &|b| b[key] = json!(-1), first),
                "QQL_INVALID_QUERY",
            );
        }
        let asked = json!({"human_confirmed": true, "version": 1, "signal": true,
            "spread_bps": 2, "carry_bps_per_day": 4});
        let unknown = body(super::put(
            root,
            &previews,
            ("DOGE_JPY", &id),
            &asked,
            first,
        ));
        assert_eq!(unknown.0, 404, "{unknown:?}");
        assert!(!watch_path(root).exists());

        // Bound and on from the tenth minute: the bars after it are judged at once.
        let on = first + 10 * 60_000;
        let (status, listed) = put(&id, &|_| {}, on);
        assert_eq!(status, 200, "{listed}");
        let row = &listed["pairs"]["BTC_JPY"]["bindings"][0];
        assert_eq!(row["strategy"], json!({"id": id, "version": 1}));
        assert_eq!(
            (&row["signal"], &row["since"], &row["spread_bps"]),
            (&json!(true), &json!(on), &json!(2.0))
        );
        assert_eq!(row["carry_bps_per_day"], 4.0);
        assert_eq!(row["error"], Value::Null, "{row}");
        assert_eq!(row["checked"], on);
        assert!(row.get("auto").is_none());
        let before = row["total_calls"].as_u64().unwrap();
        assert!(before > 0, "{row}");
        assert!(
            row["calls"]
                .as_array()
                .unwrap()
                .iter()
                .all(|call| call["decided"].as_i64().unwrap() >= on),
            "{row}"
        );
        // The calls are those of the trial of the same rules over the same bars.
        let trial = crate::qql::fx_trial_query(
            root,
            &query_of(
                &Binding {
                    strategy: Named {
                        id: id.clone(),
                        version: 1,
                    },
                    signal: true,
                    since: Some(on),
                    changed: on,
                    spread_bps: 2.0,
                    carry_bps_per_day: 4.0,
                },
                on,
                "BTC_JPY",
            ),
        )
        .unwrap();
        let view = qrp_data::DataPlane::new(root).open_view().unwrap();
        let whole = qrp_qql::fx_trial::calls(&view, &trial).unwrap();
        assert_eq!(before as usize, whole.calls.len());

        // More bars taken in: the new calls are added to the ones written down, once.
        take_in(root, &bars(60, 60));
        bars_arrived(root, &previews, "BTC_JPY");
        bars_arrived(root, &previews, "BTC_JPY");
        let listed = body(list(root)).1;
        let row = &listed["pairs"]["BTC_JPY"]["bindings"][0];
        let after = row["total_calls"].as_u64().unwrap();
        assert!(after > before, "{row}");
        let view = qrp_data::DataPlane::new(root).open_view().unwrap();
        let whole = qrp_qql::fx_trial::calls(&view, &trial).unwrap();
        assert_eq!(after as usize, whole.calls.len());
        let record = read_calls(root, "BTC_JPY", &id).unwrap_or_default();
        let told: Vec<(bool, i64)> = whole
            .calls
            .iter()
            .map(|call| (call.entry, call.decided / MICROS_PER_MS))
            .collect();
        let written: Vec<(bool, i64)> = record.calls.iter().map(|r| (r.entry, r.decided)).collect();
        assert_eq!(written, told);

        // Off: nothing is judged; the calls stay. Unbound: the binding goes, the record stays.
        let (_, listed) = put(&id, &|b| b["signal"] = json!(false), on + 1);
        assert_eq!(
            listed["pairs"]["BTC_JPY"]["bindings"][0]["since"],
            Value::Null
        );
        take_in(root, &bars(120, 30));
        bars_arrived(root, &previews, "BTC_JPY");
        assert_eq!(
            read_calls(root, "BTC_JPY", &id)
                .unwrap_or_default()
                .calls
                .len(),
            after as usize
        );
        let (_, listed) = put(&id, &|b| b["version"] = Value::Null, on + 2);
        assert_eq!(listed["pairs"], json!({}));
        assert!(calls_path(root, "BTC_JPY", &id).exists());
        // Nothing but the bindings, the records and the log is written: no order, no mark.
        assert!(!root.join("fx").join("orders").exists());
        assert!(!root.join("fx").join("watch.json").exists());
    }

    /// Bars of a made-up random walk, one minute each (synthetic values only).
    fn walk(from: i64, minutes: i64) -> Vec<qrp_data::CryptoBar> {
        let mut dice = 12_345_u64;
        let mut level = 10_000_000.0_f64;
        let mut all = Vec::new();
        for m in 0..from + minutes {
            dice = dice
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            level += (((dice >> 33) % 21) as f64 - 10.0) * 100.0;
            if m >= from {
                all.push(qrp_data::CryptoBar {
                    open_time: (19_800 * 1440 + m) * qrp_data::FX_MINUTE_MICROS,
                    prices: [level; 4],
                    volume: 0.5,
                });
            }
        }
        all
    }

    /// What `calls_written_minute_by_minute` found: the record, and the calls of one run over
    /// all the bars, each as (entry, side, decided, filled, qty in thousandths, reason).
    type Told = Vec<(bool, String, i64, Option<i64>, Option<i64>, Option<String>)>;

    /// The Strategy's signals watched as every minute's bar comes in (what the Service does;
    /// with `restarts`, with the Service restarted now and then), against one run over all the
    /// bars (the trial a person reads). Returns (written, one run, the error written, if any).
    fn calls_written_minute_by_minute(
        script: &str,
        minutes: i64,
        restarts: bool,
    ) -> (Told, Told, Value) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previews = Previews::new(qrp_data::schedule::Scheduler::for_host());
        let all = walk(0, minutes);
        take_in(root, &all[..30]);
        let id = qrp_strategy::StrategyStore::new(root)
            .save(None, "ロットか途転", script, "2024-03-01T00:00:00Z")
            .unwrap()
            .strategy_id;
        let first = 19_800 * 1440 * 60_000_i64;
        let asked = json!({"human_confirmed": true, "version": 1, "signal": true,
            "spread_bps": 2, "carry_bps_per_day": 4});
        let (status, listed) = body(put(root, &previews, ("BTC_JPY", &id), &asked, first));
        assert_eq!(status, 200, "{listed}");
        // With `restarts`, the Service is taken down every 37 minutes (its judging queue is
        // new) and the bars of the 7 minutes it was down come in at once when it is back.
        let mut previews = previews;
        let mut m = 30;
        while m < minutes {
            let batch = if restarts && m % 37 == 0 {
                previews = Previews::new(qrp_data::schedule::Scheduler::for_host());
                7.min(minutes - m)
            } else {
                1
            };
            take_in(root, &all[m as usize..(m + batch) as usize]);
            bars_arrived(root, &previews, "BTC_JPY");
            m += batch;
        }
        let record = read_calls(root, "BTC_JPY", &id).unwrap_or_default();
        let thousandths = |q: Option<f64>| q.map(|q| (q * 1000.0).round() as i64);
        let written: Told = record
            .calls
            .iter()
            .map(|r| {
                (
                    r.entry,
                    r.side.clone(),
                    r.decided,
                    r.filled,
                    thousandths(r.qty),
                    r.reason.clone(),
                )
            })
            .collect();
        let trial = crate::qql::fx_trial_query(
            root,
            &query_of(
                &Binding {
                    strategy: Named {
                        id: id.clone(),
                        version: 1,
                    },
                    signal: true,
                    since: Some(first),
                    changed: first,
                    spread_bps: 2.0,
                    carry_bps_per_day: 4.0,
                },
                first,
                "BTC_JPY",
            ),
        )
        .unwrap();
        let view = qrp_data::DataPlane::new(root).open_view().unwrap();
        let whole = qrp_qql::fx_trial::calls(&view, &trial).unwrap();
        let once: Told = whole
            .calls
            .iter()
            .map(|c| {
                (
                    c.entry,
                    c.side.to_owned(),
                    c.decided / MICROS_PER_MS,
                    c.filled.map(|t| t / MICROS_PER_MS),
                    thousandths(c.qty),
                    c.reason.map(str::to_owned),
                )
            })
            .collect();
        let error = read_calls(root, "BTC_JPY", &id)
            .unwrap_or_default()
            .error
            .unwrap_or(Value::Null);
        (written, once, error)
    }

    /// How the record differs from the one run: the calls it has twice (same bar, side,
    /// direction and quantity), the calls the one run has that it lacks, the calls it has with
    /// no fill that the one run fills, and the first difference.
    fn differences(written: &Told, once: &Told) -> String {
        let key = |c: &(bool, String, i64, Option<i64>, Option<i64>, Option<String>)| {
            (c.0, c.1.clone(), c.2, c.4)
        };
        let mut seen = std::collections::BTreeMap::new();
        for c in written {
            *seen.entry(key(c)).or_insert(0_usize) += 1;
        }
        let twice = seen.values().filter(|n| **n > 1).count();
        let extra: usize = seen.values().map(|n| n - 1).sum();
        let lacking = once.iter().filter(|c| !seen.contains_key(&key(c))).count();
        let told: std::collections::BTreeSet<_> = once.iter().map(key).collect();
        let not_in_one_run = seen.keys().filter(|k| !told.contains(*k)).count();
        let unfilled = written
            .iter()
            .filter(|w| w.3.is_none() && once.iter().any(|o| key(o) == key(w) && o.3.is_some()))
            .count();
        let at = written.iter().zip(once).position(|(w, o)| w != o);
        format!(
            "written {} calls, one run {}; written more than once: {twice} calls ({extra} extra \
             lines); lacking from the record: {lacking}; in the record but not in the one run: \
             {not_in_one_run}; without a fill the one run gives: {unfilled}; first \
             difference at {at:?}: written {:?}, one run {:?}",
            written.len(),
            once.len(),
            at.map(|at| &written[at]),
            at.map(|at| &once[at]),
        )
    }

    const PLAIN: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 1))
max_bars(5)
";
    const ADD: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 1))
add(m.close > lag(m.close, 2), qty = 1, max_lots = 3)
max_bars(12)
";
    const SCALE_OUT: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 1))
scale_out(m.close < lag(m.close, 1), qty = 0.5)
max_bars(12)
";
    const TURNED_OVER: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 3))
exit(m.close < lag(m.close, 1))
entry(m.close < lag(m.close, 3), side = short)
exit(m.close > lag(m.close, 1), side = short)
max_bars(20)
";

    const STOPS: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 1))
stop_loss(0.0002)
take_profit(0.00003)
max_bars(30)
";
    const HOURS: &str = "market(fx, frame = m1)
entry(m.close > lag(m.close, 1))
hours(entry = 09:10-10:40, flat = 12:00)
max_bars(30)
";

    /// The calls written down as each minute's bar comes in, and after a restart (the bars of
    /// the minutes it was down come in at once), are those of the one run over all the bars.
    fn is_the_one_run(script: &str, shown: impl Fn(&Told) -> bool) {
        for restarts in [false, true] {
            let (written, once, error) = calls_written_minute_by_minute(script, 240, restarts);
            assert!(shown(&once), "the rules are not seen at work: {once:?}");
            assert_eq!(error, Value::Null, "{}", differences(&written, &once));
            assert!(
                written == once,
                "restarts: {restarts}: {}",
                differences(&written, &once)
            );
        }
    }

    /// The control: rules with no lots and no turning over.
    #[test]
    fn plain_rules_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(PLAIN, |once| once.len() > 6);
    }

    /// A lot added (`add`): the calls that carry a quantity are not a place to go on from
    /// (docs/spec/qql.md 2.11d), the record's last call without one is.
    #[test]
    fn rules_that_add_a_lot_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(ADD, |once| once.iter().any(|c| c.0 && c.4.is_some()));
    }

    /// A part closed (`scale_out`).
    #[test]
    fn rules_that_close_a_part_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(SCALE_OUT, |once| once.iter().any(|c| !c.0 && c.4.is_some()));
    }

    /// A position turned over (the close and the entry the other way wait for the next bar
    /// together, docs/spec/qql.md 2.11 rule 4b): the close is where the judging goes on from
    /// ([`qrp_qql::fx_trial::resume_point`]), so that both get their fills.
    #[test]
    fn rules_that_turn_over_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(TURNED_OVER, |once| {
            once.windows(2)
                .any(|w| !w[0].0 && w[1].0 && w[0].2 == w[1].2)
        });
    }

    /// A stop and a take profit close the position inside a bar: their calls are written as the
    /// one run writes them.
    #[test]
    fn rules_with_a_stop_and_a_take_profit_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(STOPS, |once| {
            once.iter().any(|c| c.5.as_deref() == Some("STOP"))
                && once.iter().any(|c| c.5.as_deref() == Some("TAKE"))
        });
    }

    /// Hours of entry and a time to be flat by (JST; the bars start at 09:00).
    #[test]
    fn rules_with_hours_judged_every_minute_are_the_calls_of_one_run() {
        is_the_one_run(HOURS, |once| once.len() > 4);
    }
}
