//! The bars of a few seconds made from the ticks this machine wrote down (docs/spec/qql.md
//! §2.9f・§2.9h; the user asked on 2026-12-15 for 5-second bars, a warning when the zoom goes below the minute bars, and Tick support in the crypto screen, and agreed on 2026-12-16 to show them with a notice): the currency rates ([`crate::fx_ticks`]) and the crypto
//! trades ([`crate::crypto_ticks`]). Not the venue's bars:
//!
//! - A tick missed (a reconnect, the Service stopped) is missing from them. A crypto trade the
//!   venue sent again after a reconnect is in them twice (the venue gives its trades no number,
//!   and the reconnects are not written down). The currency rates are written down at least
//!   every [`crate::tick_capture::BEAT_MS`] while they come, so a longer silence while the
//!   market is open is answered as a gap (`gaps`); the crypto trades come only when there is a
//!   trade, so no gap can be told from a quiet second.
//! - A second with no line (a currency rate that did not change, a second without a trade)
//!   has no bar: nothing is filled forward.
//!
//! Read only, by the screens that show the minute bars (api.rs; starting and ending the writing
//! down stays at this machine's own screen). The trials, the signals and the orders do not read
//! them. What is logged is counts and times, no price.
//!
//! Nothing is held between two reads. A read folds the lines into its bars as it reads them
//! (no list of the ticks is made), over at most [`MAX_BARS`] bars of its width: a span longer
//! than that is cut to its newest part, so one read opens at most a few day files.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use qrp_data::Market;
use qrp_data::schedule::{Priority, Weight};
use serde::de::IgnoredAny;
use serde_json::json;

use crate::features::{self, Previews};
use crate::fx_view::MAX_BARS;
use crate::http::Response;
use crate::tick_capture::{BEAT_MS, DAY_MS};

type Answer = Result<Response, Response>;

/// The widths of the bars (seconds), as the screen offers them.
pub const WIDTHS: [i64; 4] = [1, 5, 15, 30];
/// How far past `to` a tick's time may be while lines of ticks before `to` may still come
/// (the lines are in the order received, and a tick is received a little after its time).
const LATE_MS: i64 = 60_000;
/// How much of the end of the newest day file is read for the last tick.
const TAIL_BYTES: u64 = 64 * 1024;
/// A silence between two currency lines longer than this, while the market is open, is a gap
/// (a line comes at least every BEAT_MS while the rates come; the rest is room for a late one).
pub const GAP_MS: i64 = BEAT_MS + 5_000;

/// Which ticks.
#[derive(Clone, Copy)]
pub enum Source {
    /// `fx/ticks/<PAIR>/…`: `[t, received, sent, "bid", "ask"]` (`t` in UTC ms; `received` and
    /// `sent` are ms *after `t`*, not clock times; `sent` may be null; see `fx_ticks.rs`).
    Fx,
    /// `crypto/ticks/<SYMBOL>/…`: `[t, received, sent, "side", "price", "size"]` (`received` and
    /// `sent` are ms after `t`, as for the currency lines).
    Crypto,
}

/// One line's tick.
struct Tick {
    t: i64,
    bid: f64,
    ask: f64,
    size: f64,
}

impl Source {
    fn folder(self) -> [&'static str; 2] {
        match self {
            Source::Fx => ["fx", "ticks"],
            Source::Crypto => ["crypto", "ticks"],
        }
    }

    fn key_of(self, name: &str) -> Result<&'static str, Response> {
        match self {
            Source::Fx => crate::fx_view::pair_of(name),
            Source::Crypto => crate::crypto_view::symbol_of(name),
        }
    }

    /// [`Source::key_of`] for the doors that show: the made-up currency pair too, while it is
    /// on (its rates are written down under its place).
    fn key_shown(self, data_root: &Path, name: &str) -> Result<&'static str, Response> {
        match self {
            Source::Fx => crate::fx_view::pair_shown(data_root, name),
            Source::Crypto => self.key_of(name),
        }
    }

    fn pip_size(self, key: &str) -> f64 {
        match self {
            Source::Fx => qrp_data::fx_pip_size(key),
            Source::Crypto => 1.0,
        }
    }

    fn event(self) -> &'static str {
        match self {
            Source::Fx => "fx_second_bars_view",
            Source::Crypto => "crypto_second_bars_view",
        }
    }

    /// One line's tick; none for a line that is not one.
    fn tick_of(self, line: &str) -> Option<Tick> {
        let number = |text: &str| text.parse::<f64>().ok().filter(|v| v.is_finite());
        match self {
            Source::Fx => {
                let (t, _, _, bid, ask): (i64, IgnoredAny, IgnoredAny, &str, &str) =
                    serde_json::from_str(line).ok()?;
                Some(Tick {
                    t,
                    bid: number(bid)?,
                    ask: number(ask)?,
                    size: 0.0,
                })
            }
            Source::Crypto => {
                let (t, _, _, _, price, size): (
                    i64,
                    IgnoredAny,
                    IgnoredAny,
                    IgnoredAny,
                    &str,
                    &str,
                ) = serde_json::from_str(line).ok()?;
                let price = number(price)?;
                Some(Tick {
                    t,
                    bid: price,
                    ask: price,
                    size: number(size)?,
                })
            }
        }
    }
}

