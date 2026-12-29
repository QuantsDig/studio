//! Values carried from bar to bar (`carry name = expression from first` before an expression
//! over bars; docs/spec/dsl.md): the small cases of the specification with the values they
//! must give, and what holds of every group (a later bar changes no earlier cell; every bar,
//! the bars from a bar on, and bar by bar from the states kept give the same cells).

use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{BarColumn, BarProgram, FrameBars, JpDays, Reason, evaluate_bars, evaluate_frames};

/// Bars whose closes (both sides) are `closes`, an hour each.
fn bars_of(closes: &[f64]) -> FxBars {
    let side = |spread: f64| -> [Vec<f64>; 4] {
        std::array::from_fn(|_| closes.iter().map(|c| c + spread).collect())
    };
    FxBars {
        open_times: (0..closes.len() as i64)
            .map(|t| (19_723 * 1440 + t * 60) * FX_MINUTE_MICROS)
            .collect(),
        bid: side(0.0),
        ask: side(0.0),
        minutes: vec![60; closes.len()],
    }
}

/// Bars that wander with no pattern (a fixed sequence, no clock).
fn wandering(n: usize) -> FxBars {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut level = 150.0;
    let mut bid: [Vec<f64>; 4] = Default::default();
    let mut ask: [Vec<f64>; 4] = Default::default();
    for _ in 0..n {
        let open = level;
        let close = open + (next() - 0.5) * 0.4;
        let high = open.max(close) + next() * 0.1;
        let low = open.min(close) - next() * 0.1;
        let spread = 0.002 + next() * 0.004;
        for (v, value) in [open, high, low, close].into_iter().enumerate() {
            bid[v].push(value - spread / 2.0);
            ask[v].push(value + spread / 2.0);
        }
        level = close;
    }
    FxBars {
        open_times: (0..n as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid,
        ask,
        minutes: vec![5; n],
    }
}

fn program(text: &str) -> BarProgram {
    BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[])
        .unwrap_or_else(|d| panic!("{text}: {d:?}"))
}

fn read(bars: &FxBars, text: &str) -> BarColumn {
    evaluate_bars(&[&program(text)], bars, &JpDays::default())
        .unwrap_or_else(|e| panic!("{text}: {e:?}"))
        .remove(0)
}

fn refused(text: &str) -> &'static str {
    match BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[]) {
        Ok(_) => panic!("{text}: not refused"),
        Err(diagnostics) => diagnostics[0].code,
    }
}

/// The cells as values, `None` where unknown.
fn cells(column: &BarColumn) -> Vec<Option<f64>> {
    column
        .values
        .iter()
        .zip(&column.reasons)
        .map(|(v, r)| r.is_none().then_some(*v))
        .collect()
}

fn known(values: &[f64]) -> Vec<Option<f64>> {
    values.iter().map(|v| Some(*v)).collect()
}

#[test]
fn the_small_cases_give_the_values_of_the_specification() {
    let three = bars_of(&[10.0, 11.0, 12.0]);
    // A count of the bars.
    assert_eq!(
        cells(&read(&three, "carry n = prev.n + 1 from 0\nn")),
        known(&[1.0, 2.0, 3.0])
    );
    // Two rows that read each other a bar before: both read the bar before, whichever is
    // written first.
    let two = bars_of(&[10.0, 11.0]);
    for rows in [
        "carry a = prev.b from 1\ncarry b = prev.a from 2",
        "carry b = prev.a from 2\ncarry a = prev.b from 1",
    ] {
        assert_eq!(
            cells(&read(&two, &format!("{rows}\na"))),
            known(&[2.0, 1.0])
        );
        assert_eq!(
            cells(&read(&two, &format!("{rows}\nb"))),
            known(&[1.0, 2.0])
        );
    }
    // Two bars before: the first two bars read what the row is from.
    let four = bars_of(&[10.0, 11.0, 12.0, 13.0]);
    assert_eq!(
        cells(&read(&four, "carry y = prev(y, 2) + 1 from 0\ny")),
        known(&[1.0, 1.0, 2.0, 2.0])
    );
    assert_eq!(
        cells(&read(&four, "carry y = prev(y, 1) + 1 from 0\ny")),
        cells(&read(&four, "carry y = prev.y + 1 from 0\ny")),
    );
    // A row above is read at the same bar.
    assert_eq!(
        cells(&read(
            &three,
            "carry n = prev.n + 1 from 0\ncarry m = n * 2 + prev.m from 0\nm"
        )),
        known(&[2.0, 6.0, 12.0])
    );
}

