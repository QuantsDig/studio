//! A crypto asset and a pair of the same prices go through one trial. The same bars (a crypto
//! bar's four trade prices with the BID and the ASK `spread_bps` of the price around them, a
//! pair's bars with those BIDs and ASKs), the same rules (lots added and closed in parts,
//! stops, turning over), the same costs and no carry: the trades and their legs must be the
//! same, field by field. Every value is synthetic. (The trades are also checked against a naive
//! model written from the spec alone, outside this file: see the last test.)

use qrp_data::{CryptoBar, DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use serde_json::{Value, json};
use tempfile::TempDir;

const SPREAD_BPS: f64 = 4.0;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// One random walk of `minutes` 1-minute bars: (minute, [open, high, low, close]) of the trade
/// prices. With `gappy`, 4% of the minutes have no bar (no trade) and 3% of the bars open
/// 0.3% away from the last close (a jump over a stop).
fn walk(seed: u64, minutes: usize, gappy: bool) -> Vec<(i64, [f64; 4])> {
    let mut rng = Rng(seed * 7919 + 13);
    let mut price = 150.0;
    let mut out = Vec::new();
    for m in 0..minutes {
        let mut open = price;
        let (skip, jump) = (rng.next() < 0.04, rng.next() < 0.03);
        let up = rng.next() < 0.5;
        if gappy && jump {
            open *= if up { 1.003 } else { 0.997 };
        }
        let close = open * (1.0 + (rng.next() - 0.5) * 0.0016);
        let high = open.max(close) * (1.0 + rng.next() * 0.0006);
        let low = open.min(close) * (1.0 - rng.next() * 0.0006);
        price = close;
        if !(gappy && skip) {
            out.push((m as i64, [open, high, low, close]));
        }
    }
    out
}

/// [`walk`], where a quarter of the bars close at their open (a body of nothing).
fn walk_flat(seed: u64, minutes: usize, gappy: bool) -> Vec<(i64, [f64; 4])> {
    let mut rng = Rng(seed * 7919 + 17);
    let mut price = 150.0;
    let mut out = Vec::new();
    for m in 0..minutes {
        let open = price;
        let (skip, flat) = (rng.next() < 0.04, rng.next() < 0.25);
        let close = if flat {
            open
        } else {
            open * (1.0 + (rng.next() - 0.5) * 0.0016)
        };
        let high = open.max(close) * (1.0 + rng.next() * 0.0020);
        let low = open.min(close) * (1.0 - rng.next() * 0.0020);
        price = close;
        if !(gappy && skip) {
            out.push((m as i64, [open, high, low, close]));
        }
    }
    out
}

/// The bars without the minutes `from..to` (a weekend of a market that closes: nothing there).
fn with_hole(bars: &[(i64, [f64; 4])], from: i64, to: i64) -> Vec<(i64, [f64; 4])> {
    bars.iter()
        .filter(|(m, _)| *m < from || *m >= to)
        .cloned()
        .collect()
}

/// The times the highs and lows of a minute were made at (the live rates'), made up from the
/// minute's number: for 7 minutes of 8 each of the four is a source's own, and 1 of 8 has no
/// row. `oracle.py` makes the same.
fn hl_times(minute: i64) -> Option<qrp_qql::fx_trial::HighLowTimes> {
    let mut x = (minute as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 32;
    if (x >> 60) & 7 == 0 {
        return None;
    }
    let ms = [0, 1, 2, 3].map(|k| ((x >> (k * 8)) % 997) as u32);
    let sure = [0, 1, 2, 3].map(|k| ((x >> (32 + k * 3)) & 7) != 0);
    Some(qrp_qql::fx_trial::HighLowTimes { ms, sure })
}

/// 2024-03-15 00:00 UTC (a Friday): the 2 days of bars go over the weekend.
const START: &str = "2024-03-15";

/// 00:00 UTC of `date`, in microseconds.
fn first_of(date: &str) -> i64 {
    i64::from(Date::parse(date).unwrap().0) * 1440 * FX_MINUTE_MICROS
}

fn world(bars: &[(i64, [f64; 4])]) -> (TempDir, View) {
    world_from(bars, START)
}

/// The Data Plane of a crypto asset and a pair whose minute `m` is `m` minutes after 00:00
/// UTC of `start`.
fn world_from(bars: &[(i64, [f64; 4])], start: &str) -> (TempDir, View) {
    let first = first_of(start);
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let (below, above) = (
        1.0 - SPREAD_BPS / 10_000.0 / 2.0,
        1.0 + SPREAD_BPS / 10_000.0 / 2.0,
    );
    let fx: Vec<FxBar> = bars
        .iter()
        .map(|(m, p)| FxBar {
            open_time: first + m * FX_MINUTE_MICROS,
            bid: p.map(|v| v * below),
            ask: p.map(|v| v * above),
        })
        .collect();
    let crypto: Vec<CryptoBar> = bars
        .iter()
        .map(|(m, p)| CryptoBar {
            open_time: first + m * FX_MINUTE_MICROS,
            prices: *p,
            volume: 1.0,
        })
        .collect();
    ingest.add_fx_bars("USD_JPY", &fx).unwrap();
    ingest.add_crypto_bars("BTC_JPY", &crypto).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// [`world_from`] and, beside it, EUR/USD (the same bars over 139: a pip of 0.0001) and XRP/JPY
/// (the same bars times a half: a price of tens of yen).
fn world_wide(bars: &[(i64, [f64; 4])], start: &str) -> (TempDir, View) {
    let first = first_of(start);
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let (below, above) = (
        1.0 - SPREAD_BPS / 10_000.0 / 2.0,
        1.0 + SPREAD_BPS / 10_000.0 / 2.0,
    );
    let fx = |scale: f64| -> Vec<FxBar> {
        bars.iter()
            .map(|(m, p)| FxBar {
                open_time: first + m * FX_MINUTE_MICROS,
                bid: p.map(|v| v * scale * below),
                ask: p.map(|v| v * scale * above),
            })
            .collect()
    };
    let crypto = |scale: f64| -> Vec<CryptoBar> {
        bars.iter()
            .map(|(m, p)| CryptoBar {
                open_time: first + m * FX_MINUTE_MICROS,
                prices: p.map(|v| v * scale),
                volume: 1.0,
            })
            .collect()
    };
    ingest.add_fx_bars("USD_JPY", &fx(1.0)).unwrap();
    ingest.add_fx_bars("EUR_USD", &fx(1.0 / 139.0)).unwrap();
    ingest.add_crypto_bars("BTC_JPY", &crypto(1.0)).unwrap();
    ingest.add_crypto_bars("XRP_JPY", &crypto(0.5)).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// The bars with their prices times `scale`.
fn scaled(bars: &[(i64, [f64; 4])], scale: f64) -> Vec<(i64, [f64; 4])> {
    bars.iter()
        .map(|(m, p)| (*m, p.map(|v| v * scale)))
        .collect()
}

/// The rules the trials are run with: each is a `long`/`short` of the query (the minutes'
/// frames are 1 and 5).
fn rules() -> Vec<(&'static str, Value)> {
    vec![
        (
            "plain",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "exit": "m.close < lag(m.close, 1)", "max_bars": 30}}),
        ),
        (
            "stops",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0006, "take_profit": 0.0008, "max_bars": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0006, "take_profit": 0.0008, "max_bars": 40}}),
        ),
        (
            "add",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 4},
                            "exit": "m.close < lag(m.close, 4)", "max_bars": 60}}),
        ),
        (
            "scale_out",
            json!({"long": {"entry": "m.close > lag(m.close, 3)",
                            "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 0.5}, {"when": "m.close < lag(m.close, 2)", "qty": 0.25}],
                            "max_bars": 50}}),
        ),
        (
            "add_and_scale_out",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 5},
                            "scale_out": [{"when": "m.close < lag(m.close, 2)", "qty": 1.5}],
                            "stop_loss": 0.0007, "max_bars": 40}}),
        ),
        (
            "all_stops",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "stop_loss_all": 0.0006, "take_profit_all": 0.0009, "max_bars_all": 45}}),
        ),
        (
            "turn_over",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "exit": "m.close < lag(m.close, 1)", "max_bars": 20},
                   "short": {"entry": "m.close < lag(m.close, 3)", "exit": "m.close > lag(m.close, 1)", "max_bars": 20}}),
        ),
        (
            "turn_over_with_lots",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 0.5}], "exit": "m.close < lag(m.close, 5)", "max_bars": 25},
                   "short": {"entry": "m.close < lag(m.close, 3)", "add": {"when": "m.close < lag(m.close, 2)", "qty": 1, "max_lots": 3},
                             "scale_out": [{"when": "m.close > lag(m.close, 1)", "qty": 0.5}], "exit": "m.close > lag(m.close, 5)", "max_bars": 25}}),
        ),
    ]
}

