//! Evaluation over small Data Planes built through ingestion, with hand-checked values
//! (docs/spec/dsl.md §4–6, feature.md §4).

mod common;

use common::*;
use qrp_dsl::Targets;

const A: &str = "13010";
const B: &str = "72030";
const C: &str = "67580";
const D: &str = "99840";
const E: &str = "13050";
const BAR: &str = "input primary c: equity_bar\n";

fn world() -> World {
    World::new("2024-01-01", "2024-02-29")
}

fn some(values: &[f64]) -> Vec<Option<f64>> {
    values.iter().map(|v| Some(*v)).collect()
}

const PI: [f64; 10] = [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0, 3.0];

#[test]
fn pointwise_arithmetic_and_missing_reasons() {
    let mut w = world();
    w.closes(
        A,
        &[Some(100.0), Some(110.0), None, Some(121.0), Some(121.0)],
    );
    w.bar(B, w.sessions[0], Some(10.0), None, Some(1.0));
    w.bar(B, w.sessions[1], Some(1e200), Some(5.0), Some(1.0));
    w.classify(A, Some("0050"));
    w.classify(B, Some("3700"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}c.close / lag(c.close, 1) - 1"),
        s[1],
        s[4],
        &["JP_1301"],
    );
    assert_values(
        &out[0],
        &[
            Ok(0.1),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            // The missing day is skipped: the lag is the observation before it.
            Ok(121.0 / 110.0 - 1.0),
            Ok(0.0),
        ],
    );
    let out = run(&view, &format!("{BAR}c.volume"), s[0], s[0], &["JP_7203"]);
    assert_eq!(out[0].reasons, vec![Some("MISSING_VALUE")]);
    let out = run(
        &view,
        &format!("{BAR}c.close / (c.close - c.close)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_eq!(out[0].reasons, vec![Some("ZERO_DENOMINATOR")]);
    let out = run(
        &view,
        &format!("{BAR}log(c.close / c.close - 1)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_eq!(out[0].reasons, vec![Some("DOMAIN_ERROR")]);
    let out = run(
        &view,
        &format!("{BAR}sqrt(c.close / c.close - 2)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_eq!(out[0].reasons, vec![Some("DOMAIN_ERROR")]);
    let out = run(
        &view,
        &format!("{BAR}sqrt(c.close / c.close + 3)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(2.0)]);
    // A constant integer is a Ratio for `sqrt` and `log`.
    let out = run(
        &view,
        &format!("{BAR}sqrt(9) * (c.close / c.close)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(3.0)]);
    let out = run(
        &view,
        &format!("{BAR}log(1) + c.close / c.close"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(1.0)]);
    // A non-finite result is a fatal reason; it survives the population gate.
    let out = run(
        &view,
        &format!("{BAR}c.close * c.close"),
        s[1],
        s[1],
        &["JP_7203"],
    );
    assert_eq!(out[0].reasons, vec![Some("NON_FINITE_RESULT")]);
    let out = run(
        &view,
        &format!("{BAR}-abs(c.close - 105)"),
        s[0],
        s[1],
        &["JP_1301"],
    );
    assert_eq!(out[0].values, some(&[-5.0, -5.0]));
}

#[test]
fn sign_is_minus_one_zero_or_one_without_a_unit() {
    let mut w = world();
    w.closes(
        A,
        &[Some(100.0), Some(110.0), None, Some(121.0), Some(121.0)],
    );
    w.bar(B, w.sessions[0], Some(10.0), None, Some(1.0));
    w.bar(B, w.sessions[1], Some(1e200), Some(5.0), Some(1.0));
    w.classify(A, Some("0050"));
    w.classify(B, Some("3700"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}sign(c.close - 105)"),
        s[0],
        s[1],
        &["JP_1301"],
    );
    assert_eq!(out[0].values, some(&[-1.0, 1.0]));
    // Zero is zero (not the 1 of `f64::signum`), and the unit is gone: it can scale a ratio.
    let out = run(
        &view,
        &format!("{BAR}sign(c.close - 100) * 0.5"),
        s[0],
        s[1],
        &["JP_1301"],
    );
    assert_eq!(out[0].values, some(&[0.0, 0.5]));
}

#[test]
fn lag_difference_and_pct_change() {
    let mut w = world();
    w.closes(
        A,
        &[
            None,
            None,
            Some(10.0),
            Some(12.0),
            None,
            Some(15.0),
            Some(0.0),
            Some(30.0),
        ],
    );
    // Another instrument's bar on the first session: the calendar begins there.
    w.closes(B, &[Some(1.0)]);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    // The observations are the days with a close (s2, s3, s5, s6, s7): a missing day is
    // skipped, and before the first observation there is none to lag.
    let out = run(&view, &format!("{BAR}lag(c.close, 1)"), s[2], s[7], id);
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_WINDOW"),
            Ok(10.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(12.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(0.0),
        ],
    );
    let out = run(&view, &format!("{BAR}lag(c.close, 0)"), s[3], s[3], id);
    assert_values(&out[0], &[Ok(12.0)]);
    let out = run(
        &view,
        &format!("{BAR}difference(c.close, 2)"),
        s[2],
        s[7],
        id,
    );
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_WINDOW"),
            Err("INCOMPLETE_WINDOW"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(5.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(15.0),
        ],
    );
    let out = run(&view, &format!("{BAR}pct_change(c.close)"), s[3], s[7], id);
    assert_values(
        &out[0],
        &[
            Ok(0.2),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(0.25),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("ZERO_DENOMINATOR"),
        ],
    );
}

fn mean(w: &[f64]) -> f64 {
    w.iter().sum::<f64>() / w.len() as f64
}

fn std(w: &[f64]) -> f64 {
    let m = mean(w);
    (w.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (w.len() - 1) as f64).sqrt()
}

#[test]
fn rolling_windows() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.closes(B, &[Some(7.0); 10]);
    w.classify(A, Some("0050"));
    w.classify(B, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    let window = |t: usize, n: usize| &PI[t + 1 - n..=t];
    let expect = |f: &dyn Fn(&[f64]) -> f64| -> Vec<Result<f64, &str>> {
        (4..10).map(|t| Ok(f(window(t, 5)))).collect()
    };
    // The newest of the 5 weighs 5, the oldest 1; the weights sum to 15.
    let wma = |w: &[f64]| {
        w.iter()
            .enumerate()
            .map(|(i, v)| (i + 1) as f64 * v)
            .sum::<f64>()
            / 15.0
    };
    let cases: [(&str, Vec<Result<f64, &str>>); 8] = [
        ("rolling_mean", expect(&mean)),
        ("wma", expect(&wma)),
        ("rolling_sum", expect(&|w| w.iter().sum())),
        (
            "rolling_min",
            expect(&|w| w.iter().copied().fold(f64::MAX, f64::min)),
        ),
        (
            "rolling_max",
            expect(&|w| w.iter().copied().fold(f64::MIN, f64::max)),
        ),
        ("rolling_std", expect(&std)),
        (
            "rolling_mean_abs_dev",
            expect(&|w| w.iter().map(|v| (v - mean(w)).abs()).sum::<f64>() / w.len() as f64),
        ),
        ("rolling_zscore", expect(&|w| (w[4] - mean(w)) / std(w))),
    ];
    for (function, expected) in cases {
        let out = run(
            &view,
            &format!("{BAR}{function}(c.close, 5)"),
            s[4],
            s[9],
            id,
        );
        assert_values(&out[0], &expected);
    }
    let out = run(
        &view,
        &format!("{BAR}rolling_mean(c.close, 5)"),
        s[4],
        s[5],
        id,
    );
    assert_values(&out[0], &[Ok(2.8), Ok(4.0)]);
    let out = run(
        &view,
        &format!("{BAR}rolling_std(c.close, 5)"),
        s[4],
        s[4],
        id,
    );
    assert_values(&out[0], &[Ok(3.2f64.sqrt())]);
    // `ddof=1` is the same; `ddof=0` divides the same sum of squares (12.8) by the 5 values.
    for (ddof, expected) in [("1", 3.2f64.sqrt()), ("0", 2.56f64.sqrt()), ("$d", 1.6)] {
        let declared = if ddof == "$d" { "$d:0\n" } else { "" };
        let out = run(
            &view,
            &format!("{declared}{BAR}rolling_std(c.close, 5, ddof={ddof})"),
            s[4],
            s[4],
            id,
        );
        assert_values(&out[0], &[Ok(expected)]);
    }
    let both = run(
        &view,
        &format!("{BAR}rolling_std(c.close, 5) - rolling_std(c.close, 5, ddof=0)"),
        s[4],
        s[4],
        id,
    );
    assert_values(&both[0], &[Ok(3.2f64.sqrt() - 1.6)]);
    let constant = run(
        &view,
        &format!("{BAR}rolling_zscore(c.close, 3)"),
        s[2],
        s[2],
        &["JP_7203"],
    );
    assert_eq!(constant[0].reasons, vec![Some("ZERO_STANDARD_DEVIATION")]);
    let constant = run(
        &view,
        &format!("{BAR}rolling_std(c.close, 3)"),
        s[2],
        s[2],
        &["JP_7203"],
    );
    assert_values(&constant[0], &[Ok(0.0)]);

    // rci(x, 3) over (4, 1, 5): 6/(3·8)·(1·(-1) + 2·(+1) + 1·(+1)) = 0.5.
    let out = run(&view, &format!("{BAR}rci(c.close, 3)"), s[4], s[5], id);
    assert_values(&out[0], &[Ok(0.5), Ok(1.0)]);

    // A window holding a fatal reason takes the newest one; otherwise it computes.
    let out = run(
        &view,
        &format!("{BAR}rolling_sum(1 / (c.close - 1), 3)"),
        s[3],
        s[6],
        id,
    );
    assert_values(
        &out[0],
        &[
            Err("ZERO_DENOMINATOR"),
            Err("ZERO_DENOMINATOR"),
            Err("ZERO_DENOMINATOR"),
            Ok(0.25 + 0.125 + 1.0),
        ],
    );
}

/// The textbook sample correlation and regression slope of the windows ending at `t`.
fn corr_beta(x: &[f64], y: &[f64]) -> (f64, f64) {
    let (mx, my) = (mean(x), mean(y));
    let cov: f64 = x.iter().zip(y).map(|(a, b)| (a - mx) * (b - my)).sum();
    let vx: f64 = x.iter().map(|a| (a - mx).powi(2)).sum();
    let vy: f64 = y.iter().map(|b| (b - my).powi(2)).sum();
    (cov / (vx * vy).sqrt(), cov / vy)
}

#[test]
fn rolling_corr_beta_and_cumulative_sum() {
    let mut w = world();
    let volumes = [2.0, 7.0, 1.0, 8.0, 2.0, 8.0, 1.0, 8.0, 2.0, 8.0];
    for t in 0..10 {
        let d = w.sessions[t];
        w.bar(A, d, Some(PI[t]), Some(volumes[t]), Some(1.0));
    }
    let mut gap = PI.map(Some);
    gap[6] = None;
    w.closes(B, &gap);
    w.closes(C, &[Some(7.0); 10]);
    for code in [A, B, C] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    let expected = |pick: fn((f64, f64)) -> f64| -> Vec<Result<f64, &str>> {
        (4..10)
            .map(|t| Ok(pick(corr_beta(&PI[t - 4..=t], &volumes[t - 4..=t]))))
            .collect()
    };
    let out = run(
        &view,
        &format!("{BAR}rolling_corr(c.close, c.volume, 5)"),
        s[4],
        s[9],
        id,
    );
    assert_values(&out[0], &expected(|(c, _)| c));
    let out = run(
        &view,
        &format!("{BAR}rolling_beta(c.close, c.volume, 5)"),
        s[4],
        s[9],
        id,
    );
    assert_values(&out[0], &expected(|(_, b)| b));
    // Perfectly (anti-)correlated: exactly ±1 (clipped), the slope of 2x+1 on x is 2.
    let out = run(
        &view,
        &format!("{BAR}rolling_corr(c.close, -c.close, 3)"),
        s[2],
        s[9],
        id,
    );
    assert_values(&out[0], &[Ok(-1.0); 8]);
    let out = run(
        &view,
        &format!("{BAR}rolling_beta(2 * c.close + 1, c.close, 4)"),
        s[3],
        s[9],
        id,
    );
    assert_values(&out[0], &[Ok(2.0); 7]);
    // A constant series has no variance; a day without a row is skipped.
    let out = run(
        &view,
        &format!("{BAR}rolling_corr(c.close, c.close, 3)"),
        s[2],
        s[3],
        &["JP_6758"],
    );
    assert_eq!(out[0].reasons, vec![Some("ZERO_DENOMINATOR"); 2]);
    let out = run(
        &view,
        &format!("{BAR}rolling_corr(c.close, c.close, 2)"),
        s[5],
        s[8],
        &["JP_7203"],
    );
    assert_eq!(
        out[0].reasons[..3],
        [None, Some("OUTSIDE_PRIMARY_MEMBERSHIP"), None]
    );
    assert!(close_to(out[0].values[2], 1.0), "{:?}", out[0]);

    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let out = run(
        &view,
        &format!("{BAR}cumulative_sum(c.close, {start})"),
        s[0],
        s[9],
        id,
    );
    let ip = Err("INCOMPLETE_PREFIX");
    let mut total = 0.0;
    let mut sums = vec![ip];
    for v in &PI[1..] {
        total += v;
        sums.push(Ok(total));
    }
    assert_values(&out[0], &sums);
    // A day without a row is skipped: the sum goes on after it.
    let out = run(
        &view,
        &format!("{BAR}cumulative_sum(c.close, {start})"),
        s[5],
        s[9],
        &["JP_7203"],
    );
    let outside = Err("OUTSIDE_PRIMARY_MEMBERSHIP");
    let before: f64 = PI[1..=5].iter().sum();
    assert_values(
        &out[0],
        &[
            Ok(before),
            outside,
            Ok(before + PI[7]),
            Ok(before + PI[7] + PI[8]),
            Ok(before + PI[7] + PI[8] + PI[9]),
        ],
    );
}

#[test]
fn windows_require_complete_history() {
    let mut w = world();
    w.closes(A, &[None, None, Some(1.0), Some(2.0), Some(3.0), Some(4.0)]);
    // Another instrument's bar on the first session: the calendar begins there.
    w.closes(B, &[Some(1.0)]);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}rolling_mean(c.close, 3)"),
        s[2],
        s[5],
        &["JP_1301"],
    );
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_WINDOW"),
            Err("INCOMPLETE_WINDOW"),
            Ok(2.0),
            Ok(3.0),
        ],
    );
}

#[test]
fn prefix_functions() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    let mut gap = PI.map(Some);
    gap[3] = None;
    w.closes(B, &gap);
    w.classify(A, Some("0050"));
    w.classify(B, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let id = &["JP_1301"];
    let out = run(
        &view,
        &format!("{BAR}wilder_mean(c.close, 3, {start})"),
        s[0],
        s[9],
        id,
    );
    let ip = Err("INCOMPLETE_PREFIX");
    assert_values(
        &out[0],
        &[
            ip,
            ip,
            ip,
            Ok(2.0),
            Ok(3.0),
            Ok(5.0),
            Ok(4.0),
            Ok(14.0 / 3.0),
            Ok(43.0 / 9.0),
            Ok(113.0 / 27.0),
        ],
    );
    // ema(x, 3): seeded with the mean of the first 3 observations, then α = 2/(3+1). The
    // same as pandas `ewm(span=3, adjust=False)` on the series whose first value is that
    // mean (checked with pandas 3.0.5).
    let out = run(
        &view,
        &format!("{BAR}ema(c.close, 3, {start})"),
        s[0],
        s[9],
        id,
    );
    assert_values(
        &out[0],
        &[
            ip,
            ip,
            ip,
            Ok(2.0),
            Ok(3.5),
            Ok(6.25),
            Ok(4.125),
            Ok(5.0625),
            Ok(5.03125),
            Ok(4.015625),
        ],
    );
    let out = run(
        &view,
        &format!("{BAR}cumulative_max(c.close, {start})"),
        s[0],
        s[9],
        id,
    );
    assert_values(
        &out[0],
        &[
            ip,
            Ok(1.0),
            Ok(4.0),
            Ok(4.0),
            Ok(5.0),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
        ],
    );
    let out = run(
        &view,
        &format!("{BAR}bars_since(c.close >= 5, {start})"),
        s[0],
        s[9],
        id,
    );
    let none = Err("NO_EVENT");
    assert_values(
        &out[0],
        &[
            ip,
            none,
            none,
            none,
            Ok(0.0),
            Ok(0.0),
            Ok(1.0),
            Ok(0.0),
            Ok(0.0),
            Ok(1.0),
        ],
    );
    // The value of `x` on the newest day the condition held: x = close − 1 on the days with
    // close ≥ 5 (5, 9, 6, 5).
    let out = run(
        &view,
        &format!("{BAR}value_when(c.close >= 5, c.close - 1, {start})"),
        s[0],
        s[9],
        id,
    );
    assert_values(
        &out[0],
        &[
            ip,
            none,
            none,
            none,
            Ok(4.0),
            Ok(8.0),
            Ok(8.0),
            Ok(5.0),
            Ok(4.0),
            Ok(4.0),
        ],
    );
    // A resistance line from the 4th session: the newest confirmed peak (k = 1, a close
    // at the maximum of itself and both neighbours).
    let peak_start = format!("start=\"{}T00:00:00Z\"", s[3]);
    let out = run(
        &view,
        &format!(
            "{BAR}value_when(lag(c.close, 1) == rolling_max(c.close, 3), lag(c.close, 1), {peak_start})"
        ),
        s[3],
        s[9],
        id,
    );
    assert_values(
        &out[0],
        &[
            Ok(4.0),
            Ok(4.0),
            Ok(4.0),
            Ok(9.0),
            Ok(9.0),
            Ok(6.0),
            Ok(6.0),
        ],
    );
    // The value does not depend on the displayed period.
    let late = run(
        &view,
        &format!("{BAR}wilder_mean(c.close, 3, {start})"),
        s[8],
        s[9],
        id,
    );
    assert_values(&late[0], &[Ok(43.0 / 9.0), Ok(113.0 / 27.0)]);
    // A missing observation is skipped: the mean goes on from the next one (here 1, 4,
    // then 5, 9, 2, 6, 5, 3 with α = 1/2).
    let out = run(
        &view,
        &format!("{BAR}wilder_mean(c.close, 2, {start})"),
        s[2],
        s[9],
        &["JP_7203"],
    );
    assert_values(
        &out[0],
        &[
            Ok(2.5),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(3.75),
            Ok(6.375),
            Ok(4.1875),
            Ok(5.09375),
            Ok(5.046875),
            Ok(4.0234375),
        ],
    );
    // A fatal reason is that day's only: the prefix goes on without it.
    let out = run(
        &view,
        &format!("{BAR}cumulative_max(1 / (c.close - 4), {start})"),
        s[1],
        s[4],
        id,
    );
    assert_values(
        &out[0],
        &[
            Ok(-1.0 / 3.0),
            Err("ZERO_DENOMINATOR"),
            Ok(-1.0 / 3.0),
            Ok(1.0),
        ],
    );
}

#[test]
fn start_first_is_the_first_day_the_input_can_be_read() {
    const PI: [f64; 10] = [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0, 3.0];
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.closes(B, &PI.map(Some));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    let same = |first: String, date: String, from| {
        let a = run(&view, &format!("{BAR}{first}"), from, s[9], id);
        let b = run(&view, &format!("{BAR}{date}"), from, s[9], id);
        assert_eq!(a[0].values, b[0].values, "{first}");
    };
    let date = |i: usize| format!("start=\"{}\"", s[i]);
    // From the calendar's first session, whatever the period shown.
    for f in [
        "wilder_mean(c.close, 3, {})",
        "ema(c.close, 3, {})",
        "cumulative_max(c.close, {})",
        "cumulative_sum(c.close, {})",
    ] {
        for from in [s[0], s[5]] {
            same(
                f.replace("{}", "start=first"),
                f.replace("{}", &date(0)),
                from,
            );
        }
    }
    // An input that reads the session before starts the count where it can be read: a date
    // on the first session is refused for the history it lacks.
    same(
        "wilder_mean(difference(c.close, 1), 3, start=first)".into(),
        format!("wilder_mean(difference(c.close, 1), 3, {})", date(1)),
        s[1],
    );
    same(
        "wilder_mean(pct_change(c.close, 2), 3, start=first) + cumulative_max(pct_change(c.close, 1), start=first)".into(),
        format!("wilder_mean(pct_change(c.close, 2), 3, {}) + cumulative_max(pct_change(c.close, 1), {})", date(2), date(1)),
        s[2],
    );
    let refused = compile(&format!(
        "{BAR}wilder_mean(difference(c.close, 1), 3, {})",
        date(0)
    ));
    let target = || Targets::Instruments(id.iter().map(|i| i.to_string()).collect());
    assert!(run_with(&view, &refused, s[1], s[9], target()).is_err());
}

#[test]
fn start_first_follows_the_data_a_date_before_it_is_refused() {
    // The same definition over data that begins later (a shorter plan, the demo).
    let source = format!("{BAR}cumulative_sum(c.close, start=first)");
    let mut long = world();
    let days = long.sessions.clone();
    for (i, d) in days.iter().take(8).enumerate() {
        long.bar(A, *d, Some(i as f64 + 1.0), Some(1000.0), Some(1.0));
        long.master_row(A, *d, Some("0050"), "011");
    }
    let (_a, long) = long.open();
    let mut short = world();
    for (i, d) in days.iter().take(8).enumerate().skip(4) {
        short.bar(A, *d, Some(i as f64 + 1.0), Some(1000.0), Some(1.0));
        short.master_row(A, *d, Some("0050"), "011");
    }
    let (_b, short) = short.open();
    let id = &["JP_1301"];
    assert_values(&run(&long, &source, days[7], days[7], id)[0], &[Ok(36.0)]);
    assert_values(&run(&short, &source, days[7], days[7], id)[0], &[Ok(26.0)]);
    let dated = format!("{BAR}cumulative_sum(c.close, start=\"{}\")", days[0]);
    let target = Targets::Instruments(vec!["JP_1301".to_owned()]);
    let refused = run_with(&short, &compile(&dated), days[7], days[7], target);
    assert_eq!(refused.err().map(|e| e.code), Some("DSL_INVALID_START"));
}

#[test]
fn scores_and_three_valued_conditions() {
    let mut w = world();
    w.closes(A, &[Some(3.0), Some(1.0), Some(4.0), Some(1.0), Some(5.0)]);
    w.closes(B, &[Some(3.0), Some(1.0), None, Some(1.0), Some(5.0)]);
    w.closes(C, &[None, None, Some(1.0), Some(1.0), Some(5.0)]);
    w.classify(A, Some("0050"));
    w.classify(B, Some("0050"));
    w.classify(C, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let a =
        |source: &str| run(&view, &format!("{BAR}{source}"), s[0], s[4], &["JP_1301"]).remove(0);
    assert_eq!(
        a("between(c.close, 1, 4)").values,
        some(&[1.0, 1.0, 1.0, 1.0, 0.0])
    );
    assert_eq!(
        a("digital_score(c.close, 2, 4)").values,
        some(&[1.0, 0.0, 1.0, 0.0, 0.0])
    );
    assert_eq!(
        a("linear_score(c.close, 1, 5)").values,
        some(&[0.5, 0.0, 0.75, 0.0, 1.0])
    );
    let n = |z: f64| (-0.5 * z * z).exp();
    assert_values(
        &a("normal_score(c.close, 3, 2)"),
        &[Ok(1.0), Ok(n(1.0)), Ok(n(0.5)), Ok(n(1.0)), Ok(n(1.0))],
    );
    assert_eq!(
        a("clip(c.close, 2, 4)").values,
        some(&[3.0, 2.0, 4.0, 2.0, 4.0])
    );
    // Two-operand `max` / `min`: pointwise, the unknown of either side is unknown.
    assert_eq!(
        a("max(c.close, 2)").values,
        some(&[3.0, 2.0, 4.0, 2.0, 5.0])
    );
    assert_eq!(
        a("min(c.close, 2)").values,
        some(&[2.0, 1.0, 2.0, 1.0, 2.0])
    );
    // A constant `max` folds, so it can be a bound.
    assert_eq!(
        a("clip(c.close, min(1, 2), max(3, 4))").values,
        some(&[3.0, 1.0, 4.0, 1.0, 4.0])
    );
    // `random(seed)`: known on every day, in [0, 1), the same on another start, and a
    // different column for another seed or another instrument.
    let r = a("random(1)");
    assert!(r.reasons.iter().all(Option::is_none));
    assert!(r.values.iter().all(|v| (0.0..1.0).contains(&v.unwrap())));
    assert_eq!(r.values, a("random(1)").values);
    assert_ne!(r.values, a("random(2)").values);
    let tail = run(&view, &format!("{BAR}random(1)"), s[2], s[4], &["JP_1301"]).remove(0);
    assert_eq!(tail.values, r.values[2..].to_vec());
    let both = run(
        &view,
        &format!("{BAR}random(1)"),
        s[0],
        s[4],
        &["JP_7203", "JP_1301"],
    );
    assert_eq!(both[1].values, r.values);
    assert_ne!(both[0].values, r.values);
    assert_eq!(a("random(1) < 2").values, some(&[1.0; 5]));
    // One random instrument a day: `top_n(random(1), 1)` holds for exactly one of them.
    let top = run(
        &view,
        &format!("{BAR}top_n(random(1), 1)"),
        s[4],
        s[4],
        &["JP_1301", "JP_7203", "JP_6758"],
    );
    let held: f64 = top.iter().map(|o| o.values[0].unwrap()).sum();
    assert_eq!(held, 1.0, "{top:?}");
    assert_eq!(a("is_finite(c.close)").values, some(&[1.0; 5]));
    assert_eq!(a("!(c.close > 2)").values, some(&[0.0, 1.0, 0.0, 1.0, 0.0]));
    let b =
        |source: &str| run(&view, &format!("{BAR}{source}"), s[1], s[4], &["JP_7203"]).remove(0);
    // The missing day is skipped: the next day's lag is the close before it.
    let known = b("is_known(lag(c.close, 1))");
    assert_eq!(known.values, vec![Some(1.0), None, Some(1.0), Some(1.0)]);
    assert_eq!(known.reasons[1], Some("OUTSIDE_PRIMARY_MEMBERSHIP"));
    // JP_6758 is listed on day 2: its first observation has no lag.
    let c =
        |source: &str| run(&view, &format!("{BAR}{source}"), s[1], s[4], &["JP_6758"]).remove(0);
    let known = c("is_known(lag(c.close, 1))");
    assert_eq!(known.values, vec![None, Some(0.0), Some(1.0), Some(1.0)]);
    // The unknown of either side of `max` is unknown (here the first observation's lag).
    let both = c("max(c.close, lag(c.close, 1))");
    assert_eq!(both.values, vec![None, None, Some(1.0), Some(5.0)]);
    // Three-valued logic (Kleene's, user decision 2026-10-25): `false & unknown` is false,
    // `true | unknown` is true, and `false | unknown` stays unknown.
    let and = c("(c.close > 2) & (lag(c.close, 1) > 2)");
    assert_eq!((and.values[1], and.reasons[1]), (Some(0.0), None));
    let or = c("(c.close > 2) | (lag(c.close, 1) > 2)");
    assert_eq!(or.reasons[1], Some("INCOMPLETE_WINDOW"));
    assert_eq!(or.values[3], Some(1.0));
    let or = c("(c.close < 9) | (lag(c.close, 1) > 2)");
    assert_eq!((or.values[1], or.reasons[1]), (Some(1.0), None));
    let and = c("(c.close < 9) & (lag(c.close, 1) > 2)");
    assert_eq!(and.reasons[1], Some("INCOMPLETE_WINDOW"));
    let not = c("!((c.close > 2) & (lag(c.close, 1) > 2))");
    assert_eq!((not.values[1], not.reasons[1]), (Some(1.0), None));
    let between = c("between(lag(c.close, 1), 0, 9)");
    assert_eq!(between.reasons[1], Some("INCOMPLETE_WINDOW"));
    assert_eq!(
        c("is_finite(lag(c.close, 1))").reasons[1],
        Some("INCOMPLETE_WINDOW")
    );
}

/// A, B, C, D on three sessions; C has no row on s1; D is over budget on s2.
fn cross_world() -> (tempfile::TempDir, qrp_data::View, Vec<qrp_data::Date>) {
    let mut w = world();
    w.closes(A, &[Some(10.0), Some(10.0), Some(10.0)]);
    w.closes(B, &[Some(20.0), Some(10.0), Some(30.0)]);
    w.closes(C, &[Some(30.0), None, Some(30.0)]);
    w.closes(D, &[Some(10.0), Some(20.0), Some(200_000.0)]);
    w.classify(A, Some("0050"));
    w.classify(B, Some("3700"));
    w.classify(C, Some("3700"));
    w.classify(D, Some("3700"));
    let s = w.sessions.clone();
    let (root, view) = w.open();
    (root, view, s)
}

const ALL: [&str; 4] = ["JP_1301", "JP_7203", "JP_6758", "JP_9984"];

#[test]
fn rank_uses_the_universe_with_average_ties() {
    let (_root, view, s) = cross_world();
    let out = run(&view, &format!("{BAR}rank(c.close)"), s[0], s[2], &ALL);
    let o = "OUTSIDE_PRIMARY_MEMBERSHIP";
    // JP_9984 at 200,000 yen on day 2 is over a budget of 10 million yen per unit, but the
    // population of an expression is the universe, which has no budget (user decision
    // 2026-10-21): it is ranked, and counts in the others' ranks.
    assert_values(&out[0], &[Ok(1.0 / 6.0), Ok(0.25), Ok(0.0)]);
    assert_values(&out[1], &[Ok(2.0 / 3.0), Ok(0.25), Ok(0.5)]);
    assert_values(&out[2], &[Ok(1.0), Err(o), Ok(0.5)]);
    assert_values(&out[3], &[Ok(1.0 / 6.0), Ok(1.0), Ok(1.0)]);
    // A member with an unknown value is not counted and keeps its own reason; the others
    // are ranked among the known values (as top_n, user decision 2026-10-22). On day 2,
    // JP_6758 has no close two observations back (it has no row on day 1): JP_1301 and
    // JP_9984 tie at 10 below JP_7203 at 20.
    let out = run(
        &view,
        &format!("{BAR}rank(lag(c.close, 2))"),
        s[2],
        s[2],
        &ALL,
    );
    assert_values(&out[0], &[Ok(0.25)]);
    assert_values(&out[1], &[Ok(1.0)]);
    assert_values(&out[2], &[Err("INCOMPLETE_WINDOW")]);
    assert_values(&out[3], &[Ok(0.25)]);
    // A missing day is skipped: JP_6758's previous close on day 2 is that of day 0.
    let out = run(
        &view,
        &format!("{BAR}rank(lag(c.close, 1))"),
        s[1],
        s[2],
        &ALL,
    );
    assert_values(&out[0], &[Ok(0.25), Ok(1.0 / 6.0)]);
    assert_values(&out[1], &[Ok(1.0), Ok(1.0 / 6.0)]);
    assert_values(&out[2], &[Err(o), Ok(1.0)]);
    assert_values(&out[3], &[Ok(0.25), Ok(2.0 / 3.0)]);
    // One known member is ranked 0.5: on day 1, JP_1301 and JP_7203 close at 10 and divide
    // by zero.
    let out = run(
        &view,
        &format!("{BAR}rank(1 / (c.close - 10))"),
        s[1],
        s[1],
        &ALL,
    );
    assert_values(&out[0], &[Err("ZERO_DENOMINATOR")]);
    assert_values(&out[1], &[Err("ZERO_DENOMINATOR")]);
    assert_values(&out[2], &[Err(o)]);
    assert_values(&out[3], &[Ok(0.5)]);
    // Narrowing the displayed targets does not narrow the population.
    let one = run(
        &view,
        &format!("{BAR}rank(c.close)"),
        s[0],
        s[0],
        &["JP_7203"],
    );
    assert_values(&one[0], &[Ok(2.0 / 3.0)]);
}

fn market(view: &qrp_data::View, source: &str, from: qrp_data::Date, to: qrp_data::Date) -> Out {
    run_with(view, &compile(source), from, to, Targets::Market)
        .unwrap()
        .remove(0)
}

#[test]
fn an_empty_universe_averages_to_null_with_zero_admitted() {
    // Not an ordinary share (`product_category` other than "011"): outside the universe,
    // whatever the price or the Settings.
    let mut w = world();
    w.closes(A, &[Some(10.0)]);
    w.master_row(A, w.sessions[0], Some("0050"), "012");
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = market(&view, &format!("{BAR}mean(c.close)"), s[0], s[0]);
    assert_eq!(out.reasons, vec![Some("EMPTY_AVERAGE_MEMBERSHIP")]);
    assert_eq!((out.admitted, out.excluded), (Some(vec![0]), Some(vec![0])));
}

#[test]
fn market_aggregations_count_admitted_and_excluded_members() {
    let (_root, view, s) = cross_world();
    let out = market(&view, &format!("{BAR}mean(c.close)"), s[0], s[2]);
    // Day 2 counts JP_9984 at 200,000 yen: the universe has no budget (user decision
    // 2026-10-21).
    assert_values(&out, &[Ok(17.5), Ok(40.0 / 3.0), Ok(200_070.0 / 4.0)]);
    assert_eq!(out.admitted, Some(vec![4, 3, 4]));
    assert_eq!(out.excluded, Some(vec![0, 0, 0]));
    // JP_6758's lag skips its missing day 1: its close of day 0.
    let out = market(&view, &format!("{BAR}mean(lag(c.close, 1))"), s[2], s[2]);
    assert_values(&out, &[Ok(17.5)]);
    assert_eq!((out.admitted, out.excluded), (Some(vec![4]), Some(vec![0])));
    let out = market(&view, &format!("{BAR}mean(lag(c.close, 2))"), s[2], s[2]);
    assert_values(&out, &[Ok(40.0 / 3.0)]);
    assert_eq!((out.admitted, out.excluded), (Some(vec![3]), Some(vec![1])));
    let out = market(&view, &format!("{BAR}sum(c.close)"), s[0], s[0]);
    assert_values(&out, &[Ok(70.0)]);
    let out = market(&view, &format!("{BAR}count(lag(c.close, 2))"), s[2], s[2]);
    assert_values(&out, &[Ok(3.0)]);
    // A fatal reason is never excluded: it makes the aggregate unknown.
    let out = market(
        &view,
        &format!("{BAR}mean(c.close / (c.close - 10))"),
        s[0],
        s[0],
    );
    assert_eq!(out.reasons, vec![Some("ZERO_DENOMINATOR")]);
    // Without a primary input the population is every instrument observed that day.
    let out = market(&view, "input c: equity_bar\ncount(c.close)", s[0], s[2]);
    assert_values(&out, &[Ok(4.0), Ok(3.0), Ok(4.0)]);
    let out = market(
        &view,
        "input c: equity_bar\nrolling_mean(mean(c.close), 2)",
        s[1],
        s[1],
    );
    assert_values(&out, &[Ok((17.5 + 40.0 / 3.0) / 2.0)]);
}

#[test]
fn group_functions_partition_by_sector_key() {
    let (_root, view, s) = cross_world();
    let groups = Targets::Groups(vec!["0050".into(), "3700".into()]);
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let group = |expr: &str, from, to| {
        run_with(
            &view,
            &compile(&format!("{source}{expr}")),
            from,
            to,
            groups.clone(),
        )
        .unwrap()
    };
    let out = group("group_mean(c.close, s)", s[0], s[1]);
    assert_values(&out[0], &[Ok(10.0), Ok(10.0)]);
    assert_values(&out[1], &[Ok(20.0), Ok(15.0)]);
    assert_eq!(out[1].admitted, Some(vec![3, 2]));
    let out = group("group_sum(c.close, s)", s[0], s[0]);
    assert_values(&out[1], &[Ok(60.0)]);
    let out = group("group_count(c.close, s) - 1", s[0], s[0]);
    assert_values(&out[0], &[Ok(0.0)]);
    assert_values(&out[1], &[Ok(2.0)]);
    let out = run(
        &view,
        &format!("{source}group_rank(c.close, s)"),
        s[0],
        s[0],
        &ALL,
    );
    let values: Vec<Option<f64>> = out.iter().map(|o| o.values[0]).collect();
    assert_eq!(values, vec![Some(0.5), Some(0.5), Some(1.0), Some(0.0)]);
}

#[test]
fn market_and_group_values_are_given_to_each_instrument() {
    let (_root, view, s) = cross_world();
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let o = "OUTSIDE_PRIMARY_MEMBERSHIP";
    let day1 = 40.0 / 3.0;
    let out = run(
        &view,
        &format!("{BAR}c.close - mean(c.close)"),
        s[0],
        s[1],
        &ALL,
    );
    assert_values(&out[0], &[Ok(-7.5), Ok(10.0 - day1)]);
    assert_values(&out[1], &[Ok(2.5), Ok(10.0 - day1)]);
    assert_values(&out[2], &[Ok(12.5), Err(o)]);
    assert_values(&out[3], &[Ok(-7.5), Ok(20.0 - day1)]);
    let out = run(
        &view,
        &format!("{source}c.close - group_mean(c.close, s)"),
        s[0],
        s[1],
        &ALL,
    );
    assert_values(&out[0], &[Ok(0.0), Ok(0.0)]);
    assert_values(&out[1], &[Ok(0.0), Ok(-5.0)]);
    assert_values(&out[2], &[Ok(10.0), Err(o)]);
    assert_values(&out[3], &[Ok(-10.0), Ok(5.0)]);
    // Comparisons too; the market's value of a day is the same for every instrument.
    let out = run(
        &view,
        &format!("{BAR}c.close > mean(c.close)"),
        s[0],
        s[0],
        &ALL,
    );
    let values: Vec<Option<f64>> = out.iter().map(|o| o.values[0]).collect();
    assert_eq!(values, vec![Some(0.0), Some(1.0), Some(1.0), Some(0.0)]);
    // A market value given to each group key.
    let groups = Targets::Groups(vec!["0050".into(), "3700".into()]);
    let out = run_with(
        &view,
        &compile(&format!("{source}group_mean(c.close, s) - mean(c.close)")),
        s[0],
        s[1],
        groups,
    )
    .unwrap();
    assert_values(&out[0], &[Ok(-7.5), Ok(10.0 - day1)]);
    assert_values(&out[1], &[Ok(2.5), Ok(15.0 - day1)]);
}

/// A group's value alone, read by each instrument by its key: as in a binary operation.
#[test]
fn a_group_value_is_broadcast_to_instruments() {
    let (_root, view, s) = cross_world();
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let group = compile(&format!("{source}group_mean(c.close, s)"));
    let program = group.clone().broadcast_to_instruments();
    // Its own canonical form and digest: not the group's.
    assert_ne!(program.canonical(), group.canonical());
    assert_ne!(program.digest(), group.digest());
    assert_eq!(
        program.output_type().scope,
        Some(qrp_dsl::Scope::Instrument)
    );
    let out = run_with(
        &view,
        &program,
        s[0],
        s[1],
        Targets::Instruments(ALL.iter().map(|s| (*s).to_owned()).collect()),
    )
    .unwrap();
    let joined = run(
        &view,
        &format!("{source}group_mean(c.close, s) + 0 * c.close"),
        s[0],
        s[1],
        &ALL,
    );
    for (a, b) in out.iter().zip(&joined) {
        assert_eq!((&a.values, &a.reasons), (&b.values, &b.reasons));
    }
    assert_values(&out[1], &[Ok(20.0), Ok(15.0)]);
}

#[test]
fn top_n_marks_the_largest_with_ties_by_instrument_id() {
    let (_root, view, s) = cross_world();
    let o = "OUTSIDE_PRIMARY_MEMBERSHIP";
    let out = run(&view, &format!("{BAR}top_n(c.close, 2)"), s[0], s[1], &ALL);
    // Day 1: JP_6758 has no row; JP_1301 and JP_7203 tie at 10, the smaller id first.
    assert_values(&out[0], &[Ok(0.0), Ok(1.0)]);
    assert_values(&out[1], &[Ok(1.0), Ok(0.0)]);
    assert_values(&out[2], &[Ok(1.0), Err(o)]);
    assert_values(&out[3], &[Ok(0.0), Ok(1.0)]);
    let out = run(&view, &format!("{BAR}top_n(c.close, 3)"), s[0], s[0], &ALL);
    let values: Vec<Option<f64>> = out.iter().map(|o| o.values[0]).collect();
    assert_eq!(values, vec![Some(1.0), Some(1.0), Some(1.0), Some(0.0)]);
    // An unknown value is not counted; the others are still decided.
    let out = run(
        &view,
        &format!("{BAR}top_n(c.close / (c.close - 30), 1)"),
        s[0],
        s[0],
        &ALL,
    );
    let values: Vec<Option<f64>> = out.iter().map(|o| o.values[0]).collect();
    // -0.5, -2, unknown, -0.5: the tie at the top goes to the smaller id.
    assert_eq!(values, vec![Some(1.0), Some(0.0), None, Some(0.0)]);
    assert_eq!(out[2].reasons, vec![Some("ZERO_DENOMINATOR")]);
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let out = run(
        &view,
        &format!("{source}group_top_n(c.close, s, 1)"),
        s[0],
        s[0],
        &ALL,
    );
    let values: Vec<Option<f64>> = out.iter().map(|o| o.values[0]).collect();
    assert_eq!(values, vec![Some(1.0), Some(0.0), Some(1.0), Some(0.0)]);
}

#[test]
fn month_start_is_the_value_before_the_month_began() {
    let mut w = World::new("2024-01-01", "2024-03-29");
    let n = w.sessions.len();
    let closes: Vec<Option<f64>> = (0..n).map(|t| Some(100.0 + t as f64)).collect();
    w.closes(A, &closes);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let feb = s.iter().position(|d| d.month() != s[0].month()).unwrap();
    let mar = s
        .iter()
        .position(|d| d.month() == s[feb].month() + 1)
        .unwrap();
    let out = run(
        &view,
        &format!("{BAR}month_start(c.close)"),
        s[feb],
        s[n - 1],
        &["JP_1301"],
    );
    let expected: Vec<Result<f64, &str>> = (feb..n)
        .map(|t| Ok(100.0 + if t < mar { feb - 1 } else { mar - 1 } as f64))
        .collect();
    assert_values(&out[0], &expected);
}

#[test]
fn topix100_reads_the_size_category_in_effect() {
    let mut w = world();
    w.closes(A, &[Some(10.0); 4]);
    w.closes(B, &[Some(20.0); 4]);
    w.classify_scaled(
        A,
        Some("0050"),
        &[
            Some("TOPIX Core30"),
            Some("TOPIX Large70"),
            Some("TOPIX Mid400"),
            None,
        ],
    );
    w.classify(B, Some("3700"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}c.topix100"),
        s[0],
        s[3],
        &["JP_1301", "JP_7203"],
    );
    assert_values(&out[0], &[Ok(1.0), Ok(1.0), Ok(0.0), Err("MISSING_VALUE")]);
    assert_values(&out[1], &[Err("MISSING_VALUE"); 4]);
}

#[test]
fn loanable_reads_the_margin_classification_in_effect() {
    let mut w = world();
    w.closes(A, &[Some(10.0); 4]);
    w.closes(B, &[Some(20.0); 4]);
    w.classify_margin(A, &[Some("2"), Some("1"), Some("3"), None]);
    w.classify(B, Some("3700"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}c.loanable"),
        s[0],
        s[3],
        &["JP_1301", "JP_7203"],
    );
    assert_values(&out[0], &[Ok(1.0), Ok(0.0), Ok(0.0), Err("MISSING_VALUE")]);
    assert_values(&out[1], &[Err("MISSING_VALUE"); 4]);
}

#[test]
fn market_code_reads_the_market_division_in_effect() {
    let mut w = world();
    w.closes(A, &[Some(10.0); 4]);
    w.closes(B, &[Some(20.0); 4]);
    // A moves from the old First Section (0101) to Prime (0111); a code that is not a number
    // and a missing code are unknown, not guessed.
    w.classify_market(A, &[Some("0101"), Some("0111"), Some("0113"), None]);
    w.classify_market(B, &[Some("0112"), Some("x"), Some("0112"), Some("0112")]);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}c.market_code"),
        s[0],
        s[3],
        &["JP_1301", "JP_7203"],
    );
    assert_values(
        &out[0],
        &[Ok(101.0), Ok(111.0), Ok(113.0), Err("MISSING_VALUE")],
    );
    assert_values(
        &out[1],
        &[Ok(112.0), Err("MISSING_VALUE"), Ok(112.0), Ok(112.0)],
    );
    let out = run(
        &view,
        &format!("{BAR}c.market_code == 111"),
        s[0],
        s[3],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(0.0), Ok(1.0), Ok(0.0), Err("MISSING_VALUE")]);
}

#[test]
fn an_unknown_group_key_is_reported_not_guessed() {
    let mut w = world();
    w.closes(A, &[Some(10.0), Some(11.0)]);
    w.closes(B, &[Some(20.0), Some(21.0)]);
    w.closes(E, &[Some(30.0), Some(31.0)]);
    w.classify(A, Some("3700"));
    w.classify(B, Some("3700"));
    w.master_row(E, w.sessions[0], Some("3700"), "011");
    w.master_row(E, w.sessions[1], None, "011");
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let ids = ["JP_1301", "JP_7203", "JP_1305"];
    let out = run(
        &view,
        &format!("{source}group_rank(c.close, s)"),
        s[0],
        s[1],
        &ids,
    );
    // On day 2, JP_1305's key is unknown: it is not counted and keeps the key's reason;
    // the others of the group are ranked among themselves (as group_top_n, user decision
    // 2026-10-22).
    assert_values(&out[0], &[Ok(0.0), Ok(0.0)]);
    assert_values(&out[1], &[Ok(0.5), Ok(1.0)]);
    assert_values(&out[2], &[Ok(1.0), Err("MISSING_VALUE")]);
    // A group's value given to an instrument with an unknown key is unknown with its reason.
    let out = run(
        &view,
        &format!("{source}c.close - group_mean(c.close, s)"),
        s[0],
        s[1],
        &ids,
    );
    assert_values(&out[2], &[Ok(10.0), Err("MISSING_VALUE")]);
    let groups = Targets::Groups(vec!["3700".into()]);
    let out = run_with(
        &view,
        &compile(&format!("{source}group_count(c.close, s)")),
        s[0],
        s[1],
        groups,
    )
    .unwrap();
    assert_values(&out[0], &[Ok(3.0), Ok(2.0)]);
}

#[test]
fn split_adjusted_fields_use_only_factors_known_by_that_day() {
    let mut w = world();
    let s = w.sessions.clone();
    w.bar(A, s[0], Some(100.0), Some(1000.0), Some(1.0));
    w.bar(A, s[1], Some(100.0), Some(1000.0), Some(1.0));
    w.bar(A, s[2], Some(50.0), Some(2000.0), Some(0.5));
    w.bar(A, s[3], Some(52.0), Some(2000.0), Some(1.0));
    w.bar(B, s[0], Some(10.0), Some(10.0), Some(1.0));
    w.bar(B, s[1], Some(10.0), Some(10.0), None);
    w.classify(A, Some("0050"));
    w.classify(B, Some("0050"));
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    let adj = run(
        &view,
        &format!("{BAR}pct_change(c.adj_close)"),
        s[1],
        s[3],
        id,
    );
    assert_values(&adj[0], &[Ok(0.0), Ok(0.0), Ok(0.04)]);
    let raw = run(&view, &format!("{BAR}pct_change(c.close)"), s[2], s[2], id);
    assert_values(&raw[0], &[Ok(-0.5)]);
    let volume = run(
        &view,
        &format!("{BAR}c.adj_volume / lag(c.adj_volume, 1)"),
        s[2],
        s[2],
        id,
    );
    assert_values(&volume[0], &[Ok(1.0)]);
    // Evaluating up to s1 gives the same s1 value: no later factor is used (PIT).
    let early = run(
        &view,
        &format!("{BAR}c.adj_close / lag(c.adj_close, 1)"),
        s[1],
        s[1],
        id,
    );
    let late = run(
        &view,
        &format!("{BAR}c.adj_close / lag(c.adj_close, 1)"),
        s[1],
        s[3],
        id,
    );
    assert_eq!(early[0].values[0], late[0].values[0]);
    let factor = run(
        &view,
        &format!("{BAR}c.adjustment_factor"),
        s[1],
        s[2],
        &["JP_1301", "JP_7203"],
    );
    assert_values(&factor[0], &[Ok(1.0), Ok(0.5)]);
    assert_values(
        &factor[1],
        &[Err("MISSING_VALUE"), Err("OUTSIDE_PRIMARY_MEMBERSHIP")],
    );
    // A NULL factor counts as 1.
    let b = run(
        &view,
        &format!("{BAR}c.adj_close / lag(c.adj_close, 1)"),
        s[1],
        s[1],
        &["JP_7203"],
    );
    assert_values(&b[0], &[Ok(1.0)]);
}

#[test]
fn values_never_read_later_observations() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    for expression in [
        "rank(rolling_mean(pct_change(c.close), 3))",
        "ema(c.close, 2, start=\"2024-01-02\")",
        "rci(c.close, 3)",
        "value_when(lag(c.close, 1) == rolling_max(c.close, 3), lag(c.close, 1), start=\"2024-01-04T00:00:00Z\")",
    ] {
        let source = format!("{BAR}{expression}");
        let full = run(&view, &source, s[4], s[9], &["JP_1301"]);
        for t in 4..10 {
            let cut = run(&view, &source, s[4], s[t], &["JP_1301"]);
            assert_eq!(cut[0].values[..], full[0].values[..=t - 4]);
        }
    }
}

#[test]
fn min_max_and_mean_since_fold_x_from_the_newest_event_through_today() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let ip = Err("INCOMPLETE_PREFIX");
    let none = Err("NO_EVENT");
    // PI = 3 1 4 1 5 9 2 6 5 3; the condition close >= 5 holds on 5, 9, 6, 5. Each event starts a
    // segment of its own that includes the event day: the segments are 5 | 9 2 | 6 | 5 3.
    let cases = [
        ("min_since", [5.0, 9.0, 2.0, 6.0, 5.0, 3.0]),
        ("max_since", [5.0, 9.0, 9.0, 6.0, 5.0, 5.0]),
        ("mean_since", [5.0, 9.0, 5.5, 6.0, 5.0, 4.0]),
    ];
    for (name, tail) in cases {
        let out = run(
            &view,
            &format!("{BAR}{name}(c.close >= 5, c.close, {start})"),
            s[0],
            s[9],
            &["JP_1301"],
        );
        let mut want = vec![ip, none, none, none];
        want.extend(tail.map(Ok));
        assert_values(&out[0], &want);
    }
    // `x` on the event day is x itself, not a value of an earlier day.
    let out = run(
        &view,
        &format!("{BAR}min_since(c.close >= 5, c.close - 1, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    assert_values(
        &out[0],
        &[
            ip,
            none,
            none,
            none,
            Ok(4.0),
            Ok(8.0),
            Ok(1.0),
            Ok(5.0),
            Ok(4.0),
            Ok(2.0),
        ],
    );
}

#[test]
fn an_unknown_day_makes_the_segment_unknown_until_the_next_event() {
    let mut w = world();
    w.classify(A, Some("0050"));
    // The condition is on the close (an event on days 1, 7 and 9) and x is the volume. Day 3 has
    // no row: it is skipped. Day 5 has a row with no volume: the segment is unknown.
    let closes = [3.0, 6.0, 4.0, 0.0, 2.0, 3.0, 3.0, 9.0, 1.0, 5.0];
    let volumes = [
        Some(10.0),
        Some(20.0),
        Some(15.0),
        None,
        Some(12.0),
        None,
        Some(50.0),
        Some(60.0),
        Some(55.0),
        Some(80.0),
    ];
    for i in 0..10 {
        if i != 3 {
            w.bar(A, w.sessions[i], Some(closes[i]), volumes[i], Some(1.0));
        }
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let out = run(
        &view,
        &format!("{BAR}min_since(c.close >= 5, c.volume, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    let day3 = out[0].reasons[3].expect("a day without a row has a reason");
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_PREFIX"),
            Ok(20.0),
            Ok(15.0),
            Err(day3),
            // The skipped day does not interrupt the segment: min(20, 15, 12).
            Ok(12.0),
            Err("MISSING_VALUE"),
            // Unknown until the next event.
            Err("MISSING_VALUE"),
            Ok(60.0),
            Ok(55.0),
            Ok(80.0),
        ],
    );
}

#[test]
fn an_unknown_condition_before_the_first_event_keeps_its_reason_over_the_false_days_after() {
    let mut w = world();
    w.classify(A, Some("0050"));
    // The condition is on the volume (an event on days 4 and 8) and x is the close. The volume
    // of day 1 is unknown (the day might have been an event); days 2 and 3 are false.
    let volumes = [
        Some(10.0),
        None,
        Some(10.0),
        Some(20.0),
        Some(60.0),
        Some(10.0),
        Some(10.0),
        Some(10.0),
        Some(70.0),
        Some(10.0),
    ];
    for (i, volume) in volumes.iter().enumerate() {
        w.bar(A, w.sessions[i], Some(5.0 + i as f64), *volume, Some(1.0));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let out = run(
        &view,
        &format!("{BAR}min_since(c.volume >= 50, c.close, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    let none = Err("NO_EVENT");
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_PREFIX"),
            Err("MISSING_VALUE"),
            // Not `NO_EVENT`: day 1 might have been the first event.
            Err("MISSING_VALUE"),
            Err("MISSING_VALUE"),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(13.0),
            Ok(13.0),
        ],
    );
    // With the volume known on day 1 the days before the first event are `NO_EVENT`.
    let mut known = volumes;
    known[1] = Some(10.0);
    let mut w = world();
    w.classify(A, Some("0050"));
    for (i, volume) in known.iter().enumerate() {
        w.bar(A, w.sessions[i], Some(5.0 + i as f64), *volume, Some(1.0));
    }
    let (_root, view) = w.open();
    let out = run(
        &view,
        &format!("{BAR}min_since(c.volume >= 50, c.close, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_PREFIX"),
            none,
            none,
            none,
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(9.0),
            Ok(13.0),
            Ok(13.0),
        ],
    );
}

#[test]
fn an_unknown_condition_counts_on_a_day_on_which_x_has_no_row() {
    let mut w = world();
    w.classify(A, Some("0050"));
    // Day 3 has no row. The condition is true on the closes >= 5 (days 1 and 5), false on the
    // other days with a row, and unknown (not for a missing row) on the day without a row.
    let closes = [3.0, 6.0, 4.0, 0.0, 2.0, 8.0, 3.0, 3.0, 1.0, 1.0];
    for (i, close) in closes.iter().enumerate() {
        if i != 3 {
            w.bar(A, w.sessions[i], Some(*close), Some(1.0), Some(1.0));
        }
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let condition = "(c.close >= 5 | (c.close < 0 & sqrt(0.0 - 1.0) > 0))";
    let out = run(
        &view,
        &format!("{BAR}min_since({condition}, c.close, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    let day3 = out[0].reasons[3].expect("a day without a row has a reason");
    assert_ne!(day3, "MISSING_ROW");
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_PREFIX"),
            Ok(6.0),
            Ok(4.0),
            Err(day3),
            // Unknown until the next event.
            Err(day3),
            Ok(8.0),
            Ok(3.0),
            Ok(3.0),
            Ok(1.0),
            Ok(1.0),
        ],
    );
}

#[test]
fn the_mean_since_of_values_whose_sum_overflows_is_non_finite() {
    let mut w = world();
    w.classify(A, Some("0050"));
    for i in 0..10 {
        // The only event is day 1.
        let volume = if i == 1 { 1.0 } else { 0.0 };
        // Not one value throughout: the mean of closes that all are one is that close,
        // however large (it is not summed).
        let close = if i <= 1 { 1.0e308 } else { 1.5e308 };
        w.bar(A, w.sessions[i], Some(close), Some(volume), Some(1.0));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = "start=\"2024-01-02T09:00:00+09:00\"";
    let out = run(
        &view,
        &format!("{BAR}mean_since(c.volume >= 1, c.close, {start})"),
        s[0],
        s[9],
        &["JP_1301"],
    );
    // The mean of one close is the close; of two the sum overflows.
    assert_values(
        &out[0],
        &[
            Err("INCOMPLETE_PREFIX"),
            Ok(1.0e308),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
            Err("NON_FINITE_RESULT"),
        ],
    );
}

#[test]
fn value_when_never_reads_later_observations() {
    // Two Data Planes equal up to session `t` and different after it give the same values
    // up to `t`: the event a day reads is on that day or before it.
    let source = format!(
        "{BAR}value_when(lag(c.close, 1) == rolling_max(c.close, 3), lag(c.close, 1), start=\"2024-01-04T00:00:00Z\")"
    );
    let open = |closes: &[f64]| {
        let mut w = world();
        w.closes(A, &closes.iter().map(|c| Some(*c)).collect::<Vec<_>>());
        w.classify(A, Some("0050"));
        let s = w.sessions.clone();
        (w.open(), s)
    };
    let ((_root, view), s) = open(&PI);
    let full = run(&view, &source, s[3], s[9], &["JP_1301"]);
    for t in 3..9 {
        // After `t`, the closes alternate 100 and 200 + k: every other day is a new peak.
        let mut changed = PI;
        for (k, close) in changed.iter_mut().enumerate().skip(t + 1) {
            *close = if k % 2 == 1 { 200.0 + k as f64 } else { 100.0 };
        }
        let ((_other, view), _) = open(&changed);
        let out = run(&view, &source, s[3], s[9], &["JP_1301"]);
        assert_eq!(out[0].values[..=t - 3], full[0].values[..=t - 3], "t {t}");
        assert_eq!(out[0].reasons[..=t - 3], full[0].reasons[..=t - 3], "t {t}");
        // The later days do read the changed closes (a peak on session 9 is seen on 10).
        if t < 8 {
            assert_ne!(out[0].values[6], full[0].values[6], "t {t}");
        }
    }
}

/// Valleys (k = 2) and the one before: with a flat bottom (the same lowest close twice in
/// the window) the plain `lag(x, k) == rolling_min(x, 2k+1)` stands twice and the "one
/// before" is the same bottom; strict on the left, one valley stands per bottom.
/// `value_when(…, nth=n)` is the `x` of the `n`-th newest event: the second is what the nested
/// `value_when(c, lag(value_when(c, x), 1))` gives, the third what the next nesting gives, and
/// before `n` events it is `NO_EVENT`.
#[test]
fn value_when_nth_is_the_nth_newest_event() {
    let closes: [f64; 24] = [
        10.0, 9.0, 8.0, 7.0, 7.0, 7.0, 8.0, 9.0, 10.0, 9.0, 8.0, 6.0, 7.0, 8.0, 9.0, 10.0, 9.0,
        8.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0,
    ];
    let mut w = world();
    w.closes(A, &some(&closes));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let begin = 5;
    let start = format!("start=\"{}T00:00:00Z\"", s[begin]);
    let valley = "lag(c.close, 2) < lag(rolling_min(c.close, 2), 3) & lag(c.close, 2) <= rolling_min(c.close, 2)";
    let first = format!("value_when({valley}, lag(c.close, 2), {start})");
    let nested2 = format!("{BAR}value_when({valley}, lag({first}, 1), {start})");
    let nested3 = format!(
        "{BAR}value_when({valley}, lag(value_when({valley}, lag({first}, 1), {start}), 1), {start})"
    );
    let nth = |n: usize| format!("{BAR}value_when({valley}, lag(c.close, 2), {start}, nth={n})");
    let get = |text: &str| {
        run(&view, text, s[begin], s[23], &["JP_1301"])[0]
            .values
            .clone()
    };
    assert_eq!(get(&nth(2)), get(&nested2));
    assert_eq!(get(&nth(3)), get(&nested3));
    assert_eq!(get(&nth(1)), get(&format!("{BAR}{first}")));
    // The valleys (7, 6, 8) are known on three days; the 2nd newest is the earlier of the
    // last two, and nothing before the 2nd (3rd) valley is known.
    let valleys: Vec<usize> = (begin..24)
        .filter(|&t| {
            let at = closes[t - 2];
            closes[t - 4..t - 2].iter().all(|&c| c > at)
                && closes[t - 1..=t].iter().all(|&c| c >= at)
        })
        .collect();
    for n in [2usize, 3, 4] {
        let out = get(&nth(n));
        for t in begin..24 {
            let known: Vec<usize> = valleys.iter().copied().filter(|&v| v <= t).collect();
            let want = known.len().checked_sub(n).map(|at| closes[known[at] - 2]);
            assert_eq!(out[t - begin], want, "nth {n} t {t}");
        }
    }
}

#[test]
fn a_flat_bottom_is_one_valley_when_the_left_side_is_strict() {
    const K: usize = 2;
    let closes: [f64; 24] = [
        10.0, 9.0, 8.0, 7.0, 7.0, 7.0, 8.0, 9.0, 10.0, 9.0, 8.0, 6.0, 7.0, 8.0, 9.0, 10.0, 9.0,
        8.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0,
    ];
    let mut w = world();
    w.closes(A, &some(&closes));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let begin = 5;
    let start = format!("start=\"{}T00:00:00Z\"", s[begin]);
    let strict = "lag(c.close, 2) < lag(rolling_min(c.close, 2), 3) & lag(c.close, 2) <= rolling_min(c.close, 2)";
    let plain = "lag(c.close, 2) == rolling_min(c.close, 5)";
    let expression = |valley: &str| {
        let last = format!("value_when({valley}, lag(c.close, 2), {start})");
        format!("{BAR}value_when({valley}, lag({last}, 1), {start})")
    };
    // By brute force: the valleys known on `t`.
    let valley_strict = |t: usize| {
        let at = closes[t - K];
        closes[t - 2 * K..t - K].iter().all(|&c| c > at)
            && closes[t - K + 1..=t].iter().all(|&c| c >= at)
    };
    let valley_plain = |t: usize| closes[t - 2 * K..=t].iter().all(|&c| c >= closes[t - K]);
    for (valley, text, rule) in [
        (strict, "strict", &valley_strict as &dyn Fn(usize) -> bool),
        (plain, "plain", &valley_plain as &dyn Fn(usize) -> bool),
    ] {
        let out = run(&view, &expression(valley), s[begin], s[23], &["JP_1301"]);
        let mut known: Vec<usize> = Vec::new();
        for t in begin..24 {
            if rule(t) {
                known.push(t);
            }
            let got = out[0].values[t - begin];
            match known.as_slice() {
                [.., previous, _] => {
                    assert_eq!(got, Some(closes[previous - K]), "{text} t {t}");
                }
                _ => assert_eq!(got, None, "{text} t {t}"),
            }
        }
        if text == "strict" {
            // One valley per bottom: 7 (sessions 3-5), 6 and 8 (sessions 17-18) are three
            // valleys; the one before the 6 is the 7, and the one before the 8 is the 6.
            assert_eq!(
                known.iter().map(|t| closes[t - K]).collect::<Vec<_>>(),
                [7.0, 6.0, 8.0]
            );
        } else {
            // The flat bottom stands twice, so the one before the second 7 is a 7.
            assert!(
                known
                    .iter()
                    .map(|t| closes[t - K])
                    .collect::<Vec<_>>()
                    .windows(2)
                    .any(|p| p[0] == p[1])
            );
        }
    }
}

#[test]
fn evaluation_fails_closed() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let attempt = |source: &str, from, to, targets: Targets| {
        run_with(&view, &compile(source), from, to, targets)
            .map(|_| ())
            .unwrap_err()
            .code
    };
    let a = || Targets::Instruments(vec!["JP_1301".into()]);
    assert_eq!(
        attempt(&format!("{BAR}rolling_mean(c.close, 5)"), s[0], s[5], a()),
        "DSL_INSUFFICIENT_HISTORY"
    );
    assert_eq!(
        attempt(
            &format!("{BAR}c.close"),
            s[0],
            qrp_data::Date(s[0].0 + 400),
            a()
        ),
        "DSL_UNRESOLVED_CALENDAR"
    );
    // A day that is not an observed market day stands for the next one (Saturday for
    // Monday, the 6th session).
    assert_eq!(s[5], common::day("2024-01-08"));
    let cumulative_max = |start: &str| {
        run(
            &view,
            &format!("{BAR}cumulative_max(c.close, start=\"{start}\")"),
            s[0],
            s[9],
            &["JP_1301"],
        )
    };
    let monday = cumulative_max("2024-01-08");
    assert_eq!(cumulative_max("2024-01-06T00:00:00Z"), monday);
    assert_eq!(cumulative_max("2024-01-06"), monday);
    assert_eq!(monday[0].reasons[4], Some("INCOMPLETE_PREFIX"));
    assert_eq!(monday[0].values[5], Some(PI[5]));
    // A day outside the calendar is refused.
    assert_eq!(
        attempt(
            &format!("{BAR}cumulative_max(c.close, start=\"2023-12-30\")"),
            s[0],
            s[5],
            a()
        ),
        "DSL_INVALID_START"
    );
    let not_midnight = "start=\"2024-01-02T00:00:00+09:00\"";
    assert_eq!(
        attempt(
            &format!("{BAR}cumulative_max(c.close, {not_midnight})"),
            s[0],
            s[5],
            a()
        ),
        "DSL_INVALID_START"
    );
    let before = "start=\"2024-01-01T00:00:00Z\"";
    assert_eq!(
        attempt(
            &format!("{BAR}cumulative_max(pct_change(c.close), {before})"),
            s[0],
            s[5],
            a()
        ),
        "DSL_INSUFFICIENT_HISTORY"
    );
    assert_eq!(
        attempt(&format!("{BAR}c.close"), s[0], s[1], Targets::Market),
        "DSL_OUTPUT_SCOPE_MISMATCH"
    );
    assert_eq!(
        attempt(
            &format!("{BAR}c.close"),
            s[0],
            s[1],
            Targets::Instruments(vec!["JP_0000".into()])
        ),
        "DSL_UNKNOWN_TARGET"
    );

    let mut gap = world();
    gap.closes(A, &[Some(1.0); 5]);
    gap.calendar.remove(10);
    let (_gap_root, gap_view) = gap.open();
    let program = compile(&format!("{BAR}c.close"));
    let error = run_with(&gap_view, &program, s[0], s[9], a()).unwrap_err();
    assert_eq!(error.code, "DSL_UNRESOLVED_CALENDAR");

    let mut weekend = world();
    weekend.closes(A, &[Some(1.0); 5]);
    weekend.bar(
        A,
        common::day("2024-01-06"),
        Some(1.0),
        Some(1.0),
        Some(1.0),
    );
    weekend.classify(A, Some("0050"));
    let (_weekend_root, weekend_view) = weekend.open();
    let error = run_with(&weekend_view, &program, s[0], s[6], a()).unwrap_err();
    assert_eq!(error.code, "DSL_UNRESOLVED_CALENDAR");
}

#[test]
fn output_sessions_and_warmup() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let request = qrp_dsl::Request {
        from: common::day("2024-01-06"),
        to: s[9],
        targets: Targets::Instruments(vec!["JP_1301".into()]),
        primary_admission: true,
    };
    let evaluation = qrp_dsl::evaluate(
        &compile(&format!("{BAR}rolling_mean(pct_change(c.close), 3)")),
        &view,
        &request,
        |_| {},
    )
    .unwrap();
    assert_eq!(evaluation.sessions, s[5..10].to_vec());
    // The 3 observations it requires (no instrument misses a day here).
    assert_eq!(evaluation.warmup_sessions, 3);
}

#[test]
fn outputs_without_primary_admission_are_not_masked() {
    let mut w = world();
    w.closes(A, &[Some(100.0), Some(110.0), Some(121.0)]);
    // Classified on the first session only: later sessions are outside the population.
    w.master_row(A, w.sessions[0], Some("0050"), "011");
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let program = compile(&format!("{BAR}c.close > 105"));
    let lane = |primary_admission| {
        let request = qrp_dsl::Request {
            from: s[0],
            to: s[2],
            targets: Targets::Instruments(vec!["JP_1301".into()]),
            primary_admission,
        };
        let mut reasons = Vec::new();
        qrp_dsl::evaluate(&program, &view, &request, |lane| {
            reasons = lane.reasons.iter().map(|r| r.map(|r| r.code())).collect();
        })
        .unwrap();
        reasons
    };
    assert_eq!(
        lane(true),
        vec![
            None,
            Some("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Some("OUTSIDE_PRIMARY_MEMBERSHIP")
        ]
    );
    assert_eq!(lane(false), vec![None, None, None]);
}

#[test]
fn insufficient_history_names_the_first_start_day_that_works() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let a = || Targets::Instruments(vec!["JP_1301".into()]);
    let program = compile(&format!("{BAR}rolling_mean(c.close, 5)"));
    let error = run_with(&view, &program, s[1], s[5], a())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code, "DSL_INSUFFICIENT_HISTORY");
    assert_eq!(
        error.message,
        format!(
            "暦の先頭より前の履歴が必要な式です（rolling_mean(…, 5)で開始日の前に4観測が必要）。開始日を{}以後にしてください",
            s[4]
        )
    );
    // The named day works.
    assert!(run_with(&view, &program, s[4], s[5], a()).is_ok());
    // A `start` before the calendar cannot be cured by a later period: no day is named.
    let before = "start=\"2024-01-01T00:00:00Z\"";
    let program = compile(&format!(
        "{BAR}cumulative_max(pct_change(c.close), {before})"
    ));
    let error = run_with(&view, &program, s[0], s[5], a())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(
        error.message,
        "暦の先頭より前の履歴が必要な式です。期間または `start` を後ろにしてください"
    );
}

#[test]
fn earliest_from_is_the_first_period_start_the_grid_accepts() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let a = || Targets::Instruments(vec!["JP_1301".into()]);
    let last = s[PI.len() - 1];
    let earliest = |sources: &[&str]| {
        let programs: Vec<qrp_dsl::Program> = sources
            .iter()
            .map(|source| compile(&format!("{BAR}{source}")))
            .collect();
        let refs: Vec<&qrp_dsl::Program> = programs.iter().collect();
        qrp_dsl::earliest_from(&refs, &view, last)
    };
    // A pointwise expression starts on the calendar's first day.
    assert_eq!(earliest(&["c.close > 100"]).unwrap(), Some(s[0]));
    // Case B of production: a prefix function from the second day, then a 3-day window:
    // two sessions of the calendar before the period's start.
    let start = format!("start=\"{}T00:00:00Z\"", s[1]);
    let case_b = format!("rolling_mean(wilder_mean(pct_change(c.close, 1), 14, {start}), 3)");
    assert_eq!(earliest(&[&case_b]).unwrap(), Some(s[2]));
    let program = compile(&format!("{BAR}{case_b}"));
    assert!(run_with(&view, &program, s[2], last, a()).is_ok());
    let error = run_with(&view, &program, s[1], last, a())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code, "DSL_INSUFFICIENT_HISTORY");
    assert!(error.message.contains(&format!("開始日を{}以後に", s[2])));
    // Expressions evaluated together need the longest warm-up of them.
    assert_eq!(
        earliest(&["c.close", "rolling_mean(c.close, 5)"]).unwrap(),
        Some(s[4])
    );
    // A `start` before the calendar: no period start works.
    let before = "start=\"2024-01-01T00:00:00Z\"";
    assert_eq!(
        earliest(&[&format!("cumulative_max(pct_change(c.close), {before})")]).unwrap(),
        None
    );
    // A start that is not an observation time is the grid's refusal.
    let invalid = format!("start=\"{}T09:00:00Z\"", s[1]);
    assert_eq!(
        earliest(&[&format!("cumulative_max(c.close, {invalid})")])
            .unwrap_err()
            .code,
        "DSL_INVALID_START"
    );
}

#[test]
fn turnover_and_market_cap_are_read_in_yen() {
    let mut w = world();
    w.closes(A, &[Some(100.0), Some(110.0), Some(120.0)]);
    let s = w.sessions.clone();
    w.turnover(A, s[0], Some(105_000.0));
    w.turnover(A, s[1], None);
    w.market_cap(A, s[0], Some(1_234.0));
    w.market_cap(A, s[1], None);
    w.classify(A, Some("0050"));
    let (_root, view) = w.open();
    let out = run(&view, &format!("{BAR}c.turnover"), s[0], s[2], &["JP_1301"]);
    assert_values(
        &out[0],
        &[Ok(105_000.0), Err("MISSING_VALUE"), Err("MISSING_VALUE")],
    );
    // `MktCap` is stored in millions of yen and read in yen.
    let out = run(
        &view,
        &format!("{BAR}c.market_cap"),
        s[0],
        s[2],
        &["JP_1301"],
    );
    assert_values(
        &out[0],
        &[
            Ok(1_234_000_000.0),
            Err("MISSING_VALUE"),
            Err("MISSING_ROW"),
        ],
    );
    // The same unit as `close * volume`, so they can be compared.
    let out = run(
        &view,
        &format!("{BAR}c.turnover / (c.close * c.volume)"),
        s[0],
        s[0],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(1.05)]);
}

