//! `GET /api/fx/slippage/<pair>/<from>/<to>` (docs/spec/qql.md §2.9b): the slips written in
//! the minute views' log (`fx/log/<UTC day>.ndjson`) over a period, by the hour of the day in
//! Japan. Two kinds are kept apart: the signals' (`fx_slippage`: the rate when a call was
//! written down against the fill the trial assumes) and the orders' (`fx_order`: a market
//! order's fill against the rate when it was pressed). Counts and pips only, as the log
//! holds them: no price is read or answered, and nothing is stored.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::FX_REAL_PAIRS;
use serde_json::{Value, json};

use crate::http::Response;

type Answer = Result<Response, Response>;

/// The longest period one read sums.
const MAX_DAYS: i64 = 92;
const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
const JST_MS: i64 = 9 * HOUR_MS;

/// The slips of one kind, or of one hour of them.
#[derive(Clone, Copy, Default)]
struct Slips {
    count: u64,
    sum: f64,
    max: f64,
    min: f64,
}

impl Slips {
    fn add(&mut self, pips: f64) {
        if self.count == 0 {
            (self.max, self.min) = (pips, pips);
        }
        self.count += 1;
        self.sum += pips;
        self.max = self.max.max(pips);
        self.min = self.min.min(pips);
    }

    fn fields(&self) -> serde_json::Map<String, Value> {
        let known = |v: f64| (self.count > 0).then_some((v * 1000.0).round() / 1000.0);
        let mut fields = serde_json::Map::new();
        fields.insert("count".into(), json!(self.count));
        fields.insert(
            "mean_pips".into(),
            json!(known(self.sum / self.count as f64)),
        );
        fields.insert("max_pips".into(), json!(known(self.max)));
        fields.insert("min_pips".into(), json!(known(self.min)));
        fields
    }
}

/// One kind's slips: all of them, and by the hour (Japan's, 0–23) they were at.
#[derive(Default)]
struct Kind {
    all: Slips,
    hours: BTreeMap<i64, Slips>,
}

impl Kind {
    fn add(&mut self, at: i64, pips: f64) {
        self.all.add(pips);
        self.hours
            .entry((at + JST_MS).div_euclid(HOUR_MS).rem_euclid(24))
            .or_default()
            .add(pips);
    }

    fn json(&self) -> Value {
        let mut value = self.all.fields();
        let hours: Vec<Value> = self
            .hours
            .iter()
            .map(|(hour, slips)| {
                let mut row = slips.fields();
                row.insert("hour".into(), json!(hour));
                Value::Object(row)
            })
            .collect();
        value.insert("hours".into(), json!(hours));
        Value::Object(value)
    }
}

/// The ends of the stretches of the time from a rate to the fill (ms): up to half a second,
/// a second, two, five, and longer.
const DELAYS_MS: [i64; 4] = [500, 1_000, 2_000, 5_000];

/// The slips of fills by how long after a rate they were seen filled.
#[derive(Clone, Copy, Default)]
struct Delays {
    /// Of each stretch (the last: longer than every end): how many, the pips summed, and
    /// their sizes summed.
    of: [(u64, f64, f64); DELAYS_MS.len() + 1],
}

impl Delays {
    fn add(&mut self, delay_ms: i64, pips: f64) {
        let at = DELAYS_MS
            .iter()
            .position(|end| delay_ms <= *end)
            .unwrap_or(DELAYS_MS.len());
        let (count, sum, sizes) = &mut self.of[at];
        *count += 1;
        *sum += pips;
        *sizes += pips.abs();
    }

    fn json(&self) -> Value {
        let rows: Vec<Value> = self
            .of
            .iter()
            .enumerate()
            .map(|(at, (count, sum, sizes))| {
                let mean =
                    |v: f64| (*count > 0).then_some((v / *count as f64 * 1000.0).round() / 1000.0);
                json!({"up_to_ms": DELAYS_MS.get(at), "count": count,
                    "mean_pips": mean(*sum), "mean_abs_pips": mean(*sizes)})
            })
            .collect();
        json!(rows)
    }
}

/// The fills of orders of one kind (entries, or closes): their slips, and the slips by how
/// long after the rate they are measured against (the one when sent, the one when decided).
#[derive(Default)]
struct Fills {
    slips: Kind,
    after_sent: Delays,
    after_decided: Delays,
}

impl Fills {
    fn json(&self) -> Value {
        let mut value = self.slips.json();
        value["by_delay"] = json!({"at_send": self.after_sent.json(),
            "at_decided": self.after_decided.json()});
        value
    }
}

/// A slip a line holds: a number, or the text of one (`fx_order` writes its `slip_pips` so).
fn pips_of(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .filter(|v| v.is_finite())
}

