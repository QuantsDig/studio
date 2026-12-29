//! The FX rules the signals judge (`fx_trial`: `let` rows, `carry`, entry, exit, stops, a
//! longer frame) made by a generator: no way of judging them panics, and the live way (the
//! bars judged on from the last call written down) gives the calls of the whole history.
//!
//! A panic of the judgement stops that Strategy's look on the pair (旧番号 1700); this looks for the
//! rules that make one. A rule the DSL refuses is counted and left.
//!
//! `FXG_SEED` (default 1) and `FXG_N` (default 100) set what is made.

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

use exprgen::*;
use qrp_data::{CryptoBar, DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::fx_trial::{calls, calls_resumed, compile, resume_point, run};
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use tempfile::TempDir;

/// USD/JPY, every minute of 2024-02-28 21:00 UTC for `minutes`, the level swinging about 150.
fn world(minutes: i64, gap: Option<std::ops::Range<i64>>, crypto: bool) -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let level = |m: i64| 150.0 + ((m as f64 / 37.0).sin() * 500.0).round() / 1000.0;
    let mut ingest = plane.ingest().unwrap();
    let moments = (0..minutes).filter(|m| gap.as_ref().is_none_or(|g| !g.contains(m)));
    if crypto {
        // A crypto asset's bar is the trades of the minute: one value each, a volume, the
        // BID and the ASK set apart by `spread_bps`.
        let bars: Vec<CryptoBar> = moments
            .map(|m| {
                let (open, close) = (level(m), level(m + 1));
                CryptoBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    prices: [
                        open,
                        open.max(close) + 0.003,
                        open.min(close) - 0.003,
                        close,
                    ],
                    volume: 1.0 + (m % 7) as f64,
                }
            })
            .collect();
        ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
    } else {
        let bars: Vec<FxBar> = moments
            .map(|m| {
                let (open, close) = (level(m), level(m + 1));
                let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
                FxBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    bid: [open, high, low, close],
                    ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
                }
            })
            .collect();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    }
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// What a price of the generator may be read from in the FX bars.
const SOURCES: [&str; 12] = [
    "m.close",
    "m.close",
    "m.open",
    "m.high",
    "m.low",
    "m.bid_close",
    "((m.high + m.low) / 2)",
    "h1.close",
    "ema(m.close, 5, start=first)",
    "swing_price(m.high, m.low, 2)",
    "swing_price(m.high, m.low, 3, 2)",
    "wilder_mean(m.high - m.low, 5, start=first)",
];

