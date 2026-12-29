//! `market.history` of Provider Spec 0.2 (docs/spec/provider.md §3.3, §4.5): what a provider
//! declares it can give (`datasets`), the calls a period takes, and the rows of an answer.
//!
//! Nothing here knows a company or a relation of the Data Plane: the declaration is read as
//! the facts it states, and the consumer decides what it uses of them.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::time::parse_rfc3339_utc;

/// One `datasets` entry of `markets.<market>."market.history"`: the facts as declared. A
/// field the provider left out is absent here too; nothing is assumed in its place.
#[derive(Clone, Debug, PartialEq)]
pub struct Dataset {
    pub market: String,
    pub id: String,
    pub shape: String,
    pub class: Option<String>,
    /// The symbols the provider lists; `None` when it lists none (asked by symbol).
    pub symbols: Option<Vec<String>>,
    pub granularity: BTreeMap<String, Grain>,
    /// `TRADE`, `BID`, `ASK`: the sides each row carries.
    pub sides: Vec<String>,
    /// The values a row carries beside the four prices (`volume`, `turnover`, …).
    pub fields: Vec<String>,
    /// `access` of the dataset, else of `market.history` (`GRANTED`, `DENIED`, `UNTESTED`).
    pub access: Option<String>,
    pub rate: Option<Rate>,
    pub storable: Storable,
}

/// One granularity of a dataset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grain {
    /// The first instant the provider serves (unix seconds); `None`: not stated.
    pub from: Option<i64>,
    /// The longest `from..to` of one call in seconds; `None`: not stated.
    pub max_span_s: Option<i64>,
}

/// `rate_limit`: at most `calls` calls every `per_s` seconds (`"10/30s"`, `"1/s"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub calls: u32,
    pub per_s: u32,
}

impl Rate {
    pub fn parse(text: &str) -> Option<Rate> {
        let (calls, window) = text.split_once('/')?;
        let window = window.strip_suffix('s')?;
        let per_s = if window.is_empty() {
            1
        } else {
            window.parse().ok()?
        };
        let calls = calls.parse().ok()?;
        (calls > 0 && per_s > 0).then_some(Rate { calls, per_s })
    }

    /// The pause between two calls that keeps the limit, in milliseconds.
    pub fn interval_ms(self) -> u64 {
        (u64::from(self.per_s) * 1000).div_ceil(u64::from(self.calls))
    }
}

/// `terms.storable` (§9) as it applies to a dataset: its own `terms`, else those of
/// `market.history`, else the provider's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Storable {
    Yes,
    /// `CONDITIONAL`: the conditions the user confirms.
    Conditional(Vec<String>),
    /// `NO`, `UNKNOWN`, or not declared (`UNDECLARED`): not counted as allowed.
    No(String),
}

pub(crate) fn storable(terms: &[&Value]) -> Storable {
    let Some(value) = terms.iter().find_map(|t| t.get("storable")) else {
        return Storable::No("UNDECLARED".into());
    };
    let (name, conditions) = match value {
        Value::String(name) => (name.as_str(), Vec::new()),
        other => (
            other["value"].as_str().unwrap_or("UNKNOWN"),
            strings(&other["conditions"]).unwrap_or_default(),
        ),
    };
    match name {
        "YES" => Storable::Yes,
        "CONDITIONAL" => Storable::Conditional(conditions),
        other => Storable::No(other.to_owned()),
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    Some(
        value
            .as_array()?
            .iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
    )
}

/// The first instant of a declared day (`YYYY-MM-DD`) or instant (RFC 3339, UTC).
fn instant(text: &str) -> Option<i64> {
    parse_rfc3339_utc(text).or_else(|| parse_rfc3339_utc(&format!("{text}T00:00:00Z")))
}

/// Every dataset the provider's `spec` declares, in the order of the markets and of each
/// list. An entry without an `id` or a `shape` is not a dataset and is left out.
pub fn datasets(spec: &Value) -> Vec<Dataset> {
    let mut out = Vec::new();
    for (market, features) in spec["markets"].as_object().into_iter().flatten() {
        let history = &features["market.history"];
        for entry in history["datasets"].as_array().into_iter().flatten() {
            let (Some(id), Some(shape)) = (entry["id"].as_str(), entry["shape"].as_str()) else {
                continue;
            };
            let granularity = entry["granularity"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, grain)| {
                    let grain = Grain {
                        from: grain["from"].as_str().and_then(instant),
                        max_span_s: grain["max_span_s"].as_i64().filter(|s| *s > 0),
                    };
                    (name.clone(), grain)
                })
                .collect();
            let first = |key: &str| {
                entry
                    .get(key)
                    .or_else(|| history.get(key))
                    .and_then(Value::as_str)
            };
            out.push(Dataset {
                market: market.clone(),
                id: id.to_owned(),
                shape: shape.to_owned(),
                class: entry["class"].as_str().map(str::to_owned),
                symbols: strings(&entry["symbols"]),
                granularity,
                sides: strings(&entry["sides"]).unwrap_or_default(),
                fields: strings(&entry["fields"]).unwrap_or_default(),
                access: first("access").map(str::to_owned),
                rate: first("rate_limit").and_then(Rate::parse),
                storable: storable(&[&entry["terms"], &history["terms"], &spec["terms"]]),
            });
        }
    }
    out
}

