//! The screen's view of the currency pairs (docs/spec/qql.md §2.9a, design 2026-11-25-minute-view):
//! what each pair of the table holds, and the bars of one pair over a span, read as one of the
//! frames. Read only;
//! nothing is written, not even the QQL history (moving a chart is not a query to keep). The AI
//! reads the same bars through QQL (`fx_bars`).

use std::path::Path;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use qrp_data::{FX_REAL_PAIRS, FxBars, FxFrame, View, fx_pip_size};
use serde_json::{Value, json};

use crate::features::{self, Previews};
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The most bars one read gives; a longer span keeps its newest bars and says it was cut.
pub const MAX_BARS: usize = 5_000;
/// The start of a trading day (06:00 JST, as QQL's `fx_*` default): the day bars' boundary.
const DAY_START: i64 = 21 * 3_600_000_000;
const MICROS_PER_MS: i64 = 1_000;

pub fn route(
    data_root: &Path,
    previews: &Previews,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    let answer = match (method, segments) {
        ("GET", ["pairs"]) => pairs(data_root, previews),
        ("GET", ["bars", pair, frame, from, to]) => {
            bars(data_root, previews, pair, frame, from, to)
        }
        ("GET", ["slippage", pair, from, to]) => {
            crate::fx_slippage::read(data_root, pair, from, to)
        }
        ("POST", ["log"]) => screen_log(data_root, body),
        ("GET", ["watch"]) => crate::fx_watch::list(data_root),
        // The made-up pair's mark names the account of its venue, kept under its place.
        ("PUT", ["watch", pair, id, "auto"]) if made_up_on(data_root, pair) => {
            crate::fx_watch::mark(
                &crate::fx_synthetic::dir(data_root),
                (pair, id),
                body,
                crate::clock::now_millis() as i64,
            )
            .and_then(|_| crate::fx_watch::list(data_root))
        }
        ("PUT", ["watch", pair, id, "auto"]) => crate::fx_watch::mark(
            data_root,
            (pair, id),
            body,
            crate::clock::now_millis() as i64,
        ),
        // A binding of the made-up pair is kept under its place.
        ("PUT", ["watch", pair, id]) if made_up_on(data_root, pair) => crate::fx_watch::put(
            &crate::fx_synthetic::dir(data_root),
            previews,
            (pair, id),
            body,
            crate::clock::now_millis() as i64,
        )
        // Answered as any binding's change: every pair bound, the real ones too.
        .and_then(|_| crate::fx_watch::list(data_root)),
        ("PUT", ["watch", pair, id]) => crate::fx_watch::put(
            data_root,
            previews,
            (pair, id),
            body,
            crate::clock::now_millis() as i64,
        ),
        _ => return None,
    };
    Some(answer)
}

/// Whether `pair` is the made-up pair, and on.
fn made_up_on(data_root: &Path, pair: &str) -> bool {
    pair == crate::fx_synthetic::PAIR && crate::fx_synthetic::active(data_root)
}

/// How long one read of the latest rates is answered again from memory: screens that ask every
/// few seconds share one read of the provider (and the provider's source).
const TICKER_FOR: std::time::Duration = std::time::Duration::from_millis(1_500);

/// The last read of the latest rates, while it is fresh.
static TICKER: std::sync::Mutex<Option<(Instant, Value)>> = std::sync::Mutex::new(None);
/// One read of the provider at a time; the others answer the last read meanwhile.
static READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How new the streamed rates must be to answer from them.
const STREAM_FRESH_MS: i64 = 5_000;

/// What [`ticker`] answers while the market is closed for the weekend (fx_live.rs): `closed:
/// true`, when it opens again, and the last rates the Service holds, however old (of a
/// pair no rate came of since it started, the close of its last stored bar). The provider is not asked: its answer in these hours is
/// the last rate again, or an error.
fn closed_ticker(live: &crate::fx_live::FxLive) -> Option<Value> {
    let opens_at = live.weekend_opens_at()?;
    let now = live.now_ms();
    let (provider, mut pairs) = live
        .latest(i64::MAX)
        .map_or((Value::Null, Vec::new()), |(p, rows)| (json!(p), rows));
    // A pair no rate came of since the Service started: the close of its last stored bar.
    for (pair, bid, ask, t) in live.stored_last(opens_at) {
        if pairs.iter().all(|row| row["pair"] != pair) {
            pairs.push(json!({"pair": pair, "bid": bid, "ask": ask, "t": t}));
        }
    }
    pairs.sort_by(|a, b| a["pair"].as_str().cmp(&b["pair"].as_str()));
    Some(
        json!({"pairs": pairs, "closed": true, "opens_at": opens_at, "elapsed_ms": 0,
        "provider": provider, "as_of": now, "cached": false, "source": "closed"}),
    )
}

/// `GET /api/fx/ticker`: the latest BID and ASK of the table's pairs (docs/spec/qql.md §2.9d),
/// `{pairs: [{pair, bid, ask, t}], elapsed_ms, provider, as_of, cached, source}`. `t` is the
/// provider's time of the rate (UTC ms). From the streamed rates (fx_live.rs, `source:
/// "stream"`) when they came in the last [`STREAM_FRESH_MS`]; otherwise one `market.snapshot`
/// of the provider that grants it (`source: "snapshot"`), answered again for [`TICKER_FOR`].
/// While one read of the provider is out, the others answer the last read (`cached: true`)
/// or 503 `FX_QUOTES_BUSY` when there is none. Nothing is stored; a read of the provider
/// writes one line of the currency log (times and counts).
///
/// The made-up pair (fx_synthetic.rs) is one more row, `synthetic: true`, while its rate came
/// in the last [`STREAM_FRESH_MS`]: it has no weekend, so it is there beside `closed: true`
/// too, and when the real pairs cannot be answered (no provider that serves them) it is the
/// one row of the answer (`provider: null`, `source: "stream"`).
pub fn ticker(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
) -> Answer {
    with_made_up(
        real_ticker(data_root, hub, live),
        live.latest_made_up(STREAM_FRESH_MS),
        live.now_ms(),
    )
}

