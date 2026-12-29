//! Writes the cases of the independent check of generated FX rules (`FXV_DUMP=<dir>`): bars, a
//! rule made by the expression generator, and the trades `fx_trial` gives for it. A Python
//! program that evaluates the rule's expressions itself (it does not read the engine) and
//! follows the lots ledger of docs/spec/qql.md 2.11 compares them (`fxv_check.py`, kept on the development side). Without `FXV_DUMP` the test does
//! nothing.
//!
//! The rules are the generator's conditions over what the bars alone give (`m.open`, `m.high`,
//! `m.low`, `m.close`, the middle of the range): no `h1.close`, `ema`, `swing_price`,
//! `wilder_mean`, `let` rows, volume, rank or position fields. `FXV_SEED` (default 1) and
//! `FXV_N` (default 200) set what is made; `FXV_STOPS=0` leaves out stops, take-profits and
//! `max_bars`.

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

use exprgen::*;
use qrp_data::{CryptoBar, DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::fx_trial::{compile, run};
use serde_json::{Value, json};
use tempfile::TempDir;

const MINUTES: i64 = 2880;
const SPREAD_BPS: f64 = 4.0;
const SOURCES: [&str; 6] = [
    "m.close",
    "m.close",
    "m.open",
    "m.high",
    "m.low",
    "((m.high + m.low) / 2)",
];

/// A walk on a grid of 0.001 yen (so that ties are common) from 150, one crypto bar a minute
/// from 2024-03-15 00:00 UTC (09:00 in Japan). Gives the view and the bars as written.
fn world(seed: u64, gaps: bool) -> (TempDir, View, Vec<Value>) {
    world_of(seed, gaps, false)
}

/// [`world`], and with `pair` a pair USD_JPY of the same bars (the BID and the ASK `SPREAD_BPS`
/// of the price around them, as the crypto asset reads them) beside the crypto asset.
fn world_of(seed: u64, gaps: bool, pair: bool) -> (TempDir, View, Vec<Value>) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = i64::from(Date::parse("2024-03-15").unwrap().0) * 1440 * FX_MINUTE_MICROS;
    let mut r = Rng::new(seed ^ 0xABCD);
    let mut level = 150_000i64;
    let mut bars = Vec::new();
    let mut fx = Vec::new();
    let mut shown = Vec::new();
    let mut missing_until = -1i64;
    for m in 0..MINUTES {
        let open = level;
        let step = r.below(9) as i64 - 4;
        let close = (open + step).max(1000);
        let high = open.max(close) + r.below(3) as i64;
        let low = (open.min(close) - r.below(3) as i64).max(1);
        level = close;
        let (o, h, l, c) = (
            open as f64 / 1000.0,
            high as f64 / 1000.0,
            low as f64 / 1000.0,
            close as f64 / 1000.0,
        );
        // The minutes that were not traded: short runs, and one long stretch (the walk goes on
        // through them, so the first bar after a gap opens where the last one closed).
        if gaps && m > missing_until && (r.below(40) == 0 || m == MINUTES / 2) {
            missing_until = m + if m == MINUTES / 2 {
                180
            } else {
                r.below(25) as i64
            };
        }
        if gaps && m <= missing_until {
            continue;
        }
        bars.push(CryptoBar {
            open_time: first + m * FX_MINUTE_MICROS,
            prices: [o, h, l, c],
            volume: 1.0,
        });
        let (below, above) = (
            1.0 - SPREAD_BPS / 10_000.0 / 2.0,
            1.0 + SPREAD_BPS / 10_000.0 / 2.0,
        );
        fx.push(FxBar {
            open_time: first + m * FX_MINUTE_MICROS,
            bid: [o, h, l, c].map(|v| v * below),
            ask: [o, h, l, c].map(|v| v * above),
        });
        shown.push(json!([m, [o, h, l, c]]));
    }
    let mut ingest = plane.ingest().unwrap();
    ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
    if pair {
        ingest.add_fx_bars("USD_JPY", &fx).unwrap();
    }
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view, shown)
}

fn market() -> Reads {
    Reads {
        position: false,
        snapshot: false,
        track: false,
    }
}

/// A source for each `s.close` of the generator's text.
fn bars_text(r: &mut Rng, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("s.") {
        let before = rest[..at].chars().last();
        let named = rest[at + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .count();
        out.push_str(&rest[..at]);
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') || named == 0 {
            out.push_str("s.");
            rest = &rest[at + 2..];
        } else {
            out.push_str(SOURCES[r.below(SOURCES.len())]);
            rest = &rest[at + 2 + named..];
        }
    }
    out.push_str(rest);
    out
}