/// What fetching `from..to` (unix seconds) takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The period after the dataset's first served instant; empty when `from >= to`.
    pub from: i64,
    pub to: i64,
    /// The calls when every call is answered through its `to`; `None`: the dataset does not
    /// state the longest span of a call.
    pub calls: Option<u64>,
    /// The time the calls take at the declared rate; `None` without `calls` or a rate.
    pub seconds: Option<u64>,
}

pub fn plan(grain: Grain, rate: Option<Rate>, from: i64, to: i64) -> Plan {
    let from = grain.from.map_or(from, |first| from.max(first));
    let to = to.max(from);
    let calls = grain
        .max_span_s
        .map(|span| ((to - from) as u64).div_ceil(span as u64));
    let seconds = calls
        .zip(rate)
        .map(|(calls, rate)| (calls * rate.interval_ms()).div_ceil(1000));
    Plan {
        from,
        to,
        calls,
        seconds,
    }
}

/// One row of a `bar` answer: the bar that begins at `t` (unix seconds), with the sides it
/// carries as open, high, low, close.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub t: i64,
    pub trade: Option<[f64; 4]>,
    pub bid: Option<[f64; 4]>,
    pub ask: Option<[f64; 4]>,
    /// The amount traded in the bar, when the row states it (the field `volume`).
    pub volume: Option<f64>,
}

/// One answer of `market.history`.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub bars: Vec<Bar>,
    /// Where the next call begins when the answer stopped before `to`.
    pub next_from: Option<i64>,
    /// Bars that begin before this instant no longer change; `None`: not stated.
    pub final_through: Option<i64>,
}

fn side(row: &Value, name: &str) -> Result<Option<[f64; 4]>, String> {
    let Some(value) = row.get(name).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let prices = value
        .as_array()
        .filter(|prices| prices.len() == 4)
        .ok_or_else(|| format!("{name} is not [open, high, low, close]"))?;
    let mut out = [0.0; 4];
    for (slot, price) in out.iter_mut().zip(prices) {
        // A decimal string, as the source states it (no JSON number: no binary rounding on
        // the way).
        *slot = price
            .as_str()
            .filter(|text| {
                !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            })
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| format!("{name} holds a price that is not a decimal string"))?;
    }
    Ok(Some(out))
}

/// The decimal string a row states under `name` (a field of the dataset's `fields`).
fn field(row: &Value, name: &str) -> Result<Option<f64>, String> {
    let Some(value) = row.get(name).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .and_then(|text| text.parse().ok())
        .map(Some)
        .ok_or_else(|| format!("{name} is not a decimal string"))
}

