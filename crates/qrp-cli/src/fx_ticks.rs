//! The rates of a few pairs written down, to measure how far a rate moves in the time an order
//! takes (docs/spec/qql.md §2.9f; the user's permission 2026-12-05, "足す(14日・3ペア)", and
//! 2026-12-15 a rolling year as the crypto trades', the card 「揃える」). Off unless a person
//! starts it at this machine's own screen.
//!
//! - `<data_root>/fx/ticks/<PAIR>/<UTC day>.ndjson`: one line `[t, received, sent, "bid",
//!   "ask"]` for each rate whose BID or ASK is not the last line's (`t`: the rate's own time,
//!   UTC ms; `received`: how long after `t` it came here, by this machine's clock; `sent`:
//!   how long after `t` the provider sent it, or null; both ms). The venue sends a rate about
//!   every 100 ms whether it moved or not (848,000 a day of each pair, 2026-12-04), so the
//!   ones that say nothing new are left out, but for one every [`BEAT_MS`]: a line says the
//!   rates were coming.
//! - It goes on until a person stops it; the day files older than [`KEEP_DAYS`], and the
//!   oldest days while the files are over [`MAX_BYTES`], are deleted day by day
//!   (tick_capture.rs). A start of before, with its days, goes on without them while they
//!   have not passed.
//! - The lines are written by a thread of their own: the receiver of the rates only hands
//!   them over (the path from a rate to a signal does not wait for the disk). The vessel
//!   (state, limits, writer) is shared with the crypto trades (tick_capture.rs).
//! - The made-up pair's rates (fx_synthetic.rs) are written down under its place
//!   (`<data_root>/synth-fx/fx/ticks/XTS_JPY/…`, the same lines) for as long as the pair is
//!   on, with limits of their own ([`MADE_UP_KEEP_DAYS`], [`MADE_UP_MAX_BYTES`]): no person
//!   starts or stops that, the real pairs' three do not count it, and it goes with the place
//!   (the user's decision 2026-12-20).
//! - What is read out is pips only (`GET /api/fx/ticks/drift/...`): no entry answers a price.
//!   The trials, the signals and the orders do not read these files.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use qrp_data::FX_REAL_PAIRS;
use serde_json::{Value, json};

use crate::http::Response;
use crate::tick_capture::{self, BEAT_MS, DAY_MS, Kind};

type Answer = Result<Response, Response>;

/// The most the files may hold together (about 17 MB a weekday of the three pairs, the
/// production files of 2026-12-13 and 14).
pub const MAX_BYTES: u64 = 10 * (1 << 30);
/// The days kept (about half a year: the user 2026-12-18, a year before),
/// and the most pairs.
pub const KEEP_DAYS: i64 = 183;
pub const MAX_PAIRS: usize = 3;
const DEFAULT_PAIRS: [&str; 3] = ["USD_JPY", "EUR_JPY", "GBP_JPY"];
const HOUR_MS: i64 = 3_600_000;
const JST_MS: i64 = 9 * HOUR_MS;

/// The currency rates' kind of the shared vessel.
static KIND: Kind = Kind {
    folder: ["fx", "ticks"],
    keys: &FX_REAL_PAIRS,
    default_keys: &DEFAULT_PAIRS,
    max_keys: MAX_PAIRS,
    max_days: KEEP_DAYS,
    max_bytes: MAX_BYTES,
    code: "FX_TICKS",
    log: "fx ticks",
    noun: "ペア",
    example: "USD_JPY",
    table: "取り込みの表",
};

/// The days and the bytes kept of the made-up pair's rates (a rate every half second, each a
/// line: about 8 MB a day).
pub const MADE_UP_KEEP_DAYS: i64 = 7;
pub const MADE_UP_MAX_BYTES: u64 = 256 * (1 << 20);
const MADE_UP_PAIRS: [&str; 1] = [qrp_data::FX_SYNTHETIC_PAIR];