pub fn route(
    source: Source,
    data_root: &Path,
    previews: &Previews,
    method: &str,
    segments: &[&str],
) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", ["bars", key, width, from, to]) => {
            bars(source, data_root, previews, key, width, from, to)
        }
        ("GET", ["held", key]) => held(source, data_root, key),
        _ => return None,
    })
}

fn folder(source: Source, data_root: &Path, key: &str) -> PathBuf {
    let [a, b] = source.folder();
    // The made-up currency pair's are under its place (fx_synthetic.rs).
    let root = match source {
        Source::Fx => crate::fx_synthetic::root_of(data_root, key),
        Source::Crypto => data_root.to_owned(),
    };
    root.join(a).join(b).join(key)
}

/// The day files of a key (`YYYY-MM-DD.ndjson`), oldest first.
fn day_files(source: Source, data_root: &Path, key: &str) -> Vec<(String, PathBuf)> {
    let mut days: Vec<(String, PathBuf)> = std::fs::read_dir(folder(source, data_root, key))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let day = crate::tick_capture::day_of(&name)?.to_owned();
            Some((day, f.path()))
        })
        .collect();
    days.sort();
    days
}

/// The time of the first tick in a file, reading from its start.
fn first_in(source: Source, path: &Path) -> Option<i64> {
    let file = std::fs::File::open(path).ok()?;
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .find_map(|line| source.tick_of(&line).map(|k| k.t))
}

/// The latest tick time in the end of a file.
fn last_in(source: Source, path: &Path) -> Option<i64> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut tail).ok()?;
    let text = String::from_utf8_lossy(&tail);
    // The first line read may be cut (begun before the start read).
    let lines = text.lines().skip(usize::from(start > 0));
    lines.filter_map(|l| source.tick_of(l).map(|k| k.t)).max()
}

/// `GET /api/{fx,crypto}/ticks/held/<key>`: the first and the last tick written down (UTC ms),
/// and the day files there are; `held: null` when none.
fn held(source: Source, data_root: &Path, key: &str) -> Answer {
    let key = source.key_shown(data_root, key)?;
    let files = day_files(source, data_root, key);
    let first = files.iter().find_map(|(_, p)| first_in(source, p));
    let last = files.iter().rev().find_map(|(_, p)| last_in(source, p));
    let held = match (first, last) {
        (Some(first), Some(last)) => json!({"first": first, "last": last, "days": files.len()}),
        _ => json!(null),
    };
    Ok(Response::json(
        200,
        &json!({"pair": key, "held": held, "widths": WIDTHS}),
    ))
}

/// How much of the day files one read of the latest trades reads at most (from the end of the
/// newest one on a first read, or from where the read before ended).
const RECENT_BYTES: u64 = 256 * 1024;
/// The most trades answered (the newest of them).
pub const RECENT_MOST: usize = 200;

/// `GET /api/crypto/ticks/recent/<symbol>[/<day>/<at>]`: the trades written down after the place
/// a read before ended (`next` of its answer: the day file and the byte after its last whole
/// line), in the order received, at most [`RECENT_MOST`] of the newest: `[t, "BUY" | "SELL",
/// price, size]` (the taker's side). Followed by place, not by time, so a trade of the same
/// millisecond as one read before, or one received after a later one, is not left out. A first
/// read (no place) reads the end of the newest day file. At most [`RECENT_BYTES`] are read; more
/// to read than that (the screen was away) jumps to the end of the newest file (`cut: true`), and
/// a day file that ended is read to its end before the next day's from its head. A place
/// after the end of its file (the file is shorter now) is taken as gone: the end of the newest file
/// (`cut: true`). Nothing new answers no trade and the same `next` (the caller keeps following
/// that place; it is not the end of anything). Empty while the
/// symbol is not being written down (`writing`), so trades of a past capture are not shown as new
/// ones. Answers prices, refused to a LAN peer (api.rs, lan.rs, as the crypto `ticks`
/// entries); nothing is logged.
pub fn recent(
    data_root: &Path,
    symbol: &str,
    place: Option<(&str, &str)>,
    writing: &dyn Fn(&str) -> bool,
) -> Answer {
    let source = Source::Crypto;
    let key = source.key_of(symbol)?;
    let place = match place {
        None => None,
        Some((day, at)) => Some((
            crate::tick_capture::day_of(&format!("{day}.ndjson"))
                .map(str::to_owned)
                .ok_or_else(|| Response::error(400, "INVALID_REQUEST", "日は YYYY-MM-DD です"))?,
            at.parse::<u64>()
                .map_err(|_| Response::error(400, "INVALID_REQUEST", "位置はバイトの数です"))?,
        )),
    };
    let started = Instant::now();
    let on = writing(key);
    let mut trades: Vec<(i64, String, f64, f64)> = Vec::new();
    let (mut next, mut cut) = (place.clone(), false);
    if on {
        let files = day_files(source, data_root, key);
        // Where to read from: the place given while its file is there and what follows it fits
        // in one read; else the end of the newest file.
        let mut from = place.as_ref().and_then(|(day, at)| {
            let (day, at) = (day.as_str(), *at);
            let i = files.iter().position(|(d, _)| d == day)?;
            // A place after the end of its file is none (the file is shorter than it was when
            // the place was given): else the read would answer no trade and the same place for
            // as long as the file stays shorter, while trades are written before it.
            if at > std::fs::metadata(&files[i].1).map_or(0, |m| m.len()) {
                return None;
            }
            let after: u64 = files[i..]
                .iter()
                .enumerate()
                .map(|(k, (_, p))| {
                    let len = std::fs::metadata(p).map_or(0, |m| m.len());
                    if k == 0 { len.saturating_sub(at) } else { len }
                })
                .sum();
            (after <= RECENT_BYTES).then_some((i, at, true))
        });
        if from.is_none() && !files.is_empty() {
            let last = files.len() - 1;
            let len = std::fs::metadata(&files[last].1).map_or(0, |m| m.len());
            let at = len.saturating_sub(RECENT_BYTES);
            cut = place.is_some();
            from = Some((last, at, at == 0));
        }
        if let Some((first, mut at, mut whole_line)) = from {
            for (i, (day, path)) in files.iter().enumerate().skip(first) {
                if i > first {
                    (at, whole_line) = (0, true);
                }
                let Some((read, end)) = read_from(path, at) else {
                    break;
                };
                let text = String::from_utf8_lossy(&read);
                // A read begun in the middle of a line skips to the next whole one.
                let mut lines = text.split_inclusive('\n').peekable();
                if !whole_line {
                    lines.next();
                }
                for line in lines.filter(|l| l.ends_with('\n')) {
                    if let Some(trade) = trade_of(line.trim_end()) {
                        trades.push(trade);
                    }
                }
                next = Some((day.clone(), end));
            }
        }
    }
    let skip = trades.len().saturating_sub(RECENT_MOST);
    let rows: Vec<serde_json::Value> = trades[skip..]
        .iter()
        .map(|(t, side, price, size)| json!([t, side, price, size]))
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "pair": key,
            "writing": on,
            "trades": rows,
            "next": next.map(|(day, at)| json!({"day": day, "at": at})),
            "cut": cut || skip > 0,
            "elapsed_ms": started.elapsed().as_millis() as u64,
        }),
    ))
}

