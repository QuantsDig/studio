//! The screen's view of the crypto assets (docs/spec/qql.md §2.9a): what is held of each
//! symbol, and the bars of one over a span, in the shape of the currency pairs' view
//! ([`crate::fx_view`]) so that one chart draws both. The source states the prices of the
//! trades and no BID or ASK: both sides of a bar are its trade prices. Read only. The values
//! are kept as the currency minutes are: what came through this machine reads them (its own screen, the proxy of `public-origin`); a LAN peer and the remote entry's port do not.

use std::path::Path;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use qrp_data::{CRYPTO_SYMBOLS, FxFrame, Market, View};
use serde_json::{Value, json};

use crate::features::{self, Previews};
use crate::fx_view::MAX_BARS;
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The start of a trading day (06:00 JST, as the currency view's): the day bars' boundary.
const DAY_START: i64 = 21 * 3_600_000_000;
const MICROS_PER_MS: i64 = 1_000;
const DAY_MICROS: i64 = 86_400_000_000;

pub fn route(
    data_root: &Path,
    previews: &Previews,
    follow: Option<&crate::fx_follow::Settings>,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        // The Strategies bound to the symbols and their calls (crypto_watch.rs): nothing is ordered.
        ("GET", ["watch"]) => crate::crypto_watch::list(data_root),
        ("PUT", ["watch", symbol, id]) => crate::crypto_watch::put(
            data_root,
            previews,
            (symbol, id),
            body,
            crate::clock::now_millis() as i64,
        ),
        ("GET", ["symbols"]) => symbols(data_root, previews, follow),
        ("GET", ["live", symbol]) => live(
            data_root,
            previews,
            symbol,
            None,
            crate::clock::now_millis() as i64,
        ),
        // The minutes before one trade's time: what a screen that has the trades from there on adds to.
        ("GET", ["live", symbol, before]) => match before.parse::<i64>() {
            Ok(before) if before.unsigned_abs() < 1 << 50 => live(
                data_root,
                previews,
                symbol,
                Some(before),
                crate::clock::now_millis() as i64,
            ),
            _ => Err(Response::error(
                400,
                "INVALID_RANGE",
                "before は UTC のミリ秒（整数）です",
            )),
        },
        ("GET", ["bars", symbol, frame, from, to]) => {
            bars(data_root, previews, symbol, frame, from, to)
        }
        // The bars of seconds made from the trades written down (tick_bars.rs).
        ("GET", ["ticks", rest @ ..]) => {
            return crate::tick_bars::route(
                crate::tick_bars::Source::Crypto,
                data_root,
                previews,
                method,
                rest,
            );
        }
        _ => return None,
    })
}

/// `GET /api/crypto/symbols`: every symbol of the table, in its order, with what is held of
/// it (the first and the last minute, how many minutes, the day bars they begin in), the last
/// minute and its close, and the close of the day before the last (times are UTC
/// milliseconds; a symbol with no bar has `held: null`), and `follow` (fx_follow.rs
/// `status_of`: `{on, provider, every, last}`; `on: false` is the fetch of its minute bars
/// being off, the reason a last bar stays old). `closed_windows`: the hours the
/// market is expected to be closed in every week.
fn symbols(
    data_root: &Path,
    previews: &Previews,
    follow: Option<&crate::fx_follow::Settings>,
) -> Answer {
    let started = Instant::now();
    // The view is opened in the job's turn (see `features::Previews::run`), not before it.
    let rows = previews.run_read(
        Priority::Interactive,
        Weight::Light,
        |job| -> Result<Vec<Value>, Response> {
            let view = features::open_view(data_root)?;
            let rows: Vec<Value> = CRYPTO_SYMBOLS
                .iter()
                .map(|symbol| {
                    let mut row = symbol_row(&view, symbol);
                    // Whether the minute bars of the symbol are being taken in, said with its last
                    // one (null where the Service has no such setting).
                    row["follow"] = follow.map_or(Value::Null, |f| f.status_of(symbol));
                    row
                })
                .collect();
            crate::fx_view::fx_log(
                data_root,
                features::job_line(
                    "crypto_symbols",
                    started,
                    "OK",
                    job,
                    json!({
                        "symbols": rows.len(),
                        "held": rows.iter().filter(|r| !r["held"].is_null()).count(),
                    }),
                ),
            );
            Ok(rows)
        },
    )?;
    let (first, length) = Market::Crypto.closed_weekly();
    Ok(Response::json(
        200,
        &json!({
            "pairs": rows,
            "max_bars": MAX_BARS,
            "closed_windows": [{
                "first": first, "every_ms": 7 * 24 * 3_600_000_i64, "length_ms": length,
                "expected": true,
            }],
            "elapsed_ms": started.elapsed().as_millis() as u64,
        }),
    ))
}