/// The answer of the real pairs with the made-up pair's row, when there is one.
fn with_made_up(real: Result<Value, Response>, made_up: Option<Value>, now: i64) -> Answer {
    let mut answer = match (real, &made_up) {
        (Ok(answer), _) => answer,
        (Err(_), Some(_)) => json!({"pairs": [], "elapsed_ms": 0, "provider": null,
            "as_of": now, "cached": false, "source": "stream"}),
        (Err(refusal), None) => return Err(refusal),
    };
    if let (Some(row), Some(pairs)) = (made_up, answer["pairs"].as_array_mut()) {
        pairs.push(row);
    }
    Ok(Response::json(200, &answer))
}

/// What [`ticker`] answers of the real pairs.
fn real_ticker(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
) -> Result<Value, Response> {
    if let Some(answer) = closed_ticker(live) {
        return Ok(answer);
    }
    if let Some((provider, pairs)) = live.latest(STREAM_FRESH_MS) {
        return Ok(
            json!({"pairs": pairs, "elapsed_ms": 0, "provider": provider,
                "as_of": crate::clock::now_millis() as i64, "cached": false, "source": "stream"}),
        );
    }
    let cached = |fresh_only: bool| {
        let last = TICKER.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref()
            .filter(|(at, _)| !fresh_only || at.elapsed() < TICKER_FOR)
            .map(|(_, answer)| {
                let mut answer = answer.clone();
                answer["cached"] = json!(true);
                answer
            })
    };
    if let Some(answer) = cached(true) {
        return Ok(answer);
    }
    if READING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return cached(false).ok_or_else(|| {
            Response::error(
                503,
                "FX_QUOTES_BUSY",
                "今のレートを読んでいる途中です。少し待ってやり直してください",
            )
        });
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            READING.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _done = Done;
    let started = Instant::now();
    let read = hub.fx_quotes();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let (provider, quotes) = match read {
        Ok(read) => read,
        Err(error) => {
            fx_log(
                data_root,
                json!({"event": "fx_ticker", "elapsed_ms": elapsed_ms, "status": error.status}),
            );
            return Err(error);
        }
    };
    let pairs: Vec<Value> = quotes["quotes"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let pair = FX_REAL_PAIRS.iter().find(|p| **p == row["symbol"])?;
                    let number = |key: &str| row[key].as_str()?.parse::<f64>().ok();
                    Some(
                        json!({"pair": pair, "bid": number("bid")?, "ask": number("ask")?,
                        "t": row["t"].as_str().and_then(rfc3339_ms)}),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    fx_log(
        data_root,
        json!({"event": "fx_ticker", "provider": provider, "elapsed_ms": elapsed_ms,
            "pairs": pairs.len(), "status": 200}),
    );
    let answer = json!({"pairs": pairs, "elapsed_ms": elapsed_ms, "provider": provider,
        "as_of": crate::clock::now_millis() as i64, "cached": false, "source": "snapshot"});
    *TICKER.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), answer.clone()));
    Ok(answer)
}

/// `YYYY-MM-DDTHH:MM:SS[.ffffff]Z` as UTC milliseconds (the fraction cut to milliseconds).
pub(crate) fn rfc3339_ms(text: &str) -> Option<i64> {
    let seconds = qrp_provider::time::parse_rfc3339_utc(text)?;
    let fraction = text
        .get(19..text.len() - 1)?
        .strip_prefix('.')
        .unwrap_or("");
    let millis: i64 = format!("{fraction:0<3}").get(..3)?.parse().ok()?;
    Some(seconds * 1000 + millis)
}

/// The instant `ms` (UTC milliseconds), up to the next whole minute, as QQL's `from` takes it
/// (`YYYY-MM-DDTHH:MMZ`).
pub(crate) fn jst_minute(ms: i64) -> String {
    let minute = ms.div_euclid(60_000) + i64::from(ms.rem_euclid(60_000) > 0);
    let (day, of_day) = (minute.div_euclid(1440), minute.rem_euclid(1440));
    format!(
        "{}T{:02}:{:02}Z",
        qrp_data::Date(day as i32),
        of_day / 60,
        of_day % 60
    )
}