/// A file from `at` to its end (at most [`RECENT_BYTES`]), and the place after the last whole
/// line read (`at` when none ended).
fn read_from(path: &Path, at: u64) -> Option<(Vec<u8>, u64)> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut read = Vec::new();
    file.take(RECENT_BYTES).read_to_end(&mut read).ok()?;
    let whole = read.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    read.truncate(whole);
    Some((read, at + whole as u64))
}

/// One line's crypto trade with its side; none for a line that is not one.
fn trade_of(line: &str) -> Option<(i64, String, f64, f64)> {
    let (t, _, _, side, price, size): (i64, IgnoredAny, IgnoredAny, &str, &str, &str) =
        serde_json::from_str(line).ok()?;
    let number = |text: &str| text.parse::<f64>().ok().filter(|v| v.is_finite());
    matches!(side, "BUY" | "SELL").then_some(())?;
    Some((t, side.to_owned(), number(price)?, number(size)?))
}

/// One side's prices of a bar while it is folded.
#[derive(Clone, Copy)]
struct Side {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

/// One bar while it is folded: the open and the close by the tick's time, then by the order
/// the lines were read in (a same-time tick read later closes the bar).
struct Bar {
    opened: (i64, u64),
    closed: (i64, u64),
    bid: Side,
    ask: Side,
    volume: f64,
    ticks: u32,
}

/// How long of `from`..`to` the currency market is open (its weekly close taken out).
fn open_ms(from: i64, to: i64) -> i64 {
    const WEEK_MS: i64 = 7 * DAY_MS;
    let (first, length) = Market::Fx.closed_weekly();
    let mut shut = 0;
    let mut at = first + (from - length - first).div_euclid(WEEK_MS) * WEEK_MS;
    while at < to {
        shut += (to.min(at + length) - from.max(at)).max(0);
        at += WEEK_MS;
    }
    to - from - shut
}

/// What a read folded: the bars, the gaps (the currency rates' silences while open, that touch
/// the span), and how many lines were read.
struct Folded {
    bars: BTreeMap<i64, Bar>,
    gaps: Vec<(i64, i64)>,
    lines: u64,
}

/// The bars of `width` (ms) that begin in `from`..`to`, folded from the day files. Only ticks
/// before `until` (their own time) are taken in (`i64::MAX`: all of them).
fn fold(
    source: Source,
    data_root: &Path,
    key: &str,
    width: i64,
    (from, to): (i64, i64),
    until: i64,
) -> Folded {
    let mut done = Folded {
        bars: BTreeMap::new(),
        gaps: Vec::new(),
        lines: 0,
    };
    // A tick is in the file of the day it was received, its own day or a later one.
    let first_day = qrp_data::Date(from.div_euclid(DAY_MS) as i32).to_string();
    let last_day = qrp_data::Date((to - 1).div_euclid(DAY_MS) as i32 + 1).to_string();
    let mut seq = 0_u64;
    // The latest tick time read so far (the gaps are the silences between the lines).
    let mut before: Option<i64> = None;
    let mut line = String::new();
    'files: for (day, path) in day_files(source, data_root, key) {
        if day < first_day || day > last_day {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let mut reader = BufReader::new(file);
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let Some(tick) = source.tick_of(line.trim_end()) else {
                continue;
            };
            done.lines += 1;
            seq += 1;
            let t = tick.t;
            if let (Source::Fx, Some(was)) = (source, before)
                && t - was > GAP_MS
                && was < to
                && t > from
                && (key == crate::fx_synthetic::PAIR || open_ms(was, t) > GAP_MS)
            {
                done.gaps.push((was, t));
            }
            before = Some(before.map_or(t, |b| b.max(t)));
            if t >= to + LATE_MS {
                break 'files;
            }
            if t >= until {
                continue;
            }
            let start = t.div_euclid(width) * width;
            if start < from || start >= to {
                continue;
            }
            let side = |p: f64| Side {
                open: p,
                high: p,
                low: p,
                close: p,
            };
            let bar = done.bars.entry(start).or_insert(Bar {
                opened: (t, seq),
                closed: (t, seq),
                bid: side(tick.bid),
                ask: side(tick.ask),
                volume: 0.0,
                ticks: 0,
            });
            if (t, seq) < bar.opened {
                bar.opened = (t, seq);
                bar.bid.open = tick.bid;
                bar.ask.open = tick.ask;
            }
            if (t, seq) >= bar.closed {
                bar.closed = (t, seq);
                bar.bid.close = tick.bid;
                bar.ask.close = tick.ask;
            }
            for (side, p) in [(&mut bar.bid, tick.bid), (&mut bar.ask, tick.ask)] {
                side.high = side.high.max(p);
                side.low = side.low.min(p);
            }
            bar.volume += tick.size;
            bar.ticks += 1;
        }
    }
    done
}