#[test]
fn an_unknown_bar_is_a_bar_and_a_value_is_held_only_where_written() {
    // raw = 10, unknown, 12: made unknown at the second bar by a division of zero by zero.
    let bars = bars_of(&[10.0, 0.0, 12.0]);
    let raw = "c.close * (c.close / c.close)";
    assert_eq!(cells(&read(&bars, raw)), vec![Some(10.0), None, Some(12.0)]);
    // The row is the raw value: unknown at the second bar, with its reason.
    let x = read(&bars, &format!("carry x = {raw} from 0\nx"));
    assert_eq!(cells(&x), vec![Some(10.0), None, Some(12.0)]);
    assert_eq!(x.reasons[1], Some(Reason::ZeroDenominator));
    // `prev` is the bar before, known or not: at the third bar it is unknown, and two bars
    // before is 10.
    let one = read(
        &bars,
        &format!("carry x = {raw} from 0\ncarry p = prev.x from 0\np"),
    );
    assert_eq!(cells(&one), vec![Some(0.0), Some(10.0), None]);
    assert_eq!(one.reasons[2], Some(Reason::ZeroDenominator));
    let two = read(
        &bars,
        &format!("carry x = {raw} from 0\ncarry p = prev(x, 2) from 0\np"),
    );
    assert_eq!(cells(&two), vec![Some(0.0), Some(0.0), Some(10.0)]);
    // The same as the column a bar before, from the second bar on.
    let lagged = read(&bars, &format!("carry x = {raw} from 0\nlag(x, 1)"));
    assert_eq!(cells(&lagged)[1..], cells(&one)[1..]);
    // Held where the row says so.
    let held = read(
        &bars,
        &format!("carry x = if(is_known({raw}), {raw}, prev.x) from 0\nx"),
    );
    assert_eq!(cells(&held), known(&[10.0, 10.0, 12.0]));
}

#[test]
fn what_a_row_is_from_is_read_at_the_bar_that_has_no_bar_before() {
    let bars = bars_of(&[10.0, 11.0, 12.0, 13.0]);
    // From a column: its cell at that bar (the second bar of two bars back reads the
    // second cell).
    assert_eq!(
        cells(&read(&bars, "carry y = prev(y, 2) + 0 from c.close\ny")),
        known(&[10.0, 11.0, 10.0, 11.0])
    );
    // Unknown there: unknown, with the reason, and not filled in later.
    let late = read(&bars, "carry y = prev.y from lag(c.close, 1)\ny");
    assert_eq!(cells(&late), vec![None; 4]);
    assert_eq!(late.reasons[0], Some(Reason::IncompleteWindow));
    // A highest close so far, from the close.
    assert_eq!(
        cells(&read(
            &bars_of(&[3.0, 5.0, 4.0, 6.0]),
            "carry top = max(prev.top, c.close) from c.close\ntop"
        )),
        known(&[3.0, 5.0, 5.0, 6.0])
    );
}