/// `POST /api/fx/log` `{pair, frame, mode, charts?, bars, server_ms, total_ms, draw_ms, calc_ms?, lines?}`: one line of
/// the Service log for a read the screen drew (what the screen alone measures: the time to it
/// and the drawing). Numbers and names only; anything else is refused. Nothing is kept.
fn screen_log(data_root: &Path, body: &Value) -> Answer {
    let bad = || {
        Response::error(
            400,
            "INVALID_LOG",
            "pair・frame・mode と、数の bars・server_ms・total_ms・draw_ms です",
        )
    };
    let pair = pair_shown(data_root, body["pair"].as_str().unwrap_or(""))?;
    // The bars of seconds the screen draws from the rates written down are named as
    // the screen names them; every other frame is one of the minute bars' and longer.
    let frame = match body["frame"].as_str() {
        Some(second @ ("s1" | "s5" | "s15" | "s30")) => second,
        other => other
            .and_then(FxFrame::from_name)
            .map(FxFrame::name)
            .ok_or_else(bad)?,
    };
    let mode = match body["mode"].as_str() {
        Some("auto") => "auto",
        Some("manual") => "manual",
        Some("grid") => "grid",
        _ => return Err(bad()),
    };
    // 並べる: how many charts were laid out (absent for one chart).
    let charts = match &body["charts"] {
        Value::Null => None,
        v => Some(
            v.as_u64()
                .filter(|n| (1..=1000).contains(n))
                .ok_or_else(bad)?,
        ),
    };
    let number = |key: &str| {
        body[key]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0 && *v < 1e9)
            .ok_or_else(bad)
    };
    let mut line = json!({
        "event": "fx_screen", "pair": pair, "frame": frame, "mode": mode,
        "bars": number("bars")? as u64, "server_ms": number("server_ms")?,
        "total_ms": number("total_ms")?, "draw_ms": number("draw_ms")?,
    });
    if let Some(n) = charts {
        line["charts"] = json!(n);
    }
    // The lines laid over the candles: the time to work them out (absent without lines).
    if !body["calc_ms"].is_null() {
        line["calc_ms"] = json!(number("calc_ms")?);
    }
    // How many lines were laid over (indicators switched on), to read calc_ms by it.
    if !body["lines"].is_null() {
        line["lines"] = json!(
            body["lines"]
                .as_u64()
                .filter(|n| *n <= 100)
                .ok_or_else(bad)?
        );
    }
    // The made-up pair's lines are kept with its place, as its calls are: the log of the real
    // pairs names real pairs only.
    if pair == crate::fx_synthetic::PAIR {
        fx_log(&crate::fx_synthetic::dir(data_root), line);
    } else {
        fx_log(data_root, line);
    }
    Ok(Response::json(200, &json!({"ok": true})))
}

/// One line of the minute views' log (the user, 2026-11-25):
/// to the Service log, and appended to `<data_root>/fx/log/<UTC day>.ndjson`, which outlives
/// the Service log (that one is emptied at each start). Counts, names and times only, never a
/// price. `at` (UTC ms) is added. A line that cannot be appended is only in the Service log.
pub(crate) fn fx_log(data_root: &Path, mut line: Value) {
    use std::io::Write;
    let now = crate::clock::now_millis() as i64;
    line["at"] = json!(now);
    eprintln!("{line}");
    let day = qrp_data::Date(now.div_euclid(86_400_000) as i32);
    let dir = data_root.join("fx").join("log");
    let appended = std::fs::create_dir_all(&dir).and_then(|()| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{day}.ndjson")))?;
        // One write of the whole line, so that lines written at once do not interleave.
        file.write_all(format!("{line}\n").as_bytes())
    });
    if let Err(error) = appended {
        eprintln!("fx log not appended: {error}");
    }
}

pub(crate) fn pair_of(name: &str) -> Result<&'static str, Response> {
    FX_REAL_PAIRS
        .iter()
        .copied()
        .find(|p| *p == name)
        .ok_or_else(|| {
            Response::error(
                404,
                "FX_PAIR_NOT_FOUND",
                &format!(
                    "通貨ペア `{name}` はありません（{}）",
                    FX_REAL_PAIRS.join("、")
                ),
            )
        })
}

/// The pairs the screens show: the real markets' pairs and, while it is on, the made-up pair
/// (fx_synthetic.rs) after them.
pub(crate) fn pairs_shown(data_root: &Path) -> Vec<&'static str> {
    let mut pairs = FX_REAL_PAIRS.to_vec();
    if crate::fx_synthetic::active(data_root) {
        pairs.push(crate::fx_synthetic::PAIR);
    }
    pairs
}

/// [`pair_of`] for a door that shows a pair (the list, the bars, the stream): the made-up
/// pair too, while it is on.
pub(crate) fn pair_shown(data_root: &Path, name: &str) -> Result<&'static str, Response> {
    if name == crate::fx_synthetic::PAIR && crate::fx_synthetic::active(data_root) {
        return Ok(crate::fx_synthetic::PAIR);
    }
    pair_of(name)
}

/// The answer while the made-up pair's history is not taken in yet ([`view_of`] None).
fn not_ready() -> Response {
    Response::error(
        409,
        "FX_SYNTHETIC_NOT_READY",
        "架空の通貨ペアの足を用意しています。少し待ってやり直してください",
    )
}

/// The view the bars of `pair` are read from: the Data Plane of the made-up pair's place for
/// that pair (None until its history was taken in), the screens' own for every other.
fn view_of(data_root: &Path, pair: &str) -> Result<Option<View>, Response> {
    if pair == crate::fx_synthetic::PAIR {
        let place = crate::fx_synthetic::dir(data_root);
        return Ok(qrp_data::DataPlane::new(&place).open_view().ok());
    }
    features::open_view(data_root).map(Some)
}

