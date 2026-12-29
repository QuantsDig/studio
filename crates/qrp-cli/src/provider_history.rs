//! The history a provider declares (`market.history` datasets, docs/spec/provider.md §3.3)
//! and what QRP does with it: which dataset goes to which relation of the Data Plane and
//! which is not used (with the fact that says why), the calls a period takes, and one batch
//! of a fetch into the Data Plane.
//!
//! No company is named here. What is taken in is decided from the declared facts only: a
//! `bar` dataset with 1-minute bars of both the BID and the ASK side of a currency pair goes
//! to `fx_bar_m1` (docs/spec/data.md §4.13), and one of the class `CRYPTO` with 1-minute bars
//! of the trades and their volume goes to `crypto_bar_m1` (§4.22). Daily bars are not taken
//! in from here (the daily bars of the equities come from the built-in source).

use std::time::{Duration, Instant};

use qrp_data::{
    CRYPTO_SYMBOLS, CryptoBar, CryptoBarColumns, DataPlane, FX_REAL_PAIRS, FX_SYNTHETIC_PAIR,
    FxBar, FxBarColumns, View,
};
use qrp_provider::history::{self, Dataset, Grain, Rate, Storable};
use qrp_provider::time::{format_rfc3339_utc, parse_rfc3339_utc};
use qrp_provider::{CallError, Session};
use serde_json::{Value, json};

/// The relations a dataset can go to.
const FX_BARS: &str = "fx_bar_m1";
const CRYPTO_BARS: &str = "crypto_bar_m1";

/// The granularity the relations hold.
const MIN1: &str = "MIN1";
const MINUTE: i64 = 60;

/// One batch ends after this many calls or this long, whichever comes first: the caller asks
/// again for the rest (the HTTP call stays short and a stop loses at most one batch).
const BATCH_CALLS: u32 = 20;
const BATCH_TIME: Duration = Duration::from_secs(10);

/// The pace when the dataset declares no `rate_limit`: one call a second.
const UNDECLARED_RATE: Rate = Rate { calls: 1, per_s: 1 };

/// Why a dataset (or a symbol of it) is not taken in: a stable code and the fact.
#[derive(Debug, PartialEq, Eq)]
pub struct NotUsed {
    pub code: &'static str,
    pub fact: String,
}

fn not_used(code: &'static str, fact: impl Into<String>) -> NotUsed {
    NotUsed {
        code,
        fact: fact.into(),
    }
}

/// The relation a dataset goes to, from what it declares.
pub fn relation(dataset: &Dataset) -> Result<&'static str, NotUsed> {
    if dataset.shape != "bar" {
        return Err(not_used(
            "SHAPE_NOT_USED",
            format!("QuantsDig はこの形({})をまだ取り込まない", dataset.shape),
        ));
    }
    if !dataset.granularity.contains_key(MIN1) {
        let declared: Vec<&str> = dataset.granularity.keys().map(String::as_str).collect();
        return Err(not_used(
            "GRANULARITY_NOT_USED",
            format!(
                "QuantsDig がプロバイダーから取り込むのは1分足(MIN1)だけ。宣言は {}",
                if declared.is_empty() {
                    "なし".to_owned()
                } else {
                    declared.join("・")
                }
            ),
        ));
    }
    let has = |side: &str| dataset.sides.iter().any(|s| s == side);
    let relation = if has("BID") && has("ASK") {
        Some(FX_BARS)
    } else if dataset.class.as_deref() == Some("CRYPTO")
        && has("TRADE")
        && dataset.fields.iter().any(|field| field == "volume")
    {
        Some(CRYPTO_BARS)
    } else {
        None
    };
    let Some(relation) = relation else {
        return Err(not_used(
            "SIDES_NOT_USED",
            format!(
                "QuantsDig が取り込む1分足は、BID と ASK の両方を持つものか、class が CRYPTO で約定値(TRADE)と出来高(fields の volume)を持つもの。宣言は {}",
                if dataset.sides.is_empty() {
                    "なし".to_owned()
                } else {
                    dataset.sides.join("・")
                }
            ),
        ));
    };
    match dataset.access.as_deref() {
        Some("GRANTED") => Ok(relation),
        other => Err(not_used(
            "ACCESS_NOT_GRANTED",
            format!("access は {}", other.unwrap_or("宣言なし")),
        )),
    }
}

