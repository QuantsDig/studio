//! The middle of a BID and an ASK is one number wherever it is read (旧番号 1384): the `f64` nearest
//! to the mean of the two decimals. `m.close` (the frames), the base of a limit order
//! (`entry_limit.from = mid`) and the middle of `fx_bars`' rows were `(bid + ask) / 2` in
//! three places, and a quarter of the pairs of prices on a grid of 0.001 or 0.00001 have that
//! sum off by a unit in the last place from the decimal in between, so two of them, set side
//! by side or against a constant, said `>` or `<` where the decimals are equal. Synthetic bars.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, FxFrame, View};
use qrp_qql::fx::{compile, run};
use qrp_qql::fx_trial;
use serde_json::{Value, json};

fn first() -> i64 {
    (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A bar of one minute from counts of `tick`ths: BID and ASK of the open and the close, the
/// high and the low the open's and the close's (a BID's high is the greater of its two).
fn bar(
    minute: usize,
    tick: f64,
    bid_open: i64,
    ask_open: i64,
    bid_close: i64,
    ask_close: i64,
) -> FxBar {
    let p = |c: i64| c as f64 / tick;
    let (bo, ao, bc, ac) = (p(bid_open), p(ask_open), p(bid_close), p(ask_close));
    FxBar {
        open_time: first() + minute as i64 * FX_MINUTE_MICROS,
        bid: [bo, bo.max(bc), bo.min(bc), bc],
        ask: [ao, ao.max(ac), ao.min(ac), ac],
    }
}

fn stored(bars: &[FxBar]) -> (tempfile::TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", bars).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view)
}

/// The text of a minute as the queries write it (Japan time).
fn jst(minute: i64) -> String {
    let minute = minute + 9 * 60;
    let day = Date(minute.div_euclid(1440) as i32);
    let of_day = minute.rem_euclid(1440);
    format!("{day}T{:02}:{:02}", of_day / 60, of_day % 60)
}

fn period(bars: &[FxBar]) -> (String, String) {
    let base = first() / FX_MINUTE_MICROS;
    (jst(base), jst(base + bars.len() as i64 + 1))
}

fn trial(view: &View, bars: &[FxBar], long: Value, short: Value) -> Value {
    let (from, to) = period(bars);
    let query = json!({
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": from, "to": to, "slippage_bps": 0, "limit": 5000,
        "long": long, "short": short,
    });
    fx_trial::run(view, &fx_trial::compile(&query).unwrap()).unwrap()
}

fn column(result: &Value, name: &str) -> usize {
    result["columns"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c == name)
        .unwrap()
}

/// A buy limit at the middle, with the next bar's ASK at exactly that middle.
///
/// BID 150.100, ASK 150.108: the middle is 150.104. In floats `(150.100 + 150.108) / 2` is
/// 150.10399999999998, a unit in the last place under it, so a limit put there was not reached
/// by an ASK of 150.104. The order is reached (ASK 150.104 is not above 150.104) and filled
/// at 150.104, the one trade.
#[test]
fn a_buy_limit_at_a_middle_that_is_a_decimal_is_filled_by_an_ask_of_exactly_that_decimal() {
    let mut bars = vec![
        bar(0, 1000.0, 150_100, 150_108, 150_100, 150_108),
        // The next bar: the ASK comes down to 150.104 (and the BID to 150.102).
        bar(1, 1000.0, 150_102, 150_104, 150_102, 150_104),
    ];
    // Then far above: no decision, no fill.
    bars.extend((2..8).map(|m| bar(m, 1000.0, 152_000, 152_002, 152_000, 152_002)));
    let (_root, view) = stored(&bars);
    let result = trial(
        &view,
        &bars,
        json!({"entry": "m.close < 150.5", "exit": "m.close > 1000", "max_bars": 2,
               "entry_limit": {"from": "mid", "offset": 0, "bars": 1}}),
        Value::Null,
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let entry = column(&result, "entry_price");
    assert_eq!(rows[0][entry].as_f64().unwrap(), 150.104);
}

/// A sell limit at the middle, with the next bar's BID at exactly that middle: BID 150.101,
/// ASK 150.109, the middle 150.105 (in floats 150.10500000000002, above it).
#[test]
fn a_sell_limit_at_a_middle_that_is_a_decimal_is_filled_by_a_bid_of_exactly_that_decimal() {
    let mut bars = vec![
        bar(0, 1000.0, 150_101, 150_109, 150_101, 150_109),
        bar(1, 1000.0, 150_105, 150_107, 150_105, 150_107),
    ];
    bars.extend((2..8).map(|m| bar(m, 1000.0, 148_000, 148_002, 148_000, 148_002)));
    let (_root, view) = stored(&bars);
    let result = trial(
        &view,
        &bars,
        Value::Null,
        json!({"entry": "m.close > 149.5", "exit": "m.close < 1", "max_bars": 2,
               "entry_limit": {"from": "mid", "offset": 0, "bars": 1}}),
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let entry = column(&result, "entry_price");
    assert_eq!(rows[0][entry].as_f64().unwrap(), 150.105);
}

/// A world of bars on a grid of `tick`, falling so that every limit put at a bar's middle is
/// reached by the next bar: the price of each fill is the middle of the bar before it, bit for
/// bit that of the frames (`m.close`) and of the rows of `fx_bars`.
#[test]
fn the_base_of_a_limit_the_frames_close_and_the_rows_of_fx_bars_are_one_middle() {
    for (tick, start) in [(1000.0, 150_000i64), (100_000.0, 110_000)] {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D ^ start as u64);
        let mut bars = Vec::new();
        let mut level = start;
        for m in 0..400 {
            let spread = rng.below(9) as i64 + 1;
            let bid = level;
            bars.push(bar(m, tick, bid, bid + spread, bid, bid + spread));
            // The next bar's ASK is below this bar's middle, always (a fall of 20 steps).
            level -= 20;
        }
        let (_root, view) = stored(&bars);
        let held = view.fx_bars(
            "USD_JPY",
            FxFrame::M1,
            i64::MIN,
            i64::MAX,
            21 * 60 * FX_MINUTE_MICROS,
        );
        let at = |time: &str| -> usize {
            (0..held.len())
                .find(|&t| jst(held.open_times[t] / FX_MINUTE_MICROS) == time)
                .unwrap()
        };
        // The rows of `fx_bars`.
        let (from, to) = period(&bars);
        let rows_of = run(
            &view,
            &compile(&json!({
                "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
                "from": from, "to": to, "limit": 5000,
            }))
            .unwrap(),
        )
        .unwrap();
        let mid = column(&rows_of, "mid_close");
        let rows = rows_of["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 400);
        let mut off_the_plain_sum = 0;
        for (t, row) in rows.iter().enumerate() {
            let frames = held.middle(3, t);
            assert_eq!(
                row[mid].as_f64().unwrap().to_bits(),
                frames.to_bits(),
                "{tick} {t}"
            );
            if frames != (held.bid[3][t] + held.ask[3][t]) / 2.0 {
                off_the_plain_sum += 1;
            }
        }
        // The check has something to check: a good share of the middles are not the plain sum.
        assert!(off_the_plain_sum > 40, "{off_the_plain_sum}");
        // The fills of limits at the middle.
        let result = trial(
            &view,
            &bars,
            json!({"entry": "m.close > 0", "exit": "m.close > 1000", "max_bars": 1,
                   "entry_limit": {"from": "mid", "offset": 0, "bars": 1}}),
            Value::Null,
        );
        let trades = result["rows"].as_array().unwrap();
        assert!(trades.len() > 100, "{}", trades.len());
        let (entry, entry_time) = (
            column(&result, "entry_price"),
            column(&result, "entry_time"),
        );
        for trade in trades {
            let filled = at(trade[entry_time]
                .as_str()
                .unwrap()
                .trim_end_matches("+09:00"));
            assert_eq!(
                trade[entry].as_f64().unwrap().to_bits(),
                held.middle(3, filled - 1).to_bits(),
                "{tick} {filled}"
            );
        }
    }
}

/// `m.close` against a constant that is a decimal of the grid: a bar's middle is the constant
/// exactly when the counts say so (BID + ASK = twice the constant's count), in the frames and
/// in the rows of `fx_bars`, and the trial and the calls make the same trades of it.
#[test]
fn the_close_against_a_decimal_is_decided_by_the_counts() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut bars = Vec::new();
    let mut level = 150_000i64;
    for m in 0..3000 {
        let spread = 2 * (rng.below(3) as i64 + 1);
        let open = level;
        level += rng.below(11) as i64 - 5;
        bars.push(bar(m, 1000.0, open, open + spread, level, level + spread));
    }
    let (_root, view) = stored(&bars);
    let held = view.fx_bars(
        "USD_JPY",
        FxFrame::M1,
        i64::MIN,
        i64::MAX,
        21 * 60 * FX_MINUTE_MICROS,
    );
    let sums: Vec<i64> = {
        let counts = |c: f64| (c * 1000.0).round() as i64;
        (0..held.len())
            .map(|t| counts(held.bid[3][t]) + counts(held.ask[3][t]))
            .collect()
    };
    for k in [150_007i64, 149_993, 150_013, 150_021, 149_987, 150_033] {
        let constant = k as f64 / 1000.0;
        let greater = (0..held.len())
            .filter(|&t| held.middle(3, t) > constant)
            .count();
        let less = (0..held.len())
            .filter(|&t| held.middle(3, t) < constant)
            .count();
        let equal = (0..held.len())
            .filter(|&t| held.middle(3, t) == constant)
            .count();
        assert_eq!(greater, sums.iter().filter(|&&s| s > 2 * k).count(), "{k}");
        assert_eq!(less, sums.iter().filter(|&&s| s < 2 * k).count(), "{k}");
        assert_eq!(equal, sums.iter().filter(|&&s| s == 2 * k).count(), "{k}");
        assert!(equal > 0, "{k}: no bar at the constant");
        let rule = json!({
            "entry": format!("m.close > {constant}"), "exit": format!("m.close < {constant}"),
        });
        let result = trial(&view, &bars, rule.clone(), Value::Null);
        let (from, to) = period(&bars);
        let query = json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
            "from": from, "to": to, "slippage_bps": 0, "limit": 5000,
            "long": rule,
        });
        let called = fx_trial::calls(&view, &fx_trial::compile(&query).unwrap()).unwrap();
        let entries = called.calls.iter().filter(|c| c.entry).count();
        assert_eq!(result["rows"].as_array().unwrap().len(), entries, "{k}");
    }
}