fn symbol_row(view: &View, symbol: &str) -> Value {
    let Some((first, last, minutes)) = view.crypto_held(symbol) else {
        return json!({"pair": symbol, "pip_size": 1.0, "held": null});
    };
    let day_of = |t: i64| FxFrame::D1.bar_of(t, DAY_START);
    let last_day = day_of(last);
    // The last two day bars that have a minute: the last day's, and one before it within a week.
    let days = view
        .crypto_bars(
            symbol,
            FxFrame::D1,
            (last_day - 7 * DAY_MICROS, i64::MAX),
            DAY_START,
            0.0,
        )
        .0;
    let n = days.len();
    let close = |k: usize| json!({"t": days.open_times[k] / MICROS_PER_MS, "bid": days.bid[3][k], "ask": days.ask[3][k]});
    let last_minute = (n > 0).then(
        || json!({"t": last / MICROS_PER_MS, "bid": days.bid[3][n - 1], "ask": days.ask[3][n - 1]}),
    );
    json!({
        "pair": symbol,
        "pip_size": 1.0,
        "held": {
            "first": first / MICROS_PER_MS, "last": last / MICROS_PER_MS, "minutes": minutes,
            "first_day": day_of(first) / MICROS_PER_MS, "last_day": last_day / MICROS_PER_MS,
        },
        "last": last_minute,
        "previous_close": (n >= 2).then(|| close(n - 2)),
        "live_to": null,
    })
}

/// `GET /api/crypto/bars/<symbol>/<frame>/<from>/<to>`: the bars of `frame` that begin in
/// `from`..`to` (UTC milliseconds, `to` excluded), as the currency view's columns (`t`, the
/// BID and the ASK open/high/low/close, both the trade prices, and `minutes`), with `volume`
/// (the amount traded in each bar) and `untraded` (true for a bar nothing traded in). Over
/// [`MAX_BARS`] the newest are kept and `truncated` is true.
fn bars(
    data_root: &Path,
    previews: &Previews,
    symbol: &str,
    frame: &str,
    from: &str,
    to: &str,
) -> Answer {
    let symbol = symbol_of(symbol)?;
    let frame = FxFrame::from_name(frame).ok_or_else(|| {
        let names: Vec<&str> = FxFrame::ALL.iter().map(|f| f.name()).collect();
        Response::error(
            400,
            "INVALID_FRAME",
            &format!("frame は {} のどれかです", names.join("、")),
        )
    })?;
    let (from, to) = range_of(from, to)?;
    let started = Instant::now();
    let response = previews.run_read(Priority::Interactive, Weight::Light, |job| -> Answer {
        let view = features::open_view(data_root)?;
        let (read, volumes) = view.crypto_bars(
            symbol,
            frame,
            (from * MICROS_PER_MS, to * MICROS_PER_MS),
            DAY_START,
            0.0,
        );
        let n = read.len();
        let skip = n.saturating_sub(MAX_BARS);
        let column = |values: &[f64]| values[skip..].to_vec();
        let prices = [
            column(&read.bid[0]),
            column(&read.bid[1]),
            column(&read.bid[2]),
            column(&read.bid[3]),
        ];
        let response = Response::json(
            200,
            &json!({
                "pair": symbol,
                "frame": frame.name(),
                "pip_size": 1.0,
                "t": read.open_times[skip..].iter().map(|t| t / MICROS_PER_MS).collect::<Vec<_>>(),
                "bid": prices,
                "ask": prices,
                "minutes": read.minutes[skip..].to_vec(),
                "volume": column(&volumes),
                "untraded": volumes[skip..].iter().map(|v| *v == 0.0).collect::<Vec<_>>(),
                "total": n,
                "truncated": skip > 0,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            }),
        );
        // Counts and times only: no price is logged.
        crate::fx_view::fx_log(
            data_root,
            features::job_line(
                "crypto_bars_view",
                started,
                "OK",
                job,
                json!({
                    "symbol": symbol, "frame": frame.name(), "from": from, "to": to,
                    "bars": n, "sent": n.min(MAX_BARS), "truncated": skip > 0,
                    "minutes": read.minutes.iter().map(|m| u64::from(*m)).sum::<u64>(),
                    "bytes": response.body.len(),
                }),
            ),
        );
        Ok(response)
    })?;
    Ok(response)
}