#[test]
fn the_calendar_begins_at_the_first_day_with_bars() {
    // The calendar was fetched from 2024-01-01 but no bar was published before the third
    // session (the day's bars were not available): the sessions before it are not observed.
    let mut w = world();
    let s = w.sessions.clone();
    for (i, close) in PI.iter().enumerate() {
        w.bar(A, s[i + 2], Some(*close), Some(1000.0), Some(1.0));
    }
    w.classify(A, Some("0050"));
    let (_root, view) = w.open();
    let a = || Targets::Instruments(vec!["JP_1301".into()]);
    let program = compile(&format!("{BAR}rolling_mean(c.close, 5)"));
    let error = run_with(&view, &program, s[2], s[11], a())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code, "DSL_INSUFFICIENT_HISTORY");
    assert_eq!(
        error.message,
        format!(
            "暦の先頭より前の履歴が必要な式です（rolling_mean(…, 5)で開始日の前に4観測が必要）。開始日を{}以後にしてください",
            s[6]
        )
    );
    // The named day's first point is a full window of observed bars.
    let out = run_with(&view, &program, s[6], s[11], a()).unwrap();
    assert_eq!(out[0].reasons[0], None);
    assert!(close_to(
        out[0].values[0],
        (3.0 + 1.0 + 4.0 + 1.0 + 5.0) / 5.0
    ));
}