/// Whether the conditions are mixed with the forms of the second round: the `swing_*`
/// functions, an `if` whose condition can be unknown, a `clip` with its bounds inside the
/// walk's range, and the names of `let` rows (`FXV_EXTRA=1`).
static EXTRA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The names the `let` rows give (put into a query as `let`).
const LETS: [(&str, &str); 4] = [
    ("la", "((m.high + m.low) / 2)"),
    ("lb", "rolling_mean(m.close, 3)"),
    ("lc", "max(m.high, lag(m.close, 1))"),
    // Not one term: written without brackets into `ld * 0.9` it would be read differently.
    ("ld", "m.high - m.low + m.close"),
];

fn src(r: &mut Rng) -> &'static str {
    SOURCES[r.below(SOURCES.len())]
}

fn cmp_op(r: &mut Rng) -> &'static str {
    [">", "<", ">=", "<=", "=="][r.below(5)]
}

fn price_literal(r: &mut Rng) -> String {
    format!("{:.2}", 150.0 + (r.below(61) as f64 - 30.0) / 100.0)
}

/// A condition of the second round's forms.
fn extra_cond(r: &mut Rng) -> String {
    let (k, n) = (1 + r.below(3), 1 + r.below(3));
    let swing = format!("m.high, m.low, {k}");
    match r.below(15) {
        0 => format!("(swing_price({swing}, {n}) {} {})", cmp_op(r), src(r)),
        1 => format!("(swing_side({swing}, {n}) == {})", ["1", "-1"][r.below(2)]),
        2 => format!("(swing_bars({swing}, {n}) >= {})", r.below(7)),
        3 => format!("(swing_event({swing}) == {})", r.below(4)),
        4 => format!("(swing_open({swing}) {} {})", cmp_op(r), src(r)),
        5 => format!("is_known(swing_price({swing}, {n}))"),
        6 => format!(
            "(if((rolling_zscore({}, 3) {} {}), {}, {}) {} {})",
            src(r),
            cmp_op(r),
            ["-0.5", "0", "0.5"][r.below(3)],
            src(r),
            src(r),
            cmp_op(r),
            src(r)
        ),
        7 => format!(
            "(if(is_known(rolling_corr({}, {}, 3)), {}, {}) {} {})",
            src(r),
            src(r),
            src(r),
            src(r),
            cmp_op(r),
            src(r)
        ),
        8 | 9 => {
            let lo = 150.0 + (r.below(41) as f64 - 30.0) / 100.0;
            format!(
                "(clip({}, {:.2}, {:.2}) {} {})",
                src(r),
                lo,
                lo + 0.05 + r.below(20) as f64 / 100.0,
                ["==", "<", ">"][r.below(3)],
                src(r)
            )
        }
        10 => format!("({} {} {})", LETS[r.below(4)].0, cmp_op(r), src(r)),
        11 => {
            let name = LETS[r.below(4)].0;
            format!("(lag({name}, 1) {} {name})", cmp_op(r))
        }
        12 => format!(
            "(rolling_mean({}, 2) {} {})",
            LETS[r.below(4)].0,
            cmp_op(r),
            src(r)
        ),
        // `ld` is `m.high - m.low + m.close`: read as one term this is `l - h` on both sides.
        14 => format!("((m.close - ld) {} (m.low - m.high))", cmp_op(r)),
        _ => format!(
            "(({} * 0.9) {} {})",
            LETS[r.below(4)].0,
            cmp_op(r),
            price_literal(r)
        ),
    }
}

fn rule_cond(r: &mut Rng) -> String {
    if EXTRA.load(std::sync::atomic::Ordering::Relaxed) && r.chance(2) {
        let extra = extra_cond(r);
        return match r.below(3) {
            0 => extra,
            1 => format!("({extra} & {})", rule_cond_plain(r)),
            _ => format!("({extra} | {})", rule_cond_plain(r)),
        };
    }
    rule_cond_plain(r)
}

fn rule_cond_plain(r: &mut Rng) -> String {
    loop {
        let text = cond(r, 3, market()).render();
        if text.contains("s.volume") || text.contains("rank(") {
            continue;
        }
        return bars_text(r, &text);
    }
}