fn query(asset: &str, frame: &str, rule: &Value, slippage: f64) -> Value {
    let mut q = json!({
        "kind": "fx_trial", "asset": asset, "frame": frame,
        "from": "2024-03-15", "to": "2024-03-17", "slippage_bps": slippage,
        "limit": 5000,
    });
    if asset.contains("crypto") {
        q["spread_bps"] = json!(SPREAD_BPS);
        q["carry_bps_per_day"] = json!(0);
    }
    for (k, v) in rule.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

/// The table `{columns, rows}` without the columns in pips (a pair's pip is 0.01, a crypto
/// asset's is 1).
fn without_pips(table: &Value) -> Vec<Vec<Value>> {
    let columns = table["columns"].as_array().unwrap();
    let keep: Vec<usize> = (0..columns.len())
        .filter(|&i| !columns[i].as_str().unwrap().contains("pips"))
        .collect();
    table["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| keep.iter().map(|&i| row[i].clone()).collect())
        .collect()
}

/// The series that go over the turn of a month and of a year (and a 29th of February): (the
/// first day, the day after the last, seed, gappy).
const LONG_SERIES: [(&str, &str, u64, bool); 5] = [
    ("2024-12-20", "2025-02-06", 301, false),
    ("2024-12-20", "2025-02-06", 302, false),
    ("2024-12-20", "2025-02-06", 303, true),
    ("2023-12-20", "2024-03-06", 311, false),
    ("2023-12-20", "2024-03-06", 312, true),
];

/// The days from `from` to `to`, a day's worth of minutes each.
fn days_between(from: &str, to: &str) -> usize {
    (Date::parse(to).unwrap().0 - Date::parse(from).unwrap().0) as usize
}

/// Rules that hold for days (the windows of hundreds of minutes, a hold of up to 8 days):
/// what the carry of a day counts.
fn long_rules() -> Vec<(&'static str, Value)> {
    vec![
        (
            "carry_plain",
            json!({"long": {"entry": "m.close > lag(m.close, 300)", "max_bars_all": 11500}}),
        ),
        (
            "carry_lots",
            json!({"long": {"entry": "m.close > lag(m.close, 300)", "add": {"when": "m.close > lag(m.close, 1350)", "qty": 1, "max_lots": 4},
                            "scale_out": [{"when": "m.close < lag(m.close, 1200)", "qty": 1.5}], "max_bars_all": 11500}}),
        ),
        (
            "carry_turn_over",
            json!({"long": {"entry": "m.close > lag(m.close, 1800)", "add": {"when": "m.close > lag(m.close, 600)", "qty": 1, "max_lots": 3},
                            "max_bars_all": 9000},
                   "short": {"entry": "m.close < lag(m.close, 1800)", "add": {"when": "m.close < lag(m.close, 600)", "qty": 1, "max_lots": 3},
                             "scale_out": [{"when": "m.close > lag(m.close, 900)", "qty": 1}], "max_bars_all": 9000}}),
        ),
    ]
}

/// A crypto asset and a pair of the same bars over the turn of a month, of a year and of a
/// leap day are the same trades (no carry: a pair has none).
#[test]
fn the_same_bars_over_the_turn_of_a_year_and_a_leap_day_are_the_same_trades() {
    let (mut trades, mut legs, mut differ) = (0usize, 0usize, Vec::new());
    for (from, to, seed, gappy) in LONG_SERIES {
        let bars = walk(seed, days_between(from, to) * 1440, gappy);
        let (_root, view) = world_from(&bars, from);
        for (name, rule) in rules().into_iter().chain(long_rules()) {
            let run = |asset: &str| {
                let mut q = query(asset, "m1", &rule, 1.5);
                q["from"] = json!(from);
                q["to"] = json!(to);
                q["limit"] = json!(5000);
                let compiled =
                    qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                qrp_qql::fx_trial::run(&view, &compiled).unwrap()
            };
            let (fx, crypto) = (run("gmo.fx.usdjpy.m1"), run("gmo.crypto.btcjpy.m1"));
            let (a, b) = (without_pips(&fx), without_pips(&crypto));
            trades += a.len();
            legs += fx["legs"]["rows"].as_array().map_or(0, Vec::len);
            let mut same = a == b;
            if !fx["legs"].is_null() || !crypto["legs"].is_null() {
                same &= without_pips(&fx["legs"]) == without_pips(&crypto["legs"]);
            }
            same &= fx["open_position"].is_null() == crypto["open_position"].is_null();
            if !same {
                differ.push(format!("{from} seed {seed} {name}"));
            }
        }
    }
    eprintln!(
        "LONG PARITY trades {trades} legs {legs} runs-differing {}",
        differ.len()
    );
    assert!(trades > 100, "{trades}");
    assert!(
        differ.is_empty(),
        "{} runs differ: {:?}",
        differ.len(),
        &differ[..differ.len().min(10)]
    );
}

#[test]
fn a_crypto_asset_and_a_pair_of_the_same_bars_are_the_same_trades() {
    let (mut trades, mut legs, mut differ) = (0usize, 0usize, Vec::new());
    for (seed, gappy) in (1..=12u64)
        .map(|s| (s, false))
        .chain((101..=106u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 2 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, rule) in rules() {
            for frame in ["m1", "m5"] {
                for slippage in [0.0, 1.5] {
                    let run = |asset: &str| {
                        let compiled =
                            qrp_qql::fx_trial::compile(&query(asset, frame, &rule, slippage))
                                .unwrap_or_else(|e| panic!("{name}: {e}"));
                        qrp_qql::fx_trial::run(&view, &compiled).unwrap()
                    };
                    let (fx, crypto) = (run("gmo.fx.usdjpy.m1"), run("gmo.crypto.btcjpy.m1"));
                    let (a, b) = (without_pips(&fx), without_pips(&crypto));
                    trades += a.len();
                    legs += fx["legs"]["rows"].as_array().map_or(0, Vec::len);
                    let mut same = a == b;
                    if !fx["legs"].is_null() || !crypto["legs"].is_null() {
                        same &= without_pips(&fx["legs"]) == without_pips(&crypto["legs"]);
                    }
                    same &= fx["open_position"].is_null() == crypto["open_position"].is_null();
                    if !same {
                        differ.push(format!("seed {seed} {name} {frame} slippage {slippage}"));
                    }
                }
            }
        }
    }
    eprintln!(
        "PARITY trades {trades} legs {legs} runs-differing {}",
        differ.len()
    );
    assert!(trades > 2000, "{trades}");
    assert!(
        differ.is_empty(),
        "{} runs differ: {:?}",
        differ.len(),
        &differ[..differ.len().min(10)]
    );
}

/// What the trades are, apart from how the query was written and how much of the list is shown.
fn trades_of(result: &Value) -> Value {
    json!({
        "rows": result["rows"], "legs": result["legs"], "summary": result["summary"],
        "monthly": result["monthly"], "trade_days": result["trade_days"],
        "total_rows": result["total_rows"], "flat_bars": result["flat_bars"],
        "unknown_entries": result["unknown_entries"], "unknown_levels": result["unknown_levels"],
        "open_position": result["open_position"],
    })
}

/// A name of `let` is the expression it stands for (also one made of other names), and `limit` and
/// `order` choose which of the trades are shown and in what order, nothing about the trades.
#[test]
fn let_names_and_the_paging_of_the_list_do_not_change_the_trades() {
    let named = json!({
        "let": {"d": "m.close - lag(m.close, 2)", "up": "d > 0", "dn": "d < 0", "slow": "m.close < lag(m.close, 9)"},
        "long": {"entry": "up", "exit": "dn", "stop_loss": 0.0009, "take_profit": 0.0012, "max_bars_all": 30},
        "short": {"entry": "dn", "exit": "up & slow", "stop_loss": 0.0009, "max_bars_all": 30},
    });
    let inline = json!({
        "long": {"entry": "m.close - lag(m.close, 2) > 0", "exit": "m.close - lag(m.close, 2) < 0",
                 "stop_loss": 0.0009, "take_profit": 0.0012, "max_bars_all": 30},
        "short": {"entry": "m.close - lag(m.close, 2) < 0",
                  "exit": "(m.close - lag(m.close, 2) > 0) & (m.close < lag(m.close, 9))",
                  "stop_loss": 0.0009, "max_bars_all": 30},
    });
    let mut checked = 0;
    for seed in 1201..=1210u64 {
        let bars = walk(seed, 2 * 1440, seed > 1207);
        let (_root, view) = world(&bars);
        let go = |rule: &Value, change: &dyn Fn(&mut Value)| {
            let mut q = query("gmo.crypto.btcjpy.m1", "m1", rule, 0.5);
            q["to"] = json!("2024-03-18");
            change(&mut q);
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
            qrp_qql::fx_trial::run(&view, &compiled).unwrap()
        };
        let by_name = trades_of(&go(&named, &|_| {}));
        let by_text = trades_of(&go(&inline, &|_| {}));
        for key in by_name.as_object().unwrap().keys() {
            assert!(by_name[key] == by_text[key], "seed {seed}: {key}");
        }
        let all = go(&inline, &|_| {});
        let rows = all["rows"].as_array().unwrap();
        assert!(rows.len() > 20, "seed {seed}: {} trades", rows.len());
        // `limit` takes the first trades (oldest first, `asc`) or the last (newest first, `desc`).
        for k in [1usize, 7, rows.len(), 5000] {
            let first = go(&inline, &|q| q["limit"] = json!(k));
            let shown = k.min(rows.len());
            assert_eq!(first["rows"].as_array().unwrap(), &rows[..shown]);
            assert_eq!(first["truncated"], json!(k < rows.len()));
            let newest = go(&inline, &|q| {
                q["limit"] = json!(k);
                q["order"] = json!("desc");
            });
            let expect: Vec<&Value> = rows.iter().rev().take(shown).collect();
            assert_eq!(
                newest["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .collect::<Vec<_>>(),
                expect
            );
            // Everything but the list is of all the trades.
            let (mut a, mut b) = (trades_of(&all), trades_of(&newest));
            // (the legs are of the trades shown)
            for t in [&mut a, &mut b] {
                t["rows"] = json!(null);
                t["legs"] = json!(null);
            }
            assert_eq!(a, b);
        }
        checked += rows.len();
    }
    assert!(checked > 500, "{checked}");
    // The most that can be asked is 5,000; nothing, or a word, is not a number to show.
    for bad in [json!(0), json!(5001), json!("all"), json!(-1)] {
        let mut q = query("gmo.crypto.btcjpy.m1", "m1", &inline, 0.5);
        q["limit"] = bad;
        assert_eq!(
            qrp_qql::fx_trial::compile(&q).err().unwrap().code,
            "QQL_INVALID_QUERY"
        );
    }
    let mut q = query("gmo.crypto.btcjpy.m1", "m1", &inline, 0.5);
    q["order"] = json!("newest");
    assert_eq!(
        qrp_qql::fx_trial::compile(&q).err().unwrap().code,
        "QQL_INVALID_QUERY"
    );
}

/// A list of 4,999, 5,000 and 5,001 trades, asked for at most 5,000: the list is cut at 5,000 and
/// says so (`truncated`, `total_rows`), and what is counted is of every trade.
#[test]
fn a_list_of_the_most_that_can_be_asked_for_is_cut_only_past_it() {
    let rule = json!({"long": {"entry": "m.close > 0", "max_bars": 1}});
    let run_of = |n: usize, order: &str| {
        let bars = walk(77, n, false);
        let (_root, view) = world(&bars);
        let mut q = query("gmo.crypto.btcjpy.m1", "m1", &rule, 0.0);
        q["to"] = json!("2024-03-31");
        q["limit"] = json!(5000);
        q["order"] = json!(order);
        let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
        qrp_qql::fx_trial::run(&view, &compiled).unwrap()
    };
    // The trades only grow with the bars; find the first length that holds each count.
    let count = |n: usize| run_of(n, "asc")["total_rows"].as_u64().unwrap();
    let (mut low, mut high) = (100usize, 19_000usize);
    assert!(count(low) < 4_999 && count(high) > 5_001);
    let mut found = Vec::new();
    for target in [4_999u64, 5_000, 5_001] {
        let (mut a, mut b) = (low, high);
        while a < b {
            let mid = (a + b) / 2;
            if count(mid) >= target {
                b = mid
            } else {
                a = mid + 1
            }
        }
        assert_eq!(count(a), target, "no length holds {target} trades");
        found.push((target, a));
        low = a;
        high = 19_000;
    }
    for (target, n) in found {
        let (oldest, newest) = (run_of(n, "asc"), run_of(n, "desc"));
        let shown = target.min(5_000) as usize;
        for result in [&oldest, &newest] {
            assert_eq!(result["total_rows"], json!(target));
            assert_eq!(result["rows"].as_array().unwrap().len(), shown);
            assert_eq!(result["truncated"], json!(target > 5_000));
            // What is counted is of every trade, not of the list.
            let months: u64 = result["monthly"]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r[1].as_u64().unwrap())
                .sum();
            assert_eq!(months, target);
        }
        assert_eq!(oldest["summary"], newest["summary"]);
        // Newest first: the last trade of the period is the first row, and what is cut off is
        // the oldest (the oldest first cuts the newest).
        let last_oldest = oldest["rows"][shown - 1].clone();
        let first_newest = newest["rows"][0].clone();
        if target <= 5_000 {
            assert_eq!(last_oldest, first_newest);
        } else {
            assert_ne!(last_oldest, first_newest);
        }
    }
}

/// With `QRP_DUMP=<dir>`: writes `cases.json` there (the bars, the rules and the trades and legs
/// of the crypto trial) for the independent check (`oracle.py`, kept on the development side); nothing otherwise.
#[test]
fn writes_the_cases_of_the_independent_check_when_asked() {
    let Ok(dir) = std::env::var("QRP_DUMP") else {
        return;
    };
    // (name, long rule); conditions are `m.close > lag(m.close, k)` or `<`.
    let cases: Vec<(&str, Value)> = vec![
        (
            "plain",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "exit": "m.close < lag(m.close, 1)"}}),
        ),
        (
            "add",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 4},
                       "exit": "m.close < lag(m.close, 4)", "max_bars_all": 60}}),
        ),
        (
            "scale_out",
            json!({"long": {"entry": "m.close > lag(m.close, 3)",
                       "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 0.5}, {"when": "m.close < lag(m.close, 2)", "qty": 0.25}],
                       "max_bars_all": 50}}),
        ),
        (
            "add_and_scale_out",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 5},
                       "scale_out": [{"when": "m.close < lag(m.close, 2)", "qty": 1.5}], "max_bars_all": 40}}),
        ),
        (
            "turn_over",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "exit": "m.close < lag(m.close, 1)", "max_bars_all": 20},
                       "short": {"entry": "m.close < lag(m.close, 3)", "exit": "m.close > lag(m.close, 1)", "max_bars_all": 20}}),
        ),
        (
            "turn_over_with_lots",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 3},
                       "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 0.5}], "exit": "m.close < lag(m.close, 5)", "max_bars_all": 25},
                       "short": {"entry": "m.close < lag(m.close, 3)", "add": {"when": "m.close < lag(m.close, 2)", "qty": 1, "max_lots": 3},
                       "scale_out": [{"when": "m.close > lag(m.close, 1)", "qty": 0.5}], "exit": "m.close > lag(m.close, 5)", "max_bars_all": 25}}),
        ),
        (
            "stops",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "stop_loss": 0.0006, "take_profit": 0.0009, "max_bars_all": 40},
                       "short": {"entry": "m.close < lag(m.close, 3)", "stop_loss": 0.0007, "take_profit": 0.0005, "max_bars_all": 40}}),
        ),
        (
            "stop_only",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0004, "exit": "m.close < lag(m.close, 6)", "max_bars_all": 60}}),
        ),
        (
            "take_only_short",
            json!({"short": {"entry": "m.close < lag(m.close, 2)", "take_profit": 0.0004, "exit": "m.close > lag(m.close, 6)", "max_bars_all": 60}}),
        ),
        (
            "short_only_lots",
            json!({"short": {"entry": "m.close < lag(m.close, 3)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 4},
                       "scale_out": [{"when": "m.close > lag(m.close, 2)", "qty": 1.5}], "max_bars_all": 30}}),
        ),
    ];
    let mut out = Vec::new();
    let series = [(101u64, 40usize, false), (102, 60, false)]
        .into_iter()
        .chain((1..=20).map(|s| (s, 1440, false)))
        .chain((201..=220).map(|s| (s, 1440, true)));
    for (seed, minutes, gappy) in series {
        let bars = walk(seed, minutes, gappy);
        let (_root, view) = world(&bars);
        for (name, rule) in &cases {
            let mut q = query("gmo.crypto.btcjpy.m1", "m1", rule, 0.0);
            q["from"] = json!("2024-03-15");
            q["to"] = json!("2024-03-17");
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            out.push(json!({"seed": seed, "minutes": minutes, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                            "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
        }
    }
    // Over 6:00 of Japan, the weekend among it: the carry of 7 bps a day.
    let long_cases: Vec<(&str, Value)> = vec![
        (
            "carry_plain",
            json!({"long": {"entry": "m.close > lag(m.close, 30)", "exit": "m.close < lag(m.close, 90)", "max_bars_all": 1500}}),
        ),
        (
            "carry_lots",
            json!({"long": {"entry": "m.close > lag(m.close, 30)", "add": {"when": "m.close > lag(m.close, 45)", "qty": 1, "max_lots": 4},
                       "scale_out": [{"when": "m.close < lag(m.close, 40)", "qty": 1.5}], "exit": "m.close < lag(m.close, 120)", "max_bars_all": 1700}}),
        ),
        (
            "carry_turn_over",
            json!({"long": {"entry": "m.close > lag(m.close, 60)", "add": {"when": "m.close > lag(m.close, 20)", "qty": 1, "max_lots": 3},
                       "exit": "m.close < lag(m.close, 100)", "max_bars_all": 1300},
                       "short": {"entry": "m.close < lag(m.close, 60)", "add": {"when": "m.close < lag(m.close, 20)", "qty": 1, "max_lots": 3},
                       "scale_out": [{"when": "m.close > lag(m.close, 30)", "qty": 1}], "exit": "m.close > lag(m.close, 100)", "max_bars_all": 1300}}),
        ),
    ];
    for (seed, gappy) in (31..=90u64)
        .map(|s| (s, false))
        .chain((231..=270u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 3 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, rule) in &long_cases {
            let mut q = query("gmo.crypto.btcjpy.m1", "m1", rule, 0.0);
            q["to"] = json!("2024-03-19");
            q["carry_bps_per_day"] = json!(7);
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            out.push(json!({"seed": seed, "minutes": 3 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                            "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
        }
    }
    // Stops moved while held, and stops hit inside a bar over 6:00 of Japan (the carry of 7 bps a
    // day counts the 6:00 up to the start of the bar the stop is hit in).
    let moved: Vec<(&str, Value)> = vec![
        (
            "stop_trail",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "stop_loss": 0.0008, "stop_trail": 0.0006, "max_bars_all": 400}}),
        ),
        (
            "stop_breakeven",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "stop_loss": 0.0009, "stop_breakeven": 0.0005, "take_profit": 0.0012, "max_bars_all": 400}}),
        ),
        (
            "stop_trail_breakeven_step",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "stop_loss": 0.0009, "stop_trail": 0.0007, "stop_breakeven": 0.0004, "stop_step": 0.0002, "max_bars_all": 400}}),
        ),
        (
            "stop_trail_short",
            json!({"short": {"entry": "m.close < lag(m.close, 3)", "stop_loss": 0.0008, "stop_trail": 0.0005, "stop_step": 0.0001, "take_profit": 0.002, "max_bars_all": 400}}),
        ),
        (
            "stop_trail_both_sides",
            json!({"long": {"entry": "m.close > lag(m.close, 4)", "exit": "m.close < lag(m.close, 9)", "stop_loss": 0.0007, "stop_breakeven": 0.0004, "max_bars_all": 300},
                   "short": {"entry": "m.close < lag(m.close, 4)", "exit": "m.close > lag(m.close, 9)", "stop_loss": 0.0007, "stop_trail": 0.0006, "max_bars_all": 300}}),
        ),
        (
            "stops_over_6am",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0004, "take_profit": 0.0005, "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0004, "take_profit": 0.0005, "max_bars_all": 40}}),
        ),
    ];
    for (seed, gappy) in (401..=440u64)
        .map(|s| (s, false))
        .chain((441..=470u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 3 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, rule) in &moved {
            for carry in [0, 7] {
                let mut q = query("gmo.crypto.btcjpy.m1", "m1", rule, 0.0);
                q["to"] = json!("2024-03-19");
                q["carry_bps_per_day"] = json!(carry);
                let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
                let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                out.push(json!({"seed": seed, "minutes": 3 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                                "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
            }
        }
    }
    // The rest of the fields of a rule: the levels of the whole position beside the lots', levels
    // seen by the close, widths written as expressions, a lot's own most bars, the commission, bars
    // that close at their open, the times of highs and lows, and holes in the series.
    let w = |k: &str| format!("{k} * abs(m.close - lag(m.close, 1)) / m.close");
    let (ew1, ew2, ew3) = (w("1.5"), w("2"), w("0.8"));
    let rest: Vec<(&str, &str, Value, &str, bool)> = vec![
        // (name, frame, rule, series, intrabar)
        (
            "all_levels_long",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 1)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 1.5}],
                            "stop_loss_all": 0.0008, "take_profit_all": 0.0010, "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "all_levels_with_lot_levels",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "stop_loss": 0.0012, "take_profit": 0.0016, "stop_loss_all": 0.0009, "take_profit_all": 0.0012, "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 4},
                             "stop_loss": 0.0012, "take_profit": 0.0016, "stop_loss_all": 0.0009, "take_profit_all": 0.0012, "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "all_levels_short_m5",
            "m5",
            json!({"short": {"entry": "m.close < lag(m.close, 1)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "stop_loss_all": 0.0015, "take_profit_all": 0.0025, "stop_loss": 0.0030, "max_bars_all": 24}}),
            "walk",
            false,
        ),
        (
            "close_levels_plain",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0030, "stop_loss_close": 0.0007, "take_profit_close": 0.0009, "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0030, "stop_loss_close": 0.0007, "take_profit_close": 0.0009, "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "close_levels_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "scale_out": [{"when": "m.close < lag(m.close, 3)", "qty": 1}],
                            "stop_loss": 0.0030, "stop_loss_close": 0.0008, "take_profit_close": 0.0012, "max_bars_all": 50}}),
            "walk",
            false,
        ),
        (
            "close_levels_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0060, "stop_loss_close": 0.0010, "take_profit_close": 0.0015, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0060, "stop_loss_close": 0.0010, "take_profit_close": 0.0015, "max_bars_all": 30}}),
            "walk",
            false,
        ),
        (
            "width_expressions",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": ew2.clone(), "take_profit": ew1.clone(), "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": ew2.clone(), "take_profit": ew1.clone(), "max_bars_all": 30}}),
            "walk",
            false,
        ),
        (
            "width_expressions_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "stop_loss": ew2.clone(), "take_profit": ew1.clone(), "stop_loss_all": ew2.clone(), "take_profit_all": ew3.clone(), "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "width_expressions_close",
            "m1",
            json!({"short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": ew2.clone(), "stop_loss_close": ew3.clone(), "take_profit_close": ew1.clone(), "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "lot_most_bars",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "max_bars": 7, "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "exit": "m.close > lag(m.close, 4)", "max_bars": 5, "max_bars_all": 40}}),
            "walk",
            false,
        ),
        (
            "equal_bodies",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30}}),
            "flat",
            false,
        ),
        (
            "equal_bodies_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24}}),
            "flat",
            false,
        ),
        (
            "high_low_times_m1",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30}}),
            "times",
            false,
        ),
        (
            "high_low_times_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24}}),
            "times",
            false,
        ),
        (
            "intrabar_over_a_hole",
            "m15",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "exit": "m.close < lag(m.close, 1)", "max_bars": 4, "max_bars_all": 12},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0015, "take_profit": 0.0020, "max_bars_all": 12}}),
            "hole",
            true,
        ),
        (
            "intrabar_entry_stop_over_a_hole",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_stop": {"level": "m.close * 1.0004", "bars": 3},
                            "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 12},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_stop": {"level": "m.close * 0.9996", "bars": 2},
                             "exit": "m.close > lag(m.close, 1)", "max_bars_all": 10}}),
            "hole",
            true,
        ),
    ];
    for (seed, gappy) in (1001..=1015u64)
        .map(|s| (s, false))
        .chain((1016..=1025u64).map(|s| (s, true)))
    {
        for (name, frame, rule, series, intrabar) in &rest {
            for commission in [0.0, 0.00002] {
                if commission > 0.0
                    && !name.starts_with("all_levels")
                    && !name.starts_with("width_")
                {
                    continue;
                }
                let days = if *series == "hole" { 4 } else { 2 };
                let bars = match *series {
                    "flat" => walk_flat(seed, days * 1440, gappy),
                    "hole" => with_hole(&walk(seed, days * 1440, gappy), 1440, 2880),
                    _ => walk(seed, days * 1440, gappy),
                };
                let (_root, view) = world(&bars);
                let mut q = query("gmo.crypto.btcjpy.m1", frame, rule, 1.0);
                q["to"] = json!(if days == 4 {
                    "2024-03-20"
                } else {
                    "2024-03-18"
                });
                if commission > 0.0 {
                    q["commission_rate"] = json!(commission);
                }
                if *intrabar {
                    q["intrabar"] = json!(true);
                }
                let compiled =
                    qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                let times = |t: i64| hl_times((t - first_of(START)) / FX_MINUTE_MICROS);
                let r = if *series == "times" {
                    qrp_qql::fx_trial::run_with_times(&view, &compiled, Some(&times)).unwrap()
                } else {
                    qrp_qql::fx_trial::run(&view, &compiled).unwrap()
                };
                out.push(json!({"seed": seed, "minutes": days * 1440, "gappy": gappy, "rule": name, "series": series, "query": q, "bars": bars,
                                "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
            }
        }
    }
    // `intrabar`: a rule of a longer frame judged every minute by the bar in the making, with lots
    // and stops (the stops of every lot by the minutes).
    let forming: Vec<(&str, Value)> = vec![
        (
            "intrabar_stops",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 6},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 6}}),
        ),
        (
            "intrabar_lots_and_stops",
            json!({"long": {"entry": "m.close > lag(m.close, 1)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 1.5}],
                            "stop_loss": 0.0010, "take_profit": 0.0015, "max_bars_all": 8}}),
        ),
        (
            "intrabar_lots_turn_over",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "exit": "m.close < lag(m.close, 1)", "max_bars_all": 5},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "scale_out": [{"when": "m.close > lag(m.close, 2)", "qty": 1}], "exit": "m.close > lag(m.close, 1)", "max_bars_all": 5}}),
        ),
    ];
    for (seed, gappy) in (901..=915u64)
        .map(|s| (s, false))
        .chain((916..=925u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 2 * 1440, gappy);
        let (_root, view) = world(&bars);
        for frame in ["m5", "m15", "h1"] {
            for (name, rule) in &forming {
                let mut q = query("gmo.crypto.btcjpy.m1", frame, rule, 0.0);
                q["to"] = json!("2024-03-18");
                q["intrabar"] = json!(true);
                let compiled =
                    qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                out.push(json!({"seed": seed, "minutes": 2 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                                "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
            }
        }
    }
    // Bars longer than a minute, cut from `day_start`: a bar that holds 6:00 of Japan (15 minutes
    // from 5:50, an hour from 5:30, four hours from 7:00 or 4:00) and one that begins at it; the
    // carry of 7 bps a day counts the 6:00 after the entry bar's start up to the exit bar's start.
    let long_bars = [
        ("m15", "05:50", 0.0015, 0.0020),
        ("m15", "06:00", 0.0015, 0.0020),
        ("h1", "05:30", 0.0030, 0.0040),
        ("h1", "06:00", 0.0030, 0.0040),
        ("h4", "07:00", 0.0060, 0.0080),
        ("h4", "04:00", 0.0060, 0.0080),
        ("h4", "06:00", 0.0060, 0.0080),
    ];
    for (seed, gappy) in (801..=808u64)
        .map(|s| (s, false))
        .chain((809..=812u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 14 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (frame, day_start, stop, take) in long_bars {
            let rules = [
                (
                    "long_bars_stops",
                    json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": stop, "take_profit": take, "max_bars_all": 12},
                           "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": take, "take_profit": stop, "max_bars_all": 12}}),
                ),
                (
                    "long_bars_lots",
                    json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                                    "scale_out": [{"when": "m.close < lag(m.close, 1)", "qty": 1.5}], "max_bars_all": 10}}),
                ),
                (
                    "long_bars_turn_over",
                    json!({"long": {"entry": "m.close > lag(m.close, 3)", "exit": "m.close < lag(m.close, 1)", "max_bars_all": 9},
                           "short": {"entry": "m.close < lag(m.close, 3)", "exit": "m.close > lag(m.close, 1)", "max_bars_all": 9}}),
                ),
            ];
            for (name, rule) in rules {
                let mut q = query("gmo.crypto.btcjpy.m1", frame, &rule, 0.0);
                q["from"] = json!("2024-03-15");
                q["to"] = json!("2024-03-30");
                q["day_start"] = json!(day_start);
                q["carry_bps_per_day"] = json!(7);
                let compiled =
                    qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                out.push(json!({"seed": seed, "minutes": 14 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                                "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
            }
        }
    }
    // The order of a stop and a take-profit reached by the same bar: by the minutes inside a bar
    // of 5 minutes (a minute that opens beyond a level reaches it; one that reaches both: by its
    // body), by the body of a 1-minute bar, or the stop first (`stop_first`); the stop slips by
    // `slippage_bps`, the take-profit does not.
    let both: Vec<(&str, &str, Value)> = vec![
        (
            "both_m1",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30}}),
        ),
        (
            "both_m1_stop_first",
            "m1",
            json!({"stop_first": true,
                   "long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0007, "take_profit": 0.0007, "max_bars_all": 30}}),
        ),
        (
            "both_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.0012, "take_profit": 0.0012, "max_bars_all": 24}}),
        ),
        (
            "both_m5_unequal",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "stop_loss": 0.0008, "take_profit": 0.0020, "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 3)", "stop_loss": 0.0020, "take_profit": 0.0008, "max_bars_all": 24}}),
        ),
    ];
    for (seed, gappy) in (701..=730u64)
        .map(|s| (s, false))
        .chain((731..=750u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 2 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, frame, rule) in &both {
            for slippage in [0.0, 1.5] {
                let mut q = query("gmo.crypto.btcjpy.m1", frame, rule, slippage);
                q["to"] = json!("2024-03-18");
                let compiled =
                    qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                out.push(json!({"seed": seed, "minutes": 2 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                                "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
            }
        }
    }
    // `entry_stop`: a stop order put at the close of the deciding bar, filled at the level or (when
    // the bar opens beyond it) at the open; a level already beyond the close fills at the next open.
    let stops: Vec<(&str, Value)> = vec![
        (
            "entry_stop_long",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "entry_stop": {"level": "m.close * 1.0003", "bars": 3},
                            "exit": "m.close < lag(m.close, 4)", "max_bars_all": 60}}),
        ),
        (
            "entry_stop_long_already_beyond",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "entry_stop": {"level": "m.close * 1.0001", "bars": 2},
                            "exit": "m.close < lag(m.close, 4)", "max_bars_all": 60}}),
        ),
        (
            "entry_stop_short_with_stops",
            json!({"short": {"entry": "m.close < lag(m.close, 3)", "entry_stop": {"level": "m.close * 0.9997", "bars": 3},
                             "stop_loss": 0.0006, "take_profit": 0.0008, "max_bars_all": 60}}),
        ),
        (
            "entry_stop_long_with_stops",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_stop": {"level": "m.close * 1.0004", "bars": 5},
                            "stop_loss": 0.0003, "take_profit": 0.0006, "max_bars_all": 60}}),
        ),
        (
            "entry_stop_short_already_beyond",
            json!({"short": {"entry": "m.close < lag(m.close, 3)", "entry_stop": {"level": "m.close * 0.9999", "bars": 1},
                             "exit": "m.close > lag(m.close, 4)", "max_bars_all": 60}}),
        ),
    ];
    for (seed, gappy) in (601..=630u64)
        .map(|s| (s, false))
        .chain((631..=650u64).map(|s| (s, true)))
    {
        let bars = walk(seed, 2 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, rule) in &stops {
            let mut q = query("gmo.crypto.btcjpy.m1", "m1", rule, 0.0);
            q["to"] = json!("2024-03-18");
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            out.push(json!({"seed": seed, "minutes": 2 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                            "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
        }
    }
    // `hours` on a clock of a place: winter, summer and the days the clock is turned (the hour
    // that comes twice, the hour that does not come), over the 5 days around each.
    let spans = [
        ("2024-03-08", "2024-03-13"), // New York ahead on Sunday 10 March
        ("2024-03-28", "2024-04-02"), // London ahead on Sunday 31 March
        ("2024-10-25", "2024-10-30"), // London back on Sunday 27 October
        ("2024-11-01", "2024-11-06"), // New York back on Sunday 3 November
        ("2025-01-06", "2025-01-09"), // winter
        ("2024-07-08", "2024-07-11"), // summer
    ];
    let shapes = |zone: Option<&str>| -> Vec<Value> {
        let (e, f) = match zone {
            Some(_) => ("entry", "flat"),
            None => ("entry_jst", "flat_jst"),
        };
        let mut v = Vec::new();
        for (entry, flat) in [
            (
                json!([["09:00", "17:00"], ["21:00", "02:00"]]),
                Some("16:30"),
            ),
            (json!([["22:00", "04:00"]]), Some("01:30")),
            (json!([["00:30", "03:30"]]), Some("02:30")),
            (json!([["13:00", "00:00"]]), None),
            (json!([["06:00", "23:00"]]), Some("08:00")),
        ] {
            let mut h = serde_json::Map::new();
            if let Some(z) = zone {
                h.insert("zone".into(), json!(z));
            }
            h.insert(e.into(), entry);
            if let Some(flat) = flat {
                h.insert(f.into(), json!(flat));
            }
            v.push(Value::Object(h));
        }
        v
    };
    let hours_rule = json!({"long": {"entry": "m.close > lag(m.close, 5)", "exit": "m.close < lag(m.close, 30)", "max_bars_all": 2000},
                            "short": {"entry": "m.close < lag(m.close, 5)", "exit": "m.close > lag(m.close, 30)", "max_bars_all": 2000}});
    for (from, to) in spans {
        for (seed, gappy) in [(501u64, false), (502, true)] {
            let bars = walk(seed, days_between(from, to) * 1440, gappy);
            let (_root, view) = world_from(&bars, from);
            for zone in [Some("Europe/London"), Some("America/New_York"), None] {
                for hours in shapes(zone) {
                    let mut q = query("gmo.crypto.btcjpy.m1", "m1", &hours_rule, 0.0);
                    q["from"] = json!(from);
                    q["to"] = json!(Date(Date::parse(to).unwrap().0 + 1).to_string());
                    q["hours"] = hours.clone();
                    let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
                    let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                    out.push(json!({"seed": seed, "start": from, "minutes": days_between(from, to) * 1440, "gappy": gappy, "rule": "hours",
                                    "query": q, "bars": bars, "columns": r["columns"], "rows": r["rows"], "legs": r["legs"],
                                    "open_position": r["open_position"]}));
                }
            }
        }
    }
    // Over the turn of a month, of a year and a 29th of February, the carry of 7 bps a day.
    for (from, to, seed, gappy) in LONG_SERIES {
        let bars = walk(seed, days_between(from, to) * 1440, gappy);
        let (_root, view) = world_from(&bars, from);
        for (name, rule) in long_rules() {
            let mut q = query("gmo.crypto.btcjpy.m1", "m1", &rule, 0.0);
            q["from"] = json!(from);
            q["to"] = json!(to);
            q["limit"] = json!(5000);
            q["carry_bps_per_day"] = json!(7);
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap();
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            out.push(json!({"seed": seed, "start": from, "minutes": days_between(from, to) * 1440, "gappy": gappy, "rule": name,
                            "query": q, "bars": bars, "columns": r["columns"], "rows": r["rows"], "legs": r["legs"],
                            "open_position": r["open_position"]}));
        }
    }
    // The rest of the combinations that bear on the values: a limit order to enter (`entry_limit`)
    // in its shapes, `hours` beside lots, a trailing stop beside lots, and the stop and take-profit
    // seen by the close beside lots and the turn-over.
    let mut more: Vec<Value> = Vec::new();
    let off = "0.5 * abs(m.close - lag(m.close, 1)) / m.close".to_string();
    let hours_day =
        json!({"entry_jst": [["09:00", "17:00"], ["21:00", "02:00"]], "flat_jst": "16:30"});
    let hours_night =
        json!({"zone": "Europe/London", "entry": [["22:00", "04:00"]], "flat": "01:30"});
    let more_rules: Vec<(&str, &str, Value, Option<Value>, bool)> = vec![
        (
            "limit_long",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 3},
                            "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 30}}),
            None,
            false,
        ),
        (
            "limit_short_mid_beyond",
            "m1",
            json!({"short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"from": "mid", "offset": 0.0001, "bars": 2, "beyond": 0.00005},
                             "stop_loss": 0.0010, "take_profit": 0.0014, "max_bars_all": 30}}),
            None,
            false,
        ),
        (
            "limit_both_sides_exit",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "entry_limit": {"bars": 4}, "exit": "m.close < lag(m.close, 2)", "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 3)", "entry_limit": {"from": "ask", "offset": 0.0001, "bars": 4}, "exit": "m.close > lag(m.close, 2)", "max_bars_all": 40}}),
            None,
            false,
        ),
        (
            "limit_with_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0001, "bars": 3},
                            "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 3)", "qty": 1}], "stop_loss": 0.0015, "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"offset": 0.0001, "bars": 3},
                             "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3}, "stop_loss_all": 0.0012, "take_profit_all": 0.0015, "max_bars_all": 40}}),
            None,
            false,
        ),
        (
            "limit_offset_expression",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": off.clone(), "bars": 3}, "stop_loss": 0.0012, "max_bars_all": 30},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"offset": off.clone(), "bars": 3}, "take_profit": 0.0012, "max_bars_all": 30}}),
            None,
            false,
        ),
        (
            "limit_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 2}, "stop_loss": 0.0020, "take_profit": 0.0025, "max_bars_all": 20},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 2}, "stop_loss": 0.0020, "take_profit": 0.0025, "max_bars_all": 20}}),
            None,
            false,
        ),
        (
            "limit_intrabar_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 2}, "stop_loss": 0.0020, "take_profit": 0.0025, "max_bars_all": 20},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 2}, "exit": "m.close > lag(m.close, 1)", "max_bars_all": 20}}),
            None,
            true,
        ),
        (
            "limit_hours",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "entry_limit": {"offset": 0.0001, "bars": 5}, "max_bars_all": 600},
                   "short": {"entry": "m.close < lag(m.close, 3)", "entry_limit": {"offset": 0.0001, "bars": 5}, "max_bars_all": 600}}),
            Some(hours_day.clone()),
            false,
        ),
        (
            "hours_with_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 5)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 10)", "qty": 1}], "stop_loss": 0.0030, "max_bars_all": 900},
                   "short": {"entry": "m.close < lag(m.close, 5)", "add": {"when": "m.close < lag(m.close, 2)", "qty": 1, "max_lots": 3},
                             "exit": "m.close > lag(m.close, 40)", "max_bars_all": 900}}),
            Some(hours_day.clone()),
            false,
        ),
        (
            "hours_zone_with_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 5)", "add": {"when": "m.close > lag(m.close, 2)", "qty": 1, "max_lots": 3},
                            "take_profit_all": 0.0020, "max_bars_all": 900},
                   "short": {"entry": "m.close < lag(m.close, 5)", "add": {"when": "m.close < lag(m.close, 2)", "qty": 1, "max_lots": 3},
                             "stop_loss": 0.0020, "max_bars_all": 900}}),
            Some(hours_night.clone()),
            false,
        ),
        (
            "trail_with_lots",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "stop_loss": 0.0010, "stop_trail": 0.0007, "max_bars_all": 60},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 4},
                             "stop_loss": 0.0010, "stop_breakeven": 0.0005, "stop_step": 0.0002, "max_bars_all": 60}}),
            None,
            false,
        ),
        (
            "trail_with_lots_scale_out",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 4},
                            "scale_out": [{"when": "m.close < lag(m.close, 2)", "qty": 1}], "stop_loss": 0.0012, "stop_trail": 0.0008, "take_profit": 0.0030, "max_bars_all": 60}}),
            None,
            false,
        ),
        (
            "trail_with_lots_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "stop_loss": 0.0020, "stop_trail": 0.0012, "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "stop_loss": 0.0020, "stop_trail": 0.0012, "stop_step": 0.0003, "max_bars_all": 24}}),
            None,
            false,
        ),
        (
            "close_levels_lots_turn_over",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 3)", "qty": 1}], "stop_loss": 0.0030, "stop_loss_close": 0.0007, "take_profit_close": 0.0010, "exit": "m.close < lag(m.close, 6)", "max_bars_all": 50},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "scale_out": [{"when": "m.close > lag(m.close, 3)", "qty": 1}], "stop_loss": 0.0030, "stop_loss_close": 0.0007, "take_profit_close": 0.0010, "exit": "m.close > lag(m.close, 6)", "max_bars_all": 50}}),
            None,
            false,
        ),
        (
            "close_levels_lots_turn_over_stops",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "stop_loss": 0.0012, "stop_loss_close": 0.0006, "take_profit": 0.0015, "max_bars_all": 50},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "stop_loss": 0.0012, "take_profit_close": 0.0008, "take_profit": 0.0015, "max_bars_all": 50}}),
            None,
            false,
        ),
        (
            "close_levels_lots_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "stop_loss": 0.0040, "stop_loss_close": 0.0012, "take_profit_close": 0.0018, "exit": "m.close < lag(m.close, 4)", "max_bars_all": 24},
                   "short": {"entry": "m.close < lag(m.close, 2)", "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
                             "stop_loss": 0.0040, "stop_loss_close": 0.0012, "take_profit_close": 0.0018, "exit": "m.close > lag(m.close, 4)", "max_bars_all": 24}}),
            None,
            false,
        ),
    ];
    for seed in 1101..=1130u64 {
        let gappy = seed > 1120;
        let bars = walk(seed, 2 * 1440, gappy);
        let (_root, view) = world(&bars);
        for (name, frame, rule, hours, intrabar) in &more_rules {
            let mut q = query("gmo.crypto.btcjpy.m1", frame, rule, 1.0);
            q["to"] = json!("2024-03-18");
            if let Some(h) = hours {
                q["hours"] = h.clone();
            }
            if *intrabar {
                q["intrabar"] = json!(true);
            }
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            more.push(json!({"seed": seed, "minutes": 2 * 1440, "gappy": gappy, "rule": name, "query": q, "bars": bars,
                             "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
        }
    }
    std::fs::write(
        format!("{dir}/more.json"),
        serde_json::to_string(&more).unwrap(),
    )
    .unwrap();
    out.extend(more);
    // Weekends and a gap of more than three days in the series (the minutes of a Saturday and a
    // Sunday, then three and a half days), over every frame: what is counted in minutes (the
    // longest hold and the bars an order waits, of a frame in the making), the carry and the
    // lags of the bars that are there.
    let mut wide: Vec<Value> = Vec::new();
    let gap_rules: Vec<(&str, &str, Value, bool, i64)> = vec![
        // (name, frame, rule, intrabar, carry)
        (
            "gap_hold_carry",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 60)", "exit": "m.close < lag(m.close, 400)", "stop_loss": 0.02, "max_bars_all": 6000},
                   "short": {"entry": "m.close < lag(m.close, 60)", "exit": "m.close > lag(m.close, 400)", "stop_loss": 0.02, "max_bars_all": 6000}}),
            false,
            7,
        ),
        (
            "gap_lots_hold",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 90)", "add": {"when": "m.close > lag(m.close, 30)", "qty": 1, "max_lots": 3},
                            "scale_out": [{"when": "m.close < lag(m.close, 200)", "qty": 1}], "stop_loss_all": 0.01, "max_bars_all": 5000},
                   "short": {"entry": "m.close < lag(m.close, 90)", "exit": "m.close > lag(m.close, 300)", "max_bars_all": 5000}}),
            false,
            7,
        ),
        (
            "gap_limit_m1",
            "m1",
            json!({"long": {"entry": "m.close > lag(m.close, 20)", "entry_limit": {"offset": 0.0003, "bars": 6}, "stop_loss": 0.002, "max_bars_all": 300},
                   "short": {"entry": "m.close < lag(m.close, 20)", "entry_limit": {"from": "mid", "offset": 0.0003, "bars": 6}, "take_profit": 0.002, "max_bars_all": 300}}),
            false,
            7,
        ),
        (
            "gap_intrabar_lots_m15",
            "m15",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "exit": "m.close < lag(m.close, 6)", "max_bars": 30, "max_bars_all": 200},
                   "short": {"entry": "m.close < lag(m.close, 2)", "stop_loss": 0.003, "take_profit": 0.004, "max_bars_all": 200}}),
            true,
            7,
        ),
        (
            "gap_intrabar_entry_stop_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_stop": {"level": "m.close * 1.0004", "bars": 5},
                            "stop_loss": 0.002, "take_profit": 0.003, "max_bars_all": 300},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_stop": {"level": "m.close * 0.9996", "bars": 5},
                             "exit": "m.close > lag(m.close, 2)", "max_bars_all": 300}}),
            true,
            7,
        ),
        (
            "gap_intrabar_entry_limit_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 4}, "stop_loss": 0.002, "max_bars_all": 300},
                   "short": {"entry": "m.close < lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 4}, "exit": "m.close > lag(m.close, 1)", "max_bars_all": 300}}),
            true,
            7,
        ),
        (
            "gap_h1_lots",
            "h1",
            json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "exit": "m.close < lag(m.close, 6)", "max_bars": 40, "max_bars_all": 120},
                   "short": {"entry": "m.close < lag(m.close, 3)", "stop_loss": 0.01, "max_bars_all": 120}}),
            false,
            7,
        ),
        (
            "gap_h4_hold",
            "h4",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "exit": "m.close < lag(m.close, 4)", "max_bars_all": 40},
                   "short": {"entry": "m.close < lag(m.close, 2)", "exit": "m.close > lag(m.close, 4)", "stop_loss": 0.02, "max_bars_all": 40}}),
            false,
            7,
        ),
        (
            "gap_d1",
            "d1",
            json!({"long": {"entry": "m.close > lag(m.close, 1)", "exit": "m.close < lag(m.close, 2)", "stop_loss": 0.02, "max_bars_all": 5},
                   "short": {"entry": "m.close < lag(m.close, 1)", "exit": "m.close > lag(m.close, 2)", "take_profit": 0.02, "max_bars_all": 5}}),
            false,
            7,
        ),
        (
            "gap_d1_lots_intrabar",
            "d1",
            json!({"long": {"entry": "m.close > lag(m.close, 1)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "stop_loss": 0.01, "max_bars_all": 4},
                   "short": {"entry": "m.close < lag(m.close, 1)", "stop_loss": 0.01, "take_profit": 0.01, "max_bars_all": 4}}),
            true,
            7,
        ),
        (
            "gap_trail_lots_m5",
            "m5",
            json!({"long": {"entry": "m.close > lag(m.close, 2)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                            "stop_loss": 0.002, "stop_trail": 0.0012, "max_bars_all": 200}}),
            false,
            7,
        ),
    ];
    for seed in 1301..=1303u64 {
        let days = 15usize;
        let walked = walk(seed, days * 1440, false);
        // minutes 1440..4320 (a Saturday and a Sunday in UTC), 8640..13680 (three and a half days)
        let bars = with_hole(&with_hole(&walked, 1440, 4320), 8640, 13680);
        let (_root, view) = world_wide(&bars, START);
        for (name, frame, rule, intrabar, carry) in &gap_rules {
            let mut q = query("gmo.crypto.btcjpy.m1", frame, rule, 1.0);
            q["to"] = json!("2024-03-31");
            q["carry_bps_per_day"] = json!(carry);
            if *intrabar {
                q["intrabar"] = json!(true);
            }
            let compiled = qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
            let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
            wide.push(json!({"seed": seed, "minutes": days * 1440, "gappy": false, "rule": name, "series": "gap", "query": q, "bars": bars,
                             "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
        }
        // Other assets: EUR/USD (a pip of 0.0001, a price near 1) and XRP/JPY (tens of yen), one
        // week of the bars, in two frames.
        let week = walk(seed, 7 * 1440, false);
        let (_root, view) = world_wide(&week, START);
        let rules_for: Vec<(&str, Value)> = vec![
            (
                "other_stops_lots",
                json!({"long": {"entry": "m.close > lag(m.close, 3)", "add": {"when": "m.close > lag(m.close, 1)", "qty": 1, "max_lots": 3},
                                "scale_out": [{"when": "m.close < lag(m.close, 5)", "qty": 1}], "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 40},
                       "short": {"entry": "m.close < lag(m.close, 3)", "stop_loss_all": 0.001, "take_profit_all": 0.0014, "max_bars_all": 40}}),
            ),
            (
                "other_limit_trail",
                json!({"long": {"entry": "m.close > lag(m.close, 2)", "entry_limit": {"offset": 0.0002, "bars": 3}, "stop_loss": 0.0012, "stop_trail": 0.0008, "max_bars_all": 40},
                       "short": {"entry": "m.close < lag(m.close, 2)", "entry_stop": {"level": "m.close * 0.9997", "bars": 3}, "stop_loss": 0.0012, "take_profit": 0.0016, "max_bars_all": 40}}),
            ),
        ];
        for (asset, scale) in [
            ("gmo.fx.eurusd.m1", 1.0 / 139.0),
            ("gmo.crypto.xrpjpy.m1", 0.5),
        ] {
            for frame in ["m1", "m5"] {
                for (name, rule) in &rules_for {
                    let mut q = query(asset, frame, rule, 1.0);
                    q["to"] = json!("2024-03-23");
                    let compiled =
                        qrp_qql::fx_trial::compile(&q).unwrap_or_else(|e| panic!("{name}: {e}"));
                    let r = qrp_qql::fx_trial::run(&view, &compiled).unwrap();
                    wide.push(json!({"seed": seed, "minutes": 7 * 1440, "gappy": false, "rule": format!("{name}_{}", asset.split('.').nth(2).unwrap()),
                                     "series": "other", "query": q, "bars": scaled(&week, scale),
                                     "columns": r["columns"], "rows": r["rows"], "legs": r["legs"], "open_position": r["open_position"]}));
                }
            }
        }
    }
    std::fs::write(
        format!("{dir}/wide.json"),
        serde_json::to_string(&wide).unwrap(),
    )
    .unwrap();
    out.extend(wide);
    std::fs::write(
        format!("{dir}/cases.json"),
        serde_json::to_string(&out).unwrap(),
    )
    .unwrap();
}