/// Whether `symbol` of a dataset that goes to `relation` can be stored. In the made-up
/// pair's place (`made_up`) the currency pairs are that pair alone, elsewhere the real ones.
fn symbol_held(
    dataset: &Dataset,
    relation: &str,
    symbol: &str,
    made_up: bool,
) -> Result<(), NotUsed> {
    if let Some(listed) = &dataset.symbols
        && !listed.iter().any(|s| s == symbol)
    {
        return Err(not_used(
            "SYMBOL_NOT_DECLARED",
            format!("この dataset の symbols に {symbol} はない"),
        ));
    }
    let (table, held): (&str, &[&str]) = if relation == CRYPTO_BARS {
        ("暗号資産の銘柄", &CRYPTO_SYMBOLS)
    } else if made_up {
        ("架空の通貨ペア", &[FX_SYNTHETIC_PAIR])
    } else {
        ("通貨ペア", &FX_REAL_PAIRS)
    };
    if !held.contains(&symbol) {
        return Err(not_used(
            "SYMBOL_NOT_HELD",
            format!(
                "QuantsDig の{table}の表に {symbol} はない(表: {})",
                held.join("・")
            ),
        ));
    }
    Ok(())
}

fn storable_json(storable: &Storable) -> Value {
    match storable {
        Storable::Yes => json!({"value": "YES"}),
        Storable::Conditional(conditions) => {
            json!({"value": "CONDITIONAL", "conditions": conditions})
        }
        Storable::No(value) => json!({"value": value}),
    }
}

fn grain_json(grain: &Grain) -> Value {
    json!({"from": grain.from.map(format_rfc3339_utc), "max_span_s": grain.max_span_s})
}

/// The last stored minute of `symbol` in `relation` (unix seconds of its first instant).
fn stored_through(view: &View, relation: &str, symbol: &str) -> Option<i64> {
    let last = if relation == CRYPTO_BARS {
        let chunks = view.crypto_bars_m1(symbol, i64::MIN, i64::MAX);
        CryptoBarColumns::new(chunks.last()?)
            .open_times
            .last()
            .copied()?
    } else {
        let chunks = view.fx_bars_m1(symbol, i64::MIN, i64::MAX);
        FxBarColumns::new(chunks.last()?)
            .open_times
            .last()
            .copied()?
    };
    Some(last / 1_000_000)
}

/// The datasets of `spec` for the screen: every declared fact, and for each either the
/// relation it goes to or why it is not used.
pub fn listing(spec: &Value) -> Value {
    let rows: Vec<Value> = history::datasets(spec)
        .iter()
        .map(|dataset| {
            let mut row = json!({
                "market": dataset.market, "id": dataset.id, "shape": dataset.shape,
                "class": dataset.class, "symbols": dataset.symbols,
                "granularity": dataset.granularity.iter()
                    .map(|(name, grain)| (name.clone(), grain_json(grain)))
                    .collect::<serde_json::Map<_, _>>(),
                "sides": dataset.sides, "fields": dataset.fields, "access": dataset.access,
                "rate_limit": dataset.rate.map(|r| format!("{}/{}s", r.calls, r.per_s)),
                "storable": storable_json(&dataset.storable),
            });
            match relation(dataset) {
                Ok(relation) => row["relation"] = json!(relation),
                Err(why) => row["not_used"] = json!({"code": why.code, "fact": why.fact}),
            }
            row
        })
        .collect();
    json!({"datasets": rows})
}

/// What a request names: a dataset, a symbol and a period.
pub struct Request<'a> {
    pub market: &'a str,
    pub id: &'a str,
    pub symbol: &'a str,
    /// The first instant asked (unix seconds); `None`: after what was fetched last.
    pub from: Option<i64>,
    /// The end of the period (exclusive); `None`: now.
    pub to: Option<i64>,
}