/// How far back the minutes made of the trades written down reach at most (ms): a day. Past the
/// last minute held, a longer stretch (the taking in stopped for days) is shown from here on.
pub(crate) const LIVE_WINDOW_MS: i64 = 24 * 3_600_000;
const MINUTE_MS: i64 = 60_000;

/// `GET /api/crypto/live/<symbol>`: the minutes after the last minute bar held, made of the trades
/// written down at this machine, in the shape of `GET /api/fx/live/<pair>` (`current`: the
/// minute being made, `bars`: the finished ones, `last`, `as_of`), so that the chart draws them as
/// it draws the currency pairs' live minutes. They are not the exchange's bars: a minute of
/// no trade is not made (nothing is filled forward); a trade lost with a reconnect or the Service
/// stopped is missing, and a trade the venue sent again after a reconnect is in twice, and a
/// lack cannot be told from a quiet minute, so every minute is told `gap: true` (its prices may be
/// short of a trade) and the answer says `source: "trades"`. Only minutes after the last one
/// held (those held are the chart's), at most [`LIVE_WINDOW_MS`] back from now; nothing without
/// trades written down. Read only; nothing is written, and the minutes held, the trials and
/// QQL do not read this.
///
/// With `before` (`GET /api/crypto/live/<symbol>/<before>`, UTC ms): only the trades before that time
/// (their own time), every minute among the finished ones and none being made: what a screen
/// that is given the trades from `before` on (the stream's first snapshot) adds under its own
/// minutes, so that no trade is counted twice and none is left between.
fn live(
    data_root: &Path,
    previews: &Previews,
    symbol: &str,
    before: Option<i64>,
    now: i64,
) -> Answer {
    let symbol = symbol_of(symbol)?;
    let started = Instant::now();
    // The view is opened in its turn (a request that waits holds no file), and not at all for one that was cut.
    let response = previews.run_read(Priority::Interactive, Weight::Light, |job| -> Answer {
        let view = features::open_view(data_root)?;
        let held = view
            .crypto_held(symbol)
            .map(|(_, last, _)| last.div_euclid(MICROS_PER_MS));
        let (answer, lines) = live_answer(data_root, symbol, held, before, now);
        let response = Response::json(200, &answer);
        // Counts and times only: no price.
        crate::fx_view::fx_log(
            data_root,
            features::job_line(
                "crypto_live_view",
                started,
                "OK",
                job,
                json!({
                    "symbol": symbol, "lines": lines,
                    "minutes": answer["bars"].as_array().map_or(0, Vec::len)
                        + usize::from(!answer["current"].is_null()),
                    "bytes": response.body.len(),
                }),
            ),
        );
        Ok(response)
    })?;
    Ok(response)
}

