//! A ledger that is behind the broker (known-limits R67).
//!
//! The ledger (and its mark) can be gone, or be an old copy, and the Service started again on it: then what QuantsDig sent is not in
//! it, and an automatic entry (or a press) could send the same order once more. Before the first new order of each Service start
//! (for each account, the ledger of the orders pressed by hand and the ledger of the orders sent for signals together) the
//! positions and the open orders of the broker are read, and the provider's fills of the last day are held beside them. What they
//! hold that no step of the ledger explains stops the plan, with no order sent: the person compares it with the broker's screen and says so
//! (`POST /api/fx/ledger/checked`), which is kept until the Service is stopped (nothing of it is written).
//!
//! It is not a proof: what the broker no longer shows (everything of QuantsDig's that was settled, a fill older than the day the
//! provider lists, or one beyond the 100 it lists) is not seen. A signal decided before the Service started is not taken when that
//! is what is missing ([`before_start`]).

use super::*;
use std::sync::atomic::AtomicI64;

/// When this Service started (UTC ms); 0 while it is not known (the tests).
static STARTED: AtomicI64 = AtomicI64::new(0);

/// The Service has started now (the first call is kept).
pub(crate) fn started_now() {
    let now = crate::clock::now_millis() as i64;
    let _ = STARTED.compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst);
}

/// When the Service started. The tests of one process run side by side and each sets its own (for its thread).
fn started_at() -> i64 {
    #[cfg(test)]
    return TEST_STARTED.with(std::cell::Cell::get);
    #[cfg(not(test))]
    STARTED.load(Ordering::SeqCst)
}

#[cfg(test)]
thread_local! {
    static TEST_STARTED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn set_started(ms: i64) {
    TEST_STARTED.with(|started| started.set(ms));
}

/// The accounts (`<fx folder>/<account>`) whose ledgers were found to match the broker, or were said so by the person, since the
/// Service started. Memory only.
static REVIEWED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The accounts (by the same key) whose new orders are not made into plans for now: the ledgers were found behind the broker and
/// nobody has said otherwise (`LEDGER_BEHIND`, until the person checks), or the broker could not be read (`LEDGER_CHECK_UNREAD`, for
/// [`READ_AGAIN_MS`]). The plan that found it is the one that was stopped and told of; the entries after it are left out with the
/// reason, and nobody is told again.
static BLOCKED: Mutex<BTreeMap<String, (&'static str, i64)>> = Mutex::new(BTreeMap::new());

/// What the log last said of the reading of the fills, by account: a failure is said once, and again only for another reason or
/// after a read (the reading is tried again every [`READ_AGAIN_MS`]).
static READ_SAID: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());

/// The accounts whose stop for not being able to read the broker was told of, and not read since (or checked by the person): the
/// next one is not told again.
static UNREAD_TOLD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The provider's fills of the last day, read once for an account since the Service started.
static EVIDENCE: Mutex<BTreeMap<String, Evidence>> = Mutex::new(BTreeMap::new());

/// When a read of the fills that failed was made (it is not made again for a while: the provider answers it slowly).
static UNREAD_AT: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());

const READ_AGAIN_MS: i64 = 30_000;
/// The most pages of fills (by the provider's cursor) that are read for one account.
pub(super) const FILLS_PAGES: usize = 10;
/// The provider lists the fills of the last day: what is known of a signal decided longer ago than this (less the time a look
/// takes) is not in them.
const FILLS_WINDOW_MS: i64 = 23 * 3_600_000;
/// What the provider means by "the last day" is not written down (24 hours, or since a day's boundary). The fills are taken to reach
/// back only to the latest of the boundaries it may be cut at that has passed when they are read. Those, as hours of the day
/// (UTC): 15:00 (0:00 in Japan, the calendar day) and 21:00 (6:00 in Japan: the only date change the provider's documents name, for
/// its bars). 22:00 (7:00 in Japan, the end of the New York day in winter) is not one: nothing written says so (a guess from the
/// summer and winter time of New York), and what a signal decided between 6:00 and 7:00 leaves is then not seen (known-limits R67).
const DAY_CUTS_UTC_HOURS: [i64; 2] = [15, 21];