/// The generator's text over the stock's field names, made FX: a source for each `s.close`.
fn fx_text(r: &mut Rng, text: &str) -> String {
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

fn market() -> Reads {
    Reads {
        position: false,
        snapshot: false,
        track: false,
    }
}

/// A condition of the bars: the generator's, without what the stocks alone have.
fn rule_cond(r: &mut Rng, (has_run, has_lv): (bool, bool)) -> String {
    loop {
        let c = cond(r, 3, market());
        let text = c.render();
        if text.contains("s.volume") || text.contains("rank(") {
            continue;
        }
        let text = fx_text(r, &text);
        // And the rows a `let` made, when it made them.
        return match r.below(6) {
            0 if has_run => format!("({text}) & (run >= {})", r.below(4)),
            1 if has_run => format!("({text}) | (run == {})", r.below(4)),
            2 if has_lv => format!("({text}) & (m.close > lv)"),
            _ => text,
        };
    }
}

#[test]
fn generated_fx_rules_do_not_panic_and_resume_to_the_whole_histories_calls() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("FXG_SEED", 1), env("FXG_N", 100) as usize);
    // The level is about 150: the yen constants of the generator are about it.
    set_price_scale(14.3);
    std::panic::set_hook(Box::new(|_| {}));
    let worlds = [
        ("whole", world(2880, None, false), world(900, None, false)),
        (
            "gap",
            world(2880, Some(500..560), false),
            world(900, Some(500..560), false),
        ),
        ("crypto", world(2880, None, true), world(900, None, true)),
        (
            "crypto-gap",
            world(2880, Some(500..560), true),
            world(900, Some(500..560), true),
        ),
    ];
    let mut r = Rng::new(seed);
    let (mut judged, mut refused, mut with_calls) = (0, 0, 0);
    let (mut ran, mut signals_refused) = (0, 0);
    let (mut resumed_plain, mut resumed_lots, mut resumed_differ) = (0, 0, 0);
    let mut signal_codes = std::collections::BTreeMap::new();
    let mut failures = Vec::new();
    let mut codes = std::collections::BTreeMap::new();
    for n in 0..count {
        let (name, (_a, whole), (_b, part)) = &worlds[r.below(worlds.len())];
        let frame = ["m5", "m15"][r.below(2)];
        let crypto = name.starts_with("crypto");
        let asset = if crypto {
            "gmo.crypto.btcjpy.m1"
        } else {
            "gmo.fx.usdjpy.m1"
        };
        let mut query = json!({
            "kind": "fx_trial", "asset": asset, "frame": frame,
            "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
            "slippage_bps": 0,
        });
        if crypto {
            query["spread_bps"] = json!(20);
            query["carry_bps_per_day"] = json!(4);
        }
        // Rows that carry a value from bar to bar, and a `let` over them.
        let mut lets = serde_json::Map::new();
        if r.chance(2) {
            let text = price(&mut r, 2, market()).render();
            let step = fx_text(&mut r, &text);
            lets.insert("lv".into(), json!(step));
        }
        if r.chance(3) {
            lets.insert(
                "run".into(),
                json!("carry if(m.close > m.open, prev.run + 1, 0) from 0"),
            );
        }
        let lets_made = (lets.contains_key("run"), lets.contains_key("lv"));
        if !lets.is_empty() {
            query["let"] = Value::Object(lets);
        }
        let side = |r: &mut Rng, entry_extra: bool| {
            let mut rule = json!({"entry": rule_cond(r, lets_made)});
            if entry_extra {
                // The rules fire at some bars at least.
                rule["entry"] = json!(format!(
                    "({}) | (m.minute_of_day == {})",
                    rule["entry"].as_str().unwrap(),
                    r.below(1440)
                ));
            }
            if r.chance(2) {
                rule["exit"] = json!(rule_cond(r, lets_made));
            }
            if r.chance(2) {
                rule["stop_loss"] = json!([0.001, 0.002, 0.005][r.below(3)]);
            }
            if r.chance(3) {
                rule["take_profit"] = json!([0.001, 0.003][r.below(2)]);
            }
            if r.chance(3) {
                rule["max_bars"] = json!(1 + r.below(20));
            }
            // What moves the stop, and the orders that wait before an entry.
            if rule.get("stop_loss").is_some() && r.chance(3) {
                rule["stop_trail"] = json!([0.001, 0.002][r.below(2)]);
                if r.chance(2) {
                    rule["stop_step"] = json!(0.0002);
                }
            } else if rule.get("stop_loss").is_some() && r.chance(4) {
                rule["stop_breakeven"] = json!(0.001);
            }
            match r.below(6) {
                0 => {
                    let from_quote = ["bid", "ask", "mid"][r.below(3)];
                    let offset = [0.0, 0.0002, 0.0005][r.below(3)];
                    let beyond = [0.0, 0.0001][r.below(2)];
                    rule["entry_limit"] = json!({
                        "from": from_quote,
                        "offset": offset,
                        "bars": 1 + r.below(5),
                        "beyond": beyond,
                    });
                }
                1 => {
                    // A level the price may be at: a price made from the bars, as the rules are.
                    let text = price(r, 2, market()).render();
                    rule["entry_stop"] =
                        json!({"level": fx_text(r, &text), "bars": 1 + r.below(5)});
                }
                _ => {}
            }
            if r.chance(5) {
                let add_qty = [0.5, 1.0, 2.0][r.below(3)];
                rule["add"] = json!({
                    "when": rule_cond(r, lets_made),
                    "qty": add_qty,
                    "max_lots": 2 + r.below(4),
                });
            }
            if r.chance(5) {
                let stages = 1 + r.below(2);
                rule["scale_out"] = Value::Array(
                    (0..stages)
                        .map(|_| {
                            let qty = [0.25, 0.5][r.below(2)];
                            json!({"when": rule_cond(r, lets_made), "qty": qty})
                        })
                        .collect(),
                );
            }
            if r.chance(6) {
                rule["stop_loss_all"] = json!(0.003);
            }
            if r.chance(6) {
                rule["max_bars_all"] = json!(5 + r.below(30));
            }
            if rule.get("exit").is_none()
                && rule.get("stop_loss").is_none()
                && rule.get("take_profit").is_none()
                && rule.get("max_bars").is_none()
            {
                rule["max_bars"] = json!(6);
            }
            rule
        };
        // The hours the entries are let in, and when the positions are let go.
        if r.chance(4) {
            let from = r.below(24);
            let mut hours = serde_json::Map::new();
            if r.chance(3) {
                hours.insert(
                    "entry_jst".into(),
                    json!([[
                        format!("{from:02}:00"),
                        format!("{:02}:30", (from + 1 + r.below(10)) % 24)
                    ]]),
                );
            }
            if r.chance(2) || hours.is_empty() {
                hours.insert("flat_jst".into(), json!(format!("{:02}:00", r.below(24))));
            }
            query["hours"] = Value::Object(hours);
        }
        // Judged at every minute of the bar.
        if r.chance(8) {
            query["intrabar"] = json!(true);
        }
        let sides = r.below(3);
        if sides != 1 {
            let extra = r.chance(2);
            query["long"] = side(&mut r, extra);
        }
        if sides != 0 {
            let extra = r.chance(2);
            query["short"] = side(&mut r, extra);
        }
        let label = format!("#{n} {name}: {query}");
        // The whole trial, and then the signals' ways (which refuse the orders that wait and the
        // stops that move: `fx_trial` alone takes those).
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let trial = compile(&query)?;
            let _ = run(whole, &trial)?;
            Ok::<_, qrp_qql::QqlError>(())
        }));
        let signals = catch_unwind(AssertUnwindSafe(|| {
            let trial = compile(&query)?;
            let whole_calls = calls(whole, &trial)?;
            // The live way: the bars judged on from the last call written down at an earlier
            // minute, as the signals do after bars arrive.
            let earlier = calls(part, &trial)?;
            let written: Vec<qrp_qql::fx_trial::Call> = earlier
                .calls
                .iter()
                .filter(|c| c.qty.is_none())
                .cloned()
                .collect();
            let resumed = calls_resumed(whole, &trial, &[], resume_point(&written))?;
            // What the record becomes, as the Service's record does (a call not there is added,
            // one that waited gets its fill), against the calls of one run over every bar.
            let mut record = written.clone();
            for call in &resumed.calls {
                if call.qty.is_some() {
                    continue;
                }
                let same = |r: &&mut qrp_qql::fx_trial::Call| {
                    (r.entry, r.side, r.decided) == (call.entry, call.side, call.decided)
                };
                match record.iter_mut().find(same) {
                    Some(seen) if seen.filled.is_none() => *seen = call.clone(),
                    Some(_) => {}
                    None => record.push(call.clone()),
                }
            }
            record.sort_by_key(|c| (c.decided, c.entry));
            let expected: Vec<_> = whole_calls
                .calls
                .iter()
                .filter(|c| c.qty.is_none())
                .cloned()
                .collect();
            Ok::<_, qrp_qql::QqlError>((
                whole_calls.calls.len(),
                record == expected,
                expected.len(),
            ))
        }));
        let what_of = |payload: Box<dyn std::any::Any + Send>| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default()
        };
        match outcome {
            Err(payload) => failures.push(format!("PANIC (run) {}\n  {label}", what_of(payload))),
            Ok(Err(e)) => {
                refused += 1;
                let note: String = e.message.chars().take(60).collect();
                *codes.entry(format!("{} {note}", e.code)).or_insert(0) += 1;
                continue;
            }
            Ok(Ok(())) => ran += 1,
        }
        match signals {
            Err(payload) => {
                failures.push(format!("PANIC (signals) {}\n  {label}", what_of(payload)))
            }
            Ok(Err(e)) => {
                signals_refused += 1;
                let note: String = e.message.chars().take(40).collect();
                *signal_codes
                    .entry(format!("{} {note}", e.code))
                    .or_insert(0) += 1;
            }
            Ok(Ok((whole_calls, same, _kept))) => {
                judged += 1;
                if whole_calls > 0 {
                    with_calls += 1;
                }
                // The record the Service keeps resumes from the last call with no quantity (the calls
                // of a lot, an add or a partial close, are not what a resume goes on from), and ends
                // as the calls of one run over every bar (旧番号 1667 resumed from the last call).
                let with_lots = ["long", "short"].iter().any(|side| {
                    query[side].get("add").is_some() || query[side].get("scale_out").is_some()
                });
                if with_lots {
                    resumed_lots += 1;
                } else {
                    resumed_plain += 1;
                }
                if !same {
                    resumed_differ += 1;
                    failures.push(format!("RESUME differs from the whole run\n  {label}"));
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "FXG|seed={seed} n={count} ran={ran} judged_as_signals={judged} with_calls={with_calls} refused={refused} {codes:?} signals_refused={signals_refused} {signal_codes:?} resumed_plain={resumed_plain} resumed_lots={resumed_lots} resumed_differ={resumed_differ} failures={}",
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "FXG_SEED={seed} FXG_N={count}");
}