/// `GET /api/fx/pairs`: every pair of the table, in its order, with what is held of it: the first and
/// the last day bar, the last minute bar and its BID/ASK close, and the close of the day before
/// the last, and `live_to`: the start of the newest minute made from the live rates after the last
/// minute held (the bars read join those; null when none) (times are UTC milliseconds; a pair with
/// no bar has `held: null`).
fn pairs(data_root: &Path, previews: &Previews) -> Answer {
    let started = Instant::now();
    // The view is opened in the job's turn, not before it: a view holds a file for each sealed segment of the Data Plane, so
    // every request that waited with its view open held them all (the Too many open files of 2026-12-31).
    let rows = previews.run_read(
        Priority::Interactive,
        Weight::Light,
        |job| -> Result<Vec<Value>, Response> {
            let view = features::open_view(data_root)?;
            let now = crate::clock::now_millis() as i64;
            let mut rows: Vec<Value> = FX_REAL_PAIRS
                .iter()
                .map(|pair| pair_row(data_root, &view, pair, now))
                .collect();
            // The made-up pair, while it is on: read from its own place, marked as invented and
            // with the name the screens show it by.
            if crate::fx_synthetic::active(data_root) {
                let pair = crate::fx_synthetic::PAIR;
                let mut row = match view_of(data_root, pair) {
                    Ok(Some(view)) => pair_row(data_root, &view, pair, now),
                    _ => json!({"pair": pair, "pip_size": fx_pip_size(pair), "held": null}),
                };
                row["synthetic"] = json!(true);
                row["shown_as"] = json!(crate::fx_synthetic::SHOWN_AS);
                rows.push(row);
            }
            // How far behind each held pair's last minute is (the end of its last minute bar to now).
            let behind: serde_json::Map<String, Value> = rows
                .iter()
                .filter_map(|r| {
                    let t = r["last"]["t"].as_i64()?;
                    Some((r["pair"].as_str()?.to_owned(), json!(now - (t + 60_000))))
                })
                .collect();
            fx_log(
                data_root,
                features::job_line(
                    "fx_pairs",
                    started,
                    "OK",
                    job,
                    json!({"pairs": rows.len(), "held": behind.len(), "behind_ms": behind}),
                ),
            );
            Ok(rows)
        },
    )?;
    Ok(Response::json(
        200,
        &json!({"pairs": rows, "max_bars": MAX_BARS, "elapsed_ms": started.elapsed().as_millis() as u64}),
    ))
}

fn pair_row(data_root: &Path, view: &View, pair: &str, now: i64) -> Value {
    let pip = fx_pip_size(pair);
    let days = view.fx_bars(pair, FxFrame::D1, i64::MIN, i64::MAX, DAY_START);
    let n = days.len();
    if n == 0 {
        return json!({"pair": pair, "pip_size": pip, "held": null});
    }
    let last_day = days.open_times[n - 1];
    let minutes = view.fx_bars(pair, FxFrame::M1, last_day, i64::MAX, DAY_START);
    let m = minutes.len();
    let last = if m == 0 {
        Value::Null
    } else {
        json!({"t": minutes.open_times[m - 1] / MICROS_PER_MS, "bid": minutes.bid[3][m - 1], "ask": minutes.ask[3][m - 1]})
    };
    // A pair not taken in any more (EUR/GBP) still has its live minutes: the
    // chart reads up to them (while closed the live rates say nothing of the minutes before).
    let live_to = (m > 0)
        .then(|| minutes.open_times[m - 1] / MICROS_PER_MS)
        .and_then(|held| crate::fx_live::FxLive::last_after_at(data_root, pair, held, now));
    let previous = (n >= 2).then(|| json!({"t": days.open_times[n - 2] / MICROS_PER_MS, "bid": days.bid[3][n - 2], "ask": days.ask[3][n - 2]}));
    json!({
        "pair": pair,
        "pip_size": pip,
        "held": {"first_day": days.open_times[0] / MICROS_PER_MS, "last_day": last_day / MICROS_PER_MS, "days": n},
        "last": last,
        "previous_close": previous,
        "live_to": live_to,
    })
}

/// `GET /api/fx/bars/<pair>/<frame>/<from>/<to>`: the bars of `frame` that begin in `from`..`to`
/// (UTC milliseconds, `to` excluded), as columns: `t` (each bar's start), the BID and the ASK
/// open/high/low/close, and how many minutes each is made of. Over [`MAX_BARS`] the newest are
/// kept and `truncated` is true.
fn bars(
    data_root: &Path,
    previews: &Previews,
    pair: &str,
    frame: &str,
    from: &str,
    to: &str,
) -> Answer {
    let pair = pair_shown(data_root, pair)?;
    let frame = FxFrame::from_name(frame).ok_or_else(|| {
        let names: Vec<&str> = FxFrame::ALL.iter().map(|f| f.name()).collect();
        Response::error(
            400,
            "INVALID_FRAME",
            &format!("frame は {} のどれかです", names.join("、")),
        )
    })?;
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
    let started = Instant::now();
    let response = previews.run_read(Priority::Interactive, Weight::Light, |job| -> Answer {
        let view = view_of(data_root, pair)?.ok_or_else(not_ready)?;
        // The time is taken with the view, in the job's turn: what passed while it waited is in the answer.
        let now = crate::clock::now_millis() as i64;
        // After the last minute the view holds, the bars made from the live rates (as the
        // signals are judged, fx_watch.rs): all of them, read from the days' files, not only
        // the newest ones the receiver keeps in memory. Only for a range that reaches them.
        let tail = live_tail(data_root, &view, pair, to, now);
        let tail_ms = started.elapsed().as_millis() as u64;
        let read = view.fx_bars_with_tail(
            pair,
            frame,
            from * MICROS_PER_MS,
            to * MICROS_PER_MS,
            DAY_START,
            &tail.bars,
        );
        let read_ms = started.elapsed().as_millis() as u64;
        let mut answer = bars_json(pair, frame, &read, started);
        // The first minute that is a live bar, how many there are and how many may lack rates.
        answer["live"] = json!({
            "from": tail.bars.first().map(|bar| bar.open_time / MICROS_PER_MS),
            "minutes": tail.bars.len(),
            "may_lack_rates": tail.gaps,
        });
        let response = Response::json(200, &answer);
        fx_log(data_root, features::job_line(
            "fx_bars_view",
            started,
            "OK",
            job,
            json!({
                "pair": pair, "frame": frame.name(), "from": from, "to": to,
                "bars": read.len(), "sent": read.len().min(MAX_BARS), "truncated": read.len() > MAX_BARS,
                "minutes": read.minutes.iter().map(|m| u64::from(*m)).sum::<u64>(),
                "read_ms": read_ms, "bytes": response.body.len(),
                "tail_bars": tail.bars.len(), "tail_gaps": tail.gaps, "tail_ms": tail_ms,
            }),
        ));
        Ok(response)
    })?;
    Ok(response)
}