/// The latest of the possible boundaries of the provider's day that has passed at `at` (UTC ms): the time the fills were read.
pub(crate) fn latest_cut(at: i64) -> i64 {
    const DAY_MS: i64 = 86_400_000;
    DAY_CUTS_UTC_HOURS
        .iter()
        .map(|hour| {
            let cut = hour * 3_600_000;
            (at - cut).div_euclid(DAY_MS) * DAY_MS + cut
        })
        .max()
        .unwrap_or(at)
}

/// The most fills of one pair a provider lists (the 101st is not seen).
pub(super) const FILLS_PER_PAIR: usize = 100;

#[derive(Clone, Debug)]
struct Evidence {
    /// When they were read (UTC ms): what "the last day" reaches back to is counted from it.
    read_at: i64,
    /// All of what the provider lists of the last day was read (no cursor left, no pair at its most).
    complete: bool,
    /// The fills of orders in the form QuantsDig makes: (plan id, client id).
    of_quantsdig: Vec<(String, String)>,
}

#[cfg(test)]
pub(crate) fn forget_account(fx_account: &Path) {
    let key = fx_account.display().to_string();
    lock(&REVIEWED).remove(&key);
    lock(&BLOCKED).remove(&key);
    lock(&UNREAD_TOLD).remove(&key);
    lock(&EVIDENCE).remove(&key);
    lock(&UNREAD_AT).remove(&key);
}

/// The two ledgers of the account of `ledger`'s folder (`<fx>/manual/<account>` or `<fx>/auto/<account>`), and the memory's key
/// for it. `None` for a ledger kept elsewhere.
fn sides(ledger: &Ledger) -> Option<(String, Ledger, Ledger)> {
    let account = ledger.dir.file_name()?;
    let kind = ledger.dir.parent()?;
    if !matches!(
        kind.file_name().and_then(|n| n.to_str()),
        Some("manual" | "auto")
    ) {
        return None;
    }
    let fx = kind.parent()?;
    Some((
        fx.join(account).display().to_string(),
        Ledger::at(fx.join("manual").join(account), "q"),
        Ledger::at(fx.join("auto").join(account), "a"),
    ))
}

/// The plan id of a client id in the form QuantsDig makes (`q` or `a`, the plan id, `s`, the step, `t`, the attempt).
fn plan_of(client_id: &str) -> Option<&str> {
    let rest = client_id
        .strip_prefix('q')
        .or_else(|| client_id.strip_prefix('a'))?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (head, attempt) = rest.rsplit_once('t')?;
    let (plan, step) = head.rsplit_once('s')?;
    (digits(attempt)
        && digits(step)
        && !plan.is_empty()
        && plan.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then_some(plan)
}

/// What the ledgers explain: the plans' ids, the positions they opened or closed.
#[derive(Default)]
struct Known {
    plans: BTreeSet<String>,
    positions: BTreeSet<String>,
}

impl Known {
    fn add(&mut self, plans: &[PlanState], fills: &[Value]) {
        for plan in plans {
            self.plans.insert(plan.id().to_owned());
            for step in &plan.steps {
                if let Some(position) = step["position"].as_str() {
                    self.positions.insert(position.to_owned());
                }
                for fill in step["fills"].as_array().into_iter().flatten() {
                    if let Some(position) = fill["position_id"].as_str() {
                        self.positions.insert(position.to_owned());
                    }
                }
            }
        }
        for fill in fills.iter().filter(|f| f["origin"] == "qrp") {
            if let Some(position) = fill["position"].as_str() {
                self.positions.insert(position.to_owned());
            }
        }
    }
}

/// What the broker holds that no ledger explains.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Behind {
    /// The ids of positions.
    positions: Vec<String>,
    /// The client ids (or the broker's) of open orders that would open a position.
    orders: Vec<String>,
    /// The client ids of fills of the last day of orders in QuantsDig's form that no plan has.
    executions: Vec<String>,
}

impl Behind {
    fn is_none(&self) -> bool {
        self.positions.is_empty() && self.orders.is_empty() && self.executions.is_empty()
    }

    fn counts(&self) -> Value {
        json!({"positions": self.positions.len(), "orders": self.orders.len(),
            "executions": self.executions.len()})
    }
}

