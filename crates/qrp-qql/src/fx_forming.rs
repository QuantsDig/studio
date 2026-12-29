//! The cells of expressions at every minute of a longer frame's bar that is still being made
//! (docs/spec/qql.md 2.11e, known-limits R61): at a minute, the last bar of the frame is the
//! minutes of it from its beginning to that minute, the bars before it are the ones that
//! ended. No minute after the one read is looked at, so a cell is what could be told then.
//!
//! The same expressions over the same bars are worked out by [`qrp_dsl::evaluate_frames_carried`]
//! (what reads every bar since a start goes on from the state the bar before gave; the bar in
//! the making is the one bar worked out again at each minute), so the cell at the last minute
//! of a bar is, bit for bit, the cell of that bar worked out when it has ended.

use qrp_data::{FxBars, FxBarsRef, View};
use qrp_dsl::{BarColumn, BarProgram, Carried, FrameBars};

use crate::QqlError;
use crate::fx::{Span, invalid};
use crate::fx_search::calendar;

/// The most bytes the states of the functions that read every bar since a start may take
/// (the cells of the bars before the one in the making, 9 bytes a bar and input). What does
/// not fit is worked out from the first bar at every minute, which is slow but the same.
const KEPT_BYTES: usize = 256 << 20;

/// The cells at the minutes of `minutes` of the period of `span` (from the first minute of
/// the bar that holds its first minute, and not before the first bar of `primary`): the
/// index of the first minute and the index after the last, and a column of `programs` for
/// each, of one cell a minute. `primary` are the bars of `span`'s frame the minutes are made into; `minutes`
/// are the one-minute bars of the same pair, in time order.
///
/// Only expressions that read the primary frame alone are given (another frame or pair
/// would need its bar that has ended by that minute, which is not told here).
pub(crate) fn evaluate_forming(
    view: &View,
    span: &Span,
    primary: &FxBars,
    minutes: FxBarsRef<'_>,
    programs: &[&BarProgram],
) -> Result<(usize, usize, Vec<BarColumn>), QqlError> {
    if programs
        .iter()
        .any(|program| !program.frames().is_empty() || !program.pairs().is_empty())
    {
        return Err(invalid(
            "intrabar（足の途中で判断する）では、別の足や別のペアを読む式はまだ使えません（その足が終わった時刻を、作りかけの足の分ごとにそろえる所が決まっていません）",
        ));
    }
    let calendar = calendar(view, span, programs)?;
    let bars = primary.open_times.len();
    let times = minutes.open_times;
    // The minutes worked out: those of the period, from the first minute of the bar that
    // holds the period's first minute (what is not of the period is not told), and not
    // before the first bar.
    let first_bar = primary.open_times.first().copied().unwrap_or(i64::MAX);
    let skip = times.partition_point(|t| *t < span.from.max(first_bar));
    let end = times.partition_point(|t| *t < span.to).max(skip);
    let start_bar = if skip < end {
        primary.open_times.partition_point(|b| *b <= times[skip]) - 1
    } else {
        bars
    };
    let begin = if start_bar < bars {
        times.partition_point(|t| *t < primary.open_times[start_bar])
    } else {
        end
    };
    let mut columns: Vec<BarColumn> = programs
        .iter()
        .map(|_| BarColumn {
            values: Vec::with_capacity(end - begin),
            reasons: Vec::with_capacity(end - begin),
        })
        .collect();
    // The bars worked on: the bars that ended, and the one in the making written over.
    let mut work = primary.clone();
    let mut carried = Carried::new(KEPT_BYTES);
    let back = qrp_dsl::bars_read_back(programs);
    if back.is_none() {
        // What reads every bar since a start goes on from the bars before the period, each
        // as it ended.
        for bar in 0..start_bar {
            let seen = FxBarsRef {
                open_times: &work.open_times[..=bar],
                bid: [0, 1, 2, 3].map(|v| &work.bid[v][..=bar]),
                ask: [0, 1, 2, 3].map(|v| &work.ask[v][..=bar]),
                minutes: &work.minutes[..=bar],
            };
            qrp_dsl::evaluate_frames_carried(
                programs,
                FrameBars {
                    pair: None,
                    frame: span.frame,
                    bars: seen,
                },
                &[],
                &calendar,
                bar,
                &mut carried,
            )
            .map_err(QqlError::from_eval)?;
        }
    }
    let mut bar = start_bar.min(bars.saturating_sub(1));
    // What the bar in the making is made of so far: BID and ASK open, high, low, close.
    let mut made = [[0.0f64; 4]; 2];
    let mut count = 0u32;
    for t in begin..end {
        let time = times[t];
        let mut began = count == 0;
        while bar + 1 < bars && time >= primary.open_times[bar + 1] {
            bar += 1;
            began = true;
        }
        if began {
            count = 0;
        }
        for (side, from) in [&minutes.bid, &minutes.ask].into_iter().enumerate() {
            let [open, high, low, close] = [0, 1, 2, 3].map(|v| from[v][t]);
            if count == 0 {
                made[side] = [open, high, low, close];
            } else {
                made[side][1] = made[side][1].max(high);
                made[side][2] = made[side][2].min(low);
                made[side][3] = close;
            }
        }
        count += 1;
        for (v, (bid, ask)) in made[0].iter().zip(&made[1]).enumerate() {
            work.bid[v][bar] = *bid;
            work.ask[v][bar] = *ask;
        }
        work.minutes[bar] = count;
        let seen = FxBarsRef {
            open_times: &work.open_times[..=bar],
            bid: [0, 1, 2, 3].map(|v| &work.bid[v][..=bar]),
            ask: [0, 1, 2, 3].map(|v| &work.ask[v][..=bar]),
            minutes: &work.minutes[..=bar],
        };
        // Expressions that read only the last bars are told from those bars alone (the cost
        // of a minute does not grow with the series); the others go on from the state the
        // bars before the one in the making gave.
        let told = match back {
            Some(back) if bar > back + 1 => {
                let first = bar - back - 1;
                let window = FxBarsRef {
                    open_times: &seen.open_times[first..],
                    bid: seen.bid.map(|c| &c[first..]),
                    ask: seen.ask.map(|c| &c[first..]),
                    minutes: &seen.minutes[first..],
                };
                qrp_dsl::evaluate_frames_window(
                    programs,
                    FrameBars {
                        pair: None,
                        frame: span.frame,
                        bars: window,
                    },
                    &calendar,
                    back + 1,
                )
                .map_err(QqlError::from_eval)?
            }
            _ => None,
        };
        let cells = match told {
            Some(cells) => cells,
            None => qrp_dsl::evaluate_frames_carried(
                programs,
                FrameBars {
                    pair: None,
                    frame: span.frame,
                    bars: seen,
                },
                &[],
                &calendar,
                bar,
                &mut carried,
            )
            .map_err(QqlError::from_eval)?,
        };
        for (column, cell) in columns.iter_mut().zip(cells) {
            column.values.push(cell.values[0]);
            column.reasons.push(cell.reasons[0]);
        }
    }
    Ok((begin, end, columns))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx_search::{evaluate, program};
    use qrp_data::{DataPlane, FX_MINUTE_MICROS, FxBar, FxFrame};
    use qrp_dsl::evaluate_frames;

    const MINUTES: i64 = 1_500;

    fn world() -> (tempfile::TempDir, View, Span) {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let first = (19_800 * 1440 + 21 * 60) * FX_MINUTE_MICROS;
        let level = |m: i64| 150.0 + (m as f64 / 97.0).sin() * 0.6 + (m as f64 / 13.0).cos() * 0.05;
        let bars: Vec<FxBar> = (0..MINUTES)
            .map(|m| {
                let (open, close) = (level(m), level(m + 1));
                let (high, low) = (
                    open.max(close) + 0.003 + (m % 7) as f64 * 0.0004,
                    open.min(close) - 0.003 - (m % 5) as f64 * 0.0004,
                );
                FxBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    bid: [open, high, low, close],
                    ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
                }
            })
            .collect();
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        let span = Span {
            source: crate::fx::Source::Gmo,
            pair: "USD_JPY",
            frame: FxFrame::M15,
            from: i64::MIN,
            to: i64::MAX,
            day_start: 21 * 60 * FX_MINUTE_MICROS,
            day_start_jst: 6 * 60,
        };
        (root, view, span)
    }

    fn bits(column: &BarColumn) -> Vec<u64> {
        column.values.iter().map(|v| v.to_bits()).collect()
    }

    const TEXTS: [&str; 7] = [
        "rolling_mean(m.close, 5) > rolling_mean(m.close, 12)",
        "(rolling_max(m.high, 8) - rolling_min(m.low, 8)) / m.close",
        "m.close > ema(m.close, 6, start=first)",
        "wilder_mean(m.high - m.low, 5, start=first)",
        "swing_price(m.high, m.low, 2, 1)",
        "max_since(m.close > lag(m.close, 1), m.high, start=first)",
        "if(m.minutes > 7, m.spread, m.high - lag(m.low, 2)) + m.spread * m.minutes",
    ];

    /// What a bar in the making is at a minute, worked out from the minutes alone.
    fn made(minutes: FxBarsRef<'_>, from: usize, to: usize) -> ([f64; 4], [f64; 4]) {
        let side = |of: &[&[f64]; 4]| {
            let high = (from..=to).map(|i| of[1][i]).fold(f64::MIN, f64::max);
            let low = (from..=to).map(|i| of[2][i]).fold(f64::MAX, f64::min);
            [of[0][from], high, low, of[3][to]]
        };
        (side(&minutes.bid), side(&minutes.ask))
    }

    /// The cell at a minute is the last cell of the same expressions worked out from scratch
    /// over the bars that ended and the bar in the making, and at the last minute of a bar it
    /// is the cell of the bar that has ended, bit for bit.
    #[test]
    fn a_bar_in_the_making_gives_the_cells_the_bars_so_far_would() {
        let (_root, view, span) = world();
        let primary = view.fx_bars("USD_JPY", FxFrame::M15, i64::MIN, i64::MAX, span.day_start);
        let one = view.fx_bars("USD_JPY", FxFrame::M1, i64::MIN, i64::MAX, span.day_start);
        let list: Vec<BarProgram> = TEXTS
            .iter()
            .map(|text| program("where", text, None).unwrap().0)
            .collect();
        let programs: Vec<&BarProgram> = list.iter().collect();
        let (skip, end, forming) =
            evaluate_forming(&view, &span, &primary, one.as_ref(), &programs).unwrap();
        assert_eq!(end, one.open_times.len());
        let ended = evaluate(&view, &span, primary.as_ref(), &[], &programs).unwrap();
        assert_eq!(forming[0].values.len(), one.open_times.len() - skip);
        // Which bar each minute is of, and the first minute of each bar.
        let bar_of = |t: usize| {
            primary
                .open_times
                .partition_point(|b| *b <= one.open_times[t])
                - 1
        };
        let mut last_of = vec![0usize; primary.open_times.len()];
        for t in skip..one.open_times.len() {
            last_of[bar_of(t)] = t;
        }
        // The cell of a bar that has ended, at the minute that ends it.
        for (b, t) in last_of.iter().enumerate().filter(|(_, t)| **t >= skip) {
            for (k, (cells, whole)) in forming.iter().zip(&ended).enumerate() {
                let (got, want) = (cells.values[t - skip], whole.values[b]);
                assert!(
                    got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                    "expression {k}, bar {b}: {got} != {want}"
                );
                assert_eq!(cells.reasons[t - skip], whole.reasons[b], "{k} {b}");
            }
        }
        // At other minutes: the bars that ended and the one made so far, from scratch.
        let mut checked = 0;
        for t in (skip..one.open_times.len()).step_by(7) {
            let b = bar_of(t);
            let mut work = primary.clone();
            let start = (skip..=t).find(|i| bar_of(*i) == b).unwrap();
            let (bid, ask) = made(one.as_ref(), start, t);
            for v in 0..4 {
                work.bid[v][b] = bid[v];
                work.ask[v][b] = ask[v];
            }
            work.minutes[b] = (t - start + 1) as u32;
            let seen = FxBarsRef {
                open_times: &work.open_times[..=b],
                bid: [0, 1, 2, 3].map(|v| &work.bid[v][..=b]),
                ask: [0, 1, 2, 3].map(|v| &work.ask[v][..=b]),
                minutes: &work.minutes[..=b],
            };
            let calendar = calendar(&view, &span, &programs).unwrap();
            let scratch = evaluate_frames(
                &programs,
                FrameBars {
                    pair: None,
                    frame: span.frame,
                    bars: seen,
                },
                &[],
                &calendar,
            )
            .unwrap();
            for (k, (cells, fresh)) in forming.iter().zip(&scratch).enumerate() {
                let (got, want) = (cells.values[t - skip], fresh.values[b]);
                assert!(
                    got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                    "expression {k}, minute {t}: {got} != {want}"
                );
                assert_eq!(cells.reasons[t - skip], fresh.reasons[b], "{k} {t}");
            }
            checked += 1;
        }
        assert!(checked > 100, "{checked}");
        // Not all unknown, and a bar in the making is not the bar that ended: the cell moves
        // from minute to minute within a bar (its high, low and close do).
        for (k, cells) in forming.iter().enumerate() {
            let known = cells.values.iter().filter(|v| v.is_finite()).count();
            assert!(
                known > cells.values.len() / 2,
                "expression {k}: {known} known"
            );
        }
        let moving = forming[1]
            .values
            .windows(2)
            .zip((skip + 1..).map(bar_of))
            .zip((skip..).map(bar_of))
            .filter(|((w, after), before)| after == before && w[0] != w[1])
            .count();
        assert!(moving > 100, "{moving}");
        let _ = bits;
    }

    /// The minutes of a period are told what they are told when the whole is: the period only
    /// leaves out the minutes that are not asked for.
    #[test]
    fn a_period_gives_the_cells_of_its_minutes_as_the_whole_does() {
        let (_root, view, span) = world();
        let primary = view.fx_bars("USD_JPY", FxFrame::M15, i64::MIN, i64::MAX, span.day_start);
        let one = view.fx_bars("USD_JPY", FxFrame::M1, i64::MIN, i64::MAX, span.day_start);
        let list: Vec<BarProgram> = TEXTS
            .iter()
            .map(|text| program("where", text, None).unwrap().0)
            .collect();
        let programs: Vec<&BarProgram> = list.iter().collect();
        let (whole_from, _, whole) =
            evaluate_forming(&view, &span, &primary, one.as_ref(), &programs).unwrap();
        let narrow = Span {
            from: one.open_times[400] + 1,
            to: one.open_times[1_100],
            ..span
        };
        let (from, to, cells) =
            evaluate_forming(&view, &narrow, &primary, one.as_ref(), &programs).unwrap();
        // Begins at the first minute of the bar that holds the period's first minute.
        assert!(from <= 401 && 401 - from < 15, "{from}");
        assert_eq!(to, 1_100);
        assert_eq!(cells[0].values.len(), to - from);
        for (k, (part, all)) in cells.iter().zip(&whole).enumerate() {
            for t in from..to {
                let (got, want) = (part.values[t - from], all.values[t - whole_from]);
                assert!(
                    got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                    "expression {k}, minute {t}: {got} != {want}"
                );
                assert_eq!(
                    part.reasons[t - from],
                    all.reasons[t - whole_from],
                    "{k} {t}"
                );
            }
        }
        // A period with no minute gives nothing.
        let none = Span {
            from: i64::MAX - 1,
            to: i64::MAX,
            ..span
        };
        let (a, b, cells) =
            evaluate_forming(&view, &none, &primary, one.as_ref(), &programs).unwrap();
        assert_eq!(a, b);
        assert!(cells[0].values.is_empty());
    }

    /// An expression that reads another frame is refused.
    #[test]
    fn an_expression_that_reads_another_frame_is_refused() {
        let (_root, view, span) = world();
        let primary = view.fx_bars("USD_JPY", FxFrame::M15, i64::MIN, i64::MAX, span.day_start);
        let one = view.fx_bars("USD_JPY", FxFrame::M1, i64::MIN, i64::MAX, span.day_start);
        let reads = program("where", "m.close > h1.close", None).unwrap().0;
        let error = evaluate_forming(&view, &span, &primary, one.as_ref(), &[&reads])
            .err()
            .unwrap();
        assert!(error.message.contains("intrabar"), "{}", error.message);
    }
}
