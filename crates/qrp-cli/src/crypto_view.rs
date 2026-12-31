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