/// The answer of [`live`] with the last minute held (UTC ms; none held) and the time now given,
/// and how many lines were read.
fn live_answer(
    data_root: &Path,
    symbol: &str,
    held: Option<i64>,
    before: Option<i64>,
    now: i64,
) -> (Value, u64) {
    // The minute the answer reaches: the one being made, or the one `before` is in.
    let this_minute = before.unwrap_or(now).div_euclid(MINUTE_MS) * MINUTE_MS;
    let window = this_minute - LIVE_WINDOW_MS;
    // The minutes after the last one held: a minute held is the chart's, whatever the trades say.
    let from = held.map_or(window, |last| (last + MINUTE_MS).max(window));
    let (minutes, lines) = if from > this_minute {
        (Vec::new(), 0)
    } else {
        crate::tick_bars::crypto_minutes(
            data_root,
            symbol,
            (from, this_minute + MINUTE_MS),
            before.unwrap_or(i64::MAX),
        )
    };
    let minute_json = |m: &crate::tick_bars::TradeMinute| {
        json!({
            "t": m.t, "bid": m.prices, "ask": m.prices, "ticks": m.ticks,
            "first": m.first, "last": m.last, "gap": true,
        })
    };
    // With `before` none is being made: the trades after it are the screen's.
    let current = minutes
        .last()
        .filter(|m| before.is_none() && m.t == this_minute)
        .map(minute_json);
    let finished: Vec<Value> = minutes
        .iter()
        .filter(|m| before.is_some() || m.t < this_minute)
        .map(minute_json)
        .collect();
    let last = minutes
        .last()
        .map(|m| json!({"bid": m.prices[3], "ask": m.prices[3], "t": m.last, "received": m.last}));
    (
        json!({
            "pair": symbol, "provider": null, "source": "trades",
            "current": current, "bars": finished, "last": last, "as_of": now,
            "from": from, "before": before, "window_ms": LIVE_WINDOW_MS,
        }),
        lines,
    )
}

/// The note of [`shapes`]' answer: what its prices are.
pub(crate) const SHAPES_PRICES: &str =
    "約定の値で見ています（BID・ASK の幅の仮定を入れていません）";

/// `GET /api/crypto/shapes/<symbol>/<frame>?from=&to=&k=[&…]`: the result of QQL's
/// `fx_shapes` over the symbol's bars, with the keys of `GET /api/fx/shapes` (docs/spec/qql.md
/// §2.11b). The shapes are read on the middle of a bar, and with no spread assumed the middle
/// of a crypto bar is its trade price: `spread_bps` is set to 0 here and is not taken
/// (`prices` of the answer says so). A spread assumed would move no point's time or side, but
/// would lower a high a little (the middle's high is kept within half the narrower spread of
/// the open and the close, [`qrp_data::FxBars::middle`]). Nothing is written to the QQL history; one line of the
/// currency log (names, times and counts, no price).
pub fn shapes(
    data_root: &Path,
    previews: &Previews,
    symbol: &str,
    frame: &str,
    query: &str,
) -> Answer {
    let symbol = symbol_of(symbol)?;
    let asset = qrp_qql::fx::crypto_asset_of(symbol);
    let mut asked = crate::fx_view::shapes_asked(&asset, frame, query)?;
    asked.insert("spread_bps".into(), json!(0));
    let refused = |error: &qrp_qql::QqlError| Response::error(400, error.code, &error.message);
    let shapes = qrp_qql::fx_shapes::compile(&Value::Object(asked)).map_err(|e| refused(&e))?;
    let started = Instant::now();
    // As heavy as the query it is (every bar of the frame up to the end is read).
    previews.run_read(Priority::Interactive, Weight::Heavy, |job| {
        let view = features::open_view(data_root)?;
        let result = qrp_qql::fx_shapes::run(&view, &shapes).map(|mut answer| {
            answer["prices"] = json!(SHAPES_PRICES);
            answer
        });
        let response = match &result {
            Ok(answer) => Ok(Response::json(200, answer)),
            Err(error) => Err(refused(error)),
        };
        let count = |key: &str| {
            result
                .as_ref()
                .map_or(0, |r| r[key].as_array().map_or(0, Vec::len))
        };
        crate::fx_view::fx_log(
            data_root,
            features::job_line(
                "crypto_shapes_view",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
                json!({
                    "symbol": symbol, "frame": frame,
                    "bars": result.as_ref().map_or(Value::Null, |r| r["bars_evaluated"].clone()),
                    "points": count("points"), "candidates": count("candidates"),
                    "bytes": response.as_ref().map_or(0, |r| r.body.len()),
                }),
            ),
        );
        response
    })
}