/// The value of `k`-th session's close in [`skipping_world`].
fn wavy(k: usize) -> f64 {
    100.0 + ((k * 7) % 23) as f64 - (k % 5) as f64 * 0.25
}

/// A year of weekdays: A halts on sessions 20–22, B on sessions 20–34, C is listed on
/// session 30.
fn skipping_world() -> (tempfile::TempDir, qrp_data::View, Vec<qrp_data::Date>) {
    let mut w = World::new("2024-01-01", "2024-12-31");
    let n = w.sessions.len();
    let a: Vec<_> = (0..n)
        .map(|k| (!(20..=22).contains(&k)).then(|| wavy(k)))
        .collect();
    let b: Vec<_> = (0..n)
        .map(|k| (!(20..=34).contains(&k)).then(|| wavy(k)))
        .collect();
    let c: Vec<_> = (0..n).map(|k| (k >= 30).then(|| wavy(k))).collect();
    w.closes(A, &a);
    w.closes(B, &b);
    w.closes(C, &c);
    for code in [A, B, C] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (root, view) = w.open();
    (root, view, s)
}

/// `ema(x, span)` over the observations `x`: pandas `x.ewm(span=span, adjust=False)` with
/// the first value replaced by the mean of the first `span` observations (the seed), `None`
/// before it.
fn ema_reference(x: &[f64], span: usize) -> Vec<Option<f64>> {
    let alpha = 2.0 / (span as f64 + 1.0);
    let mut out = vec![None; x.len()];
    let mut prev = None;
    for t in 0..x.len() {
        prev = match prev {
            None if t + 1 == span => Some(x[..span].iter().sum::<f64>() / span as f64),
            None => None,
            Some(p) => Some((1.0 - alpha) * p + alpha * x[t]),
        };
        out[t] = prev;
    }
    out
}