/// The provider's fills of the last day, read once (and again after a failure, not sooner than [`READ_AGAIN_MS`]). `Err`: not read.
fn evidence(
    key: &str,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<Evidence, ()> {
    if let Some(kept) = lock(&EVIDENCE).get(key) {
        return Ok(kept.clone());
    }
    if lock(&UNREAD_AT)
        .get(key)
        .is_some_and(|at| now - at < READ_AGAIN_MS)
    {
        return Err(());
    }
    let began = std::time::Instant::now();
    // Where a failure was (the provider's words are not said: they may carry numbers of orders).
    let mut failed: &'static str = "UNREAD";
    let mut pages_read = 0;
    let read = (|| {
        let mut rows: Vec<Value> = Vec::new();
        let mut truncated = false;
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut params = params_of(account);
            if let Some(next) = &cursor {
                params["cursor"] = json!(next);
            }
            let answer = match venue.call("fills.list", &params) {
                Called::Ok(answer) => answer,
                Called::Refused(_) | Called::RefusedAs(..) => {
                    failed = "REFUSED";
                    return None;
                }
                Called::Later(_) => {
                    failed = "NOT_READY";
                    return None;
                }
                Called::Unknown(_) => {
                    failed = "NO_ANSWER";
                    return None;
                }
            };
            let Some(fills) = answer["fills"].as_array() else {
                failed = "NO_FILLS_LIST";
                return None;
            };
            rows.extend(fills.iter().cloned());
            truncated |= answer["x-possibly_truncated"] == true;
            pages += 1;
            pages_read = pages;
            match answer["next_cursor"].as_str() {
                Some(next) if pages < FILLS_PAGES => cursor = Some(next.to_owned()),
                // A cursor left after the most pages: what is after it is not read.
                Some(_) => {
                    truncated = true;
                    break;
                }
                None => break,
            }
        }
        let mut per_pair: BTreeMap<&str, usize> = BTreeMap::new();
        for row in &rows {
            *per_pair
                .entry(row["instrument"]["symbol"].as_str().unwrap_or_default())
                .or_default() += 1;
        }
        let complete = !truncated
            && rows.iter().all(|r| r["x-possibly_truncated"] != true)
            && per_pair.values().all(|n| *n < FILLS_PER_PAIR);
        let of_quantsdig = rows
            .iter()
            .filter(|row| {
                // Older than the day is not what the window says it is: not counted.
                ms_of(&row["at"])
                    .as_i64()
                    .is_none_or(|at| now - at <= 86_400_000)
            })
            .filter_map(|row| {
                let id = row["client_id"].as_str()?;
                Some((plan_of(id)?.to_owned(), id.to_owned()))
            })
            .collect();
        // How far back the oldest of them is from the time they were read: the only figure of them that is said.
        let oldest = rows
            .iter()
            .filter_map(|row| ms_of(&row["at"]).as_i64())
            .min();
        let said = json!({"event": "fx_fills_read", "ok": true, "pairs": per_pair.len(), "pages": pages,
            "rows": rows.len(), "complete": complete,
            "oldest_hours_before": oldest.map(|at| ((now - at) as f64 / 360_000.0).round() / 10.0),
            "took_ms": began.elapsed().as_millis() as u64});
        Some((
            Evidence {
                read_at: now,
                complete,
                of_quantsdig,
            },
            said,
        ))
    })();
    match read {
        Some((read, said)) => {
            lock(&READ_SAID).remove(key);
            log(said);
            lock(&UNREAD_AT).remove(key);
            lock(&EVIDENCE).insert(key.to_owned(), read.clone());
            Ok(read)
        }
        None => {
            // Said when it is a new kind of failure for the account, not at each try.
            if lock(&READ_SAID).insert(key.to_owned(), failed) != Some(failed) {
                log(
                    json!({"event": "fx_fills_read", "ok": false, "why": failed, "pages": pages_read,
                    "took_ms": began.elapsed().as_millis() as u64}),
                );
            }
            lock(&UNREAD_AT).insert(key.to_owned(), now);
            Err(())
        }
    }
}

/// The fills are read ahead of the first order (the worker looks at an account that has a ledger): a read takes a provider that
/// reads them a pair at a time some seconds, and the first order is not to wait for it. Nothing is said of a failure (the order
/// reads them again, and stops when it cannot).
pub(crate) fn read_ahead(
    ledger: &Ledger,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    log: &dyn Fn(Value),
) {
    let Some((key, _, _)) = sides(ledger) else {
        return;
    };
    // An account of a provider that has no currency pairs has nothing to compare.
    let fx = |spec: &Value| {
        !spec["markets"]["FX"].is_null()
            || spec["markets"].is_null() && !spec["features"]["orders.place"].is_null()
    };
    if lock(&REVIEWED).contains(&key) || !venue.spec().is_ok_and(|spec| fx(&spec)) {
        return;
    }
    let _ = evidence(&key, account, venue, now, log);
}

