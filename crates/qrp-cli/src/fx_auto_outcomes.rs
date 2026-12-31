//! `GET /api/fx/auto/outcomes?account=&from=&to=&pair=` (docs/spec/live.md §6): what became
//! of the signals taken up for a marked binding, and what the trade the trial assumes made.
//!
//! The user 2026-12-05: 「ただ闇雲にやるんじゃなくてTickからの時間と滑りをきちんと計測してほしい
//! かも。Tickからどのくらい遅れるとどのくらい滑るのか」. An entry sent for a signal is a limit, so
//! a late one slips at most by what its limit crosses: what lateness costs is the entries
//! that are not filled or not sent. This counts them, by how long after the rate held when
//! the signal was written down the entry was sent or written off, by the hour in Japan and
//! by the pair, beside the pips of the trade the Strategy's record of calls assumes for the
//! same signal (and, of the filled ones, the pips of the fills themselves).
//!
//! Counts, times and pips only: the ledger and the record hold prices, the answer none.
//! Nothing is stored, and nobody is asked (the ledger and the calls' files are read).

use std::collections::BTreeMap;

use super::*;

/// The ends of the stretches of the time from the rate to the entry's sending or writing
/// off (ms): the same as the slips' (fx_slippage.rs).
const DELAYS_MS: [i64; 4] = [500, 1_000, 2_000, 5_000];
const HOUR_MS: i64 = 3_600_000;

#[derive(Clone, Copy, Default)]
struct Pips {
    count: u64,
    sum: f64,
}

impl Pips {
    fn add(&mut self, pips: Option<f64>) {
        if let Some(pips) = pips {
            self.count += 1;
            self.sum += pips;
        }
    }

    fn json(&self) -> Value {
        let round = |v: f64| (v * 10.0).round() / 10.0;
        json!({"count": self.count, "sum_pips": round(self.sum),
            "mean_pips": (self.count > 0).then(|| round(self.sum / self.count as f64))})
    }
}

#[derive(Clone, Copy, Default)]
struct Tally {
    count: u64,
    assumed: Pips,
    actual: Pips,
}