#[track_caller]
fn assert_close_12(actual: Option<f64>, expected: f64, what: &str) {
    let actual = actual.unwrap_or_else(|| panic!("{what}: no value"));
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "{what}: {actual} vs {expected}"
    );
}

#[test]
fn a_halt_is_skipped_and_the_series_goes_on() {
    let (_root, view, s) = skipping_world();
    let start = format!("start=\"{}\"", s[0]);
    let last = s.len() - 1;
    let a = &["JP_1301"];
    // The observations of A (sessions without 20–22) and the session of each.
    let days: Vec<usize> = (0..s.len()).filter(|k| !(20..=22).contains(k)).collect();
    let obs: Vec<f64> = days.iter().map(|&k| wavy(k)).collect();
    for (source, reference) in [
        (
            format!("{BAR}ema(c.close, 5, {start})"),
            ema_reference(&obs, 5),
        ),
        (
            format!("{BAR}wilder_mean(c.close, 5, {start})"),
            // Seeded with the mean of the first 5 observations, then α = 1/5.
            (0..obs.len())
                .map(|t| {
                    (t >= 4).then(|| {
                        let mut v = obs[..5].iter().sum::<f64>() / 5.0;
                        for x in &obs[5..=t] {
                            v = 0.8 * v + 0.2 * x;
                        }
                        v
                    })
                })
                .collect(),
        ),
        (
            format!("{BAR}rolling_mean(c.close, 5)"),
            (0..obs.len())
                .map(|t| (t >= 4).then(|| obs[t - 4..=t].iter().sum::<f64>() / 5.0))
                .collect(),
        ),
        (
            format!("{BAR}lag(c.close, 3)"),
            (0..obs.len())
                .map(|t| (t >= 3).then(|| obs[t - 3]))
                .collect(),
        ),
    ] {
        let out = run(&view, &source, s[10], s[last], a);
        for (k, value) in out[0].values.iter().enumerate() {
            let k = k + 10;
            match days.binary_search(&k) {
                // The halted days have no value; the series goes on after them.
                Err(_) => assert_eq!(
                    out[0].reasons[k - 10],
                    Some("OUTSIDE_PRIMARY_MEMBERSHIP"),
                    "{source} day {k}"
                ),
                Ok(t) => assert_close_12(*value, reference[t].unwrap(), &source),
            }
        }
        // A day's value does not depend on where the evaluation starts, to the bit.
        let late = run(&view, &source, s[23], s[last], a);
        let bits = |v: &[Option<f64>]| v.iter().map(|v| v.map(f64::to_bits)).collect::<Vec<_>>();
        assert_eq!(
            bits(&late[0].values),
            bits(&out[0].values[13..]),
            "{source}"
        );
    }
}