/// Whether the person is to be told of the stop `code` of a plan made now: a stop for a broker that cannot be read is told of once,
/// until it has been read (or the person has checked); a stop for what is behind is told of once by [`blocked`] itself.
pub(crate) fn to_tell(ledger: &Ledger, code: &str) -> bool {
    match sides(ledger) {
        Some((key, _, _)) if code == "LEDGER_CHECK_UNREAD" => lock(&UNREAD_TOLD).insert(key),
        _ => true,
    }
}

/// Why a new order of the account is not made into a plan now (`None`: it is). See [`BLOCKED`].
pub(crate) fn blocked(ledger: &Ledger, now: i64) -> Option<&'static str> {
    let (key, _, _) = sides(ledger)?;
    if lock(&REVIEWED).contains(&key) {
        return None;
    }
    let (code, at) = lock(&BLOCKED).get(&key).copied()?;
    (code == "LEDGER_BEHIND" || now - at < READ_AGAIN_MS).then_some(code)
}

/// What the broker holds and the provider's fills show of QuantsDig's that the ledgers of the account do not explain. `Err`: the
/// broker could not be read (`Ok(None)`: the ledger is not under a folder this works on).
fn behind_of(
    ledger: &Ledger,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<Option<(String, Behind)>, Response> {
    let Some((key, manual, auto)) = sides(ledger) else {
        return Ok(None);
    };
    let unread = || {
        refuse(
            503,
            "FX_LEDGER_BROKER_UNREAD",
            "取引先の建玉と注文を読めませんでした",
        )
    };
    let mut known = Known::default();
    for side in [&manual, &auto] {
        let (plans, fills) = fold(&side.lines()?);
        known.add(&plans, &fills);
    }
    let held = positions(venue, account).map_err(|_| unread())?;
    let Called::Ok(answer) = venue.call("orders.list", &params_of(account)) else {
        return Err(unread());
    };
    let rows = answer["orders"].as_array().ok_or_else(unread)?;
    let seen = evidence(&key, account, venue, now, log).map_err(|()| unread())?;
    let mut behind = Behind {
        positions: held
            .iter()
            .filter(|p| !known.positions.contains(&p.id))
            .map(|p| p.id.clone())
            .collect(),
        ..Behind::default()
    };
    for order in rows {
        if !matches!(
            order["state"].as_str(),
            Some("PENDING" | "PARTIALLY_FILLED")
        ) || order["position_effect"] == "CLOSE"
        {
            continue;
        }
        let id = order["client_id"]
            .as_str()
            .or_else(|| order["broker_order_id"].as_str())
            .unwrap_or_default();
        if !plan_of(id).is_some_and(|plan| known.plans.contains(plan)) {
            behind.orders.push(id.to_owned());
        }
    }
    for (plan, id) in &seen.of_quantsdig {
        if !known.plans.contains(plan) {
            behind.executions.push(id.clone());
        }
    }
    behind.positions.sort();
    behind.positions.dedup();
    behind.orders.sort();
    behind.executions.sort();
    behind.executions.dedup();
    Ok(Some((key, behind)))
}

/// A plan that puts a new order to the broker: a step not yet taken that opens a position (the plan has sent nothing).
fn new_order_plan(plan: &PlanState) -> bool {
    plan.stopped.is_none()
        && !sent_before(plan)
        && plan
            .steps
            .iter()
            .any(|s| !settled(s) && s["position_effect"] == "OPEN")
}

fn behind_words(found: &Behind) -> (String, Value) {
    let (p, o, e) = (
        found.positions.len(),
        found.orders.len(),
        found.executions.len(),
    );
    (
        format!(
            "取引先に、QuantsDig の注文の記録で説明できない物があるため、新しい注文を出しませんでした（建玉 {p} 件、新規の未約定の注文 {o} 件、QuantsDig が出した形の id の直近1日の約定 {e} 件）。注文の記録が消えた・古い控えに戻った可能性があります（手で作った建玉・注文も同じように見えます）。取引先の画面で、建玉の数と向き、未約定の注文、id が「q」「a」で始まる注文（QuantsDig が出した物）と手で出した物を見比べてください。同じ注文をもう一度出す心配が無いと確かめたら、「確かめた」を押してください（QuantsDig を止めるか起動し直すまで有効です。取引先には何も出していません）"
        ),
        json!({"positions": p, "orders": o, "executions": e}),
    )
}

const UNREAD_MESSAGE: &str = "注文の記録と取引先が合っているか照らせなかったので、新しい注文を出しませんでした（取引先の建玉・未約定・約定のどれかを読めませんでした）。取引先には何も出していません。しばらくしてから、もう一度どうぞ";

/// Before the first new order of each Service start (and of each start again until it passes): the broker is read and compared with
/// the ledgers. What it holds that they do not explain stops the plan ([`behind_words`]); not being able to read it stops the
/// plan too (and is not a pass: the next new order reads it again). Nothing is sent for a plan that is stopped here.
pub(super) fn not_behind_the_broker(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    if !new_order_plan(plan) {
        return Ok(());
    }
    let Some((key, _, _)) = sides(ledger) else {
        return Ok(());
    };
    if lock(&REVIEWED).contains(&key) {
        return Ok(());
    }
    let (code, message, values) = match behind_of(ledger, account, venue, now, log) {
        Ok(Some((_, found))) if found.is_none() => {
            lock(&UNREAD_TOLD).remove(&key);
            lock(&BLOCKED).remove(&key);
            lock(&REVIEWED).insert(key);
            return Ok(());
        }
        Ok(None) => return Ok(()),
        Ok(Some((_, found))) => {
            // It was read: a later failure to read is told of again.
            lock(&UNREAD_TOLD).remove(&key);
            log(json!({"event": "fx_ledger_behind", "found": found.counts()}));
            let (message, values) = behind_words(&found);
            ("LEDGER_BEHIND", message, values)
        }
        // The ledgers themselves cannot be read: the look says so, as for any order.
        Err(response) if is_unread(&response) || is_missing(&response) => return Err(response),
        Err(_) => {
            log(json!({"event": "fx_ledger_check_unread"}));
            ("LEDGER_CHECK_UNREAD", UNREAD_MESSAGE.to_owned(), json!({}))
        }
    };
    lock(&BLOCKED).insert(key, (code, now));
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    let reason = if code == "LEDGER_BEHIND" {
        "NOT_SENT_LEDGER_BEHIND"
    } else {
        "NOT_SENT_LEDGER_CHECK_UNREAD"
    };
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": reason}),
        )?;
    }
    stop_with(
        ledger,
        plan,
        now,
        code,
        &message,
        json!({"words_code": code, "words_values": values}),
    )
}