/// What became of a signal: `FILLED`, `UNFILLED` (sent, and over with no fill), `SKIPPED`
/// (not sent) or `WAITING`; and why (the reason written with a skip; why the limit that was
/// not filled was taken off, else the state it ended in).
type Outcome = (&'static str, Option<String>);

#[derive(Default)]
struct Rows(BTreeMap<Outcome, Tally>);

impl Rows {
    fn add(&mut self, outcome: &Outcome, assumed: Option<f64>, actual: Option<f64>) {
        let tally = self.0.entry(outcome.clone()).or_default();
        tally.count += 1;
        tally.assumed.add(assumed);
        tally.actual.add(actual);
    }

    fn json(&self) -> Value {
        self.0
            .iter()
            .map(|((outcome, reason), tally)| {
                json!({"outcome": outcome, "reason": reason, "count": tally.count,
                    "assumed": tally.assumed.json(), "actual": tally.actual.json()})
            })
            .collect()
    }
}

/// The pips of a trade from `from` to `to`, for the side that bought or sold.
fn pips(pair: &str, buy: bool, from: Decimal, to: Decimal) -> Option<f64> {
    let gained = if buy { to - from } else { from - to };
    text((gained / pip_of(pair)).round_dp(1)).parse().ok()
}

/// The pips of the trade the record of calls assumes for the entry decided at `decided`: from
/// its fill to the fill of the first exit written after it. None while either is not there.
fn assumed(
    calls: &[crate::fx_watch::Recorded],
    pair: &str,
    buy: bool,
    decided: i64,
) -> Option<f64> {
    let price = |call: &crate::fx_watch::Recorded| {
        call.price
            .and_then(|price| Decimal::from_str(&price.to_string()).ok())
    };
    let entry = calls.iter().find(|c| c.entry && c.decided == decided)?;
    let exit = calls
        .iter()
        .filter(|c| !c.entry && c.decided > decided)
        .min_by_key(|c| c.decided)?;
    pips(pair, buy, price(entry)?, price(exit)?)
}

/// The pips of the position a filled entry opened: from its fill to the fill that closed it
/// (the exit sent for it, else a closing fill of that position noted in the ledger). None
/// while it is held, or closed with no fill noted here.
fn actual(book: &Book, fills: &[Value], entry: &PlanState, pair: &str, buy: bool) -> Option<f64> {
    let step = &entry.steps[0];
    let closed = book
        .after("exit", entry.id())
        .flat_map(|exit| &exit.steps)
        .find(|s| s["kind"] == "MARKET" && s["state"] == "FILLED")
        .and_then(|s| dec(&s["avg_price"]))
        .or_else(|| {
            let position = step["position"].as_str()?;
            fills
                .iter()
                .find(|f| f["position"] == position && f["position_effect"] == "CLOSE")
                .and_then(|f| dec(&f["price"]))
        })?;
    pips(pair, buy, dec(&step["avg_price"])?, closed)
}

pub(crate) fn read(
    data_root: &Path,
    account: &BoundAccount,
    (from, to): (Option<&str>, Option<&str>),
    pair: Option<&str>,
    now: i64,
) -> Answer {
    let pair = pair.map(crate::fx_view::pair_of).transpose()?;
    let range = || {
        refuse(
            400,
            "INVALID_RANGE",
            "from と to は UTC のミリ秒（整数）で、from は to より前にします",
        )
    };
    let ms = |text: Option<&str>, or: i64| match text {
        None => Ok(or),
        Some(text) => text
            .parse::<i64>()
            .ok()
            .filter(|v| v.unsigned_abs() < 1 << 50)
            .ok_or_else(range),
    };
    let (from, to) = (ms(from, 0)?, ms(to, now)?);
    if from >= to {
        return Err(range());
    }
    let lines = ledger(data_root, &account.account_id).lines()?;
    let book = Book::of(&lines);
    let (_, fills) = fold(&lines);
    let skips: BTreeMap<&str, &Value> = lines
        .iter()
        .filter(|l| l["kind"] == "skip")
        .filter_map(|l| Some((l["id"].as_str()?, l)))
        .collect();
    let mut calls: BTreeMap<(String, String), Vec<crate::fx_watch::Recorded>> = BTreeMap::new();
    let mut all = Rows::default();
    let mut by_delay: [Rows; DELAYS_MS.len() + 1] = Default::default();
    let mut by_hour: BTreeMap<i64, Rows> = BTreeMap::new();
    let mut by_pair: BTreeMap<String, Rows> = BTreeMap::new();
    let mut signals = 0u64;
    // (A part closed is not an entry sent: it is counted by its plan, not here.)
    for signal in lines
        .iter()
        .filter(|l| l["kind"] == "signal" && l["call"] != "part")
    {
        let (Some(id), Some(of), Some(strategy), Some(decided)) = (
            signal["id"].as_str(),
            signal["pair"].as_str(),
            signal["strategy"]["id"].as_str(),
            signal["decided"].as_i64(),
        ) else {
            continue;
        };
        if !(from..to).contains(&decided) || pair.is_some_and(|pair| pair != of) {
            continue;
        }
        signals += 1;
        let buy = signal["side"] == "BUY";
        let entry = book.role("entry").find(|p| p.plan["auto"]["signal"] == id);
        // What became of it, and when the entry was sent or written off.
        let (outcome, ended): (Outcome, Option<i64>) = match (entry, skips.get(id)) {
            (Some(plan), _) => {
                let state = plan.steps[0]["state"].as_str().unwrap_or_default();
                let outcome = if matches!(state, "FILLED" | "PARTIALLY_FILLED") {
                    ("FILLED", None)
                } else if book.stands(plan) == Stands::Over {
                    // Why it was taken off, when it was (its time ended, or the record of
                    // calls moved on); else the state its order ended in.
                    let why = book
                        .after("cancel", plan.id())
                        .find_map(|cancel| cancel.plan["at_send"]["why"].as_str());
                    ("UNFILLED", Some(why.unwrap_or(state).to_owned()))
                } else {
                    ("WAITING", None)
                };
                (outcome, plan.plan["at"].as_i64())
            }
            (None, Some(skip)) => (
                ("SKIPPED", skip["reason"].as_str().map(str::to_owned)),
                skip["at"].as_i64(),
            ),
            (None, None) => (("WAITING", None), None),
        };
        let record = calls
            .entry((of.to_owned(), strategy.to_owned()))
            .or_insert_with(|| crate::fx_watch::recorded(data_root, of, strategy));
        let assumed = assumed(record, of, buy, decided);
        let actual = entry
            .filter(|_| outcome.0 == "FILLED")
            .and_then(|plan| actual(&book, &fills, plan, of, buy));
        all.add(&outcome, assumed, actual);
        // From the rate held when the signal was written down (its time of arrival; a line
        // without one: from the line's own time). Both are this machine's clock.
        let since = signal["quote_decided"]["t"]
            .as_i64()
            .or(signal["at"].as_i64());
        if let Some(delay) = ended.zip(since).map(|(ended, since)| ended - since) {
            let at = DELAYS_MS
                .iter()
                .position(|end| delay <= *end)
                .unwrap_or(DELAYS_MS.len());
            by_delay[at].add(&outcome, assumed, actual);
        }
        by_hour
            .entry((decided + 9 * HOUR_MS).div_euclid(HOUR_MS).rem_euclid(24))
            .or_default()
            .add(&outcome, assumed, actual);
        by_pair
            .entry(of.to_owned())
            .or_default()
            .add(&outcome, assumed, actual);
    }
    let delays: Vec<Value> = by_delay
        .iter()
        .enumerate()
        .map(|(at, rows)| json!({"up_to_ms": DELAYS_MS.get(at), "outcomes": rows.json()}))
        .collect();
    let hours: Vec<Value> = by_hour
        .iter()
        .map(|(hour, rows)| json!({"hour": hour, "outcomes": rows.json()}))
        .collect();
    let pairs: Vec<Value> = by_pair
        .iter()
        .map(|(pair, rows)| json!({"pair": pair, "outcomes": rows.json()}))
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "account": account.account_id, "pair": pair, "from": from, "to": to,
            "signals": signals,
            "outcomes": all.json(),
            "by_delay": delays, "by_hour": hours, "by_pair": pairs,
            "notes": [
                "合図（新規）1つにつき1行分を数えます。outcome は FILLED（約定した）、UNFILLED（送ったが約定せずに終わった。reason は取り消した理由〔TIME_ENDED は待つ時間が終わった、RECORD_MOVED_ON は合図の記録が先へ進んだ〕か、注文の最後の状態）、SKIPPED（送らなかった。reason は見送りの理由）、WAITING（まだ決まっていない）",
                "assumed は、同じ合図について合図の記録（試算と同じ規則で付けた建てと、その次の手じまい）が想定する取引の pips です。count は、その両方の値がそろっている数（まだ手じまいが記録されていない合図、記録の残っていない合図は入りません）",
                "actual は、約定した新規の値から、その建玉を閉じた約定の値までの pips です（FILLED だけ）。まだ持っている建玉と、閉じた約定がこの台帳に無い建玉は入りません",
                "pips は取引の利益の向きが正です。手数料とスワップは入っていません。値段は答えません",
                "by_delay は、合図を記録したときのティックが届いてから、注文を送るか見送ると決めるまでの時間（この機械の時計）で分けたものです。up_to_ms はその区切りの上の端（null は5秒より長い）。2026-12-05 より前の合図にはティックの時刻が無いので、合図を記録した時刻から測ります",
                "by_hour は判断した足の終わりの日本時間の時（0〜23）",
            ],
        }),
    ))
}