/// An `fx_shapes` over `view` with the finished minutes made from the live rates joined after
/// the view's own (as [`bars`] joins them), at `now` (UTC ms); and how many minutes were
/// offered to join.
pub(crate) fn shapes_result(
    data_root: &Path,
    view: &View,
    shapes: &qrp_qql::fx_shapes::FxShapes,
    now: i64,
) -> (Result<Value, qrp_qql::QqlError>, usize) {
    let to = shapes.to().div_euclid(MICROS_PER_MS);
    let tail = live_tail(data_root, view, shapes.pair(), to, now);
    let result = qrp_qql::fx_shapes::run_with_tail(
        view,
        shapes,
        qrp_qql::fx_shapes::LiveTail {
            minutes: &tail.bars,
            may_lack_rates: tail.gaps,
        },
    );
    (result, tail.bars.len())
}

/// `%XX` of a query string's value read as its byte; anything else is kept.
pub(crate) fn unescaped(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| value.get(i + 1..i + 3))
            .flatten()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `GET /api/fx/shapes/<pair>/<frame>?from=&to=&k=[&day_start=&min_score=&min_points=
/// &include_failed=&k_wide=&same_within=]`: the result of QQL's `fx_shapes` (docs/spec/qql.md §2.11b) with these
/// values, for the chart's reading again as bars end. As the chart's bars, it is not a query
/// to keep: nothing is written to the QQL history and the answer has no `query_id`, `run_id`
/// or `page`; one line of the currency log (names, times and counts).
pub fn shapes(
    data_root: &Path,
    previews: &Previews,
    pair: &str,
    frame: &str,
    query: &str,
) -> Answer {
    // The made-up pair's shapes are read from its own place, as its bars are (DIG/JPY's 形の候補 said
    // 「通貨ペア `XTS_JPY` はありません」).
    let pair = pair_shown(data_root, pair)?;
    let asked = shapes_asked(&qrp_qql::fx::asset_of(pair), frame, query)?;
    let refused = |error: &qrp_qql::QqlError| Response::error(400, error.code, &error.message);
    let shapes = qrp_qql::fx_shapes::compile(&Value::Object(asked)).map_err(|e| refused(&e))?;
    let started = Instant::now();
    // As heavy as the query it is (every bar of the frame up to the end is read).
    previews.run_read(Priority::Interactive, Weight::Heavy, |job| {
        let view = view_of(data_root, pair)?.ok_or_else(not_ready)?;
        // The time is taken with the view, in the job's turn.
        let now = crate::clock::now_millis() as i64;
        let (result, offered) = shapes_result(data_root, &view, &shapes, now);
        let response = match &result {
            Ok(answer) => Ok(Response::json(200, answer)),
            Err(error) => Err(refused(error)),
        };
        let count = |key: &str| {
            result
                .as_ref()
                .map_or(0, |r| r[key].as_array().map_or(0, Vec::len))
        };
        fx_log(
            data_root,
            features::job_line(
                "fx_shapes_view",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
                json!({
                    "pair": pair, "frame": frame,
                    "bars": result.as_ref().map_or(Value::Null, |r| r["bars_evaluated"].clone()),
                    "points": count("points"), "candidates": count("candidates"),
                    "tail_bars": offered,
                    "bytes": response.as_ref().map_or(0, |r| r.body.len()),
                }),
            ),
        );
        response
    })
}

/// The `fx_shapes` query of `asset` and `frame` with the values of `query` (the keys of
/// [`shapes`]); a key it does not take is refused.
pub(crate) fn shapes_asked(
    asset: &str,
    frame: &str,
    query: &str,
) -> Result<serde_json::Map<String, Value>, Response> {
    let mut asked = serde_json::Map::new();
    asked.insert("kind".into(), json!("fx_shapes"));
    asked.insert("asset".into(), json!(asset));
    asked.insert("frame".into(), json!(frame));
    for (key, value) in query.split('&').filter_map(|kv| kv.split_once('=')) {
        let value = unescaped(value);
        let value = match key {
            "from" | "to" | "day_start" => json!(value),
            "k" | "min_points" | "k_wide" => value
                .parse::<u64>()
                .map_or_else(|_| json!(value), |v| json!(v)),
            "min_score" | "same_within" => value
                .parse::<f64>()
                .map_or_else(|_| json!(value), |v| json!(v)),
            "include_failed" => match value.as_str() {
                "true" => json!(true),
                "false" => json!(false),
                _ => json!(value),
            },
            _ => {
                return Err(Response::error(
                    400,
                    "QQL_INVALID_QUERY",
                    &format!(
                        "`{key}` は使えません（from、to、k、day_start、min_score、min_points、include_failed、k_wide、same_within）"
                    ),
                ));
            }
        };
        asked.insert(key.to_owned(), value);
    }
    Ok(asked)
}