#[cfg(test)]
pub(crate) fn is_reviewed(ledger: &Ledger) -> bool {
    sides(ledger).is_some_and(|(key, _, _)| lock(&REVIEWED).contains(&key))
}

/// The ledgers of the account are now said to match the broker (the person checked, or the ledger was made again by the person).
pub(super) fn reviewed(ledger: &Ledger) {
    if let Some((key, _, _)) = sides(ledger) {
        lock(&BLOCKED).remove(&key);
        lock(&UNREAD_TOLD).remove(&key);
        lock(&REVIEWED).insert(key);
    }
}

/// `POST /api/fx/ledger/checked` `{account, human_confirmed: true, accept_open?: {positions, orders, executions, ids: {positions, orders, executions}}}`: the person has
/// compared what the broker holds with what the ledgers say, and the next new orders are sent. When something is unexplained the
/// first press answers 409 `FX_LEDGER_BROKER_HOLDS` with what it is (counts and ids), and it goes through when `accept_open` names the
/// same counts and ids as now. It holds until the Service is stopped.
pub(super) fn checked(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    body: &Value,
    now: i64,
    log: &dyn Fn(Value),
) -> Answer {
    if body["human_confirmed"] != true {
        return Err(invalid(
            "照らしたと確かめるには、本人の確かめ（human_confirmed）が要ります",
        ));
    }
    if !matches!(body["accept_open"], Value::Null | Value::Object(_)) {
        return Err(invalid(
            "accept_open は、見せた件数と番号（positions, orders, executions, ids）を添えます",
        ));
    }
    let ledger = Ledger::new(data_root, &account.account_id);
    let _work = lock(&WORK);
    let Some((key, found)) = behind_of(&ledger, account, venue, now, log)? else {
        return Err(invalid("この記録は照らす物ではありません"));
    };
    let said = &body["accept_open"];
    let same = |name: &str, count: usize| said[name].as_u64() == Some(count as u64);
    // The numbers too, not only how many: what was shown is what is there (one of the same count put in its place is not).
    let ids = |name: &str, shown: &[String]| {
        let mut said: Vec<String> = said["ids"][name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        said.sort();
        said.dedup();
        said == shown
    };
    if !found.is_none()
        && !(same("positions", found.positions.len())
            && same("orders", found.orders.len())
            && same("executions", found.executions.len())
            && ids("positions", &found.positions)
            && ids("orders", &found.orders)
            && ids("executions", &found.executions))
    {
        return Err(Response::json(
            409,
            &json!({"error": {"code": "FX_LEDGER_BROKER_HOLDS",
                "message": "取引先に、QuantsDig の注文の記録で説明できない物があります。取引先の画面で見比べたうえで、accept_open にこの件数を添えて、もう一度押してください。確かめた事は QuantsDig を止めるか起動し直すまで有効です"},
                "positions": found.positions.len(), "orders": found.orders.len(),
                "executions": found.executions.len(),
                "ids": {"positions": found.positions, "orders": found.orders,
                    "executions": found.executions},
                "complete": lock(&EVIDENCE).get(&key).is_some_and(|e| e.complete)}),
        ));
    }
    lock(&BLOCKED).remove(&key);
    lock(&UNREAD_TOLD).remove(&key);
    lock(&REVIEWED).insert(key);
    log(
        json!({"event": "fx_ledger_checked", "at": now, "found": found.counts(),
        "accept_open": said.is_object()}),
    );
    wake();
    Ok(Response::json(
        200,
        &json!({"account": account.account_id, "checked": true, "found": found.counts(),
            "lasts_until": "SERVICE_STOPPED"}),
    ))
}

/// What is done with an entry signal decided before this Service started.
pub(crate) enum Before {
    Take,
    Wait,
    /// Not taken, and why: `BEFORE_START_LONG_AGO` (decided longer ago than the fills of the last day go) or
    /// `BEFORE_START_FILLS_PARTIAL` (the fills could not all be read: a pair at the most the provider lists, a cursor left).
    Skip(&'static str),
}

/// A signal decided before the Service started is taken only when the fills of the last day can say whether its order was sent
/// before: decided no longer ago than 23 hours, not before the latest boundary of the provider's day as of the time the fills were
/// read (what the provider's "last day" is, is not written down; see `latest_cut`), with all the fills read. Not read yet: it waits
/// (its own time ends it). The same for every account, with a ledger or not. A signal decided after the start is judged by what
/// this Service has seen.
pub(crate) fn before_start(
    ledger: &Ledger,
    account: &BoundAccount,
    venue: &dyn Venue,
    decided: i64,
    now: i64,
    log: &dyn Fn(Value),
) -> Before {
    let started = started_at();
    if started == 0 || decided >= started {
        return Before::Take;
    }
    if now - decided > FILLS_WINDOW_MS {
        return Before::Skip("BEFORE_START_LONG_AGO");
    }
    let Some((key, _, _)) = sides(ledger) else {
        return Before::Take;
    };
    match evidence(&key, account, venue, now, log) {
        Err(()) => Before::Wait,
        // Before the latest boundary of the provider's day, as of the time the fills were read: they may not reach back to it.
        Ok(read) if decided < latest_cut(read.read_at) => Before::Skip("BEFORE_START_LONG_AGO"),
        Ok(read) if read.complete => Before::Take,
        Ok(_) => Before::Skip("BEFORE_START_FILLS_PARTIAL"),
    }
}

#[cfg(test)]
mod tests {
    use super::plan_of;

    #[test]
    fn the_plan_of_an_id_made_by_quantsdig() {
        assert_eq!(plan_of("q1a2bs1t0"), Some("1a2b"));
        assert_eq!(plan_of("aabcs12t3"), Some("abc"));
        assert_eq!(plan_of("q.123"), None);
        assert_eq!(plan_of("manual-1"), None);
        assert_eq!(plan_of("qabcs1t"), None);
        assert_eq!(plan_of("qs1t0"), None);
    }
}