fn side(r: &mut Rng, stops: bool) -> Value {
    let mut rule = json!({"entry": rule_cond(r)});
    if r.chance(2) {
        rule["exit"] = json!(rule_cond(r));
    }
    if stops {
        if r.chance(2) {
            rule["stop_loss"] = json!([0.001, 0.002, 0.005][r.below(3)]);
        }
        if r.chance(3) {
            rule["take_profit"] = json!([0.001, 0.003][r.below(2)]);
        }
        // A stop that moves (the lots' stops follow the close): it needs a stop to move.
        if EXTRA.load(std::sync::atomic::Ordering::Relaxed) && r.chance(3) {
            if rule.get("stop_loss").is_none() {
                rule["stop_loss"] = json!([0.002, 0.005][r.below(2)]);
            }
            match r.below(3) {
                0 => rule["stop_trail"] = json!([0.001, 0.002][r.below(2)]),
                1 => rule["stop_breakeven"] = json!([0.001, 0.002][r.below(2)]),
                _ => {
                    rule["stop_trail"] = json!(0.002);
                    rule["stop_breakeven"] = json!(0.001);
                    rule["stop_step"] = json!(0.0005);
                }
            }
        }
        if r.chance(3) {
            rule["max_bars"] = json!(1 + r.below(20));
        }
        if r.chance(5) {
            let qty = [0.5, 1.0, 2.0][r.below(3)];
            rule["add"] = json!({
                "when": rule_cond(r),
                "qty": qty,
                "max_lots": 2 + r.below(4),
            });
        }
        if r.chance(5) {
            let stages = 1 + r.below(2);
            rule["scale_out"] = Value::Array(
                (0..stages)
                    .map(|_| {
                        let qty = [0.25, 0.5][r.below(2)];
                        json!({"when": rule_cond(r), "qty": qty})
                    })
                    .collect(),
            );
        }
        if r.chance(6) {
            rule["max_bars_all"] = json!(5 + r.below(30));
        }
    }
    if rule.get("exit").is_none()
        && rule.get("stop_loss").is_none()
        && rule.get("take_profit").is_none()
        && rule.get("max_bars").is_none()
    {
        rule["max_bars"] = json!(6);
    }
    rule
}

#[test]
fn writes_the_cases_of_the_check_of_generated_rules_when_asked() {
    let Ok(dir) = std::env::var("FXV_DUMP") else {
        return;
    };
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("FXV_SEED", 1), env("FXV_N", 200) as usize);
    let stops = env("FXV_STOPS", 1) != 0;
    let extra = env("FXV_EXTRA", 0) != 0;
    EXTRA.store(extra, std::sync::atomic::Ordering::Relaxed);
    set_price_scale(14.3);
    let mut r = Rng::new(seed);
    let (mut cases, mut refused) = (Vec::new(), 0);
    let gaps = env("FXV_GAPS", 0) != 0;
    let worlds: Vec<_> = (0..6).map(|k| world(seed * 10 + k, gaps)).collect();
    for n in 0..count {
        let k = r.below(worlds.len());
        let (_root, view, _) = &worlds[k];
        let frame = ["m1", "m5", "m15"][r.below(3)];
        let mut query = json!({
            "kind": "fx_trial", "asset": "gmo.crypto.btcjpy.m1", "frame": frame,
            "from": "2024-03-15T09:00", "to": "2024-03-17T09:00",
            "slippage_bps": 0, "spread_bps": 4, "carry_bps_per_day": 0, "limit": 5000,
        });
        if extra {
            query["let"] = LETS
                .iter()
                .map(|(n, t)| (n.to_string(), json!(t)))
                .collect();
        }
        let sides = r.below(3);
        if sides != 1 {
            query["long"] = side(&mut r, stops);
        }
        if sides != 0 {
            query["short"] = side(&mut r, stops);
        }
        let result = match compile(&query).and_then(|trial| run(view, &trial)) {
            Ok(result) => result,
            Err(refusal) => {
                refused += 1;
                if std::env::var("FXV_WHY").is_ok() {
                    let text = format!("{refusal:?}");
                    println!("FXVWHY|{}", &text[..text.len().min(220)]);
                }
                continue;
            }
        };
        cases.push(json!({
            "id": n, "world": k, "seed": seed, "query": query,
            "columns": result["columns"], "rows": result["rows"],
            "legs": result["legs"], "total_rows": result["total_rows"],
            "unknown_entries": result["unknown_entries"],
            "unknown_exits": result["unknown_exits"],
        }));
    }
    std::fs::create_dir_all(&dir).unwrap();
    let worlds_out: Vec<&Vec<Value>> = worlds.iter().map(|(_, _, b)| b).collect();
    std::fs::write(
        format!("{dir}/fxv_{seed}.json"),
        serde_json::to_string(&json!({"worlds": worlds_out, "cases": cases})).unwrap(),
    )
    .unwrap();
    println!("FXV|seed={seed} made={} refused={refused}", cases.len());
}