/// A symbol of the table by its name.
pub(crate) fn symbol_of(symbol: &str) -> Result<&'static str, Response> {
    CRYPTO_SYMBOLS
        .iter()
        .copied()
        .find(|known| *known == symbol)
        .ok_or_else(|| {
            Response::error(
                404,
                "CRYPTO_SYMBOL_NOT_FOUND",
                &format!(
                    "銘柄 `{symbol}` はありません（{}）",
                    CRYPTO_SYMBOLS.join("、")
                ),
            )
        })
}

/// `from` and `to` (UTC ms, `to` excluded), `from` before `to`.
pub(crate) fn range_of(from: &str, to: &str) -> Result<(i64, i64), Response> {
    let ms = |text: &str| {
        text.parse::<i64>()
            .ok()
            .filter(|v| v.unsigned_abs() < 1 << 50)
    };
    let (Some(from), Some(to)) = (ms(from), ms(to)) else {
        return Err(Response::error(
            400,
            "INVALID_RANGE",
            "from と to は UTC のミリ秒（整数）です",
        ));
    };
    if from >= to {
        return Err(Response::error(
            400,
            "INVALID_RANGE",
            "from は to より前にします（to の時刻は含みません）",
        ));
    }
    Ok((from, to))
}

#[cfg(test)]
mod live_tests {
    use super::*;

    const DAY_MS: i64 = 86_400_000;
    /// 2024-03-18 00:00 UTC.
    const DAY: i64 = 19_800 * DAY_MS;
    const SYMBOL: &str = "BTC_JPY";

    /// Writes the lines of one day file, `[t, received, sent, side, price, size]`.
    fn write(root: &Path, day: i64, lines: &[(i64, &str, &str)]) {
        let dir = root.join("crypto/ticks").join(SYMBOL);
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        let text: String = lines
            .iter()
            .map(|(t, price, size)| format!("{}\n", json!([t, 5, null, "BUY", price, size])))
            .collect();
        std::fs::write(dir.join(name), text).unwrap();
    }

    fn minute(t: i64) -> i64 {
        t.div_euclid(MINUTE_MS) * MINUTE_MS
    }

    fn times(answer: &Value) -> Vec<i64> {
        answer["bars"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["t"].as_i64().unwrap())
            .collect()
    }