/// Reads the answer of a call for `from..to`: the rows must begin inside the period, in
/// strictly ascending order. Anything else is the provider's fault and nothing of the answer
/// is used.
pub fn page(answer: &Value, from: i64, to: i64) -> Result<Page, String> {
    let rows = answer["rows"]
        .as_array()
        .ok_or_else(|| "the answer has no rows".to_owned())?;
    let mut bars: Vec<Bar> = Vec::with_capacity(rows.len());
    for row in rows {
        let t = row["t"]
            .as_str()
            .and_then(parse_rfc3339_utc)
            .ok_or_else(|| "a row has no instant t (RFC 3339, UTC)".to_owned())?;
        if !(from..to).contains(&t) {
            return Err("a row begins outside the period asked".into());
        }
        if bars.last().is_some_and(|last| last.t >= t) {
            return Err("the rows are not in ascending order of t".into());
        }
        bars.push(Bar {
            t,
            trade: side(row, "trade")?,
            bid: side(row, "bid")?,
            ask: side(row, "ask")?,
            volume: field(row, "volume")?,
        });
    }
    let at = |key: &str| match answer.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .and_then(parse_rfc3339_utc)
            .map(Some)
            .ok_or_else(|| format!("{key} is not an instant")),
    };
    let next_from = at("next_from")?;
    if next_from.is_some_and(|next| next <= from || next > to) {
        return Err("next_from does not move forward inside the period".into());
    }
    Ok(Page {
        bars,
        next_from,
        final_through: at("final_through")?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn at(text: &str) -> i64 {
        parse_rfc3339_utc(text).unwrap()
    }

    #[test]
    fn the_datasets_are_read_as_declared_and_nothing_is_assumed() {
        let spec = json!({
            "terms": {"storable": "UNKNOWN"},
            "markets": {
                "FX": {"market.history": {"access": "GRANTED", "rate_limit": "1/s",
                    "terms": {"storable": {"value": "CONDITIONAL", "conditions": ["自分の取引のため"]}},
                    "datasets": [
                        {"id": "fx.m1", "shape": "bar", "class": "FX", "symbols": ["USD_JPY"],
                         "granularity": {"MIN1": {"from": "2023-10-28", "max_span_s": 86400}},
                         "sides": ["BID", "ASK"]},
                        {"id": "fx.d1", "shape": "bar", "granularity": {"DAY": {}},
                         "sides": ["BID"], "access": "UNTESTED", "rate_limit": "10/30s",
                         "terms": {"storable": "YES"}},
                        {"shape": "bar"}]}},
                "US": {"market.history": {"datasets": [
                    {"id": "eq.d1", "shape": "bar", "sides": ["TRADE"], "fields": ["volume"]}]}},
                "JP": {"market.history": {"access": "DENIED"}}}});
        let all = datasets(&spec);
        assert_eq!(
            all.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["fx.m1", "fx.d1", "eq.d1"]
        );
        let m1 = &all[0];
        assert_eq!(
            (m1.market.as_str(), m1.class.as_deref()),
            ("FX", Some("FX"))
        );
        assert_eq!(
            m1.granularity["MIN1"],
            Grain {
                from: Some(at("2023-10-28T00:00:00Z")),
                max_span_s: Some(86400)
            }
        );
        assert_eq!(m1.access.as_deref(), Some("GRANTED"));
        assert_eq!(m1.rate, Some(Rate { calls: 1, per_s: 1 }));
        assert_eq!(
            m1.storable,
            Storable::Conditional(vec!["自分の取引のため".into()])
        );
        // The dataset's own facts come before those of the feature.
        let d1 = &all[1];
        assert_eq!(d1.access.as_deref(), Some("UNTESTED"));
        assert_eq!(d1.rate.map(Rate::interval_ms), Some(3000));
        assert_eq!(d1.storable, Storable::Yes);
        assert_eq!(
            d1.granularity["DAY"],
            Grain {
                from: None,
                max_span_s: None
            }
        );
        // What is not declared stays unknown: no access, no rate, and not storable.
        let eq = &all[2];
        assert_eq!(
            (eq.access.as_deref(), eq.rate, &eq.symbols),
            (None, None, &None)
        );
        assert_eq!(eq.storable, Storable::No("UNKNOWN".into()));
        assert_eq!(eq.fields, ["volume"]);
        assert_eq!(
            datasets(&json!({"markets": {"X": {"market.history": {"datasets": [
                {"id": "a", "shape": "bar"}]}}}}))[0]
                .storable,
            Storable::No("UNDECLARED".into())
        );
    }

    #[test]
    fn a_plan_counts_the_calls_and_the_time_from_what_is_declared() {
        let grain = Grain {
            from: Some(at("2023-10-28T00:00:00Z")),
            max_span_s: Some(86400),
        };
        let rate = Rate::parse("1/s");
        let planned = plan(
            grain,
            rate,
            at("2023-01-01T00:00:00Z"),
            at("2023-11-07T12:00:00Z"),
        );
        // The days before the first served day are not asked; the half day is one more call.
        assert_eq!(planned.from, at("2023-10-28T00:00:00Z"));
        assert_eq!((planned.calls, planned.seconds), (Some(11), Some(11)));
        let slow = plan(grain, Rate::parse("10/30s"), planned.from, planned.to);
        assert_eq!(slow.seconds, Some(33));
        // Without the span of a call the number of calls is not known, and is not guessed.
        let open = Grain {
            from: None,
            max_span_s: None,
        };
        assert_eq!(plan(open, rate, 0, 100).calls, None);
        assert_eq!(plan(grain, None, planned.from, planned.to).seconds, None);
        let empty = plan(
            grain,
            rate,
            at("2024-01-02T00:00:00Z"),
            at("2024-01-01T00:00:00Z"),
        );
        assert_eq!(
            (empty.from, empty.to, empty.calls),
            (empty.to, empty.to, Some(0))
        );
        for bad in ["", "1", "0/s", "1/0s", "a/s", "1/m"] {
            assert_eq!(Rate::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_page_is_read_whole_or_not_at_all() {
        let (from, to) = (at("2024-02-01T00:00:00Z"), at("2024-02-02T00:00:00Z"));
        let answer = json!({
            "rows": [
                {"t": "2024-02-01T00:00:00Z", "bid": ["146.1", "146.2", "146.0", "146.15"],
                 "ask": ["146.102", "146.202", "146.002", "146.152"]},
                {"t": "2024-02-01T00:01:00Z", "trade": ["1", "2", "0.5", "1.5"], "bid": null}],
            "next_from": "2024-02-01T12:00:00Z",
            "final_through": "2024-02-01T06:00:00Z"});
        let read = page(&answer, from, to).unwrap();
        assert_eq!(read.bars.len(), 2);
        assert_eq!(read.bars[0].bid, Some([146.1, 146.2, 146.0, 146.15]));
        assert_eq!(read.bars[0].trade, None);
        assert_eq!((read.bars[1].bid, read.bars[1].ask), (None, None));
        assert_eq!(read.bars[1].trade, Some([1.0, 2.0, 0.5, 1.5]));
        assert_eq!(read.next_from, Some(at("2024-02-01T12:00:00Z")));
        assert_eq!(read.final_through, Some(at("2024-02-01T06:00:00Z")));
        let empty = page(&json!({"rows": []}), from, to).unwrap();
        assert_eq!(
            (empty.bars.len(), empty.next_from, empty.final_through),
            (0, None, None)
        );

        let row = |t: &str, bid: Value| json!({"t": t, "bid": bid});
        let good = json!(["1", "1", "1", "1"]);
        for (why, bad) in [
            ("no rows", json!({})),
            ("no instant", json!({"rows": [{"bid": good}]})),
            (
                "before",
                json!({"rows": [row("2024-01-31T23:59:00Z", good.clone())]}),
            ),
            (
                "at to",
                json!({"rows": [row("2024-02-02T00:00:00Z", good.clone())]}),
            ),
            (
                "order",
                json!({"rows": [row("2024-02-01T00:01:00Z", good.clone()),
                                 row("2024-02-01T00:01:00Z", good.clone())]}),
            ),
            (
                "number",
                json!({"rows": [row("2024-02-01T00:00:00Z", json!([1, 1, 1, 1]))]}),
            ),
            (
                "three",
                json!({"rows": [row("2024-02-01T00:00:00Z", json!(["1", "1", "1"]))]}),
            ),
            (
                "sign",
                json!({"rows": [row("2024-02-01T00:00:00Z", json!(["-1", "1", "1", "1"]))]}),
            ),
            (
                "next back",
                json!({"rows": [], "next_from": "2024-02-01T00:00:00Z"}),
            ),
            (
                "next past",
                json!({"rows": [], "next_from": "2024-02-03T00:00:00Z"}),
            ),
            ("final", json!({"rows": [], "final_through": 5})),
        ] {
            assert!(page(&bad, from, to).is_err(), "{why}");
        }
    }
}