#[test]
fn a_row_that_reads_no_carried_value_is_its_expression() {
    let bars = wandering(300);
    for expression in [
        "c.close",
        "c.close - rolling_mean(c.close, 20)",
        "if(c.close > c.open, c.high - c.low, c.close * log(c.close / c.open - 1))",
        "c.close > lag(c.close, 1) & c.high > rolling_max(c.high, 5) - 0.05",
        "ema(c.close, 12, start=first) / c.close - 1",
        "abs(difference(c.close, 3)) + clip(c.close - c.open, -0.1, 0.1)",
    ] {
        let first = if expression.contains('>') && !expression.starts_with("if") {
            "false"
        } else {
            "0 * c.close"
        };
        let first = if expression.starts_with("ema") {
            "0"
        } else {
            first
        };
        let plain = read(&bars, expression);
        let carried = read(&bars, &format!("carry x = {expression} from {first}\nx"));
        assert_eq!(carried.reasons, plain.reasons, "{expression}");
        let bits = |c: &BarColumn| c.values.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
        assert_eq!(bits(&carried), bits(&plain), "{expression}");
        // And bar by bar through `prev`: the same as the column a bar before.
        let through = read(
            &bars,
            &format!("carry x = {expression} from {first}\ncarry p = prev.x from {first}\np"),
        );
        let last = plain.values.len() - 1;
        assert_eq!(through.reasons[1..], plain.reasons[..last], "{expression}");
        assert_eq!(bits(&through)[1..], bits(&plain)[..last], "{expression}");
    }
}

/// Groups of several shapes: a count, a running extreme, a band and a side that read each
/// other, a filter of its own two bars before, a flag.
const GROUPS: [(&str, &[&str]); 5] = [
    (
        "carry n = if(c.close > c.open, prev.n + 1, 0) from 0",
        &["n", "n > 2", "rolling_max(n, 5)"],
    ),
    (
        "carry top = max(prev.top, c.high) from c.high\ncarry fall = top - c.close from 0 * c.close",
        &["top", "fall", "fall > 0.3", "lag(top, 3) - top"],
    ),
    (
        "carry up = if(prev.last > prev.up, max(c.low - 0.2, prev.up), c.low - 0.2) from c.low - 0.2\n\
         carry dn = if(prev.last < prev.dn, min(c.high + 0.2, prev.dn), c.high + 0.2) from c.high + 0.2\n\
         carry last = c.close from c.close\n\
         carry side = if(prev.side == -1 & c.close > prev.dn, 1, if(prev.side == 1 & c.close < prev.up, -1, prev.side)) from 1",
        &[
            "side",
            "if(side == 1, up, dn)",
            "side == 1 & lag(side, 1) == -1",
            "up",
            "dn",
        ],
    ),
    (
        "carry f = 0.2 * c.close + 0.5 * prev.f + 0.3 * prev(f, 2) from c.close",
        &["f", "c.close > f", "ema(f, 5, start=first)"],
    ),
    (
        "carry on = if(c.close > rolling_max(lag(c.high, 1), 10), true, if(c.close < rolling_min(lag(c.low, 1), 10), false, prev.on)) from false",
        &["on", "on & c.close > c.open"],
    ),
];

fn sources() -> Vec<String> {
    GROUPS
        .iter()
        .flat_map(|(rows, reads)| reads.iter().map(move |read| format!("{rows}\n{read}")))
        .collect()
}

fn bits(v: &[f64]) -> Vec<u64> {
    v.iter().map(|v| v.to_bits()).collect()
}

fn primary(bars: &FxBars) -> FrameBars<'_> {
    FrameBars {
        pair: None,
        frame: FxFrame::M5,
        bars: bars.as_ref(),
    }
}

fn first_bars(bars: &FxBars, n: usize) -> FxBars {
    FxBars {
        open_times: bars.open_times[..n].to_vec(),
        bid: [0, 1, 2, 3].map(|v| bars.bid[v][..n].to_vec()),
        ask: [0, 1, 2, 3].map(|v| bars.ask[v][..n].to_vec()),
        minutes: bars.minutes[..n].to_vec(),
    }
}

