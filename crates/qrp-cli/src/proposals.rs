//! The orders proposed for an account's next open (docs/spec/live.md §3):
//! `GET /api/accounts/{id}/proposals`, `POST /api/accounts/{id}/proposals/choice`,
//! `POST /api/accounts/{id}/proposals/send` and `POST /api/accounts/{id}/proposals/settle`.
//!
//! Every operation bound to the account keeps its own proposals in its own ledger. Here
//! they are read side by side, bundled by instrument: a person looks at an instrument once
//! however many operations want it, and holds its BUY over (保留) or passes on it (見送り)
//! for all of them at once. The orders themselves stay one per operation: nothing is netted.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_strategy::{
    AccountKind, BoundSide, ChoiceOutcome, LedgerChoice, LedgerFill, LedgerKind, LedgerRow,
    OperationStore, TradingError, ledger_choice,
};
use serde_json::{Value, json};

use crate::http::Response;

type Answer = Result<Response, Response>;

fn store_error(error: TradingError) -> Response {
    Response::error(500, "OPERATION_STORE_UNAVAILABLE", &error.to_string())
}

/// An order of an operation: its proposal and its last line.
type Order<'a> = (&'a Bound, &'a LedgerRow, &'a LedgerRow);

/// One operation running on the account and its ledger.
struct Bound {
    /// The order among the account's operations when its money is short (smaller first).
    priority: u32,
    operation_id: String,
    strategy_id: String,
    name: Option<String>,
    rows: Vec<LedgerRow>,
    /// The last day its nights have recorded (its journal's), if any.
    advanced: Option<String>,
    /// The first recorded day its latest night no longer reproduces (a new build or data
    /// received again changed the past; trading.md 4.2): its proposals are that night's
    /// computation with the ledger's holdings put on it. Told to the screen, not used here.
    restated: Option<qrp_strategy::Restated>,
    /// Its latest computation (its area: the one its proposals are made from), if it has run:
    /// the decision day and the holdings.
    computed: Option<(qrp_data::Date, Vec<qrp_strategy::OpenHolding>)>,
}

impl Bound {
    /// The decision day it stands at: the last day its nights recorded, or that of its newest
    /// proposals. A night that gives no order writes no proposal, so the proposals alone
    /// would read such an operation as one whose night has not run.
    fn day(&self) -> Option<&str> {
        self.rows
            .iter()
            .map(|r| r.decision_day.as_str())
            .chain(self.advanced.as_deref())
            .max()
    }

    /// The last line of every order of `day`, in the order they were proposed.
    fn orders(&self, day: &str) -> Vec<(&LedgerRow, &LedgerRow)> {
        let mut last: BTreeMap<&str, &LedgerRow> = BTreeMap::new();
        for row in self.rows.iter().filter(|r| r.decision_day == day) {
            last.insert(&row.client_id, row);
        }
        // A proposal written again (a choice taken back) is the same order: the first counts.
        let mut seen = std::collections::BTreeSet::new();
        self.rows
            .iter()
            .filter(|r| r.decision_day == day && r.kind == qrp_strategy::LedgerKind::Proposed)
            .filter(|r| seen.insert(r.client_id.as_str()))
            .map(|proposal| (proposal, last[proposal.client_id.as_str()]))
            .collect()
    }

    /// The instruments the ledger holds more of than its latest computation (the one its
    /// proposals are made from), with both numbers. Shown on every night, whether
    /// or not a proposal of the instrument stands; nothing for an operation with no area yet.
    /// The ledger's shares are converted across the splits and consolidations up to that
    /// decision day, as the proposals are. Without the data (`view` none) a ledger that holds
    /// anything is not compared at all (`None`): unconverted, a consolidation would read as shares
    /// held over and a split would hide them.
    fn ledger_over(&self, view: Option<&qrp_data::View>) -> Option<Vec<qrp_strategy::LedgerOver>> {
        let Some((day, holdings)) = &self.computed else {
            return Some(Vec::new());
        };
        if !self
            .rows
            .iter()
            .any(|r| r.kind == qrp_strategy::LedgerKind::Filled)
        {
            return Some(Vec::new());
        }
        let conversions = qrp_strategy::LedgerConversions::read(view?, &self.rows, *day);
        Some(qrp_strategy::ledger_over(
            &self.rows,
            holdings,
            &conversions,
        ))
    }

    /// How many decision days in a row before `day` the BUY of `instrument` was held over.
    fn held_over_days(&self, day: &str, instrument: &str) -> u32 {
        let mut days: Vec<&str> = self
            .rows
            .iter()
            .map(|r| r.decision_day.as_str())
            .filter(|d| *d < day)
            .collect();
        days.sort_unstable();
        days.dedup();
        let mut count = 0;
        for earlier in days.into_iter().rev() {
            let held = self.orders(earlier).iter().any(|(proposal, last)| {
                proposal.instrument_id == instrument
                    && proposal.side == BoundSide::Buy
                    && ledger_choice(last) == Some(LedgerChoice::HoldOver)
            });
            if !held {
                break;
            }
            count += 1;
        }
        count
    }
}

/// The operations running on `account_id`, by id.
fn bound_to(data_root: &Path, account_id: &str) -> Result<Vec<Bound>, Response> {
    let store = OperationStore::new(data_root);
    let mut out = Vec::new();
    for operation in store.list().map_err(store_error)? {
        let definition = &operation.definition;
        if operation.stopped_at.is_some()
            || definition.account.kind != AccountKind::Bound
            || definition.account.account_id.as_deref() != Some(account_id)
        {
            continue;
        }
        let last = store
            .journal(&definition.operation_id)
            .map_err(store_error)?
            .pop();
        out.push(Bound {
            priority: operation.settings_as_of(None).priority,
            rows: store
                .ledger(&definition.operation_id)
                .map_err(store_error)?,
            computed: store.computed_holdings(&definition.operation_id),
            advanced: last.map(|entry| entry.day),
            restated: store.restated_now(&definition.operation_id),
            operation_id: definition.operation_id.clone(),
            strategy_id: definition.strategy_id.clone(),
            name: definition.name.clone(),
        });
    }
    Ok(out)
}

fn choice_name(choice: Option<LedgerChoice>) -> Value {
    choice.map_or(Value::Null, |c| json!(c))
}

/// The Data Plane of the real market, for what is put beside a real account's orders: none
/// while the synthetic demo is shown (its prices, volumes and factors are invented) or when it
/// cannot be opened.
fn real_data(data_root: &Path) -> Option<qrp_data::View> {
    if crate::demo::active(data_root) {
        return None;
    }
    crate::features::open_view(data_root).ok()
}

/// The account's proposals of its newest decision day, bundled by instrument and side.
pub(crate) fn read(data_root: &Path, account_id: &str) -> Result<Value, Response> {
    crate::accounts::bound(data_root, account_id)?;
    let operations = bound_to(data_root, account_id)?;
    let day = operations.iter().filter_map(Bound::day).max();
    // The Data Plane, for the conversions of the ledgers' shares; opened only when a ledger
    // holds anything a computation could be compared with.
    // The synthetic demo's factors are not a real account's: nothing is converted by them.
    let held = operations.iter().any(|o| {
        o.computed.is_some()
            && o.rows
                .iter()
                .any(|r| r.kind == qrp_strategy::LedgerKind::Filled)
    });
    let data = if held { real_data(data_root) } else { None };
    let listed: Vec<Value> = operations
        .iter()
        .map(|o| {
            let over = o.ledger_over(data.as_ref());
            json!({
                "operation_id": o.operation_id,
                "strategy_id": o.strategy_id,
                "name": o.name,
                "decision_day": o.day(),
                // An operation whose night has not run yet stands at an earlier day.
                "current": o.day().is_some() && o.day() == day,
                "restated": o.restated,
                "ledger_over": over,
                // Said as the evening's settle says it (`holdings_unavailable`).
                "ledger_over_unavailable": if over.is_none() {
                    json!({
                        "code": "CONVERSIONS_UNREADABLE",
                        "message": "データを開けず、分割・併合を換算できなかったので、台帳と計算の保有は比べていません",
                    })
                } else {
                    Value::Null
                },
            })
        })
        .collect();
    // SELLs first, then BUYs by their best place in a purchase order, then by instrument.
    let mut bundles: BTreeMap<(u8, String), Vec<Order<'_>>> = BTreeMap::new();
    if let Some(day) = day {
        for operation in operations.iter().filter(|o| o.day() == Some(day)) {
            for (proposal, last) in operation.orders(day) {
                let side = u8::from(proposal.side == BoundSide::Buy);
                bundles
                    .entry((side, proposal.instrument_id.clone()))
                    .or_default()
                    .push((operation, proposal, last));
            }
        }
    }
    // The decision day's traded volume of each instrument bought (display only):
    // the data are opened only when a BUY stands; none where they cannot be read, and none while
    // the synthetic demo is shown (its invented volumes are not a real account's market).
    let session = day.and_then(qrp_data::Date::parse);
    let view = match session {
        Some(_)
            if !crate::demo::active(data_root) && bundles.keys().any(|(side, _)| *side == 1) =>
        {
            crate::features::open_view(data_root).ok()
        }
        _ => None,
    };
    let mut instruments: Vec<(Option<u32>, Value)> = bundles
        .into_iter()
        .map(|((side, instrument_id), orders)| {
            let buy = side == 1;
            // What is still to be sent as things stand: an order held over or passed on
            // sends nothing.
            let quantity: u64 = orders
                .iter()
                .filter(|(_, _, last)| last.kind == qrp_strategy::LedgerKind::Proposed)
                .map(|(_, proposal, _)| proposal.quantity)
                .sum();
            // The choice of the bundle: the one its orders that can be sent share. Orders
            // that differ (one chosen through another door) read as MIXED.
            let choices: Vec<Option<LedgerChoice>> = orders
                .iter()
                .filter(|(_, proposal, _)| proposal.quantity > 0)
                .map(|(_, _, last)| ledger_choice(last))
                .collect();
            let choice = match choices.first() {
                _ if !buy => Value::Null,
                Some(first) if choices.iter().all(|c| c == first) => choice_name(*first),
                Some(_) => json!("MIXED"),
                None => Value::Null,
            };
            let held_over_days = if buy {
                day.map_or(0, |day| {
                    orders
                        .iter()
                        .map(|(o, _, _)| o.held_over_days(day, &instrument_id))
                        .max()
                        .unwrap_or(0)
                })
            } else {
                0
            };
            let rank = orders.iter().filter_map(|(_, p, _)| p.rank).min();
            let rows: Vec<Value> = orders
                .iter()
                .map(|(operation, proposal, last)| {
                    json!({
                        "operation_id": operation.operation_id,
                        "client_id": proposal.client_id,
                        "quantity": proposal.quantity,
                        "computed_quantity": proposal.computed_quantity,
                        "reference_price": proposal.reference_price,
                        "rank": proposal.rank,
                        "note": proposal.note,
                        "state": last.kind,
                        "reason": last.reason,
                    })
                })
                .collect();
            let mut bundle = json!({
                "instrument_id": instrument_id,
                "side": if buy { BoundSide::Buy } else { BoundSide::Sell },
                "quantity": quantity,
                "choice": choice,
                "held_over_days": held_over_days,
                "orders": rows,
            });
            if buy {
                bundle["session_volume"] =
                    json!(view.as_ref().zip(session).and_then(|(view, session)| {
                        qrp_strategy::session_volume(view, &instrument_id, session)
                    }));
            }
            (if buy { rank } else { None }, bundle)
        })
        .collect();
    instruments.sort_by_key(|(rank, bundle)| {
        (
            bundle["side"] == "BUY",
            rank.unwrap_or(u32::MAX),
            bundle["instrument_id"].as_str().unwrap_or("").to_owned(),
        )
    });
    Ok(json!({
        "account_id": account_id,
        "decision_day": day,
        "operations": listed,
        "instruments": instruments.into_iter().map(|(_, b)| b).collect::<Vec<_>>(),
    }))
}

pub fn get(data_root: &Path, account_id: &str) -> Answer {
    Ok(Response::json(200, &read(data_root, account_id)?))
}