/// The same generated rules (both sides, stops, adds, scale-outs, `max_bars`) on the crypto
/// asset and on a pair of the same bars (the pair's BID and ASK the crypto asset's `spread_bps`
/// around the price): the trades and their legs are the same, field by field, apart from the
/// pips (a pair's pip is 0.01, the crypto asset's is 1). The rules read the middle of the BID
/// and the ASK on the pair and the trade prices on the crypto asset; on a grid of 0.001 yen,
/// where equal prices are common, a 1-ulp difference in a middle would show as a rule that
/// holds on one asset and not on the other. `FXV_SEED` (default 1) and `FXV_N` (default 100).
#[test]
fn generated_rules_trade_alike_on_a_crypto_asset_and_a_pair_of_the_same_bars() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("FXV_SEED", 1), env("FXV_N", 100) as usize);
    set_price_scale(14.3);
    let mut r = Rng::new(seed);
    let worlds: Vec<_> = (0..3)
        .map(|k| world_of(seed * 10 + k, k == 2, true))
        .collect();
    let without_pips = |table: &Value| -> Vec<Vec<Value>> {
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
    };
    let (mut compared, mut refused, mut with_trades, mut shorts, mut failures) =
        (0, 0, 0, 0, Vec::new());
    for n in 0..count {
        let (_root, view, _) = &worlds[r.below(worlds.len())];
        let frame = ["m1", "m5", "m15"][r.below(3)];
        let mut rule = json!({});
        let sides = r.below(3);
        if sides != 1 {
            rule["long"] = side(&mut r, true);
        }
        if sides != 0 {
            rule["short"] = side(&mut r, true);
        }
        let query = |asset: &str| {
            let mut q = json!({
                "kind": "fx_trial", "asset": asset, "frame": frame,
                "from": "2024-03-15T09:00", "to": "2024-03-17T09:00",
                "slippage_bps": 0, "limit": 5000,
            });
            if asset.contains("crypto") {
                q["spread_bps"] = json!(SPREAD_BPS);
                q["carry_bps_per_day"] = json!(0);
            }
            for (k, v) in rule.as_object().unwrap() {
                q[k] = v.clone();
            }
            q
        };
        let run_on = |asset: &str| compile(&query(asset)).and_then(|trial| run(view, &trial));
        let (fx, crypto) = match (run_on("gmo.fx.usdjpy.m1"), run_on("gmo.crypto.btcjpy.m1")) {
            (Ok(a), Ok(b)) => (a, b),
            (a, b) => {
                // A rule one of them refuses and the other runs is a difference too.
                if a.is_ok() != b.is_ok() {
                    failures.push(format!("#{n} {frame}: one refuses, one runs: {rule}"));
                }
                refused += 1;
                if std::env::var("FXV_WHY").is_ok() {
                    let text = format!("{:?} / {:?}", a.err(), b.err());
                    println!("FXPAIRWHY|{}", text.chars().take(200).collect::<String>());
                }
                continue;
            }
        };
        compared += 1;
        let (a, b) = (without_pips(&fx), without_pips(&crypto));
        if !a.is_empty() {
            with_trades += 1;
        }
        if sides != 0 && !a.is_empty() {
            shorts += 1;
        }
        let mut same = a == b;
        if !fx["legs"].is_null() || !crypto["legs"].is_null() {
            same &= without_pips(&fx["legs"]) == without_pips(&crypto["legs"]);
        }
        same &= fx["open_position"].is_null() == crypto["open_position"].is_null();
        same &= fx["unknown_entries"] == crypto["unknown_entries"];
        if !same {
            failures.push(format!("#{n} {frame}: {rule}"));
        }
    }
    println!(
        "FXPAIR|seed={seed} n={count} compared={compared} refused={refused} with_trades={with_trades} with_short_side_and_trades={shorts} failures={}",
        failures.len()
    );
    for f in failures.iter().take(5) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} differ", failures.len());
    assert!(with_trades > 0, "the generator reaches trades");
}