#[test]
fn a_later_bar_changes_no_earlier_cell() {
    let mut all = wandering(260);
    let sources = sources();
    let programs: Vec<BarProgram> = sources.iter().map(|s| program(s)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let days = JpDays::default();
    let short = evaluate_bars(&together, &first_bars(&all, 200), &days).unwrap();
    // The bars after the first 200 are made extreme.
    for v in 0..4 {
        for t in 200..260 {
            let wild = if t % 2 == 0 { 1.0e6 } else { -1.0e6 };
            all.bid[v][t] += wild;
            all.ask[v][t] += wild;
        }
    }
    let long = evaluate_bars(&together, &all, &days).unwrap();
    for (k, source) in sources.iter().enumerate() {
        assert_eq!(short[k].reasons, long[k].reasons[..200], "{source}");
        assert_eq!(
            bits(&short[k].values),
            bits(&long[k].values[..200]),
            "{source}"
        );
        // Not a column of one value.
        assert!(
            short[k]
                .values
                .iter()
                .any(|v| v.to_bits() != short[k].values[199].to_bits()),
            "{source}"
        );
    }
}

#[test]
fn every_bar_from_a_bar_on_and_bar_by_bar_give_the_same_cells() {
    let all = wandering(320);
    let sources = sources();
    let programs: Vec<BarProgram> = sources.iter().map(|s| program(s)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let days = JpDays::default();
    let whole = evaluate_frames(&together, primary(&all), &[], &days).unwrap();
    // Alone, and with an expression that reads a long window beside it: the same cells.
    let beside = program("rolling_mean(c.close, 150) - c.close");
    for (k, source) in sources.iter().enumerate() {
        let alone = evaluate_frames(&[&programs[k], &beside], primary(&all), &[], &days).unwrap();
        assert_eq!(alone[0].reasons, whole[k].reasons, "{source}");
        assert_eq!(bits(&alone[0].values), bits(&whole[k].values), "{source}");
    }
    for from in [0, 1, 2, 9, 150, 319, 320] {
        let given =
            qrp_dsl::evaluate_frames_from(&together, primary(&all), &[], &days, from).unwrap();
        for (k, source) in sources.iter().enumerate() {
            assert_eq!(
                given[k].reasons,
                whole[k].reasons[from..],
                "{source} from {from}"
            );
            assert_eq!(
                bits(&given[k].values),
                bits(&whole[k].values[from..]),
                "{source} from {from}"
            );
        }
    }
    for room in [1 << 22, 2_000, 0] {
        let mut carried = qrp_dsl::Carried::new(room);
        // Bar by bar from the first, a bar received again, then jumps.
        let steps = (1..=60usize).map(|n| (n, n - 1)).chain([
            (60, 59),
            (61, 60),
            (61, 60),
            (200, 150),
            (201, 200),
            (320, 0),
            (320, 319),
        ]);
        for (n, from) in steps {
            let bars = first_bars(&all, n);
            let given = qrp_dsl::evaluate_frames_carried(
                &together,
                primary(&bars),
                &[],
                &days,
                from,
                &mut carried,
            )
            .unwrap();
            for (k, source) in sources.iter().enumerate() {
                assert_eq!(
                    given[k].reasons,
                    whole[k].reasons[from..n],
                    "{source}, {n} bars from {from}, room {room}"
                );
                assert_eq!(
                    bits(&given[k].values),
                    bits(&whole[k].values[from..n]),
                    "{source}, {n} bars from {from}, room {room}"
                );
            }
        }
        assert!(carried.bytes() <= room);
    }
}

#[test]
fn what_a_group_cannot_say_is_refused_with_the_reason() {
    for (text, code) in [
        // A function of earlier bars of a carried value, inside a row.
        (
            "carry x = rolling_mean(prev.x, 3) + c.close from c.close\nx",
            "DSL_CARRY_HISTORY",
        ),
        (
            "carry n = prev.n + 1 from 0\ncarry m = lag(n, 1) from 0\nm",
            "DSL_CARRY_HISTORY",
        ),
        (
            "carry x = ema(prev.x + c.close, 5, start=first) from c.close\nx",
            "DSL_CARRY_HISTORY",
        ),
        // The same bar of itself or of a row below.
        ("carry x = x + 1 from 0\nx", "DSL_CARRY_ORDER"),
        (
            "carry a = b + 1 from 0\ncarry b = prev.a from 0\na",
            "DSL_CARRY_ORDER",
        ),
        // What a row is from reads no row.
        (
            "carry a = prev.a + 1 from 0\ncarry b = prev.b from a\nb",
            "DSL_CARRY_FROM",
        ),
        ("carry a = prev.a + 1 from prev.a\na", "DSL_PREV_ELSEWHERE"),
        // `prev` outside the rows.
        ("carry a = prev.a + 1 from 0\nprev.a", "DSL_PREV_ELSEWHERE"),
        // How far back.
        ("carry a = prev(a, 9) from 0\na", "DSL_PREV_BACK"),
        ("carry a = prev(a, 0) from 0\na", "DSL_PREV_BACK"),
        ("carry a = prev(a, c.close) from 0\na", "DSL_PREV_BACK"),
        ("carry a = prev(c, 1) from 0\na", "DSL_PREV_NAME"),
        // Names.
        (
            "carry a = 1 from 0\ncarry a = 2 from 0\na",
            "DSL_CARRY_NAME",
        ),
        ("carry c = 1 from 0\nc", "DSL_CARRY_NAME"),
        ("carry lag = 1 from 0\nlag", "DSL_CARRY_NAME"),
        ("carry prev = 1 from 0\nprev", "DSL_CARRY_NAME"),
        // The shape of the line.
        ("carry a = prev.a + 1\na", "DSL_CARRY_SYNTAX"),
        // Kinds and units.
        (
            "carry a = c.close > prev.b from 0\ncarry b = c.close from c.close\na",
            "DSL_CARRY_TYPE",
        ),
        (
            "carry a = prev.a * c.close from c.close\na",
            "DSL_CARRY_TYPE",
        ),
    ] {
        assert_eq!(refused(text), code, "{text}");
    }
    // The words are not reserved: without rows they are read as they were.
    let bars = wandering(30);
    let plain = read(&bars, "c.close");
    for text in [
        "input primary carry: fx_bar\ncarry.close",
        "input primary prev: fx_bar\nprev.close",
        "input primary from: fx_bar\nfrom.close",
    ] {
        let renamed = evaluate_bars(
            &[&BarProgram::compile(text, &[]).unwrap()],
            &bars,
            &JpDays::default(),
        )
        .unwrap()
        .remove(0);
        assert_eq!(bits(&renamed.values), bits(&plain.values), "{text}");
    }
    // Over market days there are no rows.
    let daily = qrp_dsl::Program::compile(
        "input primary c: equity_bar\ncarry n = prev.n + 1 from 0\nn",
        qrp_dsl::Mode::Feature,
        &[],
    );
    assert_eq!(daily.unwrap_err()[0].code, "DSL_CARRY_ELSEWHERE");
}

#[test]
fn rows_have_the_canonical_text_they_are_written_with_and_none_changes_nothing() {
    let with = program("carry n = prev.n+1 from 0\ncarry m = prev( m , 2 ) + n from 0\nm > 3");
    assert!(
        with.canonical()
            .ends_with("carry n = (prev.n + 1) from 0\ncarry m = (prev(m, 2) + n) from 0\n(m > 3)"),
        "{}",
        with.canonical()
    );
    let other = program("carry n = prev.n + 2 from 0\ncarry m = prev(m, 2) + n from 0\nm > 3");
    assert_ne!(with.digest(), other.digest());
    // An expression without rows: the text and the digest it had.
    let plain = program("c.close > rolling_mean(c.close, 20)");
    assert_eq!(
        plain.canonical(),
        "input primary c: fx_bar\n(c.close > rolling_mean(c.close, 20))"
    );
}

/// A stop that follows the price and turns over (a parabolic stop written out): six rows
/// that read each other give the values of the same rule worked out by hand.
#[test]
fn a_stop_that_turns_over_written_as_rows_is_the_rule_worked_out_by_hand() {
    const ROWS: &str = "carry cand = prev.sar + prev.af * (prev.ep - prev.sar) from c.low\n\
        carry flip = if(prev.up, c.low < cand, c.high > cand) from false\n\
        carry up = if(flip, !prev.up, prev.up) from true\n\
        carry sar = if(flip, prev.ep, cand) from c.low\n\
        carry ep = if(flip, if(up, c.high, c.low), if(up, max(prev.ep, c.high), min(prev.ep, c.low))) from c.high\n\
        carry af = if(flip, 0.02, if(ep != prev.ep, min(prev.af + 0.02, 0.2), prev.af)) from 0.02";
    let bars = wandering(400);
    let (high, low) = (read(&bars, "c.high").values, read(&bars, "c.low").values);
    // The rule, bar by bar.
    let (mut sar, mut ep, mut af, mut up) = (low[0], high[0], 0.02, true);
    let mut by_hand = Vec::new();
    for t in 0..400 {
        let cand = sar + af * (ep - sar);
        let flip = if up { low[t] < cand } else { high[t] > cand };
        let now_up = if flip { !up } else { up };
        let now_sar = if flip { ep } else { cand };
        let now_ep = match (flip, now_up) {
            (true, true) => high[t],
            (true, false) => low[t],
            (false, true) => ep.max(high[t]),
            (false, false) => ep.min(low[t]),
        };
        let now_af = if flip {
            0.02
        } else if now_ep != ep {
            (af + 0.02_f64).min(0.2)
        } else {
            af
        };
        (sar, ep, af, up) = (now_sar, now_ep, now_af, now_up);
        by_hand.push((sar, f64::from(u8::from(up)), af));
    }
    let column = |text: &str| read(&bars, &format!("{ROWS}\n{text}"));
    let (sar, up, af) = (column("sar"), column("up"), column("af"));
    for (t, (s, u, a)) in by_hand.iter().enumerate() {
        assert_eq!(sar.reasons[t], None, "bar {t}");
        assert_eq!(
            (
                sar.values[t].to_bits(),
                up.values[t],
                af.values[t].to_bits()
            ),
            (s.to_bits(), *u, a.to_bits()),
            "bar {t}"
        );
    }
    // It turns over both ways.
    let turns = (1..400)
        .filter(|&t| up.values[t] != up.values[t - 1])
        .count();
    assert!(turns > 4, "{turns}");
}

/// A row from a number alone takes the unit of what its expression is, whichever way the
/// expression reads the row a bar before.
#[test]
fn a_row_from_a_number_alone_has_the_unit_of_its_expression() {
    let bars = bars_of(&[3.0, 5.0, 4.0, 6.0]);
    for (text, values) in [
        (
            "carry top = if(c.close > prev.top, c.close, prev.top) from 0\ntop",
            [3.0, 5.0, 5.0, 6.0],
        ),
        (
            "carry top = max(c.close, prev.top) from 0\ncarry was = prev.top from 0\nwas + c.close",
            [3.0, 8.0, 9.0, 11.0],
        ),
        (
            "carry acc = prev.acc + c.close - c.open + c.close from 0\nacc - c.close",
            [0.0, 3.0, 8.0, 12.0],
        ),
        (
            "carry held = if(c.close > 4, c.close, prev.held) from 0\ncarry two = prev(held, 2) from 0\nif(two > c.close, two, held)",
            [0.0, 5.0, 5.0, 6.0],
        ),
    ] {
        assert_eq!(cells(&read(&bars, text)), known(&values), "{text}");
    }
    // A price is not a count.
    assert_eq!(
        refused("carry n = prev.n + 1 from 0\ncarry top = max(c.close, prev.n) from c.close\ntop"),
        "DSL_UNIT_MISMATCH"
    );
}