    /// The report: the bars held end at 14:14, the trades run to 14:24:45, and the minutes
    /// between are made of them, a minute of no trade left out (nothing made up).
    #[test]
    fn the_minutes_after_the_last_held_are_made_of_the_trades_and_a_quiet_minute_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let at = |m: i64, s: i64| DAY + 5 * 3_600_000 + m * MINUTE_MS + s * 1_000;
        let held = minute(at(14, 0));
        write(
            dir.path(),
            DAY,
            &[
                // A trade of a minute held, and of the one held last: the chart's, not made again.
                (at(13, 30), "100", "1"),
                (at(14, 10), "101", "1"),
                // 14:15: two trades; 14:16 none; 14:17: one; then 14:24 (the minute being made).
                (at(15, 5), "110", "0.5"),
                (at(15, 40), "112", "0.25"),
                (at(15, 50), "108", "0.25"),
                (at(17, 0), "109", "2"),
                (at(24, 10), "120", "1"),
                (at(24, 45), "119", "1"),
            ],
        );
        let now = at(24, 45) + 300;
        let (answer, lines) = live_answer(dir.path(), SYMBOL, Some(held), None, now);
        assert_eq!(lines, 8, "{answer}");
        assert_eq!(answer["source"], "trades");
        assert_eq!(times(&answer), vec![minute(at(15, 0)), minute(at(17, 0))]);
        let first = &answer["bars"][0];
        // Open, high, low, close in the order of the trades' times; the BID and the ASK are one.
        assert_eq!(first["bid"], json!([110.0, 112.0, 108.0, 108.0]));
        assert_eq!(first["ask"], first["bid"]);
        assert_eq!(
            (
                first["ticks"].as_i64(),
                first["first"].as_i64(),
                first["last"].as_i64()
            ),
            (Some(3), Some(at(15, 5)), Some(at(15, 50)))
        );
        // A minute made of trades may lack one (a reconnect cannot be told from a quiet minute).
        assert!(
            answer["bars"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b["gap"] == true)
        );
        assert_eq!(answer["current"]["t"], minute(at(24, 0)));
        assert_eq!(
            answer["current"]["bid"],
            json!([120.0, 120.0, 119.0, 119.0])
        );
        assert_eq!(answer["last"]["t"], at(24, 45));
        assert_eq!(answer["as_of"], now);
    }

    /// A minute the held bars cover is theirs whatever the trades say; a held bar that is not the
    /// newest does not matter (only the last one decides where the trades' minutes begin).
    #[test]
    fn a_held_minute_is_not_made_again_and_nothing_is_made_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = |m: i64| DAY + 3 * 3_600_000 + m * MINUTE_MS + 1_000;
        write(
            dir.path(),
            DAY,
            &[(at(1), "1", "1"), (at(2), "2", "1"), (at(3), "3", "1")],
        );
        let held = minute(at(2));
        let (answer, _) = live_answer(dir.path(), SYMBOL, Some(held), None, at(3) + 500);
        assert_eq!(times(&answer), Vec::<i64>::new());
        assert_eq!(answer["current"]["t"], minute(at(3)));
        // The held bars catch up to the minute being made: nothing is left of the trades' minutes.
        let (caught, _) = live_answer(dir.path(), SYMBOL, Some(minute(at(3))), None, at(3) + 500);
        assert_eq!(caught["current"], Value::Null);
        assert_eq!(times(&caught), Vec::<i64>::new());
    }

    /// The day files are cut at 00:00 UTC (9:00 JST), by the day a trade was received: a span over
    /// the cut joins the two, and a trade received after the cut that was made before it is the
    /// minute it was made in.
    #[test]
    fn a_span_over_the_cut_of_the_day_files_is_joined() {
        let dir = tempfile::tempdir().unwrap();
        let next = DAY + DAY_MS;
        let before = |s: i64| next - s * 1_000;
        write(
            dir.path(),
            DAY,
            &[(before(130), "10", "1"), (before(70), "11", "1")],
        );
        write(
            dir.path(),
            next,
            &[
                // Made at 23:59:50 and received after midnight: in the next day's file, in its minute.
                (before(10), "12", "1"),
                (next + 20_000, "13", "1"),
                (next + 80_000, "14", "1"),
            ],
        );
        let held = minute(before(200));
        let now = next + 100_000;
        let (answer, _) = live_answer(dir.path(), SYMBOL, Some(held), None, now);
        assert_eq!(
            times(&answer),
            vec![
                minute(before(130)),
                minute(before(70)),
                minute(before(10)),
                next,
                next + MINUTE_MS
            ]
            .into_iter()
            .filter(|t| *t < minute(now))
            .collect::<Vec<_>>()
        );
        assert_eq!(answer["current"]["t"], minute(now));
        // 23:59:50's trade is in 23:59, not in 00:00.
        let in_2359 = answer["bars"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["t"] == minute(before(10)))
            .unwrap();
        assert_eq!(in_2359["bid"][3], 12.0);
    }

    /// Nothing written down, or nothing after the last minute held: an empty answer (the chart
    /// then looks as it did before this door).
    #[test]
    fn without_trades_the_answer_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let (answer, lines) =
            live_answer(dir.path(), SYMBOL, Some(DAY), None, DAY + 10 * MINUTE_MS);
        assert_eq!(
            (lines, &answer["current"], &answer["last"]),
            (0, &Value::Null, &Value::Null)
        );
        assert_eq!(times(&answer), Vec::<i64>::new());
        // A held minute after now (a clock behind): nothing to make, nothing read.
        let (ahead, lines) = live_answer(dir.path(), SYMBOL, Some(DAY + DAY_MS), None, DAY);
        assert_eq!((lines, times(&ahead)), (0, Vec::<i64>::new()));
    }

    /// The taking in stopped for days: the minutes are made from a day back at most, not from the
    /// last held minute.
    #[test]
    fn the_window_is_a_day_back_from_now_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let now = DAY + 2 * DAY_MS + 3_600_000;
        write(dir.path(), DAY, &[(DAY + 3_600_000, "1", "1")]);
        write(
            dir.path(),
            DAY + DAY_MS,
            &[(DAY + DAY_MS + 1_800_000, "2", "1")],
        );
        write(
            dir.path(),
            DAY + 2 * DAY_MS,
            &[
                (now - 30 * MINUTE_MS, "3", "1"),
                (now - 20 * 3_600_000, "4", "1"),
            ],
        );
        // The oldest held is three days old; none after.
        let (answer, _) = live_answer(dir.path(), SYMBOL, Some(DAY), None, now);
        assert_eq!(answer["from"], minute(now) - LIVE_WINDOW_MS);
        let got = times(&answer);
        assert!(
            got.iter().all(|t| *t >= minute(now) - LIVE_WINDOW_MS),
            "{got:?}"
        );
        // The trades before the window (two and three days old) are not read into minutes; the one 20 hours back is in.
        assert_eq!(
            got,
            vec![minute(now - 20 * 3_600_000), minute(now - 30 * MINUTE_MS)]
        );
    }

    /// Without any minute held, the minutes are still made (a symbol taken in by no one).
    #[test]
    fn with_no_minute_held_the_trades_make_the_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let now = DAY + 6 * 3_600_000;
        write(dir.path(), DAY, &[(now - 90_000, "5", "1")]);
        let (answer, _) = live_answer(dir.path(), SYMBOL, None, None, now);
        assert_eq!(times(&answer), vec![minute(now - 90_000)]);
    }

    /// `before`: the trades before that time only, a minute cut by it holds what came before it,
    /// every minute is a finished one, and the trades from it on (the screen's own) are not read.
    #[test]
    fn before_cuts_the_trades_at_a_time_and_makes_no_current_minute() {
        let dir = tempfile::tempdir().unwrap();
        let at = |m: i64, s: i64| DAY + 4 * 3_600_000 + m * MINUTE_MS + s * 1_000;
        write(
            dir.path(),
            DAY,
            &[
                (at(1, 5), "10", "1"),
                (at(2, 5), "20", "1"),
                (at(2, 30), "25", "1"),
                // The cut is 14:02:40's: these are the screen's.
                (at(2, 50), "30", "1"),
                (at(3, 5), "40", "1"),
            ],
        );
        let cut = at(2, 40);
        let (answer, lines) = live_answer(
            dir.path(),
            SYMBOL,
            Some(minute(at(0, 0))),
            Some(cut),
            at(9, 0),
        );
        assert_eq!(lines, 5);
        assert_eq!(answer["current"], Value::Null);
        assert_eq!(times(&answer), vec![minute(at(1, 0)), minute(at(2, 0))]);
        assert_eq!(answer["bars"][1]["bid"], json!([20.0, 25.0, 20.0, 25.0]));
        assert_eq!(answer["bars"][1]["ticks"], 2);
        assert_eq!(answer["before"], cut);
    }

    /// Through the door: an unknown symbol is refused as the other doors do, and a symbol with
    /// trades written down answers 200 with the shape of the currency pairs' live minutes.
    #[test]
    fn the_door_answers_in_the_shape_of_the_currency_live_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let previews = Previews::new(qrp_data::schedule::Scheduler::for_host());
        let now = DAY + 6 * 3_600_000;
        write(dir.path(), DAY, &[(now - 90_000, "5", "1")]);
        let answer = live(dir.path(), &previews, SYMBOL, None, now).unwrap_or_else(|r| r);
        assert_eq!(answer.status, 200);
        let body: Value = serde_json::from_slice(&answer.body).unwrap();
        for key in ["pair", "provider", "current", "bars", "last", "as_of"] {
            assert!(body.get(key).is_some(), "{key}: {body}");
        }
        assert_eq!(body["bars"].as_array().unwrap().len(), 1);
        match live(dir.path(), &previews, "NOPE", None, now) {
            Err(refused) => assert_eq!(refused.status, 404),
            Ok(_) => panic!("an unknown symbol is refused"),
        }
    }
}