/// One minute made of the crypto trades written down: its open, high, low and close (the trade
/// prices), how many lines it is made of, and the times of its first and its
/// last trade (UTC ms).
pub(crate) struct TradeMinute {
    pub t: i64,
    pub prices: [f64; 4],
    pub ticks: u32,
    pub first: i64,
    pub last: i64,
}

/// The minutes of the crypto symbol `key` that begin in `from..to` (UTC ms, both on a minute),
/// made of the trades written down, in time order. A minute with no trade has none: nothing is
/// made up for it. The same lines [`bars`] folds, of the day files the span touches; only the
/// trades before `until` (UTC ms, their own time) are taken in.
pub(crate) fn crypto_minutes(
    data_root: &Path,
    key: &str,
    (from, to): (i64, i64),
    until: i64,
) -> (Vec<TradeMinute>, u64) {
    let folded = fold(Source::Crypto, data_root, key, 60_000, (from, to), until);
    let minutes = folded
        .bars
        .iter()
        .map(|(&t, bar)| TradeMinute {
            t,
            prices: [bar.bid.open, bar.bid.high, bar.bid.low, bar.bid.close],
            ticks: bar.ticks,
            first: bar.opened.0,
            last: bar.closed.0,
        })
        .collect();
    (minutes, folded.lines)
}