#[test]
fn a_window_reaches_back_across_a_long_halt() {
    let (_root, view, s) = skipping_world();
    let b = &["JP_7203"];
    // After a 15-day halt the 5-observation window reaches back past it, however long it
    // was: its observations are the 5 latest before and on the day.
    let out = run(
        &view,
        &format!("{BAR}rolling_mean(c.close, 5)"),
        s[35],
        s[40],
        b,
    );
    let obs = |k: usize| -> Vec<usize> {
        (0..=k)
            .rev()
            .filter(|u| !(20..=34).contains(u))
            .take(5)
            .collect()
    };
    let mean = |k: usize| obs(k).into_iter().map(wavy).sum::<f64>() / 5.0;
    let want: Vec<_> = (35..=40).map(|k| Ok(mean(k))).collect();
    assert_values(&out[0], &want);
    let out = run(&view, &format!("{BAR}lag(c.close, 3)"), s[35], s[38], b);
    assert_values(
        &out[0],
        &[Ok(wavy(17)), Ok(wavy(18)), Ok(wavy(19)), Ok(wavy(35))],
    );
    // A prefix function goes on across it.
    let start = format!("start=\"{}\"", s[0]);
    let out = run(
        &view,
        &format!("{BAR}ema(c.close, 5, {start})"),
        s[35],
        s[35],
        b,
    );
    let obs: Vec<f64> = (0..=35)
        .filter(|k| !(20..=34).contains(k))
        .map(wavy)
        .collect();
    assert_close_12(
        out[0].values[0],
        ema_reference(&obs, 5).last().unwrap().unwrap(),
        "ema",
    );
}