/// Holds over, passes on, or takes back the choice for the BUY of one instrument, in every
/// operation of the account that proposed it for `decision_day`. Nothing is written when
/// any of them has gone to the provider already.
pub fn choose(data_root: &Path, account_id: &str, body: &Value, now: &str) -> Answer {
    let bad = |message: &str| Response::error(400, "INVALID_CHOICE", message);
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(Response::error(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let choice: LedgerChoice = serde_json::from_value(body["choice"].clone())
        .map_err(|_| bad("choice は SEND(そのまま買う)・HOLD_OVER(保留)・PASS(見送り)です"))?;
    let day = body["decision_day"]
        .as_str()
        .ok_or_else(|| bad("decision_day(注文案の判断日)を指定します"))?;
    let instrument = body["instrument_id"]
        .as_str()
        .ok_or_else(|| bad("instrument_id を指定します"))?;
    crate::accounts::bound(data_root, account_id)?;
    let operations = bound_to(data_root, account_id)?;
    let latest = operations.iter().filter_map(Bound::day).max();
    if latest != Some(day) {
        return Err(Response::error(
            409,
            "PROPOSALS_MOVED_ON",
            "この判断日の注文案はもう最新ではありません。読み直してください",
        ));
    }
    let mut targets = Vec::new();
    for operation in operations.iter().filter(|o| o.day() == Some(day)) {
        for (proposal, last) in operation.orders(day) {
            if proposal.instrument_id != instrument
                || proposal.side != BoundSide::Buy
                || proposal.quantity == 0
            {
                continue;
            }
            if ledger_choice(last).is_none() {
                return Err(Response::error(
                    409,
                    "ORDER_ALREADY_SENT",
                    "この銘柄の買い注文は送信の手順に入っています。保留・見送りは選べません",
                ));
            }
            targets.push((operation.operation_id.clone(), proposal.client_id.clone()));
        }
    }
    if targets.is_empty() {
        return Err(Response::error(
            404,
            "PROPOSAL_NOT_FOUND",
            "この銘柄の買いの注文案はありません(保留・見送りは買いだけに選べます)",
        ));
    }
    let store = OperationStore::new(data_root);
    for (operation_id, client_id) in &targets {
        match store
            .choose(operation_id, client_id, choice, now)
            .map_err(store_error)?
        {
            ChoiceOutcome::Written | ChoiceOutcome::Unchanged => {}
            // The ledger moved between the read and the write: the person reads again.
            _ => {
                return Err(Response::error(
                    409,
                    "PROPOSALS_MOVED_ON",
                    "注文案が変わりました。読み直してください",
                ));
            }
        }
    }
    Ok(Response::json(200, &read(data_root, account_id)?))
}

/// What the provider said of an order handed to it.
pub(crate) enum Placed {
    /// Taken: the state of its record (`PENDING`, …).
    Accepted(String),
    /// Refused, with the provider's reason.
    Rejected(String),
    /// No answer: it may or may not be placed. Never sent again; asked for later.
    Unknown(String),
    /// Not handed over for a reason that passes (the provider is busy or not connected):
    /// the order stays proposed and a later send of the morning tries it again.
    Later(String),
}

/// The account at its broker, as the morning's send needs it.
pub(crate) trait Desk {
    /// The account's buying power in yen, read now.
    fn buying_power(&self) -> Result<f64, Response>;
    /// What the provider declares of orders.
    fn terms(&self) -> Result<Terms, Response>;
    /// `account.positions`, as answered, read now (what the account holds before a SELL is sent).
    fn holdings(&self) -> Result<Value, Response>;
    fn place(&self, order: &Value) -> Placed;
}

/// What a provider declares of the orders it takes (provider.md §3.1).
pub(crate) struct Terms {
    /// The shares an order is a multiple of.
    pub unit: u64,
    /// Whether it takes the market order at the open, valid for the day.
    pub open_market: bool,
    /// Its deadline for that order, in minutes since midnight in Japan, when it declares one.
    pub cutoff: Option<u32>,
}

/// When a send is asked for: the day and the minutes since midnight in Japan, and the time
/// its lines carry (UTC, RFC 3339).
pub(crate) struct SendAt<'a> {
    pub today: qrp_data::Date,
    pub minutes: u32,
    pub now: &'a str,
}

/// The minutes of the day (Japan) a market order for the open is sent in: from 8:00, before
/// 8:59 (the provider's cutoff; the open is at 9:00).
const SEND_WINDOW: std::ops::Range<u32> = 8 * 60..8 * 60 + 59;

/// The last session of the exchange before `day` by the rule calendar, looking back at most
/// two weeks; none when the calendar does not cover the days.
fn session_before(day: qrp_data::Date) -> Option<qrp_data::Date> {
    (1..=14)
        .map(|back| qrp_data::Date(day.0 - back))
        .find(|d| qrp_data::jp_is_session(*d) == Some(true))
}

/// The provider's instrument of a QRP instrument id (`JP_9432` → market `JP`, symbol `9432`).
fn instrument_of(instrument_id: &str) -> Option<Value> {
    let (market, symbol) = instrument_id.split_once('_')?;
    (!market.is_empty() && !symbol.is_empty()).then(|| json!({"market": market, "symbol": symbol}))
}

/// What the account holds of each instrument (`JP_9432`), in shares, as `account.positions` answered: the sum of the rows of an
/// instrument (a short position is below zero). `None` when a row cannot be read (no instrument, or a count that is not a whole
/// number): it is not known what the account holds then, and nothing is guessed.
fn held_by_instrument(answer: &Value) -> Option<BTreeMap<String, i64>> {
    let rows = answer["positions"].as_array()?;
    let mut held: BTreeMap<String, i64> = BTreeMap::new();
    for row in rows {
        let instrument = &row["instrument"];
        let (market, symbol) = (
            instrument["market"].as_str()?,
            instrument["symbol"].as_str()?,
        );
        *held.entry(format!("{market}_{symbol}")).or_default() +=
            position_shares(&row["quantity"])?;
    }
    Some(held)
}

/// Sends the account's proposals of last night for this morning's open (live.md §3): every
/// SELL, then the BUYs a person did not hold over or pass on, operation by operation in the
/// order of `priority` and within one in its purchase order, while the account's buying
/// power covers them. What is sent, refused, left out or unknown is a line in the
/// operation's ledger. An order that has gone before is not sent again, so the send can be
/// asked for again the same morning.
pub(crate) fn send_with(
    data_root: &Path,
    account: &qrp_strategy::live::BoundAccount,
    confirmed: bool,
    desk: &dyn Desk,
    at: &SendAt<'_>,
) -> Answer {
    let account_id = account.account_id.as_str();
    if account.stage < 3 {
        return Err(Response::error(
            409,
            "ACCOUNT_STAGE_TOO_LOW",
            "この口座は発注の段階(3以上)になっていません",
        ));
    }
    // Stage 3 sends after a person's look; stage 4 without.
    if account.stage == 3 && !confirmed {
        return Err(Response::error(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "この口座は注文案を確認してから発注する段階です。human_confirmed: true が必要です",
        ));
    }
    if account.env.as_deref() != Some("PAPER") {
        return Err(Response::error(
            409,
            "REAL_ACCOUNT_NOT_OPEN",
            "発注できるのは、プロバイダーがペーパーと宣言した口座だけです",
        ));
    }
    let terms = desk.terms()?;
    let closes = terms
        .cutoff
        .map_or(SEND_WINDOW.end, |c| c.min(SEND_WINDOW.end));
    if !(SEND_WINDOW.start..closes).contains(&at.minutes) {
        return Err(Response::json(
            409,
            &json!({"error": {"code": "SEND_WINDOW_CLOSED",
                "message": "寄付きの成行を出せるのは、日本時間の8:00から締め切りの前までです",
                "details": {"from": "08:00", "before": format!("{:02}:{:02}", closes / 60, closes % 60)}}}),
        ));
    }
    let mut operations = bound_to(data_root, account_id)?;
    operations.sort_by(|a, b| {
        (a.priority, a.operation_id.len(), &a.operation_id).cmp(&(
            b.priority,
            b.operation_id.len(),
            &b.operation_id,
        ))
    });
    let Some(day) = operations
        .iter()
        .filter_map(Bound::day)
        .max()
        .map(str::to_owned)
    else {
        return Ok(Response::json(
            200,
            &json!({"account_id": account_id, "decision_day": null, "orders": []}),
        ));
    };
    // The orders are of the session before today's, and today is a session.
    let expected = session_before(at.today);
    let today_trades = qrp_data::jp_is_session(at.today) == Some(true);
    if !today_trades || expected.map(|d| d.to_string()).as_deref() != Some(day.as_str()) {
        return Err(Response::json(
            409,
            &json!({"error": {"code": "PROPOSALS_STALE",
                "message": "注文案の判断日が、今日の寄付きの前の営業日ではありません（今日が休場か、昨夜の取り込み・計算が進んでいません）。何も出しません",
                "details": {"decision_day": day, "expected_day": expected.map(|d| d.to_string()),
                    "today": at.today.to_string(), "today_is_session": today_trades}}}),
        ));
    }
    let unit = terms.unit;
    if !terms.open_market {
        return Err(Response::error(
            409,
            "ORDER_TYPE_NOT_DECLARED",
            "このプロバイダーは寄付きの成行(MARKET・OPEN・DAY)を宣言していません",
        ));
    }
    let mut power = desk.buying_power()?;
    let store = OperationStore::new(data_root);
    let mut sent = Vec::new();
    // What the account holds, read once and only when a SELL is about to go: the shares left to sell of each instrument. SELLs
    // already sent this morning and not yet filled (asked again the same morning) are not yet in what the account holds, and are
    // taken off it; an order with no known result may be placed, and is taken off too. `Err`: the account could not be read.
    let mut left: Option<Result<BTreeMap<String, i64>, ()>> = None;
    // The SELLs left proposed because the account's holdings said nothing of them, by reason (counted for the log).
    let mut held_back_counts: BTreeMap<&str, u64> = BTreeMap::new();
    // Every SELL first, then the BUYs: a SELL never waits for money.
    for buys in [false, true] {
        for operation in operations.iter().filter(|o| o.day() == Some(day.as_str())) {
            let mut orders = operation.orders(&day);
            orders.sort_by_key(|(proposal, _)| (proposal.rank.unwrap_or(u32::MAX), proposal.n));
            for (proposal, last) in orders {
                if (proposal.side == BoundSide::Buy) != buys
                    || proposal.quantity == 0
                    || last.kind != qrp_strategy::LedgerKind::Proposed
                {
                    continue;
                }
                let mut note = |kind: qrp_strategy::LedgerKind, reason: Option<&str>| {
                    store
                        .record(
                            &operation.operation_id,
                            &proposal.client_id,
                            kind,
                            reason,
                            at.now,
                        )
                        .map_err(store_error)?;
                    sent.push(json!({
                        "operation_id": operation.operation_id,
                        "client_id": proposal.client_id,
                        "instrument_id": proposal.instrument_id,
                        "side": proposal.side,
                        "quantity": proposal.quantity,
                        "state": kind,
                        "reason": reason,
                    }));
                    Ok::<(), Response>(())
                };
                let Some(instrument) = instrument_of(&proposal.instrument_id) else {
                    note(
                        qrp_strategy::LedgerKind::Skipped,
                        Some("INSTRUMENT_NOT_MAPPED"),
                    )?;
                    continue;
                };
                if unit == 0 || proposal.quantity % unit != 0 {
                    note(
                        qrp_strategy::LedgerKind::Skipped,
                        Some("NOT_A_MULTIPLE_OF_UNIT"),
                    )?;
                    continue;
                }
                // A SELL is sent only for shares the account holds, counted over all the operations of the account in the order
                // they are sent: what is over is left out whole (the shares are not cut), and with the account's holdings not
                // read nothing is sent (the order stays proposed for the next send).
                if !buys {
                    let shares = left.get_or_insert_with(|| {
                        let mut held = desk
                            .holdings()
                            .ok()
                            .and_then(|answer| held_by_instrument(&answer))
                            .ok_or(())?;
                        for operation in &operations {
                            for (proposal, last) in operation.orders(&day) {
                                if proposal.side != BoundSide::Sell {
                                    continue;
                                }
                                // Shares that may still be on their way out: a SELL sent (or of no known result) is out of
                                // the account's holding only when it fills. A SELL the provider ended as `FILLED` with fewer
                                // shares than proposed leaves the rest unaccounted for: it is taken off too (its end by a
                                // cancel or an expiry is a `reason`, and the rest is not resting then).
                                let resting = match last.kind {
                                    qrp_strategy::LedgerKind::Sent
                                    | qrp_strategy::LedgerKind::Unknown => proposal.quantity,
                                    qrp_strategy::LedgerKind::Filled if last.reason.is_none() => {
                                        proposal.quantity.saturating_sub(last.quantity)
                                    }
                                    _ => 0,
                                };
                                // An instrument the account does not show is not counted down (it stays "not seen").
                                if let Some(shares) = held.get_mut(&proposal.instrument_id) {
                                    *shares -= resting as i64;
                                }
                            }
                        }
                        Ok(held)
                    });
                    let held_back = match shares {
                        Err(()) => Some("POSITIONS_UNREADABLE"),
                        // The account answered and does not show the instrument (an empty answer too): a provider that
                        // answers empty just after a connection is no different from an account that holds nothing, so
                        // nothing is decided on it. The order stays proposed and is read again at the next send.
                        Ok(held) => match held.get(&proposal.instrument_id) {
                            None => Some("POSITIONS_NOT_SEEN"),
                            Some(have) if proposal.quantity as i64 > (*have).max(0) => {
                                note(qrp_strategy::LedgerKind::Skipped, Some("SELL_OVER_HOLDING"))?;
                                continue;
                            }
                            Some(_) => None,
                        },
                    };
                    if let Some(reason) = held_back {
                        *held_back_counts.entry(reason).or_default() += 1;
                        sent.push(json!({
                            "operation_id": operation.operation_id,
                            "client_id": proposal.client_id,
                            "instrument_id": proposal.instrument_id,
                            "side": proposal.side,
                            "quantity": proposal.quantity,
                            "state": qrp_strategy::LedgerKind::Proposed,
                            "reason": reason,
                        }));
                        continue;
                    }
                }
                // The estimate the night gave is what the power is counted in.
                let cost = proposal.quantity as f64 * proposal.reference_price.unwrap_or(0.0);
                if buys && cost > power {
                    note(
                        qrp_strategy::LedgerKind::Skipped,
                        Some("ACCOUNT_POWER_SHORT"),
                    )?;
                    continue;
                }
                let order = json!({
                    "client_id": proposal.client_id,
                    "account": account.account,
                    "instrument": instrument,
                    "side": proposal.side,
                    "quantity": proposal.quantity.to_string(),
                    "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"},
                    "decision_day": day,
                });
                match desk.place(&order) {
                    Placed::Accepted(state) => {
                        if buys {
                            power -= cost;
                        } else {
                            take_off(&mut left, &proposal.instrument_id, proposal.quantity);
                        }
                        note(qrp_strategy::LedgerKind::Sent, Some(&state))?;
                    }
                    Placed::Rejected(reason) => {
                        note(qrp_strategy::LedgerKind::Rejected, Some(&reason))?;
                    }
                    Placed::Later(reason) => sent.push(json!({
                        "operation_id": operation.operation_id,
                        "client_id": proposal.client_id,
                        "instrument_id": proposal.instrument_id,
                        "side": proposal.side,
                        "quantity": proposal.quantity,
                        "state": qrp_strategy::LedgerKind::Proposed,
                        "reason": reason,
                    })),
                    Placed::Unknown(reason) => {
                        // It may be placed: its money is counted as used, and its shares.
                        if buys {
                            power -= cost;
                        } else {
                            take_off(&mut left, &proposal.instrument_id, proposal.quantity);
                        }
                        note(qrp_strategy::LedgerKind::Unknown, Some(&reason))?;
                    }
                }
            }
        }
    }
    if let Some(line) = held_back_line(&account.account_id, &held_back_counts, &sent) {
        eprintln!("{line}");
    }
    Ok(Response::json(
        200,
        &json!({"account_id": account_id, "decision_day": day, "orders": sent}),
    ))
}