/// `GET /api/{fx,crypto}/ticks/bars/<key>/<width>/<from>/<to>`: the bars of `width` seconds (one
/// of [`WIDTHS`]) that begin in `from`..`to` (UTC ms, `to` excluded), in the columns of the
/// minute bars' answer (`t`, the BID and the ASK open/high/low/close; a crypto symbol's both
/// its trade prices, with `volume`), with `ticks` (how many lines each is made of) and, for a
/// currency pair, `gaps` (`[from, to]` of each silence while the market was open). A second
/// with no line has no bar. A span of more than [`MAX_BARS`] bars is cut to its newest part:
/// `truncated` is true and `from` says where the span read began (a cut span may hold no tick
/// at all, so its first bar cannot say it).
fn bars(
    source: Source,
    data_root: &Path,
    previews: &Previews,
    key: &str,
    width: &str,
    from: &str,
    to: &str,
) -> Answer {
    let key = source.key_shown(data_root, key)?;
    let seconds = width
        .parse::<i64>()
        .ok()
        .filter(|w| WIDTHS.contains(w))
        .ok_or_else(|| {
            Response::error(400, "INVALID_WIDTH", "幅は 1・5・15・30(秒)のどれかです")
        })?;
    let (from, to) = crate::crypto_view::range_of(from, to)?;
    let width = seconds * 1000;
    let cut = to - from > width * MAX_BARS as i64;
    let from = if cut {
        to - width * MAX_BARS as i64
    } else {
        from
    };
    let started = Instant::now();
    Ok(previews.run(Priority::Interactive, Weight::Light, |job| {
        let folded = fold(source, data_root, key, width, (from, to), i64::MAX);
        let bars = &folded.bars;
        let n = bars.len();
        let column = |f: &dyn Fn(&Bar) -> f64| bars.values().map(f).collect::<Vec<f64>>();
        let ohlc = |side: fn(&Bar) -> Side| {
            [
                column(&|b| side(b).open),
                column(&|b| side(b).high),
                column(&|b| side(b).low),
                column(&|b| side(b).close),
            ]
        };
        let mut answer = json!({
            "pair": key,
            "frame": format!("s{seconds}"),
            "pip_size": source.pip_size(key),
            "t": bars.keys().collect::<Vec<_>>(),
            "bid": ohlc(|b| b.bid),
            "ask": ohlc(|b| b.ask),
            "ticks": bars.values().map(|b| b.ticks).collect::<Vec<_>>(),
            "total": n,
            "truncated": cut,
            // Where the span read began (after a cut, later than the `from` asked for).
            "from": from,
            "elapsed_ms": started.elapsed().as_millis() as u64,
        });
        match source {
            Source::Fx => answer["gaps"] = json!(folded.gaps),
            Source::Crypto => {
                answer["volume"] = json!(column(&|b| b.volume));
                answer["untraded"] = json!(vec![false; n]);
            }
        }
        let response = Response::json(200, &answer);
        // Counts and times only: no price.
        crate::fx_view::fx_log(
            data_root,
            features::job_line(
                source.event(),
                started,
                "OK",
                job,
                json!({
                    "pair": key, "width_s": seconds, "from": from, "to": to,
                    "bars": n, "gaps": folded.gaps.len(), "lines": folded.lines,
                    "truncated": cut, "bytes": response.body.len(),
                }),
            ),
        );
        response
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// 2024-03-18 00:00 UTC.
    const DAY: i64 = 19_800 * DAY_MS;

    fn write(source: Source, root: &Path, symbol: &str, day: i64, lines: &[Value]) {
        let dir = folder(source, root, symbol);
        std::fs::create_dir_all(&dir).unwrap();
        let name = format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.join(name), text).unwrap();
    }

    fn line(t: i64, price: &str, size: &str) -> Value {
        json!([t, 5, null, "BUY", price, size])
    }

    fn body(answer: Answer) -> (u16, Value) {
        let r = answer.unwrap_or_else(|r| r);
        (r.status, serde_json::from_slice(&r.body).unwrap())
    }

    #[test]
    fn the_latest_trades_are_followed_by_their_place_in_the_files_while_written_down() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let end = DAY + DAY_MS;
        let day = |t: i64| qrp_data::Date(t.div_euclid(DAY_MS) as i32).to_string();
        let path =
            |t: i64| folder(Source::Crypto, root, "BTC_JPY").join(format!("{}.ndjson", day(t)));
        let append = |t: i64, lines: &[Value]| {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(path(t))
                .unwrap();
            for l in lines {
                writeln!(f, "{l}").unwrap();
            }
        };
        let read = |place: Option<&Value>, writing: bool| {
            let at = place.map(|p| (p["day"].as_str().unwrap().to_owned(), p["at"].to_string()));
            body(recent(
                root,
                "BTC_JPY",
                at.as_ref().map(|(d, a)| (d.as_str(), a.as_str())),
                &|_| writing,
            ))
            .1
        };
        // The day before's file, then today's with a line that is not a trade.
        write(
            Source::Crypto,
            root,
            "BTC_JPY",
            end - 1,
            &[line(end - 2_000, "100", "0.1")],
        );
        write(
            Source::Crypto,
            root,
            "BTC_JPY",
            end,
            &[
                json!([end + 1_000, 5, null, "SELL", "101", "0.2"]),
                json!({"epoch": 2}),
            ],
        );
        // A first read: the end of the newest file.
        let first = read(None, true);
        assert_eq!(first["trades"], json!([[end + 1_000, "SELL", 101.0, 0.2]]));
        assert_eq!(first["next"]["day"], day(end));
        assert_eq!(first["cut"], false);
        // Then from its place: a trade of the same millisecond, one received after a later one,
        // and half a line (written later) are followed without leaving any out.
        append(
            end,
            &[
                line(end + 1_000, "101", "0.3"),
                line(end + 500, "102", "0.4"),
            ],
        );
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(path(end))
                .unwrap();
            write!(f, "[{}, 5, null, \"BUY\", \"10", end + 2_000).unwrap();
        }
        let second = read(Some(&first["next"]), true);
        assert_eq!(
            second["trades"],
            json!([
                [end + 1_000, "BUY", 101.0, 0.3],
                [end + 500, "BUY", 102.0, 0.4]
            ])
        );
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(path(end))
                .unwrap();
            writeln!(f, "3\", \"0.5\"]").unwrap();
        }
        let third = read(Some(&second["next"]), true);
        assert_eq!(third["trades"], json!([[end + 2_000, "BUY", 103.0, 0.5]]));
        // A day that ended is read to its end, then the next day's file from its head.
        append(end, &[line(end + 3_000, "104", "0.1")]);
        write(
            Source::Crypto,
            root,
            "BTC_JPY",
            end + DAY_MS,
            &[line(end + DAY_MS + 1, "105", "0.1")],
        );
        let fourth = read(Some(&third["next"]), true);
        assert_eq!(
            fourth["trades"],
            json!([
                [end + 3_000, "BUY", 104.0, 0.1],
                [end + DAY_MS + 1, "BUY", 105.0, 0.1]
            ])
        );
        assert_eq!(fourth["next"]["day"], day(end + DAY_MS));
        // Nothing new: none, at the same place.
        let fifth = read(Some(&fourth["next"]), true);
        assert_eq!(fifth["trades"], json!([]));
        assert_eq!(fifth["next"], fourth["next"]);
        // Not written down now: none, though the files are there.
        let off = read(None, false);
        assert_eq!(
            (off["trades"].clone(), off["writing"].clone()),
            (json!([]), json!(false))
        );
        // More than the most: the newest of them.
        let many: Vec<Value> = (0..RECENT_MOST as i64 + 5)
            .map(|i| line(end + DAY_MS + 10 + i, "1", "1"))
            .collect();
        append(end + DAY_MS, &many);
        let cut = read(Some(&fifth["next"]), true);
        assert_eq!(cut["trades"].as_array().unwrap().len(), RECENT_MOST);
        assert_eq!(cut["trades"][0][0], end + DAY_MS + 15);
        assert_eq!(cut["cut"], true);
        // More to read than one read: to the end of the newest file.
        let big: Vec<Value> = (0..10_000)
            .map(|i| line(end + DAY_MS + 1_000 + i, "1", "1"))
            .collect();
        append(end + DAY_MS, &big);
        let jumped = read(Some(&cut["next"]), true);
        assert_eq!(jumped["cut"], true);
        assert_eq!(
            jumped["trades"].as_array().unwrap().last().unwrap()[0],
            end + DAY_MS + 1_000 + 9_999
        );
        // Not a place: refused.
        let (status, _) = body(recent(root, "BTC_JPY", Some(("x", "0")), &|_| true));
        assert_eq!(status, 400);
    }

    /// Following the place through many appends, half lines and a change of day: every trade comes
    /// once, in the order written, and an answer with no trade keeps the place (旧Issue 1990: the
    /// same `next` with no row is the idle answer, and the next read goes on from it).
    #[test]
    fn following_the_place_through_appends_half_lines_and_a_new_day_loses_and_repeats_nothing() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = |day: i64| {
            folder(Source::Crypto, root, "BTC_JPY")
                .join(format!("{}.ndjson", qrp_data::Date(day as i32)))
        };
        std::fs::create_dir_all(folder(Source::Crypto, root, "BTC_JPY")).unwrap();
        let first_day = DAY.div_euclid(DAY_MS);
        let read = |place: &Option<(String, String)>| {
            body(recent(
                root,
                "BTC_JPY",
                place.as_ref().map(|(d, a)| (d.as_str(), a.as_str())),
                &|_| true,
            ))
            .1
        };
        // Day one has a trade before the first read, so the place is set.
        std::fs::write(path(first_day), format!("{}\n", line(DAY, "1", "1"))).unwrap();
        let mut got: Vec<i64> = Vec::new();
        let mut place: Option<(String, String)> = None;
        let mut idle = 0;
        let mut note = |answer: &Value, place: &mut Option<(String, String)>| {
            assert_eq!(answer["cut"], false, "{answer}");
            let rows = answer["trades"].as_array().unwrap();
            for row in rows {
                got.push(row[0].as_i64().unwrap());
            }
            *place = Some((
                answer["next"]["day"].as_str().unwrap().to_owned(),
                answer["next"]["at"].to_string(),
            ));
            rows.len()
        };
        let first = read(&place);
        note(&first, &mut place);
        let mut written = vec![DAY];
        let mut seed = 7_u64;
        let mut t = DAY;
        for round in 0..400 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            // Half of the rounds write nothing (the idle answer); the day changes at the 200th.
            let day = first_day + i64::from(round >= 200);
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path(day))
                .unwrap();
            let n = if seed >> 60 < 8 { 0 } else { (seed >> 40) % 7 };
            for _ in 0..n {
                t += 1;
                written.push(t);
                let text = format!("{}\n", line(t, "1", "1"));
                // Some lines are written in two pieces, with a read between them.
                if seed & 1 == 1 {
                    let (a, b) = text.split_at(text.len() / 2);
                    write!(file, "{a}").unwrap();
                    let mid = read(&place);
                    note(&mid, &mut place);
                    write!(file, "{b}").unwrap();
                } else {
                    write!(file, "{text}").unwrap();
                }
            }
            drop(file);
            let answer = read(&place);
            let rows = note(&answer, &mut place);
            if n == 0 {
                assert_eq!(rows, 0);
                idle += 1;
            }
        }
        assert!(idle > 20, "{idle}");
        let last = read(&place);
        note(&last, &mut place);
        assert_eq!(got, written, "every trade once, in the order written");
        assert_eq!(
            place.unwrap().0,
            qrp_data::Date((first_day + 1) as i32).to_string()
        );
    }

    /// A place after the end of its file (the file is shorter than it was) is taken as gone: the
    /// answer jumps to the end of the newest file and says so, and goes on from there; it does not
    /// answer no trade and the same place for as long as the file stays shorter.
    #[test]
    fn a_place_after_the_end_of_its_file_is_taken_as_gone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let day = DAY.div_euclid(DAY_MS);
        let name = qrp_data::Date(day as i32).to_string();
        let file = folder(Source::Crypto, root, "BTC_JPY").join(format!("{name}.ndjson"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let many: String = (0..50)
            .map(|i| format!("{}\n", line(DAY + i, "1", "1")))
            .collect();
        std::fs::write(&file, &many).unwrap();
        let first = body(recent(root, "BTC_JPY", None, &|_| true)).1;
        let at = first["next"]["at"].to_string();
        // The file is replaced by a shorter one that holds new trades.
        let shorter: String = (0..3)
            .map(|i| format!("{}\n", line(DAY + 9_000 + i, "2", "1")))
            .collect();
        std::fs::write(&file, &shorter).unwrap();
        let again = body(recent(root, "BTC_JPY", Some((&name, &at)), &|_| true)).1;
        assert_eq!(again["cut"], true, "{again}");
        assert_eq!(again["trades"].as_array().unwrap().len(), 3);
        assert_eq!(again["next"]["at"], shorter.len());
        // And from its new place it follows as before.
        let place = again["next"]["at"].to_string();
        let idle = body(recent(root, "BTC_JPY", Some((&name, &place)), &|_| true)).1;
        assert_eq!(
            (idle["trades"].clone(), idle["cut"].clone()),
            (json!([]), json!(false))
        );
    }

    #[test]
    fn the_trades_are_folded_into_bars_of_seconds_by_their_own_time() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        // Two lines out of time order in the first second, a same-time pair (the later read
        // closes), a line that is not a trade, a second without trades, and the last trades of
        // the day received after midnight (in the next day's file).
        let end = DAY + DAY_MS;
        write(
            Source::Crypto,
            root,
            "BTC_JPY",
            DAY,
            &[
                line(end - 3_000 + 400, "101", "0.5"),
                line(end - 3_000 + 100, "100", "0.25"),
                json!(["not", "a", "trade"]),
                line(end - 3_000 + 700, "99", "1"),
                line(end - 3_000 + 700, "98", "1"),
                line(end - 1_000 + 10, "105", "2"),
            ],
        );
        write(
            Source::Crypto,
            root,
            "BTC_JPY",
            end,
            &[
                line(end - 1_000 + 900, "106", "1"),
                line(end + 5, "200", "1"),
            ],
        );
        let path = |w: i64, from: i64, to: i64| {
            route(
                Source::Crypto,
                root,
                &previews,
                "GET",
                &[
                    "bars",
                    "BTC_JPY",
                    &w.to_string(),
                    &from.to_string(),
                    &to.to_string(),
                ],
            )
            .unwrap()
        };
        let (status, one) = body(path(1, end - 3_000, end));
        assert_eq!(status, 200, "{one}");
        assert_eq!(one["frame"], "s1");
        assert_eq!(one["t"], json!([end - 3_000, end - 1_000]));
        assert_eq!(
            one["bid"],
            json!([[100.0, 105.0], [101.0, 106.0], [98.0, 105.0], [98.0, 106.0]])
        );
        assert_eq!(one["ask"], one["bid"]);
        assert_eq!(one["volume"], json!([2.75, 3.0]));
        assert_eq!(one["ticks"], json!([4, 2]));
        assert_eq!(one["truncated"], false);
        // Five seconds: one bar of all of them.
        let five = body(path(5, end - 5_000, end)).1;
        assert_eq!(five["t"], json!([end - 5_000]));
        assert_eq!(five["bid"], json!([[100.0], [106.0], [98.0], [106.0]]));
        // A span of more than MAX_BARS bars keeps its newest part.
        let long = body(path(1, DAY - 10 * DAY_MS, end)).1;
        assert_eq!((&long["truncated"], &long["t"]), (&json!(true), &one["t"]));
        assert_eq!(long["from"], end - 5_000_000);
        // What is not a width, a symbol or a range.
        for (w, f, t, code) in [
            ("2", "0", "1", "INVALID_WIDTH"),
            ("60", "0", "1", "INVALID_WIDTH"),
            ("1", "5", "5", "INVALID_RANGE"),
            ("1", "x", "5", "INVALID_RANGE"),
        ] {
            let r = route(
                Source::Crypto,
                root,
                &previews,
                "GET",
                &["bars", "BTC_JPY", w, f, t],
            )
            .unwrap();
            assert_eq!(body(r).1["error"]["code"], code);
        }
        let r = route(
            Source::Crypto,
            root,
            &previews,
            "GET",
            &["bars", "DOGE_JPY", "1", "0", "1"],
        )
        .unwrap();
        assert_eq!(body(r).1["error"]["code"], "CRYPTO_SYMBOL_NOT_FOUND");
        // Held: the first and the last trade's time.
        let held =
            body(route(Source::Crypto, root, &previews, "GET", &["held", "BTC_JPY"]).unwrap()).1;
        assert_eq!(
            held["held"],
            json!({"first": end - 3_000 + 400, "last": end + 5, "days": 2})
        );
        let none =
            body(route(Source::Crypto, root, &previews, "GET", &["held", "ETH_JPY"]).unwrap()).1;
        assert_eq!(none["held"], json!(null));
        // The log has no price.
        let log: String = std::fs::read_dir(root.join("fx/log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        assert!(
            log.contains("crypto_second_bars_view") && !log.contains("\"bid\""),
            "{log}"
        );
    }

    #[test]
    fn the_end_of_a_long_file_is_read_for_the_last_trade() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let lines: Vec<Value> = (0..5_000).map(|i| line(DAY + i * 10, "1", "1")).collect();
        write(Source::Crypto, root, "XRP_JPY", DAY, &lines);
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        let held =
            body(route(Source::Crypto, root, &previews, "GET", &["held", "XRP_JPY"]).unwrap()).1;
        assert_eq!(
            held["held"],
            json!({"first": DAY, "last": DAY + 49_990, "days": 1})
        );
    }
}