/// The bars made from the live rates after the last minute `view` holds of `pair`, when the
/// range asked for (up to `to`, UTC ms) reaches past it; none when it does not, or when the
/// view's last minute is more than [`crate::fx_live::TAIL_DAYS`] days old.
fn live_tail(
    data_root: &Path,
    view: &qrp_data::View,
    pair: &str,
    to: i64,
    now: i64,
) -> crate::fx_live::Tail {
    let back = now - crate::fx_live::TAIL_DAYS * 86_400_000;
    if to <= back {
        return crate::fx_live::Tail::default();
    }
    // The minutes the rounds have asked the source for (final): bars of the rates for those
    // the source has none of are not drawn.
    let through = crate::fx_follow::round_through(data_root, pair);
    let held = view
        .fx_bars(pair, FxFrame::M1, back * MICROS_PER_MS, i64::MAX, 0)
        .open_times
        .last()
        .map(|t| t / MICROS_PER_MS);
    held.filter(|held| to > *held)
        .and_then(|held| {
            let stored = crate::fx_live::stored_end(view, pair, back * MICROS_PER_MS);
            let source = crate::fx_live::Source {
                stored: &stored,
                final_through: through,
            };
            crate::fx_live::FxLive::bars_after_at(data_root, pair, held, now, source)
        })
        .unwrap_or_default()
}