/// The line of the Service log for a send that left SELLs proposed because the account's holdings did not let them go
/// (counts only: no instrument, no quantity). `None` when none was left.
fn held_back_line(account_id: &str, counts: &BTreeMap<&str, u64>, sent: &[Value]) -> Option<Value> {
    if counts.is_empty() {
        return None;
    }
    let buys_sent = sent
        .iter()
        .filter(|o| o["side"] == "BUY" && o["state"] == "SENT")
        .count();
    Some(json!({
        "event": "proposals_sells_held_back",
        "account_id": account_id,
        "unreadable": counts.get("POSITIONS_UNREADABLE").copied().unwrap_or(0),
        "not_seen": counts.get("POSITIONS_NOT_SEEN").copied().unwrap_or(0),
        "buys_sent": buys_sent,
    }))
}

/// The shares of a SELL handed over are not left to sell again this send.
fn take_off(
    left: &mut Option<Result<BTreeMap<String, i64>, ()>>,
    instrument_id: &str,
    quantity: u64,
) {
    if let Some(Ok(held)) = left
        && let Some(shares) = held.get_mut(instrument_id)
    {
        *shares -= quantity as i64;
    }
}

/// The account at its provider, through the hub.
struct HubDesk<'a> {
    hub: &'a crate::provider_hub::Hub,
    account: &'a qrp_strategy::live::BoundAccount,
}

impl HubDesk<'_> {
    fn params(&self) -> Value {
        let mut params = json!({});
        if !self.account.account.is_empty() {
            params["account"] = json!(self.account.account);
        }
        params
    }
}

/// `HH:MM` as minutes since midnight.
fn minutes_of(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// The terms of `orders.place` in a provider's `spec`: the market's own where it has them,
/// else the provider's.
pub(crate) fn terms_of(spec: &Value, market: &str) -> Terms {
    let declared = [
        &spec["markets"][market]["orders.place"],
        &spec["features"]["orders.place"],
    ];
    let first = |key: &str| {
        declared
            .iter()
            .map(|d| &d[key])
            .find(|v| !v.is_null())
            .cloned()
            .unwrap_or(Value::Null)
    };
    let valid_for_the_day = |valid: &Value| match valid {
        Value::String(v) => v == "DAY",
        Value::Array(all) => all.iter().any(|v| v == "DAY"),
        _ => false,
    };
    let open_market = first("order_types").as_array().is_some_and(|types| {
        types.iter().any(|t| {
            t["kind"] == "MARKET" && t["session"] == "OPEN" && valid_for_the_day(&t["valid"])
        })
    });
    let cutoff = &first("cutoffs")["MARKET_OPEN"];
    Terms {
        unit: first("min_unit").as_u64().unwrap_or(0),
        open_market,
        // Only a deadline in Japan's time is read; another zone's is left to the provider.
        cutoff: (cutoff["tz"] == "Asia/Tokyo")
            .then(|| cutoff["time"].as_str().and_then(minutes_of))
            .flatten(),
    }
}

impl Desk for HubDesk<'_> {
    fn buying_power(&self) -> Result<f64, Response> {
        let mut params = self.params();
        params["refresh"] = json!(true);
        let balance = self
            .hub
            .call(&self.account.provider, "account.balance", &params)?
            .map_err(crate::provider_hub::call_failed)?;
        balance["balances"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["currency"] == self.account.currency.as_str())
            .and_then(|row| row["buying_power"].as_str())
            .and_then(|text| text.parse::<f64>().ok())
            .ok_or_else(|| {
                Response::error(
                    409,
                    "BUYING_POWER_UNAVAILABLE",
                    "口座の買付余力を読めませんでした。何も出しません",
                )
            })
    }

    fn terms(&self) -> Result<Terms, Response> {
        Ok(terms_of(&self.hub.spec_of(&self.account.provider)?, "JP"))
    }

    fn holdings(&self) -> Result<Value, Response> {
        Books::positions(self)
    }

    fn place(&self, order: &Value) -> Placed {
        match self.hub.call(&self.account.provider, "orders.place", order) {
            Ok(Ok(record)) => match record["state"].as_str() {
                Some("REJECTED") => {
                    Placed::Rejected(record["reason"].as_str().unwrap_or("REJECTED").to_owned())
                }
                Some("UNKNOWN") | None => Placed::Unknown("UNKNOWN".to_owned()),
                Some(state) => Placed::Accepted(state.to_owned()),
            },
            Ok(Err(qrp_provider::CallError::Provider(e))) if e.code == "TIMEOUT" => {
                Placed::Unknown(e.code)
            }
            Ok(Err(qrp_provider::CallError::Provider(e))) if e.retryable => Placed::Later(e.code),
            Ok(Err(qrp_provider::CallError::Provider(e))) => Placed::Rejected(e.code),
            Ok(Err(qrp_provider::CallError::Timeout)) => Placed::Unknown("TIMEOUT".to_owned()),
            Ok(Err(qrp_provider::CallError::Closed(_))) => {
                Placed::Unknown("CONNECTION_CLOSED".to_owned())
            }
            // Not connected before the call: nothing was handed over.
            Err(_) => Placed::Later("PROVIDER_NOT_READY".to_owned()),
        }
    }
}

/// `POST /api/accounts/{id}/proposals/send` `{human_confirmed?}`.
pub fn send(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    account_id: &str,
    body: &Value,
    now_secs: i64,
) -> Answer {
    let account = crate::accounts::bound(data_root, account_id)?;
    let local = now_secs + 9 * 3600;
    let at = SendAt {
        today: qrp_data::Date(local.div_euclid(86_400) as i32),
        minutes: (local.rem_euclid(86_400) / 60) as u32,
        now: &crate::clock::utc_timestamp(now_secs),
    };
    send_with(
        data_root,
        &account,
        body["human_confirmed"] == Value::Bool(true),
        &HubDesk {
            hub,
            account: &account,
        },
        &at,
    )
}

/// The provider's own records, as settling the sent orders needs them.
pub(crate) trait Books {
    /// The provider's record of the order `client_id` of `day` (`orders.list`); none when it
    /// has no such order.
    fn order(&self, client_id: &str, day: &str) -> Result<Option<Value>, Response>;
    /// Every fill of `day` (`fills.list`, all its pages).
    fn fills(&self, day: &str) -> Result<Vec<Value>, Response>;
    /// `account.positions`, as answered.
    fn positions(&self) -> Result<Value, Response>;
}

/// The minutes of the day (Japan) the exchange's day session has ended by.
const SESSION_OVER: u32 = 15 * 60 + 30;

/// The first session of the exchange after `day` by the rule calendar (at most two weeks on).
fn session_after(day: qrp_data::Date) -> Option<qrp_data::Date> {
    (1..=14)
        .map(|on| qrp_data::Date(day.0 + on))
        .find(|d| qrp_data::jp_is_session(*d) == Some(true))
}