/// The made-up pair's rates: the same vessel under the pair's place.
static MADE_UP: Kind = Kind {
    folder: ["fx", "ticks"],
    keys: &MADE_UP_PAIRS,
    default_keys: &MADE_UP_PAIRS,
    max_keys: 1,
    max_days: MADE_UP_KEEP_DAYS,
    max_bytes: MADE_UP_MAX_BYTES,
    code: "FX_TICKS",
    log: "fx ticks (made-up pair)",
    noun: "ペア",
    example: qrp_data::FX_SYNTHETIC_PAIR,
    table: "架空の通貨ペア",
};

/// The rates written down (the shared vessel, tick_capture.rs, with the line of a rate).
pub struct Capture(tick_capture::Capture);

impl Capture {
    /// What `data_root` holds, taken up again unless it was stopped (tick_capture.rs).
    pub fn open(data_root: &Path, now: i64) -> Arc<Capture> {
        Arc::new(Capture(tick_capture::Capture::open(data_root, &KIND, now)))
    }

    /// The made-up pair's rates under `place` (the pair's place, on), written down from now
    /// on: what was begun there before goes on, and what ended (full, a write that failed) is
    /// begun again.
    pub fn open_made_up(place: &Path, now: i64) -> Arc<Capture> {
        let capture = tick_capture::Capture::open(place, &MADE_UP, now);
        capture.start(now);
        Arc::new(Capture(capture))
    }

    /// One rate, as it came (`bid` and `ask` in the provider's own text). Called by the
    /// receiver of the rates at every rate: while nothing is written down it reads one flag.
    pub fn note(
        &self,
        pair: &'static str,
        (bid, ask): (&str, &str),
        t: i64,
        received: i64,
        sent: Option<i64>,
    ) {
        self.0.note(pair, Some((bid, ask)), received, || {
            format!(
                "{}\n",
                json!([t, received - t, sent.map(|sent| sent - t), bid, ask])
            )
        });
    }

    #[cfg(test)]
    pub(crate) fn flush(&self) {
        self.0.flush();
    }

    /// `GET /api/fx/ticks/capture`.
    pub fn read(&self) -> Answer {
        Ok(Response::json(200, &self.0.said()))
    }

    /// `PUT /api/fx/ticks/capture`: `{human_confirmed: true, pairs?}` starts it,
    /// `{human_confirmed: true, stop: true}` ends it.
    pub fn put(&self, body: &Value, now: i64) -> Answer {
        self.0.put(body, now).map(|said| Response::json(200, &said))
    }
}

// ---------------------------------------------------------------------------------------
// The reading: how far the rates moved after so long.

/// How long after a rate its move is read (ms).
const DELAYS_MS: [i64; 7] = [50, 100, 200, 500, 1_000, 2_000, 5_000];
/// A line older than this at the time read (three of [`BEAT_MS`]) says the rates had stopped
/// coming (closed, or the connection): that pair of rates is not counted.
const STALE_MS: i64 = 3 * BEAT_MS;
/// The longest period one read sums.
const MAX_READ_DAYS: i64 = 31;
/// The moves are counted by the tenth of a pip, from -[`MOST_PIPS`] to +[`MOST_PIPS`] (a
/// move beyond is counted at the end).
const MOST_PIPS: f64 = 50.0;
const BINS: usize = 1_001;

/// The moves of one side after one delay.
#[derive(Clone)]
struct Moves {
    count: u64,
    sum: f64,
    sizes: f64,
    bins: Vec<u32>,
}

impl Default for Moves {
    fn default() -> Self {
        Moves {
            count: 0,
            sum: 0.0,
            sizes: 0.0,
            bins: vec![0; BINS],
        }
    }
}

impl Moves {
    fn add(&mut self, pips: f64) {
        self.count += 1;
        self.sum += pips;
        self.sizes += pips.abs();
        let at = ((pips.clamp(-MOST_PIPS, MOST_PIPS) + MOST_PIPS) * 10.0).round() as usize;
        self.bins[at.min(BINS - 1)] += 1;
    }