fn bars_json(pair: &str, frame: FxFrame, bars: &FxBars, started: Instant) -> Value {
    let n = bars.len();
    let skip = n.saturating_sub(MAX_BARS);
    let column = |values: &[f64]| values[skip..].to_vec();
    json!({
        "pair": pair,
        "frame": frame.name(),
        "pip_size": fx_pip_size(pair),
        "t": bars.open_times[skip..].iter().map(|t| t / MICROS_PER_MS).collect::<Vec<_>>(),
        "bid": [column(&bars.bid[0]), column(&bars.bid[1]), column(&bars.bid[2]), column(&bars.bid[3])],
        "ask": [column(&bars.ask[0]), column(&bars.ask[1]), column(&bars.ask[2]), column(&bars.ask[3])],
        "minutes": bars.minutes[skip..].to_vec(),
        "total": n,
        "truncated": skip > 0,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod ticker_tests {
    use super::{DAY_START, FxFrame, MICROS_PER_MS, Value, json, live_tail, rfc3339_ms};

    /// On a weekend the ticker says the market is closed and when it opens, with the last
    /// rate held (a made-up one), and asks no provider; on a weekday it does not answer so.
    #[test]
    fn the_made_up_pair_is_one_more_row_of_the_ticker_also_on_a_weekend() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicI64, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let pair = crate::fx_synthetic::PAIR;
        // A Saturday.
        let at = "2026-11-28T03:00:00Z";
        let clock = Arc::new(AtomicI64::new(rfc3339_ms(at).unwrap()));
        let c = Arc::clone(&clock);
        let live = crate::fx_live::FxLive::with_clock(
            dir.path(),
            Box::new(move || c.load(Ordering::SeqCst)),
        );
        let quote = qrp_provider::Event {
            event: "market.quote".into(),
            epoch: "e1".into(),
            seq: 1,
            at: String::new(),
            data: json!({"symbol": pair, "bid": "100.10", "ask": "100.12", "t": at}),
        };
        live.quote_of("synth-fx", &quote, true);
        // The real pairs are closed and know nothing of it; it is one more row beside them.
        let closed = super::closed_ticker(&live).unwrap();
        assert_eq!(closed["pairs"], json!([]));
        let row = live.latest_made_up(super::STREAM_FRESH_MS).unwrap();
        assert_eq!(
            (&row["pair"], &row["synthetic"]),
            (&json!(pair), &json!(true))
        );
        let body = |answer: super::Answer| -> Value {
            serde_json::from_slice(&answer.ok().unwrap().body).unwrap()
        };
        let answer = body(super::with_made_up(Ok(closed), Some(row.clone()), 7));
        assert_eq!(
            (&answer["closed"], &answer["pairs"]),
            (&json!(true), &json!([row]))
        );
        // No provider serves the real pairs: the made-up pair's row alone, and without it
        // the refusal.
        let refusal = || {
            Err(crate::http::Response::error(
                409,
                "FX_QUOTES_UNAVAILABLE",
                "none",
            ))
        };
        let answer = body(super::with_made_up(refusal(), Some(row.clone()), 7));
        assert_eq!(
            (&answer["pairs"], &answer["provider"], &answer["as_of"]),
            (&json!([row]), &Value::Null, &json!(7))
        );
        assert_eq!(
            super::with_made_up(refusal(), None, 7)
                .err()
                .unwrap()
                .status,
            409
        );
        // Once its rate is old it is no row any more.
        clock.fetch_add(super::STREAM_FRESH_MS + 1, Ordering::SeqCst);
        assert_eq!(live.latest_made_up(super::STREAM_FRESH_MS), None);
    }

    #[test]
    fn the_ticker_says_the_market_is_closed_for_the_weekend() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicI64, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let friday = rfc3339_ms("2026-11-27T20:59:30Z").unwrap();
        let clock = Arc::new(AtomicI64::new(friday));
        let c = Arc::clone(&clock);
        let live = crate::fx_live::FxLive::with_clock(
            dir.path(),
            Box::new(move || c.load(Ordering::SeqCst)),
        );
        assert_eq!(super::closed_ticker(&live), None);
        clock.store(
            rfc3339_ms("2026-11-28T03:00:00Z").unwrap(),
            Ordering::SeqCst,
        );
        // Nothing held: closed, with no rate.
        let answer = super::closed_ticker(&live).unwrap();
        assert_eq!(
            (&answer["closed"], &answer["pairs"]),
            (&json!(true), &json!([]))
        );
        assert_eq!(
            answer["opens_at"],
            rfc3339_ms("2026-11-29T22:00:00Z").unwrap()
        );
        live.quote(
            "gmo-fx",
            &qrp_provider::Event {
                event: "market.quote".into(),
                epoch: "e1".into(),
                seq: 1,
                at: String::new(),
                data: json!({"symbol": "USD_JPY", "bid": "155.10", "ask": "155.12",
                    "t": "2026-11-27T20:59:30Z"}),
            },
        );
        // Hours later the last rate is still what is shown.
        clock.store(
            rfc3339_ms("2026-11-29T10:00:00Z").unwrap(),
            Ordering::SeqCst,
        );
        let answer = super::closed_ticker(&live).unwrap();
        assert_eq!(answer["pairs"][0]["pair"], "USD_JPY");
        assert_eq!(answer["pairs"][0]["t"], friday);
        assert_eq!(
            (&answer["source"], &answer["provider"]),
            (&json!("closed"), &json!("gmo-fx"))
        );
        // A Service started in the closed hours has no rate: the stored bars' last closes.
        let bar = |t: &str, bid: f64| {
            let t = rfc3339_ms(t).unwrap();
            json!({"t": t, "bid": vec![bid; 4], "ask": vec![bid + 0.5; 4], "ticks": 3,
                "first": t + 1_000, "last": t + 58_000})
            .to_string()
        };
        let file = dir.path().join("fx/live/EUR_JPY/2026-11-27.ndjson");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // The second line is of the closed hours and is not read.
        let lines = [
            bar("2026-11-27T20:58:00Z", 163.5),
            bar("2026-11-27T21:30:00Z", 170.0),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let c = Arc::clone(&clock);
        let again = crate::fx_live::FxLive::with_clock(
            dir.path(),
            Box::new(move || c.load(Ordering::SeqCst)),
        );
        let answer = super::closed_ticker(&again).unwrap();
        let pairs = answer["pairs"].as_array().unwrap();
        let eur = pairs.iter().find(|row| row["pair"] == "EUR_JPY").unwrap();
        assert_eq!((&eur["bid"], &eur["ask"]), (&json!(163.5), &json!(164.0)));
        assert_eq!(eur["t"], rfc3339_ms("2026-11-27T20:58:58Z").unwrap());
        assert_eq!(answer["provider"], Value::Null);
    }

    /// The chart's bars after the view's last minute are all the live bars of the files, however
    /// long ago the view's last minute is (within the days the signals join), not only the
    /// newest the receiver keeps.
    #[test]
    fn the_live_bars_after_the_views_last_minute_are_all_joined() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let minute = 60_000i64;
        // 2025-11-24 17:13 UTC: the last minute the view holds. Now is 9 hours later.
        let held = 29_400_073 * minute;
        let now = held + 540 * minute;
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        let bar = |t: i64, level: f64| qrp_data::FxBar {
            open_time: t * MICROS_PER_MS,
            bid: [level; 4],
            ask: [level + 0.004; 4],
        };
        ingest
            .add_fx_bars("USD_JPY", &[bar(held - minute, 150.0), bar(held, 150.1)])
            .unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        // 500 live minutes after it (more than the receiver keeps), one of them a gap, and one
        // of a minute the view holds (not joined).
        let day = qrp_data::Date((held / 86_400_000) as i32);
        let file = root.join("fx").join("live").join("USD_JPY");
        std::fs::create_dir_all(&file).unwrap();
        let lines: String = (0..=500)
            .map(|k| {
                let t = held + k * minute;
                // (The level moves every 3 minutes: bars of rates that never move are left out,
                // `fx_live::drop_unchanged`.)
                let level = 151.0 + ((k / 3) % 2) as f64 * 0.001;
                format!(
                    "{}\n",
                    json!({"t": t, "bid": vec![level; 4], "ask": vec![level + 0.004; 4], "ticks": 3,
                        "first": t, "last": t + 1, "gap": k == 7})
                )
            })
            .collect();
        std::fs::write(file.join(format!("{day}.ndjson")), lines).unwrap();
        let tail = live_tail(root, &view, "USD_JPY", now, now);
        assert_eq!((tail.bars.len(), tail.gaps), (500, 1));
        assert_eq!(tail.bars[0].open_time, (held + minute) * MICROS_PER_MS);
        // The list says where they end (the chart of a pair not taken in reads up to it, also
        // while closed), and nothing once the view's last minute is older than the tail reaches.
        assert_eq!(
            super::pair_row(root, &view, "USD_JPY", now)["live_to"],
            json!(held + 500 * minute)
        );
        assert_eq!(
            super::pair_row(root, &view, "USD_JPY", held + 11 * 86_400_000)["live_to"],
            Value::Null
        );
        let read = view.fx_bars_with_tail(
            "USD_JPY",
            FxFrame::M1,
            (held - minute) * MICROS_PER_MS,
            now * MICROS_PER_MS,
            DAY_START,
            &tail.bars,
        );
        assert_eq!(read.len(), 502);
        // The view's own minute keeps its values; no minute is missing up to the last.
        assert_eq!((read.bid[3][1], read.bid[3][2]), (150.1, 151.0));
        assert!(
            read.open_times
                .windows(2)
                .all(|w| w[1] - w[0] == minute * MICROS_PER_MS)
        );
        // The shapes read the same minutes: all of them up to the end asked for, none after.
        let shapes = |to: &str| {
            let query = qrp_qql::fx_shapes::compile(&json!({
                "kind": "fx_shapes", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
                "from": "2025-11-25T02:00", "to": to, "k": 2,
            }))
            .unwrap();
            super::shapes_result(root, &view, &query, now).0.unwrap()
        };
        let all = shapes("2025-11-25T11:13");
        assert_eq!(
            (&all["bars_evaluated"], &all["live"]["minutes"]),
            (&json!(502), &json!(500))
        );
        assert_eq!(all["live"]["from"], "2025-11-25T02:14+09:00");
        assert_eq!(all["live"]["may_lack_rates"], 1);
        assert_eq!(all["at"], "2025-11-25T10:34+09:00");
        let some = shapes("2025-11-25T02:23");
        assert_eq!(
            (&some["bars_evaluated"], &some["live"]["minutes"]),
            (&json!(11), &json!(9))
        );
        let held_only = shapes("2025-11-25T02:14");
        assert_eq!(held_only["live"]["minutes"], 0);
        assert_eq!(held_only["live"]["from"], Value::Null);
        // A range that ends at or before the view's last minute reads no file.
        assert!(live_tail(root, &view, "USD_JPY", held, now).bars.is_empty());
        // The view's last minute is too old: nothing is joined.
        let late = now + crate::fx_live::TAIL_DAYS * 86_400_000;
        assert!(
            live_tail(root, &view, "USD_JPY", late, late)
                .bars
                .is_empty()
        );
    }

    #[test]
    fn the_rate_time_is_read_to_the_millisecond() {
        assert_eq!(
            rfc3339_ms("2026-11-25T10:00:01.123456Z"),
            Some(1_795_600_801_123)
        );
        assert_eq!(rfc3339_ms("2026-11-25T10:00:01Z"), Some(1_795_600_801_000));
        assert_eq!(
            rfc3339_ms("2026-11-25T10:00:01.5Z"),
            Some(1_795_600_801_500)
        );
        assert_eq!(rfc3339_ms("now"), None);
    }

    /// 2026-12-31 (Too many open files): a request that waits for its turn holds no view. A view holds files (a sealed Data Plane's
    /// every segment, so about a thousand each), so what the process holds must follow the jobs that run, not the requests that wait.
    /// The rooms are taken by two jobs that do not end, thirty bars are asked for, and the files the process holds are counted.
    #[cfg(unix)]
    #[test]
    fn requests_that_wait_for_their_turn_hold_no_view() {
        crate::alone::run(
            module_path!(),
            "requests_that_wait_for_their_turn_hold_no_view",
            || {
                use qrp_data::schedule::{Priority, Weight};
                use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
                use std::sync::{Arc, Barrier};
                let dir = tempfile::tempdir().unwrap();
                let root = dir.path().to_path_buf();
                let plane = qrp_data::DataPlane::new(&root);
                let mut ingest = plane.ingest().unwrap();
                let bar = |t: i64| qrp_data::FxBar {
                    open_time: t * MICROS_PER_MS,
                    bid: [150.0; 4],
                    ask: [150.004; 4],
                };
                ingest
                    .add_fx_bars(
                        "USD_JPY",
                        &[bar(29_400_000 * 60_000), bar(29_400_001 * 60_000)],
                    )
                    .unwrap();
                ingest.publish().unwrap();
                let open_files = || std::fs::read_dir("/dev/fd").map_or(0, |d| d.count());
                let previews = Arc::new(crate::features::Previews::new(
                    qrp_data::schedule::Scheduler::new(2),
                ));
                let release = Arc::new(AtomicBool::new(false));
                let inside = Arc::new(Barrier::new(3));
                // The two rooms, taken.
                let holders: Vec<_> = (0..2)
                    .map(|_| {
                        let (previews, release, inside) =
                            (previews.clone(), release.clone(), inside.clone());
                        std::thread::spawn(move || {
                            previews.run(Priority::Interactive, Weight::Light, |_| {
                                inside.wait();
                                while !release.load(Ordering::SeqCst) {
                                    std::thread::sleep(std::time::Duration::from_millis(5));
                                }
                            });
                        })
                    })
                    .collect();
                inside.wait();
                let base = open_files();
                let finished = Arc::new(AtomicUsize::new(0));
                let asked: Vec<_> = (0..30)
                    .map(|_| {
                        let (previews, root, finished) =
                            (previews.clone(), root.clone(), finished.clone());
                        std::thread::spawn(move || {
                            let answer = super::bars(
                                &root,
                                &previews,
                                "USD_JPY",
                                "m1",
                                "0",
                                "99999999999999",
                            );
                            finished.fetch_add(1, Ordering::SeqCst);
                            answer.map(|r| r.status).unwrap_or_else(|r| r.status)
                        })
                    })
                    .collect();
                std::thread::sleep(std::time::Duration::from_millis(500));
                let waiting = open_files();
                // A job of the live judgement, the orders' and the signals' priority, comes after the thirty: it is not put behind them.
                let live = {
                    let (previews, finished) = (previews.clone(), finished.clone());
                    std::thread::spawn(move || {
                        previews.run(Priority::Live, Weight::Light, |_| {
                            finished.load(Ordering::SeqCst)
                        })
                    })
                };
                std::thread::sleep(std::time::Duration::from_millis(100));
                release.store(true, Ordering::SeqCst);
                for holder in holders {
                    holder.join().unwrap();
                }
                for ask in asked {
                    assert_eq!(ask.join().unwrap(), 200);
                }
                let before_live = live.join().unwrap();
                println!(
                    "FDS-OUT base {base} waiting {waiting} finished before the live job {before_live}"
                );
                assert!(
                    before_live <= 3,
                    "the live job waited for {before_live} of the screen's reads"
                );
                // Thirty requests wait: the files held do not grow with them (a view each would be thirty more).
                assert!(
                    waiting <= base + 3,
                    "base {base}, thirty requests waiting: {waiting}"
                );
            },
        );
    }
}