pub fn read(data_root: &Path, pair: &str, from: &str, to: &str) -> Answer {
    let pair = if pair == "all" {
        None
    } else {
        Some(crate::fx_view::pair_of(pair)?)
    };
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
    if to - from > MAX_DAYS * DAY_MS {
        return Err(range(&format!("期間は{MAX_DAYS}日までです")));
    }
    let mut signals = Kind::default();
    let (mut orders, mut closes) = (Fills::default(), Fills::default());
    let (mut days_read, mut lines_unreadable) = (0u64, 0u64);
    // A line is in the file of the UTC day it was written on: a signal's slip is written
    // after the bar it was decided at, so the day after the period's last is read too.
    let dir = data_root.join("fx").join("log");
    for day in from.div_euclid(DAY_MS)..=to.div_euclid(DAY_MS) + 1 {
        let name = format!("{}.ndjson", qrp_data::Date(day as i32));
        let Ok(text) = std::fs::read_to_string(dir.join(name)) else {
            continue;
        };
        days_read += 1;
        for line in text.lines() {
            // Most lines of the log are of other events: only these two are parsed.
            let signal = line.contains("\"fx_slippage\"");
            if !signal && !line.contains("\"fx_order\"") {
                continue;
            }
            let Ok(line) = serde_json::from_str::<Value>(line) else {
                lines_unreadable += 1;
                continue;
            };
            if pair.is_some_and(|pair| line["pair"] != pair) {
                continue;
            }
            // When it was: the end of the bar a signal was decided at, the time an order's
            // fill was seen.
            let within = |at: &Value| at.as_i64().filter(|at| (from..to).contains(at));
            match line["event"].as_str() {
                Some("fx_slippage") => {
                    if let (Some(at), Some(pips)) =
                        (within(&line["decided"]), pips_of(&line["pips"]))
                    {
                        signals.add(at, pips);
                    }
                }
                Some("fx_order") => {
                    let Some(at) = within(&line["at"]) else {
                        continue;
                    };
                    let fills = if line["position_effect"] == "CLOSE" {
                        &mut closes
                    } else {
                        &mut orders
                    };
                    // The lines of closes written before 2026-12-05 have no slip
                    // (`slip_pips: null`), and no line before it has the times of the rates.
                    let delay = |from: &str| line[from]["tick_to_fill_seen_ms"].as_i64();
                    if let Some(pips) = pips_of(&line["slip_pips"]) {
                        fills.slips.add(at, pips);
                        if let Some(delay) = delay("at_send") {
                            fills.after_sent.add(delay, pips);
                        }
                    }
                    if let (Some(pips), Some(delay)) =
                        (pips_of(&line["slip_decided_pips"]), delay("at_decided"))
                    {
                        fills.after_decided.add(delay, pips);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(Response::json(
        200,
        &json!({
            "pair": pair,
            "pairs": FX_REAL_PAIRS,
            "from": from,
            "to": to,
            "signals": signals.json(),
            "orders": orders.json(),
            "closes": closes.json(),
            "days_read": days_read,
            "lines_unreadable": lines_unreadable,
            "notes": [
                "pips は建玉に不利な向きが正です。値段は読みません（ログにも書いていません）",
                "signals は合図の記録（fx_slippage）: 合図を記録した瞬間のレートと、試算が想定する約定の値の差。実際の注文の滑りではありません。時刻は判断した足の終わり",
                "orders は新規の注文の約定（fx_order。手動の成行と、合図から自動で出した指値）: 送ったとき（手動は押したとき）のティックと約定の値の差。時刻は約定を見たとき。closes は決済の成行の約定で、同じ測り方（2026-12-05 より前の決済の行には滑りがありません）。預けた損切り・利確の約定は入っていません",
                "by_delay は、ティックが届いてから約定を見るまでの時間（この機械の時計）で分けた滑りです: up_to_ms はその区切りの上の端（null は5秒より長い）、mean_abs_pips は大きさの平均。at_send は送ったときのティックから、at_decided は合図を記録したときのティックから（自動の新規だけ。滑りもそのティックに対して測ったもの）。2026-12-05 より前の行は時刻を持たないので入りません",
                "hour は日本時間の時（0〜23）。回数が0の時間は載せません",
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

    fn write(root: &Path, day: i64, lines: &[Value]) {
        let dir = root.join("fx").join("log");
        std::fs::create_dir_all(&dir).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let name = format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        std::fs::write(dir.join(name), text + "not json \"fx_order\"\n").unwrap();
    }

    #[test]
    fn the_slips_of_a_period_are_summed_by_kind_and_by_the_hour_in_japan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let signal = |pair: &str, decided: i64, pips: f64| json!({"event": "fx_slippage", "pair": pair, "decided": decided, "pips": pips, "at": decided + 900});
        let order = |at: i64, slip: Value| json!({"event": "fx_order", "pair": "USD_JPY", "slip_pips": slip, "at": at});
        let timed =
            |at: i64, effect: &str, slip: &str, delay: i64, decided: Option<(&str, i64)>| {
                json!({"event": "fx_order", "pair": "USD_JPY", "position_effect": effect,
                "slip_pips": slip, "at": at, "at_send": {"tick_to_fill_seen_ms": delay},
                "slip_decided_pips": decided.map(|(slip, _)| slip),
                "at_decided": decided.map(|(_, delay)| json!({"tick_to_fill_seen_ms": delay}))})
            };
        write(
            root,
            DAY,
            &[
                signal("USD_JPY", DAY + 10, 1.0),
                signal("USD_JPY", DAY + 20, -0.4),
                signal("USD_JPY", DAY + HOUR_MS, 3.0),
                signal("EUR_JPY", DAY + 30, 8.0),
                order(DAY + 5, json!("0.3")),
                order(DAY + 6, Value::Null),
                timed(DAY + 7, "OPEN", "0.5", 400, Some(("1.5", 1_800))),
                timed(DAY + 8, "OPEN", "-0.1", 600, Some(("2.5", 6_000))),
                timed(DAY + 9, "CLOSE", "0.2", 500, None),
                json!({"event": "fx_signals", "pair": "USD_JPY", "at": DAY}),
            ],
        );
        // Decided at the day's last minute, written on the next day's file.
        write(
            root,
            DAY + DAY_MS,
            &[signal("USD_JPY", DAY + DAY_MS - 1, 2.0)],
        );
        let read_of = |pair: &str, from: i64, to: i64| {
            body(read(root, pair, &from.to_string(), &to.to_string()))
        };
        let (status, one) = read_of("USD_JPY", DAY, DAY + DAY_MS);
        assert_eq!(status, 200, "{one}");
        assert_eq!(one["signals"]["count"], 4);
        assert_eq!(one["signals"]["mean_pips"], 1.4);
        assert_eq!(one["signals"]["max_pips"], 3.0);
        assert_eq!(one["signals"]["min_pips"], -0.4);
        assert_eq!(
            one["signals"]["hours"],
            json!([
                {"hour": 8, "count": 1, "mean_pips": 2.0, "max_pips": 2.0, "min_pips": 2.0},
                {"hour": 9, "count": 2, "mean_pips": 0.3, "max_pips": 1.0, "min_pips": -0.4},
                {"hour": 10, "count": 1, "mean_pips": 3.0, "max_pips": 3.0, "min_pips": 3.0},
            ])
        );
        assert_eq!(one["orders"]["count"], 3);
        assert_eq!(one["orders"]["mean_pips"], 0.233);
        // By how long after the rate: the one when sent, and the one when decided.
        assert_eq!(
            one["orders"]["by_delay"]["at_send"],
            json!([
                {"up_to_ms": 500, "count": 1, "mean_pips": 0.5, "mean_abs_pips": 0.5},
                {"up_to_ms": 1000, "count": 1, "mean_pips": -0.1, "mean_abs_pips": 0.1},
                {"up_to_ms": 2000, "count": 0, "mean_pips": null, "mean_abs_pips": null},
                {"up_to_ms": 5000, "count": 0, "mean_pips": null, "mean_abs_pips": null},
                {"up_to_ms": null, "count": 0, "mean_pips": null, "mean_abs_pips": null},
            ])
        );
        let decided = &one["orders"]["by_delay"]["at_decided"];
        assert_eq!(
            decided[2],
            json!({"up_to_ms": 2000, "count": 1, "mean_pips": 1.5, "mean_abs_pips": 1.5})
        );
        assert_eq!(
            decided[4],
            json!({"up_to_ms": null, "count": 1, "mean_pips": 2.5, "mean_abs_pips": 2.5})
        );
        // The closes apart.
        assert_eq!(one["closes"]["count"], 1);
        assert_eq!(one["closes"]["by_delay"]["at_send"][0]["count"], 1);
        assert_eq!(
            (one["days_read"].clone(), one["lines_unreadable"].clone()),
            (json!(2), json!(2))
        );
        // Every pair; a period without a line; no price anywhere.
        let (_, all) = read_of("all", DAY, DAY + DAY_MS);
        assert_eq!(all["signals"]["count"], 5);
        assert_eq!(all["signals"]["max_pips"], 8.0);
        let (_, none) = read_of("USD_JPY", DAY - 5 * DAY_MS, DAY - 4 * DAY_MS);
        assert_eq!(none["signals"]["count"], 0);
        assert_eq!(none["signals"]["mean_pips"], Value::Null);
        assert_eq!(none["signals"]["hours"], json!([]));
        for (pair, from, to, code) in [
            ("XXX_JPY", DAY, DAY + 1, "FX_PAIR_NOT_FOUND"),
            ("USD_JPY", DAY, DAY, "INVALID_RANGE"),
            ("USD_JPY", DAY, DAY + 93 * DAY_MS, "INVALID_RANGE"),
        ] {
            assert_eq!(read_of(pair, from, to).1["error"]["code"], code);
        }
        assert_eq!(
            body(read(root, "USD_JPY", "a", "1")).1["error"]["code"],
            "INVALID_RANGE"
        );
    }
}