#[test]
fn a_listing_after_start_begins_its_prefix_at_the_listing() {
    let (_root, view, s) = skipping_world();
    let start = format!("start=\"{}\"", s[0]);
    let out = run(
        &view,
        &format!("{BAR}ema(c.close, 5, {start})"),
        s[30],
        s[35],
        &["JP_6758"],
    );
    let ip = Err("INCOMPLETE_PREFIX");
    let obs: Vec<f64> = (30..=35).map(wavy).collect();
    let reference = ema_reference(&obs, 5);
    assert_values(
        &out[0],
        &[
            ip,
            ip,
            ip,
            ip,
            Ok(reference[4].unwrap()),
            Ok(reference[5].unwrap()),
        ],
    );
}

#[test]
fn a_long_ema_appears_at_its_span_th_observation() {
    let (_root, view, s) = skipping_world();
    let start = format!("start=\"{}\"", s[0]);
    let a = &["JP_1301"];
    let days: Vec<usize> = (0..s.len()).filter(|k| !(20..=22).contains(k)).collect();
    let obs: Vec<f64> = days.iter().map(|&k| wavy(k)).collect();
    // ema(200): the 200th observation of A is its first value.
    let out = run(
        &view,
        &format!("{BAR}ema(c.close, 200, {start})"),
        s[0],
        s[s.len() - 1],
        a,
    );
    let first = out[0].reasons.iter().position(Option::is_none).unwrap();
    assert_eq!(first, days[199]);
    let reference = ema_reference(&obs, 200);
    for (t, &k) in days.iter().enumerate().skip(199) {
        assert_close_12(out[0].values[k], reference[t].unwrap(), "ema 200");
    }
    // A MACD signal line: its first value is at the 34th observation (26 + 9 − 1).
    let macd =
        format!("{BAR}ema(ema(c.close, 12, {start}) - ema(c.close, 26, {start}), 9, {start})");
    let out = run(&view, &macd, s[0], s[60], a);
    let first = out[0].reasons.iter().position(Option::is_none).unwrap();
    assert_eq!(first, days[33]);
    let (fast, slow) = (ema_reference(&obs, 12), ema_reference(&obs, 26));
    let line: Vec<f64> = (25..obs.len())
        .map(|t| fast[t].unwrap() - slow[t].unwrap())
        .collect();
    let signal = ema_reference(&line, 9);
    for (t, &k) in days
        .iter()
        .enumerate()
        .skip(33)
        .take_while(|(_, k)| **k <= 60)
    {
        assert_close_12(out[0].values[k], signal[t - 25].unwrap(), "macd signal");
    }
}