/// A refusal of a request: an HTTP status, a code and a message.
pub type Refusal = (u16, &'static str, String);

impl<'a> Request<'a> {
    pub fn read(body: &'a Value) -> Result<Request<'a>, Refusal> {
        let text = |key: &'static str| {
            body[key]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 100)
                .ok_or((400, "INVALID_BODY", format!("{key} must be a string")))
        };
        let instant = |key: &'static str| match body.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(value) => value
                .as_str()
                .and_then(parse_rfc3339_utc)
                .filter(|t| t % MINUTE == 0)
                .map(Some)
                .ok_or((
                    400,
                    "INVALID_BODY",
                    format!("{key} must be an instant on a minute (YYYY-MM-DDTHH:MM:00Z)"),
                )),
        };
        Ok(Request {
            market: text("market")?,
            id: text("id")?,
            symbol: text("symbol")?,
            from: instant("from")?,
            to: instant("to")?,
        })
    }

    /// The key of the request's cursor and confirmation in the provider's saved state.
    pub fn key(&self) -> String {
        format!("{}/{}/{}/{MIN1}", self.market, self.id, self.symbol)
    }
}

/// A request checked against the declaration: the dataset, and the period to fetch.
pub struct Resolved {
    pub dataset: Dataset,
    /// The relation the dataset goes to.
    relation: &'static str,
    grain: Grain,
    pub from: i64,
    pub to: i64,
}

/// Finds the dataset and settles the period: from `request.from`, else `cursor` (the instant
/// an earlier fetch reached), else the dataset's first served instant; through
/// `request.to`, else `now`, both on a minute.
pub fn resolve(
    spec: &Value,
    request: &Request<'_>,
    cursor: Option<i64>,
    now: i64,
    made_up: bool,
) -> Result<Resolved, Refusal> {
    let dataset = history::datasets(spec)
        .into_iter()
        .find(|d| d.market == request.market && d.id == request.id)
        .ok_or((404, "DATASET_NOT_FOUND", "no such dataset".to_owned()))?;
    let relation = relation(&dataset)
        .and_then(|relation| {
            symbol_held(&dataset, relation, request.symbol, made_up).map(|()| relation)
        })
        .map_err(|why| (409, why.code, why.fact))?;
    let grain = dataset.granularity[MIN1];
    let from = request.from.or(cursor).or(grain.from).ok_or((
        400,
        "FROM_REQUIRED",
        "この dataset は最初の日を宣言していないので、from が必要です".to_owned(),
    ))?;
    let to = request.to.unwrap_or(now - now.rem_euclid(MINUTE));
    let planned = history::plan(grain, dataset.rate, from, to);
    Ok(Resolved {
        dataset,
        relation,
        grain,
        from: planned.from,
        to: planned.to,
    })
}

impl Resolved {
    /// The plan for the screen: the period, the calls and the time at the declared rate.
    pub fn plan(&self, view: &View, symbol: &str) -> Value {
        let planned = history::plan(self.grain, self.dataset.rate, self.from, self.to);
        json!({
            "relation": self.relation,
            "from": format_rfc3339_utc(planned.from), "to": format_rfc3339_utc(planned.to),
            "calls": planned.calls, "seconds": planned.seconds,
            "rate_limit_declared": self.dataset.rate.is_some(),
            "storable": storable_json(&self.dataset.storable),
            "stored_through": stored_through(view, self.relation, symbol)
                .map(format_rfc3339_utc),
        })
    }
}

/// What one batch did.
pub struct Batch {
    /// The fetch reached this instant: the next batch begins here.
    pub through: i64,
    pub answer: Value,
}

/// Why a batch stored nothing, and the instant of the call it stopped at (`at`): the batch
/// stores none of its bars, so the next one begins again at its own start.
pub struct Failed {
    pub at: i64,
    pub why: Failure,
}