    /// The move that `share` of them are at or under.
    fn at(&self, share: f64) -> Option<f64> {
        let wanted = (self.count as f64 * share).ceil().max(1.0) as u64;
        let mut seen = 0u64;
        self.bins
            .iter()
            .position(|n| {
                seen += u64::from(*n);
                seen >= wanted
            })
            .filter(|_| self.count > 0)
            .map(|at| (at as f64 / 10.0 - MOST_PIPS) * 10.0)
            .map(|tenths| tenths.round() / 10.0)
    }

    fn json(&self) -> Value {
        let mean =
            |v: f64| (self.count > 0).then_some((v / self.count as f64 * 1000.0).round() / 1000.0);
        json!({"mean_pips": mean(self.sum), "mean_abs_pips": mean(self.sizes),
            "median_pips": self.at(0.5), "p95_pips": self.at(0.95)})
    }
}

/// The moves after each delay: of the ASK against a buy, of the BID against a sell.
#[derive(Clone, Default)]
struct Drift {
    of: [(Moves, Moves); DELAYS_MS.len()],
}

impl Drift {
    fn json(&self) -> Value {
        let rows: Vec<Value> = DELAYS_MS
            .iter()
            .zip(&self.of)
            .map(|(delay, (buy, sell))| {
                json!({"delay_ms": delay, "count": buy.count, "buy": buy.json(),
                    "sell": sell.json()})
            })
            .collect();
        json!(rows)
    }
}