/// A window whose values are all the same has no spread, whatever the arithmetic makes of
/// it: three 0.1 sum to 0.30000000000000004, so their mean is not 0.1 and every deviation
/// from it is about 1e-17 instead of 0. `rolling_std` and `rolling_mean_abs_dev` are exactly
/// 0 there, `rolling_zscore` is `ZERO_STANDARD_DEVIATION` (it was about ±1) and the pair
/// moments are `ZERO_DENOMINATOR` (they were quotients of two roundings). A window that
/// moves keeps its bits.
#[test]
fn a_window_of_one_repeated_value_has_no_spread() {
    let mut w = world();
    let volumes = [2.0, 7.0, 1.0, 8.0, 2.0, 9.0, 1.0, 6.0, 2.0, 5.0];
    // B closes at 0.1 on the days its volume is above 4 and elsewhere on the others.
    let mixed: Vec<f64> = (0..10)
        .map(|t| if volumes[t] > 4.0 { 0.1 } else { PI[t] })
        .collect();
    for t in 0..10 {
        let d = w.sessions[t];
        w.bar(A, d, Some(0.1), Some(volumes[t]), Some(1.0));
        w.bar(B, d, Some(mixed[t]), Some(volumes[t]), Some(1.0));
        w.bar(C, d, Some(PI[t]), Some(volumes[t]), Some(1.0));
    }
    for code in [A, B, C] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let flat = &["JP_1301"];
    for function in [
        "rolling_std(c.close, 3)",
        "rolling_std(c.close, 3, ddof=0)",
        "rolling_mean_abs_dev(c.close, 3)",
    ] {
        let out = run(&view, &format!("{BAR}{function}"), s[2], s[9], flat);
        assert_eq!(out[0].reasons, vec![None; 8], "{function}");
        for value in &out[0].values {
            assert_eq!(value.unwrap().to_bits(), 0.0f64.to_bits(), "{function}");
        }
    }
    let out = run(
        &view,
        &format!("{BAR}rolling_zscore(c.close, 3)"),
        s[2],
        s[9],
        flat,
    );
    assert_eq!(out[0].reasons, vec![Some("ZERO_STANDARD_DEVIATION"); 8]);
    for expression in [
        "rolling_corr(c.close, c.volume, 3)",
        "rolling_corr(c.volume, c.close, 3)",
        "rolling_beta(c.volume, c.close, 3)",
        "rolling_corr_when(c.volume > 0, c.close, c.volume, 3)",
        "rolling_beta_when(c.volume > 0, c.volume, c.close, 3)",
    ] {
        let out = run(&view, &format!("{BAR}{expression}"), s[2], s[9], flat);
        assert_eq!(
            out[0].reasons,
            vec![Some("ZERO_DENOMINATOR"); 8],
            "{expression}"
        );
    }
    // The same over the true days alone: the other days' closes move and are not read.
    for expression in [
        "rolling_corr_when(c.volume > 4, c.close, c.volume, 6)",
        "rolling_corr_when(c.volume > 4, c.volume, c.close, 6)",
        "rolling_beta_when(c.volume > 4, c.volume, c.close, 6)",
    ] {
        let out = run(
            &view,
            &format!("{BAR}{expression}"),
            s[5],
            s[9],
            &["JP_7203"],
        );
        assert_eq!(
            out[0].reasons,
            vec![Some("ZERO_DENOMINATOR"); 5],
            "{expression}"
        );
    }
}

/// The moments are taken about the window's own means, so a series that moves little about
/// a high level keeps its digits: closes of 1,000,000,000 plus 0, 1, 0, 1, 2, … have the
/// correlation and the slope of the small numbers themselves. (`mean(y·y) - mean(y)²` of
/// them is a difference of two numbers near 1e18, of which binary64 keeps nothing.)
#[test]
fn rolling_corr_and_beta_keep_their_digits_about_a_high_level() {
    let mut w = world();
    let volumes = [2.0, 7.0, 1.0, 8.0, 2.0, 9.0, 1.0, 6.0, 2.0, 5.0];
    let small = [0.0, 1.0, 0.0, 1.0, 2.0, 1.0, 3.0, 2.0, 2.0, 4.0];
    for t in 0..10 {
        let d = w.sessions[t];
        w.bar(A, d, Some(1e9 + small[t]), Some(volumes[t]), Some(1.0));
    }
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    let expected = |pick: fn((f64, f64)) -> f64, swap: bool| -> Vec<Result<f64, &str>> {
        (4..10)
            .map(|t| {
                let (x, y) = (&volumes[t - 4..=t], &small[t - 4..=t]);
                Ok(pick(if swap {
                    corr_beta(y, x)
                } else {
                    corr_beta(x, y)
                }))
            })
            .collect()
    };
    for (expression, values) in [
        (
            "rolling_beta(c.volume, c.close, 5)",
            expected(|(_, b)| b, false),
        ),
        (
            "rolling_beta(c.close, c.volume, 5)",
            expected(|(_, b)| b, true),
        ),
        (
            "rolling_corr(c.close, c.volume, 5)",
            expected(|(c, _)| c, false),
        ),
        (
            "rolling_beta_when(c.volume > 0, c.volume, c.close, 5)",
            expected(|(_, b)| b, false),
        ),
    ] {
        let out = run(&view, &format!("{BAR}{expression}"), s[4], s[9], id);
        assert_values(&out[0], &values);
    }
}

/// `rolling_corr_when` / `rolling_beta_when` are the correlation and slope of the window's
/// days where the condition is true; a window without two such days has no variance.
#[test]
fn rolling_corr_and_beta_when_read_only_the_days_the_condition_holds() {
    let mut w = world();
    let volumes = [2.0, 7.0, 1.0, 8.0, 2.0, 9.0, 1.0, 6.0, 2.0, 5.0];
    for t in 0..10 {
        let d = w.sessions[t];
        w.bar(A, d, Some(PI[t]), Some(volumes[t]), Some(1.0));
    }
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let id = &["JP_1301"];
    // The window of 6 days ending at t, the days with a volume above 4 only.
    let expected = |pick: fn((f64, f64)) -> f64| -> Vec<Result<f64, &str>> {
        (5..10)
            .map(|t| {
                let (x, y): (Vec<f64>, Vec<f64>) = (t - 5..=t)
                    .filter(|&k| volumes[k] > 4.0)
                    .map(|k| (PI[k], volumes[k]))
                    .unzip();
                Ok(pick(corr_beta(&x, &y)))
            })
            .collect()
    };
    let out = run(
        &view,
        &format!("{BAR}rolling_corr_when(c.volume > 4, c.close, c.volume, 6)"),
        s[5],
        s[9],
        id,
    );
    assert_values(&out[0], &expected(|(c, _)| c));
    let out = run(
        &view,
        &format!("{BAR}rolling_beta_when(c.volume > 4, c.close, c.volume, 6)"),
        s[5],
        s[9],
        id,
    );
    assert_values(&out[0], &expected(|(_, b)| b));
    // Always true: rolling_beta itself.
    let when = run(
        &view,
        &format!("{BAR}rolling_beta_when(c.volume > 0, c.close, c.volume, 4)"),
        s[3],
        s[9],
        id,
    );
    let plain = run(
        &view,
        &format!("{BAR}rolling_beta(c.close, c.volume, 4)"),
        s[3],
        s[9],
        id,
    );
    assert_eq!(when[0].values.len(), 7);
    for (a, b) in when[0].values.iter().zip(&plain[0].values) {
        assert!((a.unwrap() - b.unwrap()).abs() < 1e-9, "{a:?} {b:?}");
    }
    // No true day, or one: no variance.
    let out = run(
        &view,
        &format!("{BAR}rolling_beta_when(c.volume > 100, c.close, c.volume, 3)"),
        s[2],
        s[4],
        id,
    );
    assert_eq!(out[0].reasons, vec![Some("ZERO_DENOMINATOR"); 3]);
    let out = run(
        &view,
        &format!("{BAR}rolling_beta_when(c.volume > 8, c.close, c.volume, 3)"),
        s[5],
        s[5],
        id,
    );
    assert_eq!(out[0].reasons, vec![Some("ZERO_DENOMINATOR")]);
}

/// x = close, y = volume, the condition `c.turnover > 1000`: `truth[t]` of
/// `Some(true)` true, `Some(false)` false, `None` unknown. `y_missing` days
/// have no volume.
fn when_world(x: &[f64], y: &[f64], truth: &[Option<bool>], y_missing: &[usize]) -> World {
    let mut w = world();
    for t in 0..x.len() {
        let d = w.sessions[t];
        let volume = (!y_missing.contains(&t)).then_some(y[t]);
        w.bar(A, d, Some(x[t]), volume, Some(1.0));
        let turnover = truth[t].map(|b| if b { 5000.0 } else { 10.0 });
        w.turnover(A, d, turnover);
    }
    w.classify(A, Some("0050"));
    w
}

/// Deterministic values in [1, 101).
fn lcg(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            1.0 + 100.0 * ((s >> 11) as f64 / (1u64 << 53) as f64)
        })
        .collect()
}

/// The brute force over the window of the last `w` observations ending at each day of
/// `w - 1..n`: a `bad` day (missing on any of the three) is skipped.
fn when_expected(
    x: &[f64],
    y: &[f64],
    truth: &[Option<bool>],
    bad: &[usize],
    w: usize,
    pick: fn((f64, f64)) -> f64,
) -> Vec<Result<f64, &'static str>> {
    (w - 1..x.len())
        .map(|t| {
            if bad.contains(&t) {
                return Err("MISSING_VALUE");
            }
            let days: Vec<usize> = (0..=t).rev().filter(|k| !bad.contains(k)).take(w).collect();
            if days.len() < w {
                return Err("INCOMPLETE_WINDOW");
            }
            let (xs, ys): (Vec<f64>, Vec<f64>) = days
                .into_iter()
                .rev()
                .filter(|&k| truth[k] == Some(true))
                .map(|k| (x[k], y[k]))
                .unzip();
            if xs.len() < 2 {
                Err("ZERO_DENOMINATOR")
            } else {
                Ok(pick(corr_beta(&xs, &ys)))
            }
        })
        .collect()
}

#[test]
fn rolling_corr_and_beta_when_match_brute_force_on_random_values() {
    let n = 40;
    let (x, y) = (lcg(1, n), lcg(2, n));
    let draws = lcg(3, n);
    let one: Vec<Option<bool>> = (0..n).map(|t| Some(t == 7)).collect();
    let some: Vec<Option<bool>> = draws.iter().map(|v| Some(*v < 40.0)).collect();
    // Unknown on day 25 and no y on day 30 (both skipped), true on every other day.
    let gaps: Vec<Option<bool>> = (0..n).map(|t| (t != 25).then_some(true)).collect();
    let cases: [(&[Option<bool>], &[usize]); 3] = [(&one, &[]), (&some, &[]), (&gaps, &[30])];
    for (truth, y_missing) in cases {
        let world = when_world(&x, &y, truth, y_missing);
        let s = world.sessions.clone();
        let (_root, view) = world.open();
        let bad: Vec<usize> = (0..n)
            .filter(|t| truth[*t].is_none() || y_missing.contains(t))
            .collect();
        // 5 goes through the fixed window sums, 20 does not.
        for w in [5, 20] {
            for (name, pick) in [
                ("corr", (|(c, _)| c) as fn((f64, f64)) -> f64),
                ("beta", |(_, b)| b),
            ] {
                let src =
                    format!("{BAR}rolling_{name}_when(c.turnover > 1000, c.close, c.volume, {w})");
                let out = run(&view, &src, s[w - 1], s[n - 1], &["JP_1301"]);
                assert_values(&out[0], &when_expected(&x, &y, truth, &bad, w, pick));
            }
        }
    }
}

