//! The lines a chart lays over its bars, each as an expression over the bars
//! (`input primary m: fx_bar`): the one place a line's definition is written, so that the line
//! on the chart and the same line in a Strategy or a query are the same expression
//! (docs/spec/dsl.md, 「チャートの線の式」). The screen still works its lines out itself
//! (`frontend/src/indicators.ts`); `tests/chart_lines.rs` and
//! `frontend/src/indicators.same.test.ts` hold the two to the same numbers.

/// One line of an indicator: its name within the indicator, and its expression.
#[derive(Clone, PartialEq, Debug)]
pub struct ChartLine {
    pub key: &'static str,
    pub expression: String,
}

/// The indicators that have expressions, by the names the screen keeps them under
/// (`INDICATORS` of `frontend/src/indicators.ts`), each with the number of its parameters,
/// in the screen's order.
pub const CHART_INDICATORS: [(&str, usize); 17] = [
    ("sma", 1),
    ("sma2", 1),
    ("ema", 1),
    ("wma", 1),
    ("bb", 4),
    ("env", 2),
    ("kc", 2),
    ("dc", 1),
    ("ichimoku", 3),
    ("macd", 3),
    ("rsi", 1),
    ("stoch", 3),
    ("wr", 1),
    ("cci", 1),
    ("roc", 1),
    ("atr", 1),
    ("adx", 1),
];

/// The true range: the bar's range, or the gap from the close before where that is wider.
/// The series' first bar has no close before it, so no true range (Wilder's own start; the
/// screen's ATR and Keltner count that bar's own range, a difference that fades bar by bar
/// at 1 − 1/n).
const RANGE_FROM_BEFORE: &str =
    "max(m.high - m.low, max(abs(m.high - lag(m.close, 1)), abs(m.low - lag(m.close, 1))))";