#[cfg(test)]
mod fx_tests {
    use super::*;
    use serde_json::Value;

    /// 2026-12-16 00:00 UTC, a Wednesday (the market open all day).
    const WED: i64 = 20_803 * DAY_MS;

    fn body(answer: Answer) -> Value {
        serde_json::from_slice(&answer.unwrap_or_else(|r| r).body).unwrap()
    }

    /// The made-up pair's rates are read from under its place while the pair is on: the same
    /// answers as a real pair's, a silence on the weekend a gap too (it has no close), and
    /// nothing of it under the data root itself. Off, it is no pair.
    #[test]
    fn the_made_up_pairs_bars_of_seconds_are_read_from_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pair = crate::fx_synthetic::PAIR;
        // 2026-12-19 00:00 UTC, a Saturday.
        let sat = WED + 3 * DAY_MS;
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        let get = |segments: &[&str]| {
            let answer = route(Source::Fx, root, &previews, "GET", segments).unwrap();
            let status = answer.as_ref().map_or_else(|r| r.status, |r| r.status);
            (status, body(answer))
        };
        let span = [sat.to_string(), (sat + 60_000).to_string()];
        let bars = ["bars", pair, "1", &span[0], &span[1]];
        assert_eq!(get(&["held", pair]).0, 404);
        assert_eq!(get(&bars).0, 404);
        crate::fx_synthetic::turn_on(root).unwrap();
        assert_eq!(get(&["held", pair]).1["held"], Value::Null);
        let path = crate::fx_synthetic::dir(root).join("fx/ticks").join(pair);
        std::fs::create_dir_all(&path).unwrap();
        let rate = |t: i64, bid: &str, ask: &str| json!([t, 20, 3, bid, ask]).to_string();
        let lines = [
            rate(sat + 100, "100.100", "100.104"),
            rate(sat + 600, "100.110", "100.113"),
            rate(sat + 40_600, "100.200", "100.204"),
        ];
        std::fs::write(
            path.join(format!("{}.ndjson", qrp_data::Date((sat / DAY_MS) as i32))),
            lines.join("\n") + "\n",
        )
        .unwrap();
        let (status, held) = get(&["held", pair]);
        assert_eq!(status, 200, "{held}");
        assert_eq!(
            held["held"],
            json!({"first": sat + 100, "last": sat + 40_600, "days": 1})
        );
        let (status, read) = get(&bars);
        assert_eq!(status, 200, "{read}");
        assert_eq!(read["t"], json!([sat, sat + 40_000]));
        assert_eq!(read["bid"][3], json!([100.11, 100.2]));
        assert_eq!(read["ticks"], json!([2, 1]));
        assert_eq!(read["gaps"], json!([[sat + 600, sat + 40_600]]));
        assert!(!root.join("fx/ticks").exists());
        // A real pair's is read from the data root as before: none here.
        assert_eq!(get(&["held", "USD_JPY"]).1["held"], Value::Null);
        crate::fx_synthetic::turn_off(root).unwrap();
        assert_eq!(get(&["held", pair]).0, 404);
    }

    #[test]
    fn the_rates_are_folded_into_bid_and_ask_bars_and_a_silence_while_open_is_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = folder(Source::Fx, root, "USD_JPY");
        std::fs::create_dir_all(&path).unwrap();
        let rate = |t: i64, bid: &str, ask: &str| json!([t, 20, 3, bid, ask]).to_string();
        let lines = [
            rate(WED + 100, "155.100", "155.104"),
            rate(WED + 600, "155.110", "155.113"),
            rate(WED + 900, "155.090", "155.095"),
            // A beat 10 s later: no gap.
            rate(WED + 10_900, "155.090", "155.095"),
            // 40 s of silence: a gap.
            rate(WED + 50_900, "155.200", "155.204"),
        ];
        std::fs::write(
            path.join(format!("{}.ndjson", qrp_data::Date((WED / DAY_MS) as i32))),
            lines.join("\n") + "\n",
        )
        .unwrap();
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        let read = |w: &str, from: i64, to: i64| {
            body(
                route(
                    Source::Fx,
                    root,
                    &previews,
                    "GET",
                    &["bars", "USD_JPY", w, &from.to_string(), &to.to_string()],
                )
                .unwrap(),
            )
        };
        let one = read("1", WED, WED + 60_000);
        assert_eq!(one["frame"], "s1");
        assert_eq!(one["pip_size"], 0.01);
        assert_eq!(one["t"], json!([WED, WED + 10_000, WED + 50_000]));
        assert_eq!(one["bid"][0][0], 155.1);
        assert_eq!(one["bid"][1][0], 155.11);
        assert_eq!(one["bid"][2][0], 155.09);
        assert_eq!(one["bid"][3][0], 155.09);
        assert_eq!(one["ask"][1][0], 155.113);
        assert_eq!(one["ticks"], json!([3, 1, 1]));
        assert_eq!(one["gaps"], json!([[WED + 10_900, WED + 50_900]]));
        assert!(one.get("volume").is_none());
        // A span that does not touch the silence has no gap.
        assert_eq!(read("5", WED, WED + 10_000)["gaps"], json!([]));
        let held = body(route(Source::Fx, root, &previews, "GET", &["held", "USD_JPY"]).unwrap());
        assert_eq!(
            held["held"],
            json!({"first": WED + 100, "last": WED + 50_900, "days": 1})
        );
        let unknown =
            body(route(Source::Fx, root, &previews, "GET", &["held", "XXX_JPY"]).unwrap());
        assert_eq!(unknown["error"]["code"], "FX_PAIR_NOT_FOUND");
    }

    #[test]
    fn the_weekly_close_is_not_a_gap() {
        let (first, length) = Market::Fx.closed_weekly();
        // The whole close, and a minute either side of it.
        assert_eq!(open_ms(first - 60_000, first + length + 60_000), 120_000);
        assert_eq!(
            open_ms(first + 7 * DAY_MS - 30_000, first + 7 * DAY_MS + 1_000),
            30_000
        );
        assert_eq!(open_ms(WED, WED + 40_000), 40_000);
    }
}