/// A count of shares the provider wrote as a decimal string or a number.
fn shares(value: &Value) -> Option<u64> {
    let number = match value {
        Value::String(text) => text.parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
}

/// The shares of a position: a count that may be below zero (a short position: the account
/// has sold more than it held), as the provider wrote it. None when it is not a whole count.
fn position_shares(value: &Value) -> Option<i64> {
    let number = match value {
        Value::String(text) => text.parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    (number.is_finite() && number.fract() == 0.0 && number.abs() < 9.0e15).then_some(number as i64)
}

/// A decimal without the zeros a float's formatting leaves at its end.
fn decimal(number: f64) -> String {
    let text = format!("{number:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// What `filled` shares of an order cost: from its fills when they add up to the shares
/// (their one price as written, or their average; their fees when each has one), else from
/// the average price of its record. None when the provider gives no price.
fn fill_of(record: &Value, fills: &[&Value], filled: u64, currency: &str) -> Option<LedgerFill> {
    let counted: u64 = fills.iter().filter_map(|f| shares(&f["quantity"])).sum();
    let prices: Vec<&str> = fills.iter().filter_map(|f| f["price"].as_str()).collect();
    if counted == filled && prices.len() == fills.len() && !fills.is_empty() {
        let price = if prices.iter().all(|p| *p == prices[0]) {
            prices[0].to_owned()
        } else {
            let amount: f64 = fills
                .iter()
                .map(|f| {
                    let price: f64 = f["price"]
                        .as_str()
                        .and_then(|p| p.parse().ok())
                        .unwrap_or(0.0);
                    price * shares(&f["quantity"]).unwrap_or(0) as f64
                })
                .sum();
            decimal(amount / filled as f64)
        };
        // A fee in another currency than the account's is not one the ledger can count.
        let fees: Vec<f64> = fills
            .iter()
            .filter(|f| f["x-fee_currency"].as_str().is_none_or(|c| c == currency))
            .filter_map(|f| f["fee"].as_str().and_then(|fee| fee.parse().ok()))
            .collect();
        let fee = match (fees.len() == fills.len(), fills) {
            (true, [one]) => one["fee"].as_str().map(str::to_owned),
            (true, _) => Some(decimal(fees.iter().sum())),
            (false, _) => None,
        };
        return Some(LedgerFill {
            quantity: filled,
            price,
            fee,
        });
    }
    Some(LedgerFill {
        quantity: filled,
        price: record["avg_price"].as_str()?.to_owned(),
        fee: None,
    })
}

/// Writes what became of the account's sent orders into the ledgers, from the provider's
/// own records (live.md §3): an order whose record has ended gets its fill (one line: the
/// shares filled, their price and fee) or `UNFILLED`, a refused one `REJECTED`; one still
/// working is left. An order that had no answer in the morning is looked up, never sent
/// again. Then the shares the ledgers hold are put beside the account's positions. Asking
/// again writes nothing twice.
pub(crate) fn settle_with(
    data_root: &Path,
    account: &qrp_strategy::live::BoundAccount,
    books: &dyn Books,
    at: &SendAt,
) -> Answer {
    let account_id = account.account_id.as_str();
    if account.stage < 3 {
        return Err(Response::error(
            409,
            "ACCOUNT_STAGE_TOO_LOW",
            "この口座は注文を出す段階（3以上）ではありません",
        ));
    }
    let store = OperationStore::new(data_root);
    let mut fills_of_day: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut settled = Vec::new();
    for operation in &bound_to(data_root, account_id)? {
        let mut last: BTreeMap<&str, &LedgerRow> = BTreeMap::new();
        for row in &operation.rows {
            last.insert(&row.client_id, row);
        }
        let mut open: Vec<&LedgerRow> = last
            .into_values()
            .filter(|row| matches!(row.kind, LedgerKind::Sent | LedgerKind::Unknown))
            .collect();
        open.sort_by_key(|row| row.n);
        for row in open {
            let Some(day) = qrp_data::Date::parse(&row.decision_day).and_then(session_after) else {
                continue;
            };
            // The provider keeps a day's records for that day only: what it does not have
            // on a later day says nothing.
            let over = at.today == day && at.minutes >= SESSION_OVER;
            let gone = at.today > day;
            let day = day.to_string();
            let record = books.order(&row.client_id, &day)?;
            let state = record.as_ref().and_then(|r| r["state"].as_str());
            let mut filled = None;
            let (kind, reason) = match state {
                Some("PENDING" | "PARTIALLY_FILLED") => {
                    (LedgerKind::Sent, state.map(str::to_owned))
                }
                Some("REJECTED") => (
                    LedgerKind::Rejected,
                    Some(
                        record
                            .as_ref()
                            .and_then(|r| r["reason"].as_str())
                            .unwrap_or("REJECTED")
                            .to_owned(),
                    ),
                ),
                Some(ended @ ("FILLED" | "CANCELLED" | "EXPIRED")) => {
                    let record = record.as_ref().expect("a state is of a record");
                    match shares(&record["filled_quantity"]) {
                        Some(0) => (LedgerKind::Unfilled, Some(ended.to_owned())),
                        Some(quantity) => {
                            if !fills_of_day.contains_key(&day) {
                                fills_of_day.insert(day.clone(), books.fills(&day)?);
                            }
                            let own: Vec<&Value> = fills_of_day[&day]
                                .iter()
                                .filter(|f| f["client_id"] == row.client_id.as_str())
                                .collect();
                            match fill_of(record, &own, quantity, &account.currency) {
                                Some(fill) => {
                                    filled = Some(fill);
                                    (
                                        LedgerKind::Filled,
                                        (ended != "FILLED").then(|| ended.to_owned()),
                                    )
                                }
                                None => (row.kind, Some("FILL_PRICE_UNAVAILABLE".to_owned())),
                            }
                        }
                        None => (row.kind, Some("FILLED_QUANTITY_UNREADABLE".to_owned())),
                    }
                }
                // The provider has no such order after the session: one with no answer in
                // the morning never reached it.
                None if record.is_none() && over && row.kind == LedgerKind::Unknown => {
                    (LedgerKind::Unfilled, Some("NOT_AT_PROVIDER".to_owned()))
                }
                None if record.is_none() && gone => (row.kind, Some("RECORD_GONE".to_owned())),
                None if record.is_none() => (row.kind, Some("NOT_AT_PROVIDER".to_owned())),
                _ => (row.kind, Some("STATE_UNKNOWN".to_owned())),
            };
            if let Some(fill) = &filled {
                store
                    .record_fill(
                        &operation.operation_id,
                        &row.client_id,
                        fill,
                        reason.as_deref(),
                        at.now,
                    )
                    .map_err(store_error)?;
            } else if kind != row.kind {
                store
                    .record(
                        &operation.operation_id,
                        &row.client_id,
                        kind,
                        reason.as_deref(),
                        at.now,
                    )
                    .map_err(store_error)?;
            }
            let mut line = json!({
                "operation_id": operation.operation_id,
                "client_id": row.client_id,
                "instrument_id": row.instrument_id,
                "side": row.side,
                "quantity": row.quantity,
                "state": kind,
                "reason": reason,
            });
            if let Some(fill) = filled {
                line["filled"] = json!({"quantity": fill.quantity, "price": fill.price});
                if let Some(fee) = fill.fee {
                    line["filled"]["fee"] = json!(fee);
                }
            }
            settled.push(line);
        }
    }
    let mut answer = json!({"account_id": account_id, "orders": settled});
    // The shares the ledgers hold beside the account's own. An account that cannot be read
    // now leaves the comparison out (the orders above are written all the same).
    if let Ok(positions) = books.positions() {
        let mut ledger: BTreeMap<String, u64> = BTreeMap::new();
        // The account has converted its shares on the days of splits and consolidations: so
        // is the ledger's, by every conversion the Data Plane has up to its last day.
        let view = crate::features::open_view(data_root).ok();
        let until = view
            .as_ref()
            .and_then(|view| view.daily_market_coverage().map(|c| c.last));
        for operation in &bound_to(data_root, account_id)? {
            let conversions = match (&view, until) {
                (Some(view), Some(until)) => {
                    qrp_strategy::LedgerConversions::read(view, &operation.rows, until)
                }
                _ if operation
                    .rows
                    .iter()
                    .any(|r| r.kind == qrp_strategy::LedgerKind::Filled) =>
                {
                    // Opened with no data (or not at all) and the ledger has fills: the
                    // shares as the fills add up are not what the account holds. Nothing
                    // is compared; the orders above are written all the same.
                    answer["holdings_unavailable"] = json!({
                        "code": "CONVERSIONS_UNREADABLE",
                        "message": "データを開けず、分割・併合を換算できなかったので、台帳と口座の保有は比べていません",
                    });
                    return Ok(Response::json(200, &answer));
                }
                _ => qrp_strategy::LedgerConversions::none(),
            };
            let book = qrp_strategy::ledger_book_converted(&operation.rows, 0.0, &conversions);
            for (instrument, held) in book.held {
                *ledger.entry(instrument).or_default() += held;
            }
        }
        // Signed: a short position (the account sold more than it held) is a difference too.
        let mut held: BTreeMap<String, i64> = BTreeMap::new();
        let mut unreadable = 0;
        for position in positions["positions"].as_array().into_iter().flatten() {
            let instrument = &position["instrument"];
            match (
                instrument["market"].as_str(),
                instrument["symbol"].as_str(),
                position_shares(&position["quantity"]),
            ) {
                (Some(market), Some(symbol), Some(quantity)) => {
                    *held.entry(format!("{market}_{symbol}")).or_default() += quantity;
                }
                _ => unreadable += 1,
            }
        }
        let names: std::collections::BTreeSet<&String> = ledger.keys().chain(held.keys()).collect();
        let differences: Vec<Value> = names
            .into_iter()
            .filter_map(|name| {
                let (ours, theirs) = (
                    ledger.get(name).copied().unwrap_or(0) as i64,
                    held.get(name).copied().unwrap_or(0),
                );
                (ours != theirs)
                    .then(|| json!({"instrument_id": name, "ledger": ours, "account": theirs}))
            })
            .collect();
        answer["holdings"] = json!({
            "as_of": positions["as_of"],
            "differences": differences,
            "unreadable_positions": unreadable,
        });
    }
    Ok(Response::json(200, &answer))
}

impl Books for HubDesk<'_> {
    fn order(&self, client_id: &str, day: &str) -> Result<Option<Value>, Response> {
        let mut params = self.params();
        params["client_id"] = json!(client_id);
        params["day"] = json!(day);
        let answer = self
            .hub
            .call(&self.account.provider, "orders.list", &params)?
            .map_err(crate::provider_hub::call_failed)?;
        Ok(answer["orders"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|record| record["client_id"] == client_id)
            .cloned())
    }

    fn fills(&self, day: &str) -> Result<Vec<Value>, Response> {
        let mut all = Vec::new();
        let mut params = self.params();
        params["day"] = json!(day);
        // A provider that keeps answering a cursor is not followed for ever.
        for _ in 0..200 {
            let answer = self
                .hub
                .call(&self.account.provider, "fills.list", &params)?
                .map_err(crate::provider_hub::call_failed)?;
            all.extend(answer["fills"].as_array().into_iter().flatten().cloned());
            match answer["next_cursor"].as_str() {
                Some(next) => params["cursor"] = json!(next),
                None => return Ok(all),
            }
        }
        Err(Response::error(
            502,
            "FILLS_LIST_UNENDING",
            "プロバイダーの約定の一覧が終わりませんでした。何も書いていません",
        ))
    }

    fn positions(&self) -> Result<Value, Response> {
        self.hub
            .call(&self.account.provider, "account.positions", &self.params())?
            .map_err(crate::provider_hub::call_failed)
    }
}

/// `POST /api/accounts/{id}/proposals/settle`.
pub fn settle(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    account_id: &str,
    now_secs: i64,
) -> Answer {
    let account = crate::accounts::bound(data_root, account_id)?;
    let local = now_secs + 9 * 3600;
    let at = SendAt {
        today: qrp_data::Date(local.div_euclid(86_400) as i32),
        minutes: (local.rem_euclid(86_400) / 60) as u32,
        now: &crate::clock::utc_timestamp(now_secs),
    };
    settle_with(
        data_root,
        &account,
        &HubDesk {
            hub,
            account: &account,
        },
        &at,
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use qrp_strategy::live::{AccountStore, BoundAccount, BoundDraft};
    use qrp_strategy::{BoundNote, BoundProposal, LedgerKind, bound_client_id};

    use super::*;

    const DAY: &str = "2024-06-03";

    /// A desk that takes what it is handed, but for the instruments it is told to answer
    /// otherwise for.
    struct Fake {
        power: f64,
        placed: RefCell<Vec<Value>>,
        refuses: &'static str,
        silent: &'static str,
        busy: &'static str,
        /// What the account holds (instrument id, shares); `None`: every instrument of the tests, in a great number.
        held: Option<Vec<(&'static str, i64)>>,
        /// The account's positions cannot be read.
        unreadable: bool,
    }

    impl Fake {
        fn with(power: f64) -> Fake {
            Fake {
                power,
                placed: RefCell::new(Vec::new()),
                refuses: "",
                silent: "",
                busy: "",
                held: None,
                unreadable: false,
            }
        }
    }

    impl Desk for Fake {
        fn buying_power(&self) -> Result<f64, Response> {
            Ok(self.power)
        }
        fn terms(&self) -> Result<Terms, Response> {
            Ok(Terms {
                unit: 100,
                open_market: true,
                cutoff: Some(8 * 60 + 55),
            })
        }
        fn holdings(&self) -> Result<Value, Response> {
            if self.unreadable {
                return Err(Response::error(502, "PROVIDER_ERROR", "not read"));
            }
            let every = [
                "1001", "1002", "1003", "1004", "1005", "1006", "1111", "1301", "1302", "2222",
                "3333", "8888", "9999",
            ];
            let rows: Vec<(String, i64)> = match &self.held {
                Some(held) => held.iter().map(|(id, n)| ((*id).to_owned(), *n)).collect(),
                None => every
                    .iter()
                    .map(|symbol| (format!("JP_{symbol}"), 1_000_000))
                    .collect(),
            };
            Ok(json!({"positions": rows.iter().map(|(id, n)| {
                let (market, symbol) = id.split_once('_').unwrap();
                json!({"instrument": {"market": market, "symbol": symbol}, "side": "LONG", "quantity": n.to_string()})
            }).collect::<Vec<_>>()}))
        }
        fn place(&self, order: &Value) -> Placed {
            let symbol = order["instrument"]["symbol"].as_str().unwrap();
            if symbol == self.refuses {
                return Placed::Rejected("BROKER_REJECTED".into());
            }
            if symbol == self.silent {
                return Placed::Unknown("TIMEOUT".into());
            }
            if symbol == self.busy {
                return Placed::Later("RATE_LIMITED".into());
            }
            self.placed.borrow_mut().push(order.clone());
            Placed::Accepted("PENDING".into())
        }
    }

    fn account(root: &Path, stage: u8, env: &str) -> BoundAccount {
        let saved = AccountStore::new(root)
            .save(
                None,
                &BoundDraft {
                    name: "ペーパー".into(),
                    provider: "fake".into(),
                    account: "DU1".into(),
                    currency: "JPY".into(),
                    label: None,
                    env: Some(env.into()),
                    stage,
                    budget: None,
                    hedging: false,
                    ai_trading: false,
                    consent_at: "2024-06-01T00:00:00Z".into(),
                },
                "2024-06-01T00:00:00Z",
            )
            .unwrap();
        crate::accounts::bound(root, saved.account_id())
            .ok()
            .unwrap()
    }

    /// An operation bound to `account_id` with last night's proposals: (instrument, side,
    /// shares, estimated price, place in the purchase order).
    fn operation(
        root: &Path,
        account_id: &str,
        priority: u32,
        proposals: &[(&str, BoundSide, u64, f64, Option<u32>)],
    ) -> String {
        operation_on(root, account_id, priority, DAY, proposals)
    }

    /// [`operation`] whose night is the one of `day`.
    fn operation_on(
        root: &Path,
        account_id: &str,
        priority: u32,
        day: &str,
        proposals: &[(&str, BoundSide, u64, f64, Option<u32>)],
    ) -> String {
        let store = OperationStore::new(root);
        let made = store
            .create(|id| qrp_strategy::OperationDefinition {
                operation_id: id.to_owned(),
                name: None,
                strategy_id: "s1".into(),
                version: 1,
                parameters: serde_json::Map::new(),
                from: DAY.into(),
                account: qrp_strategy::OperationAccount {
                    kind: AccountKind::Bound,
                    account_id: Some(account_id.to_owned()),
                    initial_cash: "1000000".into(),
                },
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: qrp_strategy::SettingsRecord {
                    target_gross_budget_jpy: 1_000_000,
                    minimum_purchasable_lots: 1,
                    withholding_tax: false,
                    budget_follows_cash: false,
                    max_positions: None,
                    add_buy: None,
                    reserve_ratio: None,
                    position_budget: None,
                    account_spec: None,
                },
                budget_jpy: "1000000".into(),
                reinvest: true,
                priority,
                created_at: "2024-06-01T00:00:00Z".into(),
            })
            .unwrap();
        let id = made.operation_id;
        let rows: Vec<BoundProposal> = proposals
            .iter()
            .map(|(instrument, side, quantity, price, rank)| BoundProposal {
                client_id: bound_client_id(&id, day, instrument, *side),
                instrument_id: (*instrument).to_owned(),
                side: *side,
                quantity: *quantity,
                computed_quantity: Some(*quantity),
                reference_price: Some(*price),
                rank: *rank,
                note: BoundNote::AsComputed,
            })
            .collect();
        store
            .propose(&id, day, &rows, "2024-06-03T16:00:00Z")
            .unwrap();
        id
    }

    /// A night that gives no order writes no proposal: the operation still stands at the day
    /// that night recorded, not at its older proposals' (or at none).
    #[test]
    fn an_operation_whose_night_gave_no_order_stands_at_that_nights_day() {
        let dir = tempfile::tempdir().unwrap();
        let account = account(dir.path(), 2, "paper");
        let id = operation(
            dir.path(),
            &account.account_id,
            1,
            &[("JP_1301", BoundSide::Buy, 100, 1000.0, Some(1))],
        );
        let Ok(mut bound) = bound_to(dir.path(), &account.account_id) else {
            panic!("the operations of the account are read");
        };
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].operation_id, id);
        assert_eq!(bound[0].advanced, None);
        // Nothing recorded that a night no longer reproduces.
        assert_eq!(bound[0].restated, None);
        assert_eq!(bound[0].day(), Some(DAY));
        bound[0].advanced = Some("2024-06-04".into());
        assert_eq!(bound[0].day(), Some("2024-06-04"));
        assert!(bound[0].orders("2024-06-04").is_empty());
        bound[0].rows.clear();
        assert_eq!(bound[0].day(), Some("2024-06-04"));
    }

    #[test]
    fn a_ledger_whose_shares_cannot_be_converted_is_not_compared_with_the_computation() {
        let dir = tempfile::tempdir().unwrap();
        let account = account(dir.path(), 3, "PAPER");
        let id = operation(
            dir.path(),
            &account.account_id,
            1,
            &[
                ("JP_1301", BoundSide::Buy, 2000, 1000.0, Some(1)),
                ("JP_1302", BoundSide::Buy, 100, 2000.0, Some(2)),
            ],
        );
        let store = OperationStore::new(dir.path());
        for (instrument, quantity) in [("JP_1301", 2000), ("JP_1302", 100)] {
            let fill = qrp_strategy::LedgerFill {
                quantity,
                price: "1000".into(),
                fee: None,
            };
            let client_id = bound_client_id(&id, DAY, instrument, BoundSide::Buy);
            store
                .record_fill(&id, &client_id, &fill, None, "2024-06-04T01:00:00Z")
                .unwrap();
        }
        let Ok(mut bound) = bound_to(dir.path(), &account.account_id) else {
            panic!("the operations of the account are read");
        };
        // No night has run (no area): nothing to compare with.
        assert_eq!(bound[0].computed, None);
        assert_eq!(bound[0].ledger_over(None), Some(Vec::new()));
        let holding = |instrument_id: &str, quantity: u64| qrp_strategy::OpenHolding {
            instrument_id: instrument_id.to_owned(),
            quantity,
            price: 1000.0,
            market_value: 1000.0 * quantity as f64,
            bars_held: 1,
            entry_price: 1000.0,
            first_entry_price: 1000.0,
            high_since_entry: 1000.0,
            stage: 0,
        };
        let day = qrp_data::Date::parse(DAY).unwrap();
        bound[0].computed = Some((day, vec![holding("JP_1301", 1000)]));
        // The ledger holds shares and the data to convert them by cannot be read: not compared
        // (unconverted, a consolidation would read as shares held over), told as such.
        assert_eq!(bound[0].ledger_over(None), None);
        // A ledger with no fill has nothing to convert: nothing over.
        bound[0].rows.retain(|r| r.kind != LedgerKind::Filled);
        assert_eq!(bound[0].ledger_over(None), Some(Vec::new()));
        // The numbers themselves: qrp-strategy's tests/ledger_over.rs (with the conversions).
    }

    #[test]
    fn the_ledger_is_compared_in_shares_converted_by_the_data_and_not_while_the_demo_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // 200 of 1001 bought at the open after DAY; a split two for one the session after.
        publish_factors(
            root,
            &[
                ("2024-06-03", 1.0),
                ("2024-06-04", 1.0),
                ("2024-06-05", 0.5),
            ],
        );
        let account = account(root, 3, "PAPER");
        let id = operation(
            root,
            &account.account_id,
            1,
            &[("JP_1001", BoundSide::Buy, 200, 1000.0, Some(1))],
        );
        let fill = qrp_strategy::LedgerFill {
            quantity: 200,
            price: "1000".into(),
            fee: None,
        };
        OperationStore::new(root)
            .record_fill(
                &id,
                &bound_client_id(&id, DAY, "JP_1001", BoundSide::Buy),
                &fill,
                None,
                "2024-06-04T01:00:00Z",
            )
            .unwrap();
        let Ok(mut bound) = bound_to(root, &account.account_id) else {
            panic!("the operations of the account are read");
        };
        let holding = |quantity: u64| qrp_strategy::OpenHolding {
            instrument_id: "JP_1001".into(),
            quantity,
            price: 500.0,
            market_value: 500.0 * quantity as f64,
            bars_held: 2,
            entry_price: 500.0,
            first_entry_price: 500.0,
            high_since_entry: 500.0,
            stage: 0,
        };
        let day = qrp_data::Date::parse("2024-06-05").unwrap();
        let Ok(view) = crate::features::open_view(root) else {
            panic!("the data are opened");
        };
        // The computation holds the 400 the split made: nothing over (unconverted, the ledger's
        // 200 would hide it).
        bound[0].computed = Some((day, vec![holding(400)]));
        assert_eq!(bound[0].ledger_over(Some(&view)), Some(Vec::new()));
        // The computation sold 300 of them: the ledger's 400 are over by 300.
        bound[0].computed = Some((day, vec![holding(100)]));
        assert_eq!(
            json!(bound[0].ledger_over(Some(&view))),
            json!([{"instrument_id": "JP_1001", "held_quantity": 400, "computed_quantity": 100}])
        );
        // While the demo is shown its factors convert nothing of a real account: not compared.
        assert!(real_data(root).is_some());
        std::fs::create_dir_all(root.join("demo")).unwrap();
        std::fs::write(root.join("demo/ACTIVE"), "").unwrap();
        assert!(real_data(root).is_none());
        assert_eq!(bound[0].ledger_over(real_data(root).as_ref()), None);
    }

    /// 2024-06-04 (the session after `DAY`) at `hour:minute` in Japan.
    fn at(hour: u32, minute: u32) -> SendAt<'static> {
        SendAt {
            today: qrp_data::Date::parse("2024-06-04").unwrap(),
            minutes: hour * 60 + minute,
            now: "2024-06-03T23:10:00Z",
        }
    }

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|e| e);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    fn states(root: &Path, operation: &str) -> Vec<(String, LedgerKind, Option<String>)> {
        let rows = OperationStore::new(root).ledger(operation).unwrap();
        let mut last: BTreeMap<String, (LedgerKind, Option<String>)> = BTreeMap::new();
        for row in rows {
            last.insert(
                row.instrument_id.clone() + &json!(row.side).to_string(),
                (row.kind, row.reason),
            );
        }
        last.into_iter()
            .map(|(k, (kind, reason))| (k, kind, reason))
            .collect()
    }

    /// A SELL is sent only for shares the account holds: what is over is left out whole (`SELL_OVER_HOLDING`), exactly what is held
    /// goes, an instrument not held is over, and the BUYs are as they were.
    #[test]
    fn a_sell_over_what_the_account_holds_is_left_out_whole() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        let op = operation(
            root,
            &id,
            1,
            &[
                ("JP_1001", BoundSide::Sell, 200, 500.0, None),
                ("JP_1002", BoundSide::Sell, 200, 500.0, None),
                ("JP_1003", BoundSide::Sell, 100, 500.0, None),
                ("JP_1005", BoundSide::Sell, 100, 500.0, None),
                ("JP_1004", BoundSide::Buy, 100, 500.0, Some(1)),
            ],
        );
        // JP_1003 is shown with none held; JP_1005 is not shown at all.
        let desk = Fake {
            held: Some(vec![("JP_1001", 100), ("JP_1002", 200), ("JP_1003", 0)]),
            ..Fake::with(1_000_000.0)
        };
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        let placed: Vec<String> = desk
            .placed
            .borrow()
            .iter()
            .map(|o| o["instrument"]["symbol"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            placed,
            ["1002", "1004"],
            "exactly what is held goes; the BUY as before"
        );
        assert_eq!(
            states(root, &op),
            [
                (
                    "JP_1001\"SELL\"".to_owned(),
                    LedgerKind::Skipped,
                    Some("SELL_OVER_HOLDING".to_owned())
                ),
                (
                    "JP_1002\"SELL\"".to_owned(),
                    LedgerKind::Sent,
                    Some("PENDING".to_owned())
                ),
                (
                    "JP_1003\"SELL\"".to_owned(),
                    LedgerKind::Skipped,
                    Some("SELL_OVER_HOLDING".to_owned())
                ),
                (
                    "JP_1004\"BUY\"".to_owned(),
                    LedgerKind::Sent,
                    Some("PENDING".to_owned())
                ),
                // Not shown by the account: nothing is decided, nothing is written.
                ("JP_1005\"SELL\"".to_owned(), LedgerKind::Proposed, None),
            ]
        );
        let lines = answer["orders"].as_array().unwrap();
        let unseen = lines
            .iter()
            .find(|l| l["instrument_id"] == "JP_1005")
            .unwrap();
        assert_eq!(unseen["state"], "PROPOSED");
        assert_eq!(unseen["reason"], "POSITIONS_NOT_SEEN");
        // The shares are not cut: no order of 100 for the 200 proposed.
        assert!(
            desk.placed
                .borrow()
                .iter()
                .all(|o| o["quantity"] != "100" || o["side"] == "BUY")
        );
    }

    /// The account's holdings cannot be read: no SELL is sent, it stays proposed (and is sent by a later send); a BUY goes as before.
    #[test]
    fn with_the_holdings_unread_no_sell_is_sent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        let op = operation(
            root,
            &id,
            1,
            &[
                ("JP_1001", BoundSide::Sell, 100, 500.0, None),
                ("JP_1002", BoundSide::Buy, 100, 500.0, Some(1)),
            ],
        );
        let desk = Fake {
            unreadable: true,
            ..Fake::with(1_000_000.0)
        };
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(desk.placed.borrow().len(), 1, "only the BUY");
        let lines = answer["orders"].as_array().unwrap();
        let sell = lines.iter().find(|l| l["side"] == "SELL").unwrap();
        assert_eq!(sell["state"], "PROPOSED");
        assert_eq!(sell["reason"], "POSITIONS_UNREADABLE");
        assert_eq!(
            states(root, &op)[0],
            ("JP_1001\"SELL\"".to_owned(), LedgerKind::Proposed, None),
            "nothing written for it"
        );
        // Read again at the next send, the SELL goes.
        let again = Fake::with(1_000_000.0);
        let (_, answer) = body(send_with(root, &paper, false, &again, &at(8, 20)));
        assert!(
            answer["orders"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["side"] == "SELL" && l["state"] == "SENT"),
            "{answer}"
        );
    }

    /// An account that answers with no position at all (just after a connection, say) is not "holds nothing": no SELL is decided
    /// on it. Every SELL stays proposed, nothing is written, and a later send that reads the holdings sends them; a send after the
    /// window has closed is refused and leaves them proposed.
    #[test]
    fn an_empty_answer_leaves_the_sells_proposed_until_the_account_shows_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        let op = operation(
            root,
            &id,
            1,
            &[
                ("JP_1001", BoundSide::Sell, 100, 500.0, None),
                ("JP_1002", BoundSide::Sell, 100, 500.0, None),
                ("JP_1003", BoundSide::Buy, 100, 500.0, Some(1)),
            ],
        );
        let empty = Fake {
            held: Some(vec![]),
            ..Fake::with(1_000_000.0)
        };
        let (status, answer) = body(send_with(root, &paper, false, &empty, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(empty.placed.borrow().len(), 1, "only the BUY");
        let lines = answer["orders"].as_array().unwrap();
        assert_eq!(
            lines
                .iter()
                .filter(|l| l["side"] == "SELL"
                    && l["state"] == "PROPOSED"
                    && l["reason"] == "POSITIONS_NOT_SEEN")
                .count(),
            2,
            "{answer}"
        );
        let unwritten = |root: &Path| {
            states(root, &op)
                .into_iter()
                .filter(|s| s.0.contains("SELL"))
                .map(|s| (s.1, s.2))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            unwritten(root),
            [(LedgerKind::Proposed, None), (LedgerKind::Proposed, None)]
        );
        // Still empty a few minutes later: the same, and nothing more is placed.
        let (_, _) = body(send_with(root, &paper, false, &empty, &at(8, 40)));
        assert_eq!(empty.placed.borrow().len(), 1);
        assert_eq!(
            unwritten(root),
            [(LedgerKind::Proposed, None), (LedgerKind::Proposed, None)]
        );
        // The window closes with nothing changed: refused, the SELLs still proposed.
        let (status, answer) = body(send_with(root, &paper, false, &empty, &at(9, 5)));
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["error"]["code"], "SEND_WINDOW_CLOSED");
        assert_eq!(
            unwritten(root),
            [(LedgerKind::Proposed, None), (LedgerKind::Proposed, None)]
        );
        // The account shows them before the window closes: they go.
        let shown = Fake {
            held: Some(vec![("JP_1001", 100), ("JP_1002", 100)]),
            ..Fake::with(1_000_000.0)
        };
        let (_, answer) = body(send_with(root, &paper, false, &shown, &at(8, 50)));
        assert_eq!(shown.placed.borrow().len(), 2, "{answer}");
        assert_eq!(
            unwritten(root)
                .iter()
                .filter(|s| s.0 == LedgerKind::Sent)
                .count(),
            2
        );
    }

    /// What is sent and ended as `FILLED` with fewer shares than proposed leaves the rest unaccounted for: it is taken off the
    /// holding. One ended by a cancel or an expiry (a `reason`) has no rest on its way out.
    #[test]
    fn the_rest_of_a_sell_filled_in_part_is_taken_off_unless_it_ended_by_cancel_or_expiry() {
        for (reason, second_goes) in [(None, false), (Some("CANCELLED"), true)] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let paper = account(root, 4, "PAPER");
            let id = paper.account_id.clone();
            let first = operation(
                root,
                &id,
                1,
                &[("JP_1001", BoundSide::Sell, 200, 500.0, None)],
            );
            let second = operation(
                root,
                &id,
                2,
                &[("JP_1001", BoundSide::Sell, 100, 500.0, None)],
            );
            let store = OperationStore::new(root);
            let client = bound_client_id(&first, DAY, "JP_1001", BoundSide::Sell);
            // Sent, and the provider ended it with 50 of the 200 filled.
            store
                .record(
                    &first,
                    &client,
                    LedgerKind::Sent,
                    Some("PENDING"),
                    "2024-06-03T23:10:00Z",
                )
                .unwrap();
            let fill = qrp_strategy::LedgerFill {
                quantity: 50,
                price: "500".into(),
                fee: None,
            };
            store
                .record_fill(&first, &client, &fill, reason, "2024-06-04T00:00:00Z")
                .unwrap();
            let desk = Fake {
                held: Some(vec![("JP_1001", 200)]),
                ..Fake::with(0.0)
            };
            let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 20)));
            assert_eq!(status, 200, "{answer}");
            let kind = &states(root, &second)[0];
            if second_goes {
                assert_eq!(kind.1, LedgerKind::Sent, "{reason:?}: {answer}");
            } else {
                assert_eq!(
                    kind.2.as_deref(),
                    Some("SELL_OVER_HOLDING"),
                    "{reason:?}: {answer}"
                );
            }
        }
    }

    /// The Service log line for SELLs left proposed carries counts only.
    #[test]
    fn the_log_line_of_sells_left_proposed_has_counts_only() {
        assert_eq!(held_back_line("a1", &BTreeMap::new(), &[]), None);
        let counts = BTreeMap::from([("POSITIONS_NOT_SEEN", 2), ("POSITIONS_UNREADABLE", 1)]);
        let sent = [
            json!({"side": "BUY", "state": "SENT", "instrument_id": "JP_1001"}),
            json!({"side": "BUY", "state": "SKIPPED"}),
        ];
        assert_eq!(
            held_back_line("a1", &counts, &sent),
            Some(
                json!({"event": "proposals_sells_held_back", "account_id": "a1", "unreadable": 1, "not_seen": 2, "buys_sent": 1})
            )
        );
    }

    /// A row of the positions that cannot be read (no instrument, a count that is not whole) is a holding that is not known.
    #[test]
    fn a_position_row_that_cannot_be_read_is_not_guessed() {
        let held = |rows: Value| held_by_instrument(&json!({"positions": rows}));
        assert_eq!(
            held(
                json!([{"instrument": {"market": "JP", "symbol": "1001"}, "quantity": "100"},
                {"instrument": {"market": "JP", "symbol": "1001"}, "quantity": "-30"}])
            ),
            Some([("JP_1001".to_owned(), 70)].into())
        );
        assert_eq!(
            held(json!([{"instrument": {"market": "JP", "symbol": "1001"}, "quantity": "1.5"}])),
            None
        );
        assert_eq!(
            held(json!([{"instrument": {"market": "JP"}, "quantity": "100"}])),
            None
        );
        assert_eq!(held_by_instrument(&json!({})), None);
    }

    /// Several operations of the account sell one instrument: the holding is used up in the order of priority over all of them.
    #[test]
    fn the_sells_of_several_operations_share_the_holding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        let second = operation(
            root,
            &id,
            2,
            &[("JP_1001", BoundSide::Sell, 200, 500.0, None)],
        );
        let first = operation(
            root,
            &id,
            1,
            &[("JP_1001", BoundSide::Sell, 200, 500.0, None)],
        );
        let desk = Fake {
            held: Some(vec![("JP_1001", 300)]),
            ..Fake::with(0.0)
        };
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(states(root, &first)[0].1, LedgerKind::Sent);
        assert_eq!(
            states(root, &second)[0],
            (
                "JP_1001\"SELL\"".to_owned(),
                LedgerKind::Skipped,
                Some("SELL_OVER_HOLDING".to_owned())
            )
        );
    }

    /// Asked again the same morning: the SELLs sent before are not yet out of what the account holds, and are taken off it (not
    /// counted twice, not forgotten).
    #[test]
    fn a_second_send_takes_off_the_sells_already_sent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        let a = operation(
            root,
            &id,
            1,
            &[("JP_1001", BoundSide::Sell, 100, 500.0, None)],
        );
        let b = operation(
            root,
            &id,
            2,
            &[("JP_1001", BoundSide::Sell, 100, 500.0, None)],
        );
        let c = operation(
            root,
            &id,
            3,
            &[("JP_1001", BoundSide::Sell, 100, 500.0, None)],
        );
        // The first send: the second operation's SELL meets a busy provider and stays proposed.
        let first = Fake {
            held: Some(vec![("JP_1001", 200)]),
            busy: "1001",
            ..Fake::with(0.0)
        };
        // Every SELL meets it: nothing is sent, all stay proposed.
        let (status, _) = body(send_with(root, &paper, false, &first, &at(8, 10)));
        assert_eq!(status, 200);
        assert!(first.placed.borrow().is_empty());
        // The second send: the first operation's SELL goes (the provider is free), then the second, the third is over.
        let second = Fake {
            held: Some(vec![("JP_1001", 200)]),
            ..Fake::with(0.0)
        };
        let (status, answer) = body(send_with(root, &paper, false, &second, &at(8, 20)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(states(root, &a)[0].1, LedgerKind::Sent);
        assert_eq!(states(root, &b)[0].1, LedgerKind::Sent);
        assert_eq!(states(root, &c)[0].2.as_deref(), Some("SELL_OVER_HOLDING"));
        // A third send: what was sent (200) is taken off the 200 held, so nothing is left for a SELL that is still proposed.
        let d = operation(
            root,
            &id,
            4,
            &[("JP_1002", BoundSide::Sell, 100, 500.0, None)],
        );
        let e = operation(
            root,
            &id,
            5,
            &[("JP_1001", BoundSide::Sell, 100, 500.0, None)],
        );
        let third = Fake {
            held: Some(vec![("JP_1001", 200), ("JP_1002", 100)]),
            ..Fake::with(0.0)
        };
        let (_, answer) = body(send_with(root, &paper, false, &third, &at(8, 30)));
        assert_eq!(states(root, &d)[0].1, LedgerKind::Sent, "{answer}");
        assert_eq!(
            states(root, &e)[0].2.as_deref(),
            Some("SELL_OVER_HOLDING"),
            "the 200 sent this morning are not out of the 200 held yet: {answer}"
        );
    }

    #[test]
    fn the_morning_sends_the_sells_then_the_buys_the_power_covers_in_the_order_of_priority() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let id = paper.account_id.clone();
        // The later operation by priority is made first: the order is the priority's.
        let second = operation(
            root,
            &id,
            2,
            &[
                ("JP_1001", BoundSide::Buy, 100, 1000.0, Some(1)),
                ("JP_1002", BoundSide::Sell, 200, 500.0, None),
            ],
        );
        let first = operation(
            root,
            &id,
            1,
            &[
                ("JP_1003", BoundSide::Buy, 100, 2000.0, Some(2)),
                ("JP_1001", BoundSide::Buy, 100, 1000.0, Some(1)),
                ("JP_1004", BoundSide::Buy, 100, 900.0, Some(3)),
                ("JP_1005", BoundSide::Buy, 150, 100.0, Some(4)),
            ],
        );
        // A person passes on one BUY of the first and holds nothing else.
        let passed = bound_client_id(&first, DAY, "JP_1004", BoundSide::Buy);
        OperationStore::new(root)
            .choose(&first, &passed, LedgerChoice::Pass, "2024-06-03T20:00:00Z")
            .unwrap();
        // 350,000 yen: the first's two BUYs (100,000 and 200,000) fit, the second's does not
        // after them… it costs 100,000 and 50,000 is left.
        let desk = Fake::with(350_000.0);
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["decision_day"], DAY);
        let placed = desk.placed.borrow();
        let order: Vec<(String, String)> = placed
            .iter()
            .map(|o| {
                (
                    o["client_id"].as_str().unwrap().to_owned(),
                    o["side"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            order,
            [
                (
                    bound_client_id(&second, DAY, "JP_1002", BoundSide::Sell),
                    "SELL".to_owned()
                ),
                (
                    bound_client_id(&first, DAY, "JP_1001", BoundSide::Buy),
                    "BUY".to_owned()
                ),
                (
                    bound_client_id(&first, DAY, "JP_1003", BoundSide::Buy),
                    "BUY".to_owned()
                ),
            ]
        );
        assert_eq!(
            placed[0]["instrument"],
            json!({"market": "JP", "symbol": "1002"})
        );
        assert_eq!(placed[0]["quantity"], "200");
        assert_eq!(placed[0]["account"], "DU1");
        assert_eq!(placed[0]["decision_day"], DAY);
        assert_eq!(
            placed[0]["order_type"],
            json!({"kind": "MARKET", "session": "OPEN", "valid": "DAY"})
        );
        drop(placed);
        assert_eq!(
            states(root, &first),
            [
                (
                    "JP_1001\"BUY\"".to_owned(),
                    LedgerKind::Sent,
                    Some("PENDING".to_owned())
                ),
                (
                    "JP_1003\"BUY\"".to_owned(),
                    LedgerKind::Sent,
                    Some("PENDING".to_owned())
                ),
                (
                    "JP_1004\"BUY\"".to_owned(),
                    LedgerKind::Skipped,
                    Some("PASSED".to_owned())
                ),
                (
                    "JP_1005\"BUY\"".to_owned(),
                    LedgerKind::Skipped,
                    Some("NOT_A_MULTIPLE_OF_UNIT".to_owned())
                ),
            ]
        );
        assert_eq!(
            states(root, &second),
            [
                (
                    "JP_1001\"BUY\"".to_owned(),
                    LedgerKind::Skipped,
                    Some("ACCOUNT_POWER_SHORT".to_owned())
                ),
                (
                    "JP_1002\"SELL\"".to_owned(),
                    LedgerKind::Sent,
                    Some("PENDING".to_owned())
                ),
            ]
        );
        // Asked again the same morning, nothing goes twice.
        let again = Fake::with(350_000.0);
        let (status, answer) = body(send_with(root, &paper, false, &again, &at(8, 20)));
        assert_eq!((status, answer["orders"].clone()), (200, json!([])));
        assert!(again.placed.borrow().is_empty());
        // What was sent can no longer be held over.
        let choice = choose(
            root,
            &id,
            &json!({"human_confirmed": true, "decision_day": DAY,
                "instrument_id": "JP_1003", "choice": "HOLD_OVER"}),
            "2024-06-03T23:30:00Z",
        );
        assert_eq!(body(choice).1["error"]["code"], "ORDER_ALREADY_SENT");
    }

    /// A night whose proposals were cut short by a stop (only the first of them reached the
    /// ledger) is completed by the next run of the same night, numbered on from the last
    /// line; a night that is whole, or whose lines are not the first of the proposals, is
    /// left as it is.
    #[test]
    fn a_night_cut_short_is_completed_and_a_whole_one_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let account = account(dir.path(), 2, "paper");
        let all = [
            ("JP_1111", BoundSide::Sell, 100, 500.0, None),
            ("JP_2222", BoundSide::Buy, 100, 800.0, Some(1)),
            ("JP_3333", BoundSide::Buy, 200, 300.0, Some(2)),
        ];
        let id = operation(dir.path(), &account.account_id, 1, &all[..1]);
        let store = OperationStore::new(dir.path());
        let rows = |part: &[(&str, BoundSide, u64, f64, Option<u32>)]| -> Vec<BoundProposal> {
            part.iter()
                .map(|(instrument, side, quantity, price, rank)| BoundProposal {
                    client_id: bound_client_id(&id, DAY, instrument, *side),
                    instrument_id: (*instrument).to_owned(),
                    side: *side,
                    quantity: *quantity,
                    computed_quantity: Some(*quantity),
                    reference_price: Some(*price),
                    rank: *rank,
                    note: BoundNote::AsComputed,
                })
                .collect()
        };
        let later = "2024-06-03T16:05:00Z";
        // Other proposals than the line written: nothing is added.
        assert_eq!(store.propose(&id, DAY, &rows(&all[1..]), later).unwrap(), 0);
        assert_eq!(store.propose(&id, DAY, &rows(&all), later).unwrap(), 2);
        let ledger = store.ledger(&id).unwrap();
        let written: Vec<(u64, &str)> = ledger
            .iter()
            .map(|row| (row.n, row.instrument_id.as_str()))
            .collect();
        assert_eq!(written, [(1, "JP_1111"), (2, "JP_2222"), (3, "JP_3333")]);
        assert_eq!(store.propose(&id, DAY, &rows(&all), later).unwrap(), 0);
        assert_eq!(store.ledger(&id).unwrap().len(), 3);
    }

    #[test]
    fn what_the_provider_refuses_or_does_not_answer_is_kept_and_a_busy_one_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let one = operation(
            root,
            &paper.account_id,
            1,
            &[
                ("JP_1001", BoundSide::Buy, 100, 1000.0, Some(1)),
                ("JP_1002", BoundSide::Buy, 100, 1000.0, Some(2)),
                ("JP_1003", BoundSide::Buy, 100, 1000.0, Some(3)),
                ("JP_1004", BoundSide::Buy, 100, 1000.0, Some(4)),
            ],
        );
        // 200,000 yen. The refused one frees its money; the unanswered one keeps it.
        let desk = Fake {
            refuses: "1001",
            silent: "1002",
            busy: "1003",
            ..Fake::with(200_000.0)
        };
        let (_, answer) = body(send_with(root, &paper, false, &desk, &at(8, 0)));
        let state = |n: usize| {
            (
                answer["orders"][n]["state"].as_str().unwrap().to_owned(),
                answer["orders"][n]["reason"].as_str().unwrap().to_owned(),
            )
        };
        assert_eq!(
            state(0),
            ("REJECTED".to_owned(), "BROKER_REJECTED".to_owned())
        );
        assert_eq!(state(1), ("UNKNOWN".to_owned(), "TIMEOUT".to_owned()));
        assert_eq!(state(2), ("PROPOSED".to_owned(), "RATE_LIMITED".to_owned()));
        assert_eq!(state(3), ("SENT".to_owned(), "PENDING".to_owned()));
        // Later the same morning only the busy one is tried: the unknown one is never sent
        // again, the refused one stays refused.
        let later = Fake::with(100_000.0);
        let (_, answer) = body(send_with(root, &paper, false, &later, &at(8, 30)));
        assert_eq!(answer["orders"].as_array().unwrap().len(), 1, "{answer}");
        assert_eq!(later.placed.borrow()[0]["instrument"]["symbol"], "1003");
        assert_eq!(
            states(root, &one)
                .into_iter()
                .map(|(_, kind, _)| kind)
                .collect::<Vec<_>>(),
            [
                LedgerKind::Rejected,
                LedgerKind::Unknown,
                LedgerKind::Sent,
                LedgerKind::Sent
            ]
        );
    }

    /// The recorded day of an operation whose night gave no proposal (as an advance that
    /// stopped while it wrote the orders leaves it): a line of the journal.
    fn record_day_without_orders(root: &Path, operation: &str, day: &str) {
        use std::io::Write as _;
        let path = root
            .join("operations")
            .join(operation)
            .join("journal.ndjson");
        let line = json!({
            "day": day, "recorded_at": "2024-06-03T16:00:00Z", "build_id": "b", "view": 1,
            "cash": 1000000.0, "equity": 1000000.0, "holdings": [], "fills": [],
            "next_orders": [], "restated": null,
        });
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn placed_clients(desk: &Fake) -> Vec<String> {
        desk.placed
            .borrow()
            .iter()
            .map(|order| {
                order["client_order_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// Two operations on the account: the night of one failed (its proposals are of the day
    /// before), the other's went through. Only the new day's orders are sent.
    #[test]
    fn the_orders_of_a_night_that_failed_are_not_sent_beside_those_of_a_night_that_went_through() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let failed = operation_on(
            root,
            &paper.account_id,
            1,
            "2024-05-31",
            &[("JP_1001", BoundSide::Sell, 100, 1000.0, None)],
        );
        let went_through = operation(
            root,
            &paper.account_id,
            2,
            &[("JP_1002", BoundSide::Buy, 100, 1000.0, Some(1))],
        );
        let desk = Fake::with(1_000_000.0);
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["decision_day"], DAY);
        // Only the new day's order went out; the older one was not placed and was not touched.
        let sent = desk.placed.borrow().len();
        assert_eq!(sent, 1);
        assert_eq!(
            states(root, &went_through)
                .iter()
                .map(|s| s.1)
                .collect::<Vec<_>>(),
            [LedgerKind::Sent]
        );
        assert_eq!(
            states(root, &failed)
                .iter()
                .map(|s| s.1)
                .collect::<Vec<_>>(),
            [LedgerKind::Proposed]
        );
        assert!(
            placed_clients(&desk).iter().all(|c| !c.contains(&failed)),
            "{:?}",
            placed_clients(&desk)
        );
    }

    /// Every operation's night failed: the newest proposals are not of the session before
    /// today, so nothing is sent.
    #[test]
    fn when_every_night_failed_nothing_is_sent_and_the_answer_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        for priority in [1, 2] {
            operation_on(
                root,
                &paper.account_id,
                priority,
                "2024-05-31",
                &[("JP_1001", BoundSide::Sell, 100, 1000.0, None)],
            );
        }
        let desk = Fake::with(1_000_000.0);
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(
            (status, answer["error"]["code"].as_str()),
            (409, Some("PROPOSALS_STALE"))
        );
        assert_eq!(answer["error"]["details"]["decision_day"], "2024-05-31");
        assert!(desk.placed.borrow().is_empty());
    }

    /// The advance of one operation recorded the day but stopped while it wrote the orders (it
    /// has no proposal of the day): its older proposals are not sent as if they were new, and
    /// when no operation has orders of the day nothing is sent.
    #[test]
    fn a_night_that_stopped_while_it_wrote_the_orders_sends_neither_its_old_orders_nor_others() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        let stopped = operation_on(
            root,
            &paper.account_id,
            1,
            "2024-05-31",
            &[("JP_1001", BoundSide::Sell, 100, 1000.0, None)],
        );
        record_day_without_orders(root, &stopped, DAY);
        let desk = Fake::with(1_000_000.0);
        let (status, answer) = body(send_with(root, &paper, false, &desk, &at(8, 10)));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["decision_day"], DAY);
        // Its proposal of the day before is not sent as one of the new day.
        assert!(desk.placed.borrow().is_empty());
        assert_eq!(
            states(root, &stopped)
                .iter()
                .map(|s| s.1)
                .collect::<Vec<_>>(),
            [LedgerKind::Proposed]
        );
    }

    #[test]
    fn nothing_is_sent_outside_the_window_from_a_stale_night_or_without_the_stage() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paper = account(root, 4, "PAPER");
        operation(
            root,
            &paper.account_id,
            1,
            &[("JP_1001", BoundSide::Buy, 100, 1000.0, Some(1))],
        );
        let desk = Fake::with(1_000_000.0);
        let code = |answer: Answer| body(answer).1["error"]["code"].as_str().unwrap().to_owned();
        // Before 8:00, and from the provider's deadline (8:55 here).
        for (hour, minute) in [(7, 59), (8, 55), (9, 0), (15, 0)] {
            assert_eq!(
                code(send_with(root, &paper, false, &desk, &at(hour, minute))),
                "SEND_WINDOW_CLOSED",
                "{hour}:{minute}"
            );
        }
        // The night did not run (the proposals are of the session before last), or today is
        // not a session.
        for today in ["2024-06-05", "2024-06-08"] {
            let stale = SendAt {
                today: qrp_data::Date::parse(today).unwrap(),
                ..at(8, 10)
            };
            let (status, answer) = body(send_with(root, &paper, false, &desk, &stale));
            assert_eq!(
                (status, answer["error"]["code"].as_str()),
                (409, Some("PROPOSALS_STALE"))
            );
            assert_eq!(answer["error"]["details"]["decision_day"], DAY);
        }
        // Stage 3 sends after a person's look; an account of real money and one that only
        // reads do not send.
        let looked = account(root, 3, "PAPER");
        assert_eq!(
            code(send_with(root, &looked, false, &desk, &at(8, 10))),
            "HUMAN_CONFIRMATION_REQUIRED"
        );
        assert_eq!(
            body(send_with(root, &looked, true, &desk, &at(8, 10))).0,
            200
        );
        let reads = account(root, 1, "PAPER");
        assert_eq!(
            code(send_with(root, &reads, true, &desk, &at(8, 10))),
            "ACCOUNT_STAGE_TOO_LOW"
        );
        let mut real = paper.clone();
        real.env = Some("LIVE".into());
        assert_eq!(
            code(send_with(root, &real, true, &desk, &at(8, 10))),
            "REAL_ACCOUNT_NOT_OPEN"
        );
        assert!(desk.placed.borrow().is_empty());
        // In the window, from last night: sent.
        assert_eq!(
            body(send_with(root, &paper, false, &desk, &at(8, 54))).0,
            200
        );
        assert_eq!(desk.placed.borrow().len(), 1);
    }

    #[test]
    fn the_terms_are_the_markets_own_before_the_providers() {
        let spec = json!({
            "features": {"orders.place": {
                "order_types": [{"kind": "LIMIT", "session": "DAY", "valid": ["DAY"]}],
                "min_unit": 1,
                "cutoffs": {"MARKET_OPEN": {"time": "08:59", "tz": "Asia/Tokyo"}},
            }},
            "markets": {"JP": {"orders.place": {
                "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": "DAY"}],
                "min_unit": 100,
            }}},
        });
        let jp = terms_of(&spec, "JP");
        assert_eq!((jp.unit, jp.open_market, jp.cutoff), (100, true, Some(539)));
        let us = terms_of(&spec, "US");
        assert_eq!((us.unit, us.open_market), (1, false));
        let none = terms_of(&json!({}), "JP");
        assert_eq!((none.unit, none.open_market, none.cutoff), (0, false, None));
    }

    /// The provider's records by symbol, and its positions.
    struct Ledgers {
        orders: BTreeMap<&'static str, Value>,
        fills: Vec<Value>,
        positions: Value,
        asked_for_fills: RefCell<u32>,
    }

    impl Books for Ledgers {
        fn order(&self, client_id: &str, day: &str) -> Result<Option<Value>, Response> {
            assert_eq!(day, "2024-06-04");
            Ok(self
                .orders
                .iter()
                .find(|(symbol, _)| client_id.contains(*symbol))
                .map(|(_, record)| {
                    let mut record = record.clone();
                    record["client_id"] = json!(client_id);
                    record
                }))
        }

        fn fills(&self, _day: &str) -> Result<Vec<Value>, Response> {
            *self.asked_for_fills.borrow_mut() += 1;
            Ok(self.fills.clone())
        }

        fn positions(&self) -> Result<Value, Response> {
            Ok(self.positions.clone())
        }
    }

    /// A Data Plane with daily rows of one instrument, 10010: (day, factor).
    fn publish_factors(root: &Path, rows: &[(&str, f64)]) {
        let data: Vec<Value> = rows
            .iter()
            .map(|(day, factor)| {
                json!({"Date": day, "Code": "10010", "O": 100.0, "H": 100.0, "L": 100.0,
                       "C": 100.0, "Vo": 1000.0, "AdjFactor": factor})
            })
            .collect();
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_daily_bars(json!({"data": data}).to_string().as_bytes())
            .unwrap();
        ingest.publish().unwrap();
    }

    /// One BUY of 200 of 1001 sent in the morning and filled by the evening; the answer of
    /// the evening's settle, with the account holding `account` shares of it.
    fn settled_with_a_fill(root: &Path, account_shares: &str) -> Value {
        let paper = account(root, 4, "PAPER");
        let one = operation(
            root,
            &paper.account_id,
            1,
            &[("JP_1001", BoundSide::Buy, 200, 1000.0, Some(1))],
        );
        let desk = Fake::with(600_000.0);
        assert_eq!(
            body(send_with(root, &paper, false, &desk, &at(8, 10))).0,
            200
        );
        let client_id = bound_client_id(&one, DAY, "JP_1001", BoundSide::Buy);
        let books = Ledgers {
            orders: BTreeMap::from([(
                "JP_1001",
                json!({"state": "FILLED", "filled_quantity": "200", "avg_price": "1000"}),
            )]),
            fills: vec![json!({"client_id": client_id, "quantity": "200", "price": "1000"})],
            positions: json!({"as_of": "2024-06-04T06:40:00Z", "positions": [
                {"instrument": {"market": "JP", "symbol": "1001"}, "quantity": account_shares},
            ]}),
            asked_for_fills: RefCell::new(0),
        };
        let (status, answer) = body(settle_with(root, &paper, &books, &at(16, 0)));
        assert_eq!(status, 200, "{answer}");
        answer
    }

    #[test]
    fn the_account_is_compared_with_the_ledger_in_the_shares_of_the_conversions_after_the_fill() {
        // A split of 1 into 2 on the session after the fill (2024-06-05, 0.5): the ledger's
        // 200 are 400 shares, as the account's are.
        let dir = tempfile::tempdir().unwrap();
        publish_factors(
            dir.path(),
            &[
                ("2024-06-04", 1.0),
                ("2024-06-05", 0.5),
                ("2024-06-06", 1.0),
            ],
        );
        let answer = settled_with_a_fill(dir.path(), "400");
        assert_eq!(answer["holdings"]["differences"], json!([]), "{answer}");
        // The account has not converted yet (it says 200): that is a difference.
        let dir = tempfile::tempdir().unwrap();
        publish_factors(
            dir.path(),
            &[
                ("2024-06-04", 1.0),
                ("2024-06-05", 0.5),
                ("2024-06-06", 1.0),
            ],
        );
        let answer = settled_with_a_fill(dir.path(), "200");
        assert_eq!(
            answer["holdings"]["differences"],
            json!([{"instrument_id": "JP_1001", "ledger": 400, "account": 200}])
        );
    }

    #[test]
    fn with_no_data_to_convert_by_nothing_is_compared_and_the_answer_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let answer = settled_with_a_fill(dir.path(), "200");
        assert!(answer["holdings"].is_null(), "{answer}");
        assert_eq!(
            answer["holdings_unavailable"]["code"],
            "CONVERSIONS_UNREADABLE"
        );
        // The orders are written all the same.
        assert_eq!(answer["orders"][0]["state"], "FILLED");
    }

    #[test]
    fn the_live_report_gives_no_ledger_holdings_when_there_is_no_day_to_convert_by() {
        let dir = tempfile::tempdir().unwrap();
        // A ledger with a fill, and a Data Plane with no daily day (one with FX bars only).
        let plane = qrp_data::DataPlane::new(dir.path());
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_fx_bars(
                "USD_JPY",
                &[qrp_data::FxBar {
                    open_time: 0,
                    bid: [150.0; 4],
                    ask: [150.0; 4],
                }],
            )
            .unwrap();
        ingest.publish().unwrap();
        settled_with_a_fill(dir.path(), "200");
        let report = match crate::live_report::read(dir.path()) {
            Ok(report) => report,
            Err(_) => panic!("the report is not made"),
        };
        let notices = report["notices"].as_array().unwrap();
        assert!(
            notices
                .iter()
                .any(|n| n["kind"] == "LEDGER_CONVERSIONS_UNREADABLE"),
            "{notices:?}"
        );
        for operation in report["operations"].as_array().unwrap() {
            assert!(
                operation["account"]["account_id"].is_string() && operation["book"].is_null(),
                "{operation}"
            );
        }
    }

    #[test]
    fn the_evening_writes_what_the_provider_says_became_of_the_sent_orders_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        publish_factors(root, &[("2024-06-03", 1.0), ("2024-06-04", 1.0)]);
        let paper = account(root, 4, "PAPER");
        let one = operation(
            root,
            &paper.account_id,
            1,
            &[
                ("JP_1001", BoundSide::Buy, 200, 1000.0, Some(1)),
                ("JP_1002", BoundSide::Buy, 100, 1000.0, Some(2)),
                ("JP_1003", BoundSide::Buy, 100, 1000.0, Some(3)),
                ("JP_1004", BoundSide::Buy, 100, 1000.0, Some(4)),
                ("JP_1005", BoundSide::Buy, 100, 1000.0, Some(5)),
                ("JP_1006", BoundSide::Buy, 100, 1000.0, Some(6)),
            ],
        );
        // In the morning 1002 has no answer and 1006 is not sent (no money left for it).
        let desk = Fake {
            silent: "1002",
            ..Fake::with(600_000.0)
        };
        assert_eq!(
            body(send_with(root, &paper, false, &desk, &at(8, 10))).0,
            200
        );
        let fill = |symbol: &str, quantity: &str, price: &str, fee: Option<&str>| {
            let client_id = bound_client_id(&one, DAY, &format!("JP_{symbol}"), BoundSide::Buy);
            let mut fill = json!({"client_id": client_id, "quantity": quantity, "price": price});
            if let Some(fee) = fee {
                fill["fee"] = json!(fee);
            }
            fill
        };
        let books = Ledgers {
            orders: BTreeMap::from([
                // Two fills at two prices; one fill; filled in part then the day ended;
                // never filled. 1002 is not at the provider at all.
                (
                    "JP_1001",
                    json!({"state": "FILLED", "filled_quantity": "200", "avg_price": "1001.5"}),
                ),
                (
                    "JP_1003",
                    json!({"state": "FILLED", "filled_quantity": "100", "avg_price": "990"}),
                ),
                (
                    "JP_1004",
                    json!({"state": "PENDING", "filled_quantity": "0"}),
                ),
                (
                    "JP_1005",
                    json!({"state": "EXPIRED", "filled_quantity": "0"}),
                ),
            ]),
            fills: vec![
                fill("1001", "100", "1001", Some("50")),
                fill("1001", "100", "1002", Some("55.5")),
                {
                    // A fee in another currency is not counted.
                    let mut other = fill("1003", "100", "990.0", Some("0.5"));
                    other["x-fee_currency"] = json!("USD");
                    other
                },
            ],
            positions: json!({"as_of": "2024-06-04T06:40:00Z", "positions": [
                {"instrument": {"market": "JP", "symbol": "1001"}, "quantity": "200"},
                {"instrument": {"market": "JP", "symbol": "9999"}, "quantity": "300"},
                // Short: the account sold more than it held. A difference, not unreadable.
                {"instrument": {"market": "JP", "symbol": "8888"}, "quantity": "-500"},
                {"instrument": {"market": "JP", "symbol": "7777"}, "quantity": "12.5"},
            ]}),
            asked_for_fills: RefCell::new(0),
        };
        // Before the session is over the order with no answer is still not known.
        let (status, answer) = body(settle_with(root, &paper, &books, &at(9, 30)));
        assert_eq!(status, 200, "{answer}");
        let by = |answer: &Value, symbol: &str| {
            answer["orders"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["instrument_id"] == format!("JP_{symbol}"))
                .cloned()
                .unwrap_or(Value::Null)
        };
        assert_eq!(
            by(&answer, "1001")["filled"],
            json!({"quantity": 200, "price": "1001.5", "fee": "105.5"})
        );
        assert_eq!(
            by(&answer, "1003")["filled"],
            json!({"quantity": 100, "price": "990.0"})
        );
        assert_eq!(by(&answer, "1002")["state"], "UNKNOWN");
        assert_eq!(by(&answer, "1002")["reason"], "NOT_AT_PROVIDER");
        assert_eq!(by(&answer, "1004")["state"], "SENT");
        assert_eq!(by(&answer, "1005")["state"], "UNFILLED");
        assert_eq!(by(&answer, "1006"), Value::Null);
        assert_eq!(*books.asked_for_fills.borrow(), 1);
        // The ledgers hold 200 of 1001 and 100 of 1003; the account says 200 and none, and
        // has shares the ledgers do not.
        assert_eq!(
            answer["holdings"],
            json!({"as_of": "2024-06-04T06:40:00Z", "unreadable_positions": 1, "differences": [
                {"instrument_id": "JP_1003", "ledger": 100, "account": 0},
                {"instrument_id": "JP_8888", "ledger": 0, "account": -500},
                {"instrument_id": "JP_9999", "ledger": 0, "account": 300},
            ]})
        );
        let kinds = |root: &Path| {
            states(root, &one)
                .into_iter()
                .map(|(_, kind, reason)| (kind, reason))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds(root),
            [
                (LedgerKind::Filled, None),
                (LedgerKind::Unknown, Some("TIMEOUT".to_owned())),
                (LedgerKind::Filled, None),
                (LedgerKind::Sent, Some("PENDING".to_owned())),
                (LedgerKind::Unfilled, Some("EXPIRED".to_owned())),
                (LedgerKind::Skipped, Some("ACCOUNT_POWER_SHORT".to_owned())),
            ]
        );
        let book = qrp_strategy::ledger_book(
            &OperationStore::new(root).ledger(&one).unwrap(),
            1_000_000.0,
        );
        assert_eq!(book.fills, 2);
        assert_eq!(
            book.cash,
            1_000_000.0 - 200.0 * 1001.5 - 105.5 - 100.0 * 990.0
        );
        // After the session: the one with no answer never reached the provider, the one
        // still working ended in part. What is written stays as it is.
        let lines = OperationStore::new(root).ledger(&one).unwrap().len();
        let later = Ledgers {
            orders: BTreeMap::from([(
                "JP_1004",
                json!({"state": "CANCELLED", "filled_quantity": 40, "avg_price": "1010"}),
            )]),
            fills: Vec::new(),
            positions: json!({"positions": []}),
            asked_for_fills: RefCell::new(0),
        };
        // On a later day what the provider no longer has is not written as anything.
        let next = SendAt {
            today: qrp_data::Date::parse("2024-06-05").unwrap(),
            ..at(16, 0)
        };
        let none = Ledgers {
            orders: BTreeMap::new(),
            ..Ledgers {
                orders: BTreeMap::new(),
                fills: Vec::new(),
                positions: json!({"positions": []}),
                asked_for_fills: RefCell::new(0),
            }
        };
        let (_, answer) = body(settle_with(root, &paper, &none, &next));
        assert_eq!(by(&answer, "1002")["reason"], "RECORD_GONE");
        assert_eq!(by(&answer, "1004")["reason"], "RECORD_GONE");
        assert_eq!(OperationStore::new(root).ledger(&one).unwrap().len(), lines);
        let (_, answer) = body(settle_with(root, &paper, &later, &at(15, 30)));
        assert_eq!(answer["orders"].as_array().unwrap().len(), 2, "{answer}");
        assert_eq!(by(&answer, "1002")["state"], "UNFILLED");
        assert_eq!(
            by(&answer, "1004")["filled"],
            json!({"quantity": 40, "price": "1010"})
        );
        assert_eq!(by(&answer, "1004")["reason"], "CANCELLED");
        assert_eq!(
            OperationStore::new(root).ledger(&one).unwrap().len(),
            lines + 2
        );
        let (_, answer) = body(settle_with(root, &paper, &later, &at(16, 0)));
        assert_eq!(answer["orders"], json!([]));
        assert_eq!(
            OperationStore::new(root).ledger(&one).unwrap().len(),
            lines + 2
        );
        // An account that only reads has nothing to settle.
        let reads = account(root, 1, "PAPER");
        assert_eq!(
            body(settle_with(root, &reads, &later, &at(16, 0))).1["error"]["code"],
            "ACCOUNT_STAGE_TOO_LOW"
        );
    }
}