/// The lines of indicator `id` with the parameters `p` (in the screen's order), or `None`
/// for a name without expressions or parameters that are not as many or not numbers a
/// window can be (a count is a whole number of 1 or more).
pub fn chart_lines(id: &str, p: &[f64]) -> Option<Vec<ChartLine>> {
    let (_, takes) = CHART_INDICATORS.iter().find(|(name, _)| *name == id)?;
    if p.len() != *takes || p.iter().any(|v| !v.is_finite()) {
        return None;
    }
    // A count of bars: every parameter but the widths of the bands.
    let count = |i: usize| -> Option<u32> {
        let v = p[i];
        ((1.0..=100_000.0).contains(&v) && v.fract() == 0.0).then_some(v as u32)
    };
    let line = |key: &'static str, expression: String| ChartLine { key, expression };
    let range = RANGE_FROM_BEFORE;
    let highest = |n: u32| format!("rolling_max(m.high, {n})");
    let lowest = |n: u32| format!("rolling_min(m.low, {n})");
    let middle = |n: u32| format!("({} + {}) / 2", highest(n), lowest(n));
    Some(match id {
        "sma" | "sma2" => vec![line("sma", format!("rolling_mean(m.close, {})", count(0)?))],
        "ema" => vec![line(
            "ema",
            format!("ema(m.close, {}, start=first)", count(0)?),
        )],
        "wma" => vec![line("wma", format!("wma(m.close, {})", count(0)?))],
        "bb" => {
            let (n, k) = (count(0)?, p[1]);
            if n < 2 || p[2] < 0.0 || p[3] < 0.0 {
                return None;
            }
            let mean = format!("rolling_mean(m.close, {n})");
            // The deviation over the n values themselves (divided by n): the function's is
            // the sample's (by n − 1).
            let deviation = format!("sqrt({} / {n}) * rolling_std(m.close, {n})", n - 1);
            let mut lines = vec![
                line("middle", mean.clone()),
                line("upper", format!("{mean} + {k} * {deviation}")),
                line("lower", format!("{mean} - {k} * {deviation}")),
            ];
            // Up to two more widths, the narrower first: 0 is none, and one that is the
            // band's own or the other's again is not a line of its own.
            let mut more: Vec<f64> = p[2..]
                .iter()
                .copied()
                .filter(|x| *x > 0.0 && *x != k)
                .collect();
            more.sort_by(f64::total_cmp);
            more.dedup();
            let keys = [("upper2", "lower2"), ("upper3", "lower3")];
            for (x, (upper, lower)) in more.into_iter().zip(keys) {
                lines.push(line(upper, format!("{mean} + {x} * {deviation}")));
                lines.push(line(lower, format!("{mean} - {x} * {deviation}")));
            }
            lines
        }
        "env" => {
            let (n, pct) = (count(0)?, p[1]);
            let mean = format!("rolling_mean(m.close, {n})");
            vec![
                line("upper", format!("{mean} * (1 + {pct} / 100)")),
                line("lower", format!("{mean} * (1 - {pct} / 100)")),
            ]
        }
        "kc" => {
            let (n, k) = (count(0)?, p[1]);
            let mean = format!("ema(m.close, {n}, start=first)");
            let width = format!("{k} * wilder_mean({range}, {n}, start=first)");
            vec![
                line("middle", mean.clone()),
                line("upper", format!("{mean} + {width}")),
                line("lower", format!("{mean} - {width}")),
            ]
        }
        "dc" => {
            let n = count(0)?;
            vec![line("upper", highest(n)), line("lower", lowest(n))]
        }
        "ichimoku" => {
            let (t, k, s) = (count(0)?, count(1)?, count(2)?);
            // Where each is worked out: the chart draws the leading spans k − 1 bars later
            // and the lagging span k − 1 bars earlier.
            vec![
                line("tenkan", middle(t)),
                line("kijun", middle(k)),
                line("senkou1", format!("({} + {}) / 2", middle(t), middle(k))),
                line("senkou2", middle(s)),
                line("chikou", "m.close".to_string()),
            ]
        }
        "macd" => {
            let (fast, slow, signal) = (count(0)?, count(1)?, count(2)?);
            let macd =
                format!("ema(m.close, {fast}, start=first) - ema(m.close, {slow}, start=first)");
            let of_signal = format!("ema({macd}, {signal}, start=first)");
            vec![
                line("histogram", format!("{macd} - {of_signal}")),
                line("macd", macd),
                line("signal", of_signal),
            ]
        }
        "rsi" => {
            let n = count(0)?;
            let up = format!("wilder_mean(max(difference(m.close, 1), 0), {n}, start=first)");
            let down = format!("wilder_mean(max(-difference(m.close, 1), 0), {n}, start=first)");
            vec![line(
                "rsi",
                format!(
                    "if({down} == 0, if({up} == 0, 50.0, 100.0), 100 - 100 / (1 + {up} / {down}))"
                ),
            )]
        }
        "stoch" => {
            let (n, k, d) = (count(0)?, count(1)?, count(2)?);
            let (hi, lo) = (highest(n), lowest(n));
            let fast = format!("if({hi} == {lo}, 50, 100 * (m.close - {lo}) / ({hi} - {lo}))");
            let slow = format!("rolling_mean({fast}, {k})");
            vec![
                line("k", slow.clone()),
                line("d", format!("rolling_mean({slow}, {d})")),
            ]
        }
        "wr" => {
            let n = count(0)?;
            let (hi, lo) = (highest(n), lowest(n));
            vec![line(
                "wr",
                format!("if({hi} == {lo}, -50, -100 * ({hi} - m.close) / ({hi} - {lo}))"),
            )]
        }
        "cci" => {
            let n = count(0)?;
            let typical = "(m.high + m.low + m.close) / 3";
            let away = format!("rolling_mean_abs_dev({typical}, {n})");
            vec![line(
                "cci",
                format!(
                    "if({away} == 0, 0, ({typical} - rolling_mean({typical}, {n})) / (0.015 * {away}))"
                ),
            )]
        }
        "roc" => vec![line(
            "roc",
            format!("100 * pct_change(m.close, {})", count(0)?),
        )],
        "atr" => vec![line(
            "atr",
            format!("wilder_mean({range}, {}, start=first)", count(0)?),
        )],
        "adx" => {
            let n = count(0)?;
            let (up, down) = ("difference(m.high, 1)", "-difference(m.low, 1)");
            let wilder = |x: String| format!("wilder_mean({x}, {n}, start=first)");
            let rises = wilder(format!("if({up} > {down} & {up} > 0, {up}, 0 * {up})"));
            let falls = wilder(format!(
                "if({down} > {up} & {down} > 0, {down}, 0 * {down})"
            ));
            let range = wilder(range.to_string());
            let plus = format!("if({range} == 0, 0, 100 * {rises} / {range})");
            let minus = format!("if({range} == 0, 0, 100 * {falls} / {range})");
            let moved = format!(
                "if({plus} + {minus} == 0, 0, 100 * abs({plus} - {minus}) / ({plus} + {minus}))"
            );
            vec![
                line("adx", wilder(moved)),
                line("plus", plus),
                line("minus", minus),
            ]
        }
        _ => return None,
    })
}