/// `rolling_rank(x, w)`: the day's percentile rank among the window's values, ties at their
/// average rank; a day without a row is skipped as by every window.
#[test]
fn rolling_rank_places_the_day_in_its_window() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    let mut gap = PI.map(Some);
    gap[6] = None;
    w.closes(B, &gap);
    for code in [A, B] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let rank_in = |window: &[f64]| {
        let newest = window[window.len() - 1];
        let below = window.iter().filter(|&&v| v < newest).count() as f64;
        let equal = window.iter().filter(|&&v| v == newest).count() as f64;
        (below + (equal + 1.0) / 2.0 - 1.0) / (window.len() - 1) as f64
    };
    let expected: Vec<Result<f64, &str>> = (3..10).map(|t| Ok(rank_in(&PI[t - 3..=t]))).collect();
    let out = run(
        &view,
        &format!("{BAR}rolling_rank(c.close, 4)"),
        s[3],
        s[9],
        &["JP_1301"],
    );
    assert_values(&out[0], &expected);
    // PI[1] == PI[3] == 1: the newest of two tied lowest of four is (1.5 - 1) / 3.
    assert!((out[0].values[0].unwrap() - 0.5 / 3.0).abs() < 1e-12);
    // Session 6 has no row: its window is skipped and session 7's reaches back past it.
    let out = run(
        &view,
        &format!("{BAR}rolling_rank(c.close, 4)"),
        s[7],
        s[7],
        &["JP_7203"],
    );
    let window = [PI[3], PI[4], PI[5], PI[7]];
    assert_values(&out[0], &[Ok(rank_in(&window))]);
}

#[test]
fn rolling_rank_matches_brute_force_on_random_values() {
    let n = 40;
    // Whole numbers 1..=11: many ties.
    let x: Vec<f64> = lcg(4, n).iter().map(|v| (v / 10.0).floor() + 1.0).collect();
    // Day 12 has no close and day 25 no row: both skipped.
    let mut w = world();
    for t in (0..n).filter(|&t| t != 25) {
        let close = (t != 12).then_some(x[t]);
        w.bar(A, w.sessions[t], close, Some(1.0), Some(1.0));
    }
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let bad = [12, 25];
    for win in [5, 20] {
        let expected: Vec<Result<f64, &str>> = (win - 1..n)
            .map(|t| {
                if bad.contains(&t) {
                    return Err("OUTSIDE_PRIMARY_MEMBERSHIP");
                }
                let days: Vec<f64> = (0..=t)
                    .rev()
                    .filter(|k| !bad.contains(k))
                    .take(win)
                    .map(|k| x[k])
                    .collect();
                if days.len() < win {
                    return Err("INCOMPLETE_WINDOW");
                }
                let newest = days[0];
                let below = days.iter().filter(|&&v| v < newest).count() as f64;
                let equal = days.iter().filter(|&&v| v == newest).count() as f64;
                Ok((below + (equal + 1.0) / 2.0 - 1.0) / (win - 1) as f64)
            })
            .collect();
        let src = format!("{BAR}rolling_rank(c.close, {win})");
        let out = run(&view, &src, s[win - 1], s[n - 1], &["JP_1301"]);
        assert_values(&out[0], &expected);
    }
}

/// -0.0 and 0.0 tie in `rolling_rank` as in `rank`: `(c.close - 3) * 0` is -0.0 below 3 and
/// 0.0 from 3 on.
#[test]
fn negative_zero_ties_with_zero_in_both_ranks() {
    let mut w = world();
    w.closes(A, &PI.map(Some));
    w.closes(B, &PI.map(|v| Some(10.0 - v)));
    for code in [A, B] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let x = "(c.close - 3) * 0";
    let out = run(
        &view,
        &format!("{BAR}rolling_rank({x}, 4)"),
        s[3],
        s[9],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(0.5); 7]);
    let out = run(
        &view,
        &format!("{BAR}rank({x})"),
        s[0],
        s[9],
        &["JP_1301", "JP_7203"],
    );
    for o in &out {
        assert_values(o, &[Ok(0.5); 10]);
    }
}

/// `weekday()` (docs/spec/dsl.md §5): the calendar's day as a market value.
#[test]
fn the_weekday_comes_from_the_calendar() {
    let mut w = world();
    let all = vec![Some(1.0); w.sessions.len()];
    w.closes(A, &all);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // 2024-01-01 is a Monday: s[3] Thursday, s[4] Friday, s[5] Monday, s[6] Tuesday.
    let out = run(
        &view,
        &format!("{BAR}weekday() * (c.close / c.close)"),
        s[3],
        s[6],
        &["JP_1301"],
    );
    assert_values(&out[0], &[Ok(4.0), Ok(5.0), Ok(1.0), Ok(2.0)]);
}

/// `week_index()` / `month_index()` (docs/spec/dsl.md §5): the calendar's week and month as
/// market values that depend on the date alone, so that a week or a month changes where the
/// calendar says, whatever the first day of the data is.
#[test]
fn the_week_and_the_month_come_from_the_date() {
    let mut w = world();
    let all = vec![Some(1.0); w.sessions.len()];
    w.closes(A, &all);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // The world's sessions are the weekdays from Monday 2024-01-01 (day 19723 of the epoch):
    // s[3] and s[4] are Thursday 2024-01-04 and Friday 2024-01-05 (week (19726 - 4) / 7 =
    // 2817), s[5] and s[6] are Monday 2024-01-08 and Tuesday 2024-01-09 (week 2818). January
    // 2024 is month (2024 - 1970) * 12 = 648; s[22] is Wednesday 2024-01-31 and s[23]
    // Thursday 2024-02-01 (month 649).
    let weeks = run(
        &view,
        &format!("{BAR}week_index() * (c.close / c.close)"),
        s[3],
        s[6],
        &["JP_1301"],
    );
    assert_values(&weeks[0], &[Ok(2817.0), Ok(2817.0), Ok(2818.0), Ok(2818.0)]);
    let months = run(
        &view,
        &format!("{BAR}month_index() * (c.close / c.close)"),
        s[22],
        s[23],
        &["JP_1301"],
    );
    assert_values(&months[0], &[Ok(648.0), Ok(649.0)]);
    // A change of the week is `week_index() != lag(week_index(), 1)`: true on the Monday only.
    let changed = run(
        &view,
        &format!("{BAR}(week_index() != lag(week_index(), 1)) & (c.close > 0)"),
        s[3],
        s[6],
        &["JP_1301"],
    );
    assert_values(&changed[0], &[Ok(0.0), Ok(0.0), Ok(1.0), Ok(0.0)]);
}

/// A calendar week's high so far is `max_since(week_index() != lag(week_index(), 1), …)`: the
/// running maximum that starts again on the first session of each week.
#[test]
fn a_weeks_high_so_far_restarts_with_each_calendar_week() {
    let mut w = world();
    let mut closes = vec![Some(1.0); w.sessions.len()];
    for (i, v) in [1.0, 2.0, 3.0, 2.0, 1.0, 5.0, 4.0, 6.0, 1.0, 1.0]
        .iter()
        .enumerate()
    {
        closes[i] = Some(*v);
    }
    w.closes(A, &closes);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // s[0]..s[4] are the first week (Monday 2024-01-01 to Friday), s[5]..s[9] the second.
    let out = run(
        &view,
        &format!("{BAR}max_since(week_index() != lag(week_index(), 1), c.adj_close, start=first)"),
        s[1],
        s[9],
        &["JP_1301"],
    );
    // The first session of the data has no week before it (`lag` is unknown), so the first
    // week's running maximum starts at its second session only when that one begins a week.
    // From s[5] on, each week restarts: 5, 5, 6, 6, 6.
    assert_eq!(out[0].values[4..], some(&[5.0, 5.0, 6.0, 6.0, 6.0])[..]);
}

#[test]
fn if_takes_the_selected_branch_and_ignores_the_other_ones_unknown() {
    let mut w = world();
    w.closes(A, &[Some(100.0), Some(110.0)]);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let day = |source: &str| run(&view, &format!("{BAR}{source}"), s[0], s[1], &["JP_1301"]);
    // `(c.close - 100) / (c.close - 100)` is 1, and unknown (a zero denominator) on the
    // first day. The first day's condition holds, so the unknown `else` is not read; the
    // second day's does not, so the `then` is not.
    let ratio = "(c.close - 100) / (c.close - 100)";
    let out = day(&format!("if(c.close < 105, 7, {ratio})"));
    assert_values(&out[0], &[Ok(7.0), Ok(1.0)]);
    // The selected branch's unknown is the result's, with its own reason.
    let out = day(&format!("if(c.close < 105, {ratio}, 7)"));
    assert_values(&out[0], &[Err("ZERO_DENOMINATOR"), Ok(7.0)]);
    // An unknown condition is unknown for its reason, whatever the branches.
    let out = day("if(c.close / (c.close - c.close) > 1, 1, 2)");
    assert_eq!(out[0].reasons, vec![Some("ZERO_DENOMINATOR"); 2]);
    // A literal takes the other branch's unit; the result is a Ratio that scales.
    let out = day("if(c.close < 105, 3, 1.5) * (c.close / c.close)");
    assert_eq!(out[0].values, some(&[3.0, 1.5]));
    // Conditions select as Conditions.
    let out = day("if(c.close < 105, c.close > 90, c.close < 90)");
    assert_eq!(out[0].values, some(&[1.0, 0.0]));
}

#[test]
fn bool_parameters_and_constant_conditions_evaluate_like_any_condition() {
    let mut w = world();
    w.closes(A, &[Some(100.0), Some(110.0), Some(90.0), Some(120.0)]);
    w.classify(A, Some("0050"));
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let check = |source: &str, expected: &[f64]| {
        let out = run(&view, source, s[0], s[3], &["JP_1301"]);
        assert_values(
            &out[0],
            &expected.iter().map(|v| Ok(*v)).collect::<Vec<_>>(),
        );
    };
    let head = |f: bool| format!("$f:{f}\n{BAR}");
    // Where the parameter is on, the condition is the data's; off, `!$f |` is always true.
    check(
        &format!("{}c.close > 105 | !$f", head(true)),
        &[0.0, 1.0, 0.0, 1.0],
    );
    check(
        &format!("{}c.close > 105 | !$f", head(false)),
        &[1.0, 1.0, 1.0, 1.0],
    );
    check(
        &format!("{}c.close > 105 & $f", head(true)),
        &[0.0, 1.0, 0.0, 1.0],
    );
    check(
        &format!("{}c.close > 105 & $f", head(false)),
        &[0.0, 0.0, 0.0, 0.0],
    );
    // `if` on the parameter alone is the chosen branch's value.
    check(
        &format!("{}if($f, c.close, c.close * 2)", head(true)),
        &[100.0, 110.0, 90.0, 120.0],
    );
    check(
        &format!("{}if($f, c.close, c.close * 2)", head(false)),
        &[200.0, 220.0, 180.0, 240.0],
    );
    // A constant comparison picks too.
    check(
        &format!("$k:2\n{BAR}if($k == 1, c.close, c.close * 2)"),
        &[200.0, 220.0, 180.0, 240.0],
    );
}

#[test]
fn a_session_nobody_traded_is_skipped_by_the_windows_over_market_and_group_values() {
    // Day 4 is a session of the calendar with no row of any instrument (an exchange that
    // stopped for the day): the averages of the day have no member.
    let mut w = world();
    let a = [1.0, 2.0, 4.0, 3.0, 0.0, 5.0, 9.0, 8.0, 12.0, 10.0];
    let b = [2.0, 3.0, 4.0, 6.0, 0.0, 9.0, 8.0, 11.0, 12.0, 15.0];
    let traded =
        |v: &[f64; 10]| -> Vec<Option<f64>> { (0..10).map(|t| (t != 4).then_some(v[t])).collect() };
    w.closes(A, &traded(&a));
    w.closes(B, &traded(&b));
    for code in [A, B] {
        w.classify(code, Some("0050"));
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let source = "input primary c: equity_bar\ninput s: sector33\n";
    let id = &["JP_1301"];
    let days: Vec<usize> = (0..10).filter(|t| *t != 4).collect();
    let mean_of = |t: usize| (a[t] + b[t]) / 2.0;
    let empty = "EMPTY_AVERAGE_MEMBERSHIP";
    // The instrument has no row that day either, so its own output says so.
    let outside = "OUTSIDE_PRIMARY_MEMBERSHIP";

    // The day itself has no average; the days after it are read as before it.
    let out = run(
        &view,
        &format!("{source}0 * c.close + rolling_mean(group_mean(c.close, s), 3)"),
        s[4],
        s[9],
        id,
    );
    let mut expected = vec![Err(outside)];
    for at in 4..9 {
        let window = &days[at - 2..=at];
        expected.push(Ok(window.iter().map(|t| mean_of(*t)).sum::<f64>() / 3.0));
    }
    assert_values(&out[0], &expected);

    let out = run(
        &view,
        &format!("{source}rolling_beta(c.close, group_mean(c.close, s), 3)"),
        s[4],
        s[9],
        id,
    );
    let mut expected = vec![Err(outside)];
    for at in 4..9 {
        let window = &days[at - 2..=at];
        let x: Vec<f64> = window.iter().map(|t| a[*t]).collect();
        let y: Vec<f64> = window.iter().map(|t| mean_of(*t)).collect();
        expected.push(Ok(corr_beta(&x, &y).1));
    }
    assert_values(&out[0], &expected);

    // A market value alone: the same.
    let out = market(
        &view,
        &format!("{BAR}rolling_mean(mean(c.close), 3)"),
        s[4],
        s[6],
    );
    assert_eq!(out.reasons, vec![Some(empty), None, None]);
    assert!(close_to(
        out.values[1],
        (mean_of(2) + mean_of(3) + mean_of(5)) / 3.0
    ));
}