/// `GET /api/fx/ticks/drift/<pair>/<from>/<to>` (`from`, `to`: UTC ms, by the rates' own
/// times): for each rate written down, how far the rate had moved against an order
/// [`DELAYS_MS`] later, in pips (worse for the one who orders is positive: the ASK up for a
/// buy, the BID down for a sell). No price is answered.
pub fn drift(data_root: &Path, pair: &str, from: &str, to: &str) -> Answer {
    let pair = crate::fx_view::pair_of(pair)?;
    let ms = |text: &str| {
        text.parse::<i64>()
            .ok()
            .filter(|v| v.unsigned_abs() < 1 << 50)
    };
    let range = |message: &str| Response::error(400, "INVALID_RANGE", message);
    let (Some(from), Some(to)) = (ms(from), ms(to)) else {
        return Err(range("from と to は UTC のミリ秒（整数）です"));
    };
    if from >= to {
        return Err(range("from は to より前にします"));
    }
    if to - from > MAX_READ_DAYS * DAY_MS {
        return Err(range(&format!("期間は{MAX_READ_DAYS}日までです")));
    }
    let pip = if pair.ends_with("_JPY") { 0.01 } else { 0.0001 };
    let dir = data_root.join("fx").join("ticks").join(pair);
    let mut all = Drift::default();
    let mut hours: BTreeMap<i64, Drift> = BTreeMap::new();
    let (mut days_read, mut rates, mut lines_unreadable) = (0u64, 0u64, 0u64);
    // A day's file at a time (a line is in the file of the day it came on): the moves across
    // midnight in UTC are not counted.
    for day in from.div_euclid(DAY_MS)..=to.div_euclid(DAY_MS) {
        let name = format!("{}.ndjson", qrp_data::Date(day as i32));
        let Ok(text) = std::fs::read_to_string(dir.join(name)) else {
            continue;
        };
        days_read += 1;
        let mut ticks: Vec<(i64, f64, f64)> = Vec::new();
        for line in text.lines() {
            let read = serde_json::from_str::<Value>(line).ok().and_then(|line| {
                let price = |at: usize| line[at].as_str()?.parse::<f64>().ok();
                Some((line[0].as_i64()?, price(3)?, price(4)?))
            });
            match read {
                Some(tick) => ticks.push(tick),
                None => lines_unreadable += 1,
            }
        }
        // By the rates' own times (they come nearly so already).
        ticks.sort_by_key(|tick| tick.0);
        rates += ticks.len() as u64;
        let Some(last) = ticks.last().map(|tick| tick.0) else {
            continue;
        };
        for (nth, delay) in DELAYS_MS.iter().enumerate() {
            // The last rate at or before the time read, found from where the one before's was.
            let mut then = 0usize;
            for (at, (t, bid, ask)) in ticks.iter().enumerate() {
                if !(from..to).contains(t) || t + delay > last {
                    continue;
                }
                then = then.max(at);
                while ticks.get(then + 1).is_some_and(|next| next.0 <= t + delay) {
                    then += 1;
                }
                let (seen, bid_then, ask_then) = ticks[then];
                if t + delay - seen > STALE_MS {
                    continue;
                }
                let (buy, sell) = ((ask_then - ask) / pip, (bid - bid_then) / pip);
                let hour = (t + JST_MS).div_euclid(HOUR_MS).rem_euclid(24);
                for drift in [&mut all, hours.entry(hour).or_default()] {
                    drift.of[nth].0.add(buy);
                    drift.of[nth].1.add(sell);
                }
            }
        }
    }
    let hours: Vec<Value> = hours
        .iter()
        .map(|(hour, drift)| json!({"hour": hour, "delays": drift.json()}))
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "pair": pair, "from": from, "to": to,
            "delays": all.json(), "hours": hours,
            "days_read": days_read, "rates": rates, "lines_unreadable": lines_unreadable,
            "notes": [
                "書き留めたティック（BID か ASK が変わったときの1行と、変わらなくても10秒ごとの1行）ごとに、その delay_ms 後の時点で最後に届いていたティックまで、値がどれだけ動いたかです。buy は ASK の上がった分、sell は BID の下がった分（注文する側に不利な向きが正）。pips だけで、値は返しません",
                "時刻はティック自身の時刻（取引元の時計）どうしで測ります。count は数えた組の数で、買いと売りで同じです。その時点の行が30秒より古い組（休場・配信が止まった）と、日（UTC）をまたぐ組は数えません",
                "mean_pips は向きつきの平均（0 に近いのがふつう）、mean_abs_pips は大きさの平均、median_pips・p95_pips は 0.1 pips 刻みの中央と95%点（±50 pips を超える動きは端に数えます）。遅れが長いほど mean_abs_pips と p95_pips が大きくなる分が、遅れで増える滑りの見込みです",
                "これは値の動きだけで、会社が成行をどの値で約定させるかは入っていません。実際の注文の滑りは /api/fx/slippage の orders・closes を読みます",
                "取引元のティックは約0.1秒おきに届くので（2026-12-04 の本番で1ペア1日 約85万件）、0.1秒より短い遅れは分けて読めません（delay_ms 50 は、ほぼ「同じティックのまま」です）",
                "hours は日本時間の時（0〜23、ティックの時刻）ごとの同じ表です",
            ],
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|r| r);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// 2024-03-18 00:00 UTC (09:00 in Japan).
    const DAY: i64 = 19_800 * DAY_MS;

    fn lines(root: &Path, pair: &str, day: i64) -> Vec<Value> {
        let name = format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        std::fs::read_to_string(root.join("fx/ticks").join(pair).join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn the_rates_that_changed_are_written_down_from_the_start_to_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let capture = Capture::open(root, DAY);
        // Off: nothing is written, whatever comes.
        capture.note("USD_JPY", ("150.000", "150.004"), DAY, DAY + 5, None);
        assert_eq!(body(capture.read()).1["capturing"], false);
        assert!(!root.join("fx/ticks/USD_JPY").exists());
        // Started by a person only, with pairs of the table, and no days (it rolls).
        for (wrong, code) in [
            (json!({}), "HUMAN_CONFIRMATION_REQUIRED"),
            (
                json!({"human_confirmed": true, "days": 14}),
                "INVALID_REQUEST",
            ),
            (
                json!({"human_confirmed": true, "pairs": ["XXX_JPY"]}),
                "INVALID_REQUEST",
            ),
            (
                json!({"human_confirmed": true, "pairs": ["USD_JPY", "EUR_JPY", "GBP_JPY", "AUD_JPY"]}),
                "INVALID_REQUEST",
            ),
        ] {
            assert_eq!(body(capture.put(&wrong, DAY)).1["error"]["code"], code);
        }
        let (status, started) = body(capture.put(&json!({"human_confirmed": true}), DAY));
        assert_eq!(status, 200, "{started}");
        assert_eq!(started["capturing"], true);
        assert_eq!(started["pairs"], json!(["USD_JPY", "EUR_JPY", "GBP_JPY"]));
        assert_eq!(started["until"], Value::Null);
        assert_eq!(
            (&started["max_days"], &started["max_bytes"]),
            (&json!(KEEP_DAYS), &json!(MAX_BYTES))
        );
        assert_eq!(
            body(capture.put(&json!({"human_confirmed": true}), DAY)).1["error"]["code"],
            "FX_TICKS_GOING"
        );
        // A rate whose BID and ASK are the last line's is not a line; another pair's, and a
        // pair not asked for, neither.
        capture.note(
            "USD_JPY",
            ("150.000", "150.004"),
            DAY + 10,
            DAY + 30,
            Some(DAY + 20),
        );
        capture.note("USD_JPY", ("150.000", "150.004"), DAY + 40, DAY + 60, None);
        capture.note("USD_JPY", ("150.001", "150.004"), DAY + 70, DAY + 90, None);
        capture.note("EUR_JPY", ("160.000", "160.006"), DAY + 80, DAY + 95, None);
        capture.note("AUD_JPY", ("98.000", "98.007"), DAY + 80, DAY + 95, None);
        capture.flush();
        assert_eq!(
            lines(root, "USD_JPY", DAY),
            [
                json!([DAY + 10, 20, 10, "150.000", "150.004"]),
                json!([DAY + 70, 20, null, "150.001", "150.004"]),
            ]
        );
        assert_eq!(lines(root, "EUR_JPY", DAY).len(), 1);
        assert!(!root.join("fx/ticks/AUD_JPY").exists());
        // The same rate ten seconds after its line is a line: the rates were coming.
        capture.note(
            "EUR_JPY",
            ("160.000", "160.006"),
            DAY + 9_000,
            DAY + 9_010,
            None,
        );
        capture.note(
            "EUR_JPY",
            ("160.000", "160.006"),
            DAY + 10_090,
            DAY + 10_100,
            None,
        );
        capture.flush();
        assert_eq!(lines(root, "EUR_JPY", DAY).len(), 2);
        assert!(body(capture.read()).1["bytes"].as_u64().unwrap() > 100);
        // A Service started again goes on (the first rate is a line again), past fourteen
        // days and more: it ends only when a person stops it.
        capture.flush();
        let again = Capture::open(root, DAY);
        assert_eq!(body(again.read()).1["capturing"], true);
        again.note(
            "USD_JPY",
            ("150.001", "150.004"),
            DAY + DAY_MS,
            DAY + DAY_MS + 9,
            None,
        );
        let later = DAY + 40 * DAY_MS;
        again.note("USD_JPY", ("151.000", "151.004"), later, later, None);
        again.flush();
        assert_eq!(lines(root, "USD_JPY", DAY + DAY_MS).len(), 1);
        assert_eq!(lines(root, "USD_JPY", later).len(), 1);
        assert_eq!(lines(root, "USD_JPY", DAY).len(), 2, "within a year: kept");
        assert_eq!(body(again.read()).1["capturing"], true);
        // Stopped by a person.
        let stopped = body(again.put(&json!({"human_confirmed": true, "stop": true}), later + 5)).1;
        assert_eq!(
            (
                &stopped["capturing"],
                &stopped["stopped"],
                &stopped["stopped_at"]
            ),
            (&json!(false), &json!("STOPPED"), &json!(later + 5))
        );
        // Opened again after a stop: it stays stopped.
        assert_eq!(body(Capture::open(root, DAY).read()).1["capturing"], false);
    }

    #[test]
    fn a_start_of_before_the_rolling_goes_on_without_its_days() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("fx/ticks");
        std::fs::create_dir_all(&folder).unwrap();
        // As production's of 2026-12-13: started with fourteen days, which have passed.
        let kept = json!({
            "pairs": ["USD_JPY", "EUR_JPY", "GBP_JPY"],
            "started": DAY,
            "until": DAY + 14 * DAY_MS,
            "stopped": null,
            "stopped_at": null,
        });
        std::fs::write(folder.join("capture.json"), kept.to_string()).unwrap();
        let capture = Capture::open(root, DAY);
        let read = body(capture.read()).1;
        assert_eq!(read["capturing"], true);
        assert_eq!(read["pairs"], kept["pairs"]);
        assert_eq!(read["started"], DAY);
        assert_eq!(read["until"], Value::Null);
        // Its days are taken out of the state kept (the rest as it was).
        let now_kept: Value =
            serde_json::from_slice(&std::fs::read(folder.join("capture.json")).unwrap()).unwrap();
        assert_eq!(now_kept.get("until"), None);
        assert_eq!(now_kept["started"], DAY);
        let end = DAY + 20 * DAY_MS;
        capture.note("USD_JPY", ("150.000", "150.004"), end, end + 3, None);
        capture.flush();
        assert_eq!(
            lines(root, "USD_JPY", end),
            [json!([end, 3, null, "150.000", "150.004"])]
        );
    }

    #[test]
    fn a_start_of_before_the_rolling_whose_days_passed_is_not_taken_up_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("fx/ticks");
        std::fs::create_dir_all(&folder).unwrap();
        let until = DAY + 14 * DAY_MS;
        let kept = json!({
            "pairs": ["USD_JPY"], "started": DAY, "until": until, "stopped": null, "stopped_at": null,
        });
        std::fs::write(folder.join("capture.json"), kept.to_string()).unwrap();
        // The days passed while the Service was not running: ended then, as before the
        // rolling (only a person starts it again).
        let capture = Capture::open(root, until);
        let read = body(capture.read()).1;
        assert_eq!(
            (&read["capturing"], &read["stopped"], &read["stopped_at"]),
            (&json!(false), &json!("UNTIL"), &json!(until))
        );
        capture.note("USD_JPY", ("150.000", "150.004"), until, until + 3, None);
        assert!(!root.join("fx/ticks/USD_JPY").exists());
        assert_eq!(
            body(Capture::open(root, until + DAY_MS).read()).1["capturing"],
            false
        );
        // A person starts it: it rolls from then on.
        let started = body(capture.put(&json!({"human_confirmed": true}), until + 9)).1;
        assert_eq!(started["capturing"], true);
    }

    #[test]
    fn the_days_older_than_a_year_are_deleted_at_the_day_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("fx/ticks/USD_JPY");
        std::fs::create_dir_all(&folder).unwrap();
        let name = |day: i64| format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        let today = DAY + KEEP_DAYS * DAY_MS;
        // The oldest day kept is today's 364 days before; the one before it goes.
        std::fs::write(folder.join(name(DAY)), "old\n").unwrap();
        std::fs::write(folder.join(name(DAY + DAY_MS)), "kept\n").unwrap();
        std::fs::write(folder.join("notes.txt"), "not a day\n").unwrap();
        let capture = Capture::open(root, DAY);
        body(capture.put(
            &json!({"human_confirmed": true, "pairs": ["USD_JPY"]}),
            today,
        ));
        capture.note("USD_JPY", ("150.000", "150.004"), today, today + 1, None);
        capture.flush();
        assert!(!folder.join(name(DAY)).exists());
        assert!(folder.join(name(DAY + DAY_MS)).exists());
        assert!(folder.join("notes.txt").exists());
        let read = body(capture.read()).1;
        assert_eq!(read["pruned"]["files"], 1);
        assert_eq!(read["pruned"]["bytes"], 4);
        assert_eq!(read["capturing"], true);
    }

    #[test]
    fn a_line_that_cannot_be_written_ends_it_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // The pair's folder cannot be made: a file is where it would be.
        std::fs::create_dir_all(root.join("fx/ticks")).unwrap();
        std::fs::write(root.join("fx/ticks/USD_JPY"), "").unwrap();
        let capture = Capture::open(root, DAY);
        body(capture.put(&json!({"human_confirmed": true}), DAY));
        capture.note("USD_JPY", ("150.000", "150.004"), DAY, DAY + 5, None);
        capture.flush();
        assert_eq!(body(capture.read()).1["capturing"], true);
        // Ended at the next rate, with the reason; nothing was counted as written.
        capture.note("EUR_JPY", ("160.000", "160.006"), DAY + 9, DAY + 12, None);
        let ended = body(capture.read()).1;
        assert_eq!(
            (&ended["capturing"], &ended["stopped"], &ended["bytes"]),
            (&json!(false), &json!("WRITE_FAILED"), &json!(0))
        );
        // It can be started again once the cause is gone (the size was not reached).
        std::fs::remove_file(root.join("fx/ticks/USD_JPY")).unwrap();
        let (status, _) = body(capture.put(&json!({"human_confirmed": true}), DAY + 20));
        assert_eq!(status, 200);
        capture.note("USD_JPY", ("150.000", "150.004"), DAY + 30, DAY + 35, None);
        capture.flush();
        assert_eq!(lines(root, "USD_JPY", DAY).len(), 1);
    }

    #[test]
    fn the_moves_after_each_delay_are_read_in_pips_and_no_price() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("fx/ticks/USD_JPY");
        std::fs::create_dir_all(&folder).unwrap();
        // The ASK goes up a pip every 100 ms for 10 seconds, the BID with it; then the rates
        // stop for two minutes, and one more comes.
        // (`received` and `sent` are not read here.)
        let mut text = String::new();
        for k in 0..=100i64 {
            let bid = 150.0 + k as f64 * 0.01;
            text += &format!(
                "{}\n",
                json!([
                    DAY + k * 100,
                    7,
                    null,
                    format!("{bid:.3}"),
                    format!("{:.3}", bid + 0.004)
                ])
            );
        }
        text += &format!(
            "{}\nnot a line\n",
            json!([DAY + 130_000, 7, null, "152.000", "152.004"])
        );
        std::fs::write(folder.join("2024-03-18.ndjson"), text).unwrap();
        let (status, read) = body(drift(
            root,
            "USD_JPY",
            &DAY.to_string(),
            &(DAY + DAY_MS).to_string(),
        ));
        assert_eq!(status, 200, "{read}");
        assert_eq!(
            (&read["rates"], &read["lines_unreadable"]),
            (&json!(102), &json!(1))
        );
        let delays = read["delays"].as_array().unwrap();
        assert_eq!(delays.len(), 7);
        // After 50 ms the rate is the same one; after 100 ms the next (a pip against a buy,
        // a pip for a sell); after a second ten.
        assert_eq!(delays[0]["buy"]["mean_abs_pips"], 0.0);
        // (The last of the ten seconds has no rate after it for two minutes: it did not move.)
        assert_eq!(
            delays[1]["buy"],
            json!({"mean_pips": 0.99, "mean_abs_pips": 0.99, "median_pips": 1.0, "p95_pips": 1.0})
        );
        assert_eq!(delays[1]["sell"]["mean_pips"], -0.99);
        assert_eq!(delays[4]["buy"]["median_pips"], 10.0);
        // Counted while the line then is not thirty seconds old (the last of the ten seconds,
        // read 100 ms later, still is; the one after the stop has none after it).
        assert_eq!(delays[1]["count"], 101);
        assert_eq!(delays[6]["count"], 101);
        assert_eq!(read["hours"][0]["hour"], 9);
        let written = read.to_string();
        assert!(
            !written.contains("150.") && !written.contains("152."),
            "{written}"
        );
        for (pair, from, to, code) in [
            ("XXX_JPY", DAY, DAY + 1, "FX_PAIR_NOT_FOUND"),
            ("USD_JPY", DAY, DAY, "INVALID_RANGE"),
            ("USD_JPY", DAY, DAY + 32 * DAY_MS, "INVALID_RANGE"),
        ] {
            let (_, refused) = body(drift(root, pair, &from.to_string(), &to.to_string()));
            assert_eq!(refused["error"]["code"], code);
        }
    }
}