/// Why a batch stored nothing.
pub enum Failure {
    Call(CallError),
    /// The provider's answer is not what the spec says, or its bars are not ones the relation
    /// holds.
    BadAnswer(String),
    Data(String),
}

/// Fetches `resolved.from..resolved.to` for at most one batch and publishes its bars as one
/// view. Only bars that no longer change are stored: those before the answer's
/// `final_through`, or without it those whose minute has ended by `now`. The fetch does not
/// go past the first bar that is not final.
pub fn fetch(
    session: &Session,
    plane: &DataPlane,
    resolved: &Resolved,
    symbol: &str,
    now: i64,
) -> Result<Batch, Failed> {
    let pause = Duration::from_millis(
        resolved
            .dataset
            .rate
            .unwrap_or(UNDECLARED_RATE)
            .interval_ms(),
    );
    let started = Instant::now();
    let crypto = resolved.relation == CRYPTO_BARS;
    let mut bars: Vec<FxBar> = Vec::new();
    let mut traded: Vec<CryptoBar> = Vec::new();
    let (mut cursor, mut calls) = (resolved.from, 0);
    let mut waiting_final = false;
    while cursor < resolved.to && calls < BATCH_CALLS && started.elapsed() < BATCH_TIME {
        if calls > 0 {
            std::thread::sleep(pause);
        }
        let to = resolved
            .grain
            .max_span_s
            .map_or(resolved.to, |span| (cursor + span).min(resolved.to));
        let params = json!({"dataset": resolved.dataset.id, "symbol": symbol,
            "granularity": MIN1, "from": format_rfc3339_utc(cursor), "to": format_rfc3339_utc(to)});
        let at = cursor;
        let failed = move |why| Failed { at, why };
        let answer = session
            .call("market.history", &params)
            .map_err(|e| failed(Failure::Call(e)))?;
        calls += 1;
        let page =
            history::page(&answer, cursor, to).map_err(|what| failed(Failure::BadAnswer(what)))?;
        let reached = page.next_from.unwrap_or(to);
        let final_through = page.final_through.unwrap_or(now - MINUTE + 1).min(reached);
        for bar in &page.bars {
            if bar.t >= final_through {
                break;
            }
            if crypto {
                let (Some(prices), Some(volume)) = (bar.trade, bar.volume) else {
                    return Err(failed(Failure::BadAnswer(
                        "a row lacks the trades or the volume the dataset declares".into(),
                    )));
                };
                traded.push(CryptoBar {
                    open_time: bar.t * 1_000_000,
                    prices,
                    volume,
                });
                continue;
            }
            let (Some(bid), Some(ask)) = (bar.bid, bar.ask) else {
                return Err(failed(Failure::BadAnswer(
                    "a row lacks the BID or the ASK side the dataset declares".into(),
                )));
            };
            bars.push(FxBar {
                open_time: bar.t * 1_000_000,
                bid,
                ask,
            });
        }
        if final_through < reached {
            // Not final yet from here on: the next fetch asks this part again.
            cursor = final_through.max(cursor);
            cursor -= cursor.rem_euclid(MINUTE);
            waiting_final = true;
            break;
        }
        cursor = reached;
    }
    let (mut rows, mut crossed, mut untraded, mut view) = (0, 0, 0, None);
    if !(bars.is_empty() && traded.is_empty()) {
        // The bars are checked and stored together: the batch fails as a whole, at its start.
        let failed = |why| Failed {
            at: resolved.from,
            why,
        };
        let rejected = |e| {
            failed(match e {
                qrp_data::Error::Rejected(rejection) => {
                    Failure::BadAnswer(rejection.code().to_owned())
                }
                other => Failure::Data(other.to_string()),
            })
        };
        let mut ingest = plane
            .ingest()
            .map_err(|e| failed(Failure::Data(e.to_string())))?;
        if crypto {
            let staged = ingest.add_crypto_bars(symbol, &traded).map_err(rejected)?;
            (rows, untraded) = (staged.rows, staged.untraded);
        } else {
            let staged = ingest.add_fx_bars(symbol, &bars).map_err(rejected)?;
            (rows, crossed) = (staged.rows, staged.crossed);
        }
        if let qrp_data::Publication::Published { view: number, .. } = ingest
            .publish()
            .map_err(|e| failed(Failure::Data(e.to_string())))?
        {
            view = Some(number);
        }
    }
    let left = history::plan(resolved.grain, resolved.dataset.rate, cursor, resolved.to);
    Ok(Batch {
        through: cursor,
        answer: json!({
            "calls": calls, "rows": rows, "ask_below_bid": crossed, "untraded": untraded,
            "view": view,
            "through": format_rfc3339_utc(cursor),
            "done": cursor >= resolved.to || waiting_final,
            "waiting_final": waiting_final,
            "left": {"calls": left.calls, "seconds": left.seconds},
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dataset(change: impl FnOnce(&mut Value)) -> Dataset {
        let mut entry = json!({"id": "fx.m1", "shape": "bar", "class": "FX",
            "symbols": ["USD_JPY", "XAU_USD"], "granularity": {"MIN1": {"max_span_s": 86400}},
            "sides": ["BID", "ASK"]});
        change(&mut entry);
        let spec = json!({"markets": {"FX": {"market.history": {"access": "GRANTED",
            "datasets": [entry]}}}});
        history::datasets(&spec).remove(0)
    }

    #[test]
    fn what_is_taken_in_is_decided_from_the_declared_facts() {
        assert_eq!(relation(&dataset(|_| {})), Ok("fx_bar_m1"));
        let code = |change: &dyn Fn(&mut Value)| relation(&dataset(change)).unwrap_err().code;
        assert_eq!(code(&|d| d["shape"] = json!("ticks")), "SHAPE_NOT_USED");
        assert_eq!(
            code(&|d| d["granularity"] = json!({"DAY": {}})),
            "GRANULARITY_NOT_USED"
        );
        assert_eq!(code(&|d| d["sides"] = json!(["BID"])), "SIDES_NOT_USED");
        assert_eq!(code(&|d| d["sides"] = json!(["TRADE"])), "SIDES_NOT_USED");
        assert_eq!(
            code(&|d| d["access"] = json!("UNTESTED")),
            "ACCESS_NOT_GRANTED"
        );
        // More than is used does not hurt: the other sides and granularities are left.
        assert_eq!(
            relation(&dataset(|d| {
                d["sides"] = json!(["TRADE", "BID", "ASK"]);
                d["granularity"]["DAY"] = json!({});
            })),
            Ok("fx_bar_m1")
        );
        let plain = dataset(|_| {});
        assert_eq!(symbol_held(&plain, FX_BARS, "USD_JPY", false), Ok(()));
        assert_eq!(
            symbol_held(&plain, FX_BARS, "EUR_JPY", false)
                .unwrap_err()
                .code,
            "SYMBOL_NOT_DECLARED"
        );
        assert_eq!(
            symbol_held(&plain, FX_BARS, "XAU_USD", false)
                .unwrap_err()
                .code,
            "SYMBOL_NOT_HELD"
        );
        // The made-up pair is held in its own place alone, and nothing else is held there.
        let unlisted = dataset(|d| d["symbols"] = Value::Null);
        for (symbol, made_up, held) in [
            (FX_SYNTHETIC_PAIR, true, true),
            (FX_SYNTHETIC_PAIR, false, false),
            ("USD_JPY", true, false),
        ] {
            assert_eq!(
                symbol_held(&unlisted, FX_BARS, symbol, made_up).is_ok(),
                held,
                "{symbol} {made_up}"
            );
        }
        // The trades and their volume of the class CRYPTO are the crypto assets' bars; the
        // trades alone, or of another class, are not taken in.
        let crypto = |change: &dyn Fn(&mut Value)| {
            dataset(|d| {
                d["class"] = json!("CRYPTO");
                d["sides"] = json!(["TRADE"]);
                d["fields"] = json!(["volume"]);
                d["symbols"] = Value::Null;
                change(d);
            })
        };
        assert_eq!(relation(&crypto(&|_| {})), Ok("crypto_bar_m1"));
        for change in [
            (&|d: &mut Value| d["fields"] = json!([])) as &dyn Fn(&mut Value),
            &|d| d["class"] = json!("EQUITY"),
            &|d| d["sides"] = json!(["BID"]),
        ] {
            assert_eq!(
                relation(&crypto(change)).unwrap_err().code,
                "SIDES_NOT_USED"
            );
        }
        assert_eq!(
            symbol_held(&crypto(&|_| {}), CRYPTO_BARS, "ETH_JPY", false),
            Ok(())
        );
        for other in ["ETH", "USD_JPY"] {
            assert_eq!(
                symbol_held(&crypto(&|_| {}), CRYPTO_BARS, other, false)
                    .unwrap_err()
                    .code,
                "SYMBOL_NOT_HELD"
            );
        }
        // A dataset that lists no symbols is asked by symbol.
        let open = dataset(|d| d["symbols"] = Value::Null);
        assert_eq!(symbol_held(&open, FX_BARS, "EUR_USD", false), Ok(()));
    }

    #[test]
    fn the_period_begins_after_what_was_fetched_and_is_planned_from_the_declaration() {
        let spec = json!({"markets": {"FX": {"market.history": {"access": "GRANTED",
            "rate_limit": "1/s", "datasets": [{"id": "fx.m1", "shape": "bar",
                "granularity": {"MIN1": {"from": "2024-01-01", "max_span_s": 86400}},
                "sides": ["BID", "ASK"]}]}}}});
        let at = |text: &str| parse_rfc3339_utc(text).unwrap();
        let now = at("2024-01-11T00:00:30Z");
        let body = json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY"});
        let request = Request::read(&body).unwrap();
        assert_eq!(request.key(), "FX/fx.m1/USD_JPY/MIN1");
        let first = resolve(&spec, &request, None, now, false).unwrap();
        assert_eq!(
            (first.from, first.to),
            (at("2024-01-01T00:00:00Z"), at("2024-01-11T00:00:00Z"))
        );
        let dir = tempfile::tempdir().unwrap();
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        let plan = first.plan(&view, "USD_JPY");
        assert_eq!(
            (plan["calls"].clone(), plan["seconds"].clone()),
            (json!(10), json!(10))
        );
        assert_eq!(plan["stored_through"], Value::Null);
        let resumed = resolve(
            &spec,
            &request,
            Some(at("2024-01-09T00:00:00Z")),
            now,
            false,
        )
        .unwrap();
        assert_eq!(resumed.from, at("2024-01-09T00:00:00Z"));
        // An explicit period wins over the cursor; it is cut at the first served instant.
        let body = json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY",
            "from": "2023-12-01T00:00:00Z", "to": "2024-01-02T00:00:00Z"});
        let asked = resolve(&spec, &Request::read(&body).unwrap(), Some(now), now, false).unwrap();
        assert_eq!(
            (asked.from, asked.to),
            (at("2024-01-01T00:00:00Z"), at("2024-01-02T00:00:00Z"))
        );
        for (body, code) in [
            (
                json!({"market": "FX", "id": "x", "symbol": "USD_JPY"}),
                "DATASET_NOT_FOUND",
            ),
            (
                json!({"market": "FX", "id": "fx.m1", "symbol": "XAU_USD"}),
                "SYMBOL_NOT_HELD",
            ),
        ] {
            let refused = resolve(&spec, &Request::read(&body).unwrap(), None, now, false);
            assert_eq!(refused.err().map(|r| r.1), Some(code));
        }
        for body in [
            json!({"market": "FX", "id": "fx.m1"}),
            json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY", "from": "2024-01-01"}),
            json!({"market": "FX", "id": "fx.m1", "symbol": "USD_JPY", "to": "2024-01-01T00:00:30Z"}),
        ] {
            assert_eq!(
                Request::read(&body).err().map(|r| r.1),
                Some("INVALID_BODY")
            );
        }
    }
}
