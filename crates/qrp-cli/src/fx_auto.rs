//! Orders sent for the signals of a binding a person marked `auto` (design
//! 2026-12-04-fx-auto-orders; the user's permission 2026-12-05).
//!
//! - **Only a marked binding orders.** The mark ([`Auto`]: the account, the size, how far the
//!   limit crosses the rate) is on a binding of `fx/watch.json` and is set only by a person's
//!   press at this machine's own screen (fx_watch.rs `mark`). A binding with no mark writes
//!   its calls down as before, and nothing is sent.
//! - **The same steps as the orders pressed for by hand.** An entry is one limit order put
//!   across the rate with its stop (and take-profit) in the same order (IFD・IFDOCO), so that
//!   no position is ever without the stop its rules give it; an exit takes the resting stop
//!   off and closes at the market. The steps are taken by [`advance`]: written `SENT` before
//!   the call, never sent twice, an answer that did not come looked up by its `client_id`.
//! - **The ledger and the broker are the state.** `<data root>/fx/auto/<account>/<YYYY-MM>.ndjson`
//!   (appended only, apart from the ledger of the orders pressed for) holds every signal
//!   taken up, every order and why one was not sent. Nothing is kept in memory between looks:
//!   after a start or a reconnection the same look ([`look`]) reads the ledger, asks the
//!   broker for the orders it left open, and goes on (design §11).
//! - **Only its own.** What is cancelled or closed is an order of this ledger (`client_id`
//!   beginning `a`) and the position its fill opened. A position opened by hand or elsewhere
//!   is never touched (design §11.7).
//! - **No limit of count or loss** (the user 2026-12-04): what holds a loss is the stop left
//!   with the broker and the account's margin. The checks before an entry (the rate's age and
//!   the spread, when the mark sets them) compare what the Service holds and ask nobody.
//! - A position is kept only while the last call written down of its Strategy is the entry
//!   it was sent for: a record that has moved on (an exit, a stop the bars saw) closes it.
//!
//! The ledger holds prices: it is read only where the orders pressed for are. The currency
//! log gets codes, times and pips.

use serde::{Deserialize, Serialize};

use super::*;

/// An exit (or the taking off of a limit) that did not go through is tried again after this
/// long, twice as long after each one that did not, an hour at most.
const AGAIN_MS: i64 = 10_000;
const AGAIN_MOST_MS: i64 = 3_600_000;
/// The orders that rest at the broker are read again this often (a stop reached there is
/// seen then; each is one call of the broker).
const REREAD_EVERY_MS: i64 = 30_000;
/// An entry sent with no answer, of which the provider answers that it has no record: waited
/// for this long after it was sent (a record may show late), then let go.
pub(crate) const NO_RECORD_FOR_MS: i64 = 600_000;

/// How long the positions of the account may stay unread, with an entry unsettled, before the person is told.
const UNREAD_TELLS_MS: i64 = NO_RECORD_FOR_MS;

/// The mark of a binding that orders: set and taken off by a person's press only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Auto {
    /// The QRP account the orders are sent for.
    pub account: String,
    /// The size of every entry, of the base currency (a decimal text). The person's figure:
    /// nothing here limits it.
    pub size: String,
    /// How far across the rate the entry's limit is put, in pips (a buy above the ASK, a
    /// sell below the BID): what the order may pay beyond the rate, at most.
    pub cross_pips: String,
    /// An entry waits while the spread is wider than this many pips; none: not looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread_pips_most: Option<String>,
    /// An entry waits while the newest rate is older than this; none: not looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_age_ms_most: Option<i64>,
    /// How long after its bar an entry may still be sent, in seconds; none: until the bar
    /// after it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter_within_s: Option<i64>,
    /// A stop left with the entries of rules that give none, this many pips from the limit
    /// sent (the person's figure; the trial of the rules knows nothing of it); none: such an
    /// entry is sent with no stop. Rules that give a stop keep theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard_stop_pips: Option<String>,
    /// Where the rules came from, in the person's words (the ledger's `adopt` line).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub marked_at: i64,
}

impl Auto {
    /// The mark a person's press asks for (`{account, size, cross_pips, …}`; `cross_pips` is not put in when left out).
    pub fn of(data_root: &Path, body: &Value, now: i64) -> Result<Auto, Response> {
        let bad = |message: &str| refuse(400, "INVALID_FX_AUTO", message);
        let account = body["account"]
            .as_str()
            .ok_or_else(|| bad("account（QuantsDig の口座の番号）が要ります"))?;
        let bound = crate::accounts::bound(data_root, account)?;
        if bound.stage < 2 {
            return Err(refuse(
                409,
                "FX_AUTO_STAGE",
                "この口座は注文の段階（2以上）になっていません",
            ));
        }
        let size = dec(&body["size"])
            .filter(|v| *v > Decimal::ZERO)
            .ok_or_else(|| bad("size は 0 より大きい数です"))?;
        // No value is put in for one that is left out: the width is the person's to say (the screen shows 0.3, which
        // was the width that filled in the manual ledger of 2026-12-04, and sends what stands in its field).
        let cross = match &body["cross_pips"] {
            Value::Null => {
                return Err(bad(
                    "cross_pips（建てる指値を不利な向きへ越える幅、pips）を書いてください。省いた時の既定値はありません",
                ));
            }
            value => dec(value).filter(|v| *v >= Decimal::ZERO),
        }
        .ok_or_else(|| bad("cross_pips は 0 以上の数です"))?;
        // The prices are made on a grid of a tenth of a pip: what is off it is refused, not rounded.
        if cross.round_dp(1) != cross {
            return Err(bad(
                "cross_pips は 0.1 pip の刻みです（丸めずにお断りします）",
            ));
        }
        let spread = match &body["spread_pips_most"] {
            Value::Null => None,
            value => Some(
                dec(value)
                    .filter(|v| *v > Decimal::ZERO)
                    .ok_or_else(|| bad("spread_pips_most は 0 より大きい数か null です"))?,
            ),
        };
        let guard = match &body["guard_stop_pips"] {
            Value::Null => None,
            value => Some(
                dec(value)
                    .filter(|v| *v > Decimal::ZERO)
                    .ok_or_else(|| bad("guard_stop_pips は 0 より大きい数か null です"))?,
            ),
        };
        if guard.is_some_and(|g| g.round_dp(1) != g) {
            return Err(bad(
                "guard_stop_pips は 0.1 pip の刻みです（丸めずにお断りします）",
            ));
        }
        let whole = |key: &str| match &body[key] {
            Value::Null => Ok(None),
            value => value
                .as_i64()
                .filter(|v| *v > 0)
                .map(Some)
                .ok_or_else(|| bad(&format!("{key} は 1 以上の整数か null です"))),
        };
        let origin = match &body["origin"] {
            Value::Null => None,
            Value::String(text) if text.chars().count() <= 80 => {
                Some(text.trim().to_owned()).filter(|t| !t.is_empty())
            }
            _ => return Err(bad("origin は 80 字までの文字か null です")),
        };
        Ok(Auto {
            account: account.to_owned(),
            size: text(size),
            cross_pips: text(cross),
            spread_pips_most: spread.map(text),
            rate_age_ms_most: whole("rate_age_ms_most")?,
            enter_within_s: whole("enter_within_s")?,
            guard_stop_pips: guard.map(text),
            origin,
            marked_at: now,
        })
    }
}

/// The last call written down of a Strategy (its id) of a pair: whether an entry, and when
/// decided. None: no call, or a record that could not be read.
pub(crate) type Record<'a> = &'a dyn Fn(&str, &str) -> Option<(bool, i64)>;

/// A call handed over: the data root, the mark of its binding, and the call.
type Handed = (PathBuf, Auto, Signal);

/// A call of a marked binding, as the signals found it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Signal {
    pub pair: String,
    pub strategy: (String, u32),
    pub entry: bool,
    /// `long` or `short`.
    pub side: String,
    /// The end of the bar that decided it, and that bar's length (UTC ms).
    pub decided: i64,
    pub bar_ms: i64,
    /// An entry's stop and take-profit, as distances from the entry price (a ratio of it).
    /// None with `waiting: false`: the entry was first seen once its bar had come.
    pub stop: Option<f64>,
    pub take: Option<f64>,
    /// Whether the entry still waits for the bar it is filled at in the trial.
    pub waiting: bool,
    /// Of the lots (docs/spec/qql.md 2.11d): the quantity of the lot added (an entry) or of the
    /// part closed (an exit), in firsts of the entry; none for the first entry of a trade and
    /// the close that ends it.
    pub qty: Option<f64>,
    /// An exit's reason (`STOP`, `TAKE`, `MAX_BARS`, `SCALE_OUT`, …).
    pub reason: Option<String>,
}

/// The ledger of the orders sent for the signals of `account_id`.
pub(crate) fn ledger(data_root: &Path, account_id: &str) -> Ledger {
    Ledger::at(data_root.join("fx").join("auto").join(account_id), "a")
}

/// What a call is for (the `call` of its ledger line; a line without one is an `enter`):
/// the first entry of a trade, a lot added, a part closed, or the close that ends it.
fn call_of(signal: &Signal) -> &'static str {
    match (signal.entry, signal.qty.is_some()) {
        (true, false) => "enter",
        (true, true) => "add",
        (false, true) => "part",
        (false, false) => "exit",
    }
}

/// The id of a call. An entry's is as it was before the lots; the id of a lot added or a part
/// closed ends with its kind (a part and the close that ends the trade may be decided at the
/// same moment).
fn signal_id(strategy: &str, version: u64, pair: &str, decided: i64, call: &str) -> String {
    match call {
        "add" | "part" => format!("{strategy}/{version}:{pair}:{decided}:{call}"),
        _ => format!("{strategy}/{version}:{pair}:{decided}"),
    }
}

/// What the ledger's lines leave: the plans, and the signals taken up that have neither an
/// order nor a reason written yet.
struct Book {
    plans: Vec<PlanState>,
    /// The ids of every signal line, and of those done with (ordered for, or not sent).
    taken: std::collections::BTreeSet<String>,
    done: std::collections::BTreeSet<String>,
    /// The signal lines not done with, in the order written. Only these are copied: a
    /// ledger has a line for every signal ever taken up, and the book is made before every
    /// order (copying 5,000 of them took 7.5 ms each time, as measured 2026-12-08 with
    /// made-up lines).
    waiting: Vec<Value>,
    /// The entry plans whose position is no longer at the broker.
    gone: std::collections::BTreeSet<String>,
    /// The signal lines of the parts closed that were not sent for being more than the lots held (`OVER_SIZE`).
    over: Vec<Value>,
}

impl Book {
    fn of(lines: &[Value]) -> Book {
        let (plans, _) = fold(lines);
        let mut book = Book {
            plans,
            taken: Default::default(),
            done: Default::default(),
            waiting: Vec::new(),
            gone: Default::default(),
            over: Vec::new(),
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let mut signals = Vec::new();
        let mut parts = Vec::new();
        let mut over_ids = std::collections::BTreeSet::new();
        for line in lines {
            match line["kind"].as_str() {
                Some("signal") => {
                    book.taken.insert(text(&line["id"]));
                    // A part closed is done at once or not at all: it never waits.
                    if line["call"] == "part" {
                        parts.push(line);
                        book.done.insert(text(&line["id"]));
                    } else {
                        signals.push(line);
                    }
                }
                Some("skip") => {
                    book.done.insert(text(&line["id"]));
                    if line["reason"] == "OVER_SIZE" {
                        over_ids.insert(text(&line["id"]));
                    }
                }
                Some("plan") if line["auto"]["role"] == "entry" => {
                    book.done.insert(text(&line["auto"]["signal"]));
                }
                Some("gone") => {
                    book.gone.insert(text(&line["plan_id"]));
                }
                _ => {}
            }
        }
        let waits = |s: &&&Value| !book.done.contains(s["id"].as_str().unwrap_or_default());
        book.waiting = signals.iter().filter(waits).map(|s| (*s).clone()).collect();
        book.over = parts
            .iter()
            .filter(|s| over_ids.contains(s["id"].as_str().unwrap_or_default()))
            .map(|s| (*s).clone())
            .collect();
        book
    }

    fn role<'a>(&'a self, role: &'a str) -> impl Iterator<Item = &'a PlanState> + 'a {
        self.plans
            .iter()
            .filter(move |p| p.plan["auto"]["role"] == role)
    }

    /// The plans sent because of the entry plan `of` (its exits, the cancels of its limit).
    fn after<'a>(&'a self, role: &'a str, of: &'a str) -> impl Iterator<Item = &'a PlanState> + 'a {
        self.role(role).filter(move |p| p.plan["auto"]["of"] == of)
    }

    /// Where the entry plan stands.
    fn stands(&self, entry: &PlanState) -> Stands {
        let step = &entry.steps[0];
        // The stop or the take-profit left with the order was filled at the broker.
        let left_at_broker = step["legs"].as_array().is_some_and(|legs| {
            legs.iter()
                .any(|leg| leg["role"] != "entry" && leg["status"] == "EXECUTED")
        });
        let closed = self.after("exit", entry.id()).any(|exit| {
            exit.steps
                .iter()
                .any(|s| s["kind"] == "MARKET" && s["state"] == "FILLED")
        });
        // Its limit taken off unfilled (the step itself says so at the next reading).
        let taken_off = self
            .after("cancel", entry.id())
            .any(|cancel| cancel.steps.iter().any(|s| s["state"] == "CANCELLED"));
        match step["state"].as_str() {
            Some("PENDING") if taken_off || self.gone.contains(entry.id()) => Stands::Over,
            Some("FILLED" | "PARTIALLY_FILLED")
                if closed || left_at_broker || self.gone.contains(entry.id()) =>
            {
                Stands::Over
            }
            // Partly filled, and no number of how much (a row written when a missing number was written as 0): the
            // size held is not known and is not made up from the size ordered. It is read again until the number
            // comes.
            Some("PARTIALLY_FILLED") if lot_filled(step).is_none() => Stands::Unsettled,
            Some("FILLED" | "PARTIALLY_FILLED") => Stands::Held,
            Some("CANCELLED" | "REJECTED" | "EXPIRED" | "SKIPPED") => Stands::Over,
            // Stopped before it was sent, or with no record of it at the broker in the time
            // an answer is looked for (the look of every [`REREAD_EVERY_MS`] still asks for
            // one sent: an order found later is taken up as it stands).
            // Stopped before it was sent: never at the broker.
            Some("PLANNED") if entry.stopped.is_some() => Stands::Over,
            // Sent with no answer, and let go (`gone`: the provider has none, or it could not be
            // asked for a day).
            Some("SENT" | "UNKNOWN")
                if entry.stopped.is_some() && self.gone.contains(entry.id()) =>
            {
                Stands::Over
            }
            Some("SENT" | "UNKNOWN") if entry.stopped.is_some() => Stands::Unsettled,
            _ => Stands::Entering,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stands {
    /// The limit is not known to be filled or gone.
    Entering,
    /// Filled, and the position not known to be closed.
    Held,
    /// Sent, and the result was never known (the plan stopped for want of an answer): it may be
    /// filled. No entry of its binding is sent while it stands, however long that is: it is
    /// asked for every [`REREAD_EVERY_MS`], taken up when the provider has its record, let go
    /// when the provider answers that it has no record ([`NO_RECORD_FOR_MS`] after it was sent),
    /// or when a person takes the binding's mark off at the screen ([`released`]). Time alone
    /// does not let it go: an answer that never came is not an answer that there is none.
    Unsettled,
    Over,
}

/// What an entry's step says was filled: a number above zero as written; for `FILLED` (the whole order, by the word
/// of the provider) the order's size, or the sum of its fills when no size is there; for any other state none (a
/// partial fill with no number above zero is not known, and is not read as "the size ordered").
pub(crate) fn lot_filled(step: &Value) -> Option<Decimal> {
    if let Some(filled) = dec(&step["filled"]).filter(|f| *f > Decimal::ZERO) {
        return Some(filled);
    }
    if step["state"] != "FILLED" {
        return None;
    }
    // The provider says the whole order is filled: the size ordered first (the fills kept may be only some of them,
    // and their sum would count the position short); the fills only when the size is not there.
    dec(&step["size"])
        .filter(|n| *n > Decimal::ZERO)
        .or_else(|| {
            let fills: Decimal = step["fills"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| dec(&f["quantity"]))
                .sum();
            (fills > Decimal::ZERO).then_some(fills)
        })
}

fn of_binding(plan: &PlanState, strategy: &str, pair: &str) -> bool {
    plan.plan["auto"]["strategy"]["id"] == strategy && plan.plan["pair"] == pair
}

/// Whether an order sent for the binding still waits or its position is still held, in the
/// ledger of any account (the mark may have been taken off or moved since).
///
/// A ledger that cannot be read is an error: it is not told that nothing is held (the mark would be let go of while an
/// order may be waiting or a position held).
pub(crate) fn holds(data_root: &Path, pair: &str, strategy: &str) -> Result<bool, Response> {
    let accounts = match std::fs::read_dir(data_root.join("fx").join("auto")) {
        Ok(accounts) => accounts,
        // No order was ever sent for a signal here.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(unread(error)),
    };
    for account in accounts {
        let ledger = Ledger::at(account.map_err(unread)?.path(), "a");
        let book = Book::of(&ledger.lines()?);
        if book
            .role("entry")
            .any(|p| of_binding(p, strategy, pair) && book.stands(p) != Stands::Over)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// For the made-up venue alone (fx_synthetic.rs, 旧番号 1499): its orders and positions are in the
/// memory of its process, so a Service that starts it again finds in the ledger of its account
/// entries the venue no longer knows. A limit that rests would never be found filled or gone
/// (the cancel after its time cannot be sent for the record it cannot read), and while one
/// stands no entry of that Strategy on that pair is sent (`HELD`). Each entry that is not
/// over and was sent (resting, or filled and held) gets the `gone` line a position found
/// missing at the broker gets; an entry not yet answered is left to its own look. The caller
/// holds the work. Returns how many were written. A real broker's and a paper account's ledger
/// is never given here: a record they do not show is no proof that the broker lost it.
pub(crate) fn forget_what_the_made_up_venue_lost(
    data_root: &Path,
    account_id: &str,
    now: i64,
) -> usize {
    let ledger = ledger(data_root, account_id);
    // Not read: nothing is said to be gone.
    let Ok(lines) = ledger.lines() else {
        return 0;
    };
    let book = Book::of(&lines);
    let mut written = 0;
    for entry in book.role("entry") {
        let step = &entry.steps[0];
        let sent = matches!(
            step["state"].as_str(),
            Some("PENDING" | "FILLED" | "PARTIALLY_FILLED")
        );
        if !sent || book.stands(entry) == Stands::Over {
            continue;
        }
        let line = json!({"kind": "gone", "plan_id": entry.id(), "position": step["position"]});
        if ledger.append(now, line).is_ok() {
            written += 1;
        }
    }
    written
}

/// The plans of the ledger of the orders sent for signals, of the account whose ledger of
/// the orders pressed for by hand is `manual` (none when that one is not under `fx/manual`).
pub(crate) fn plans_beside(manual: &Ledger) -> Result<Vec<PlanState>, Response> {
    let auto = manual.dir.file_name().zip(
        manual
            .dir
            .parent()
            .and_then(Path::parent)
            .map(|fx| fx.join("auto")),
    );
    let Some((account, auto)) = auto else {
        return Ok(Vec::new());
    };
    let ledger = Ledger::at(auto.join(account), "a");
    Ok(fold(&ledger.lines()?).0)
}

/// The entry sent for a signal whose fill opened `position`, among `plans`.
pub(crate) fn entry_of<'a>(plans: &'a [PlanState], position: &str) -> Option<&'a PlanState> {
    plans
        .iter()
        .find(|p| p.plan["auto"]["role"] == "entry" && p.steps[0]["position"] == position)
}

fn code_of(response: &Response) -> String {
    serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|body| body["error"]["code"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "ERROR".to_owned())
}

/// Whether the auto ledger of the account is one that cannot be written to now: a ledger that was made and is gone (`missing`) or
/// one that cannot be read (`unreadable`). Nothing is written to either (a line would take the stop away, or be lost), but the
/// person's taking a mark off is let through without a line ([`crate::fx_watch::mark`]): the binding is stopped by that, and the
/// restart that follows does not give an automatic entry back.
pub(crate) fn why_not_written(data_root: &Path, account_id: &str) -> Option<&'static str> {
    let error = ledger(data_root, account_id).months().err()?;
    Some(
        if error
            .get_ref()
            .is_some_and(|inner| inner.is::<super::Missing>())
        {
            "missing"
        } else {
            "unreadable"
        },
    )
}

/// A person marked a binding, changed its mark or took it off (`auto: None`): one line of the
/// account's ledger, so that what was sent can be read beside what was set then.
pub(crate) fn adopted(
    data_root: &Path,
    account_id: &str,
    (pair, strategy): (&str, &Value),
    auto: Option<&Auto>,
    now: i64,
) -> Result<(), Response> {
    ledger(data_root, account_id).append(
        now,
        json!({"kind": "adopt", "pair": pair, "strategy": strategy, "auto": auto}),
    )
}

/// A call of a marked binding was just written down: an entry is taken up (and sent at once
/// when its checks pass), an exit closes the position the binding's entry opened. Never
/// twice for one call: the ledger has the signal before anything is sent for it.
pub(crate) fn called(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    auto: &Auto,
    signal: &Signal,
    record: Record<'_>,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let ledger = ledger(data_root, &account.account_id);
    let _work = lock(&WORK);
    let now = venue.now();
    // The call itself is the last of its Strategy's record (its file may not be written yet),
    // unless it is a lot added or a part closed: the record's last is the trade's entry or the
    // close that ended it. Unless the record has a call after it (decided later, or at the same
    // time and after it in the record's order): a call that is not the last (it came late, the
    // bars that gave it were judged again) is not what the position held is closed for, and
    // does not take back the record's.
    let record = &|pair: &str, id: &str| {
        let written = record(pair, id);
        if pair == signal.pair && id == signal.strategy.0 && signal.qty.is_none() {
            // (The record puts the exit of a bar before the entry that turns it over.)
            written
                .filter(|(entry, decided)| (*decided, *entry) > (signal.decided, signal.entry))
                .or(Some((signal.entry, signal.decided)))
        } else {
            written
        }
    };
    let call = call_of(signal);
    if signal.entry || call == "part" {
        let (strategy, version) = (&signal.strategy.0, u64::from(signal.strategy.1));
        let id = signal_id(strategy, version, &signal.pair, signal.decided, call);
        let book = Book::of(&ledger.lines()?);
        if book.taken.contains(&id) {
            return Ok(());
        }
        let within = auto
            .enter_within_s
            .map_or(signal.bar_ms, |seconds| seconds * 1_000);
        let line = json!({
            "kind": "signal", "id": id, "call": call, "pair": signal.pair,
            "strategy": {"id": strategy, "version": version},
            "side": if signal.side == "long" { "BUY" } else { "SELL" },
            "decided": signal.decided, "until": signal.decided + within,
            "stop": signal.stop, "take": signal.take, "waiting": signal.waiting,
            "qty": signal.qty, "reason": signal.reason,
            "size": auto.size, "cross_pips": auto.cross_pips,
            "spread_pips_most": auto.spread_pips_most,
            "rate_age_ms_most": auto.rate_age_ms_most,
            "guard_stop_pips": auto.guard_stop_pips,
            // The rate held when the signal is written down (the judgement has just ended):
            // how far the fill is from what was seen when it was decided, and how late.
            "quote_decided": venue.quote(&signal.pair).map(|q| q.json()),
        });
        // Written behind: an entry sent now is written `SENT` at once, and that sync makes
        // this line durable with it; one that waits is made durable when the ledger is let
        // go of, at the end of this call.
        ledger.append_behind(now, line.clone())?;
        wake_auto();
        if call == "part" {
            part(account, &ledger, venue, &book, &line, now, log)?;
        } else {
            attempt(account, &ledger, venue, &book, (&line, true), now, log)?;
        }
    }
    // An exit, and an entry too: the position of a record that has moved on is closed first.
    settle(account, &ledger, venue, record, venue.now(), log)
}

/// Why an entry is not sent now, when it may still be later.
enum Hold {
    Wait,
    Skip(&'static str),
}

/// The entry of a signal taken up: sent when its checks pass now; left for the next look
/// while a check that may pass later does not; written as not sent when it never can.
fn attempt(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    (signal, marked): (&Value, bool),
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let pair = signal["pair"].as_str().unwrap_or_default();
    let strategy = signal["strategy"]["id"].as_str().unwrap_or_default();
    let decided = signal["decided"].as_i64().unwrap_or(0);
    let quote = venue.quote(pair);
    let pip = pip_of(pair);
    let spread = quote.map(|q| ((q.ask - q.bid) / pip).round_dp(2));
    let age = quote.map(|q| now - q.at);
    let add = signal["call"] == "add";
    let held = book.role("entry").any(|p| {
        of_binding(p, strategy, pair) && matches!(book.stands(p), Stands::Entering | Stands::Held)
    });
    // An entry of this binding was sent and its result was never known: it may be filled, so no
    // entry (nor a lot added) is sent until it is. The call waits for as long as it may.
    let unsettled = book
        .role("entry")
        .any(|p| of_binding(p, strategy, pair) && book.stands(p) == Stands::Unsettled);
    // A lot is added to the trade held: the first entry of it filled, and still held. The
    // trade it is of is told by the first entry's moment (`series`).
    let series = book
        .role("entry")
        .filter(|p| of_binding(p, strategy, pair) && book.stands(p) == Stands::Held)
        .map(|p| {
            p.plan["auto"]["series"]
                .as_i64()
                .or(p.plan["auto"]["decided"].as_i64())
        })
        .next()
        .flatten();
    // An account that does not hedge: an entry the other way of one this ledger holds or
    // waits for (of another Strategy of the pair) is not sent. The broker would not refuse
    // it (it opens a second position, the other way), and what was opened by hand is not
    // looked at: nothing is asked of the broker before an entry.
    let against = book.role("entry").any(|p| {
        p.plan["pair"] == pair
            && p.steps[0]["side"] != signal["side"]
            && book.stands(p) != Stands::Over
    });
    // What keeps it from being sent now and may not later: looked at until its time ends.
    let waits = if unsettled {
        Some("ORDER_UNSETTLED")
    } else if crate::fx_live::pair_closed_for_the_weekend(pair, now) {
        // The source goes on sending the last rate through the weekend: it is not a rate an
        // order can be sent at.
        Some("MARKET_CLOSED")
    } else if quote.is_none() {
        Some("NO_RATE")
    } else if signal["rate_age_ms_most"]
        .as_i64()
        .zip(age)
        .is_some_and(|(most, age)| age > most)
    {
        Some("RATE_OLD")
    } else if dec(&signal["spread_pips_most"])
        .zip(spread)
        .is_some_and(|(most, spread)| spread > most)
    {
        Some("SPREAD_WIDE")
    } else {
        None
    };
    let mut hold = if !marked {
        // The mark was taken off, or moved to another account, while the entry waited.
        Some(Hold::Skip("UNMARKED"))
    } else if signal["waiting"] != true {
        // First seen once its bar had come: the levels of that bar were not read.
        Some(Hold::Skip("SEEN_LATE"))
    } else if add && series.is_none() {
        // The trial added to a position it held; here the first entry is not (or no longer)
        // held, so there is nothing to add to.
        Some(Hold::Skip("SERIES_NOT_HELD"))
    } else if held && !add {
        Some(Hold::Skip("HELD"))
    } else if !account.hedging && against && !add {
        Some(Hold::Skip("HEDGE"))
    } else if account.stage < 2 {
        Some(Hold::Skip("STAGE"))
    } else if now > signal["until"].as_i64().unwrap_or(0) {
        // Its time ended: for what it waited to the end, when it did.
        Some(Hold::Skip(waits.unwrap_or("LATE")))
    } else if waits.is_some() {
        Some(Hold::Wait)
    } else {
        None
    };
    // Decided before the Service started, when the fills of the last day cannot say whether its order was sent before (decided
    // longer ago than they go, or not all of them read): not taken. Not read yet: waited for.
    if hold.is_none() {
        // The ledgers were found behind the broker and nobody has said otherwise: no plan is made (the one that found it was
        // stopped and told of).
        hold = match super::behind::blocked(ledger, now) {
            Some(code) => Some(Hold::Skip(code)),
            None => match super::behind::before_start(ledger, account, venue, decided, now, log) {
                super::behind::Before::Take => None,
                super::behind::Before::Wait => Some(Hold::Wait),
                super::behind::Before::Skip(reason) => Some(Hold::Skip(reason)),
            },
        };
    }
    let facts =
        json!({"spread_pips": spread.map(text), "rate_age_ms": age, "late_ms": now - decided});
    let skip = |reason: &str| {
        log(
            json!({"event": "fx_auto_skip", "pair": pair, "strategy": strategy,
            "decided": decided, "reason": reason, "rate_age_ms": age,
            "late_ms": now - decided}),
        );
        ledger.append(
            now,
            json!({"kind": "skip", "id": signal["id"], "reason": reason, "at_send": facts}),
        )
    };
    match hold {
        Some(Hold::Skip(reason)) => return skip(reason),
        // Left for the next look.
        Some(Hold::Wait) => return Ok(()),
        None => {}
    }
    let Some(q) = quote else {
        return Ok(());
    };
    let ratio = |key: &str| {
        signal[key]
            .as_f64()
            .and_then(|d| Decimal::from_str(&d.to_string()).ok())
    };
    let (Some(size), Some(cross)) = (dec(&signal["size"]), dec(&signal["cross_pips"])) else {
        return skip("INVALID_MARK");
    };
    // A lot added is `qty` times the first entry's size, in whole units of the venue.
    let size = match signal["qty"].as_f64().filter(|_| add) {
        None => size,
        Some(qty) => {
            let lot = Decimal::from_str(&qty.to_string())
                .ok()
                .map(|qty| size * qty);
            let unit = venue.spec().ok().and_then(|spec| terms(&spec).unit);
            match (lot, unit) {
                (Some(lot), Some(unit)) if lot > Decimal::ZERO && (lot % unit).is_zero() => lot,
                _ => return skip("UNIT"),
            }
        }
    };
    // A mark kept from before the grid was asked for: its distances are not rounded to make a price, the entry is not sent.
    let guard_pips = dec(&signal["guard_stop_pips"]);
    if cross.round_dp(1) != cross || guard_pips.is_some_and(|g| g.round_dp(1) != g) {
        return skip("PRICE_STEP");
    }
    let buy = signal["side"] == "BUY";
    let one = Decimal::from(1);
    // Across the rate, toward the side that is worse for the one who orders: the limit is
    // the most the order pays. The stop and the take-profit by the rules' distances from it.
    let limit = price_toward(
        pair,
        if buy {
            q.ask + cross * pip
        } else {
            q.bid - cross * pip
        },
        !buy,
    );
    // Fitted to the grid toward the entry price: a stop no further than the rule's (the loss is no larger), a
    // take-profit no further than the rule's (it is reached no later). The trial of the rules does not fit them.
    let level = |distance: Decimal, below: bool| {
        price_toward(
            pair,
            if below {
                limit * (one - distance)
            } else {
                limit * (one + distance)
            },
            below,
        )
    };
    // The rules' own stop; with none, the one the person's mark leaves (pips from the limit).
    let guard = dec(&signal["guard_stop_pips"]).filter(|_| signal["stop"].is_null());
    let stop = ratio("stop").map(|d| level(d, buy)).or(guard.map(|pips| {
        price_toward(
            pair,
            if buy {
                limit - pips * pip
            } else {
                limit + pips * pip
            },
            buy,
        )
    }));
    let take = ratio("take").map(|d| level(d, !buy));
    // A stop the rate has already reached, where the position would be closed from (the
    // bid for a buy): the venue's answer to such a second leg is not written, so not sent.
    if stop.is_some_and(|stop| if buy { stop >= q.bid } else { stop <= q.ask }) {
        return skip("STOP_TOO_CLOSE");
    }
    // A take-profit the tick size rounds onto the limit: the venue refuses the pair.
    if take.is_some_and(|take| if buy { take <= limit } else { take >= limit }) {
        return skip("TAKE_TOO_CLOSE");
    }
    // A take-profit with no stop goes as a limit left with the new order: only to a
    // provider that says it takes one (gmo-fx takes a stop, or a stop and a limit). Sent to
    // one that does not, every such entry would be refused without a word.
    if stop.is_none()
        && take.is_some()
        && !venue
            .spec()
            .is_ok_and(|spec| terms(&spec).at_entry.iter().any(|kind| kind == "LIMIT"))
    {
        return skip("TAKE_WITHOUT_STOP");
    }
    let (stop, take) = (stop.map(text), take.map(text));
    let mut step = json!({
        "n": 1, "kind": "LIMIT", "position_effect": "OPEN",
        "side": signal["side"], "size": text(size), "price": text(limit),
        "when": "NOW", "state": "PLANNED",
    });
    if stop.is_some() || take.is_some() {
        let kind = match (&stop, &take) {
            (Some(_), Some(_)) => "OCO",
            (Some(_), None) => "STOP",
            _ => "LIMIT",
        };
        let mut protect = json!({"kind": kind});
        if let Some(price) = &stop {
            protect["stop_price"] = json!(price);
            step["stop_price"] = json!(price);
            if guard.is_some() {
                step["stop_from"] = json!("GUARD");
            }
        }
        if let Some(price) = &take {
            protect["limit_price"] = json!(price);
            step["take_price"] = json!(price);
        }
        step["protect"] = protect;
        step["entry"] = json!(if take.is_some() { "IFDOCO" } else { "IFD" });
    }
    let plan_id = new_plan_id(now);
    step["client_id"] = json!(client_id(ledger.head, &plan_id, 1, 0));
    let line = json!({
        "kind": "plan", "plan_id": plan_id, "account": account.account_id, "pair": pair,
        "action": "open", "pressed_at": now, "confirmed_at": now,
        "quote_pressed": q.json(),
        // The rate when the signal was written down: what the fill is measured against too.
        "quote_decided": signal["quote_decided"],
        "steps": [step],
        "auto": {"role": "entry", "signal": signal["id"], "strategy": signal["strategy"],
            "decided": decided, "until": signal["until"],
            "series": if add { json!(series) } else { json!(decided) },
            "lot": if add { signal["qty"].clone() } else { Value::Null }},
        "at_send": facts,
    });
    send(account, ledger, venue, line, now, log)
}

/// Writes a plan to the ledger and takes its steps.
fn send(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    mut line: Value,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    plan_line(ledger, now, &line)?;
    line["at"] = json!(now);
    log(
        json!({"event": "fx_auto_plan", "pair": line["pair"], "role": line["auto"]["role"],
        "strategy": line["auto"]["strategy"]["id"], "decided": line["auto"]["decided"],
        "late_ms": line["at_send"]["late_ms"], "rate_age_ms": line["at_send"]["rate_age_ms"]}),
    );
    let mut plan = PlanState {
        steps: line["steps"].as_array().cloned().unwrap_or_default(),
        plan: line,
        stopped: None,
    };
    wake_auto();
    advance(account, ledger, venue, &mut plan, now, log)?;
    failed(&plan, log);
    // Stopped as it was made, by the comparison with the broker (nothing was sent): the person is told (a look that finds a plan
    // stopped tells only of a plan that was running). The entries after it are left out with no plan, so this is once.
    if let Some(stopped) = plan.stopped.as_ref().filter(|s| {
        matches!(
            s["code"].as_str(),
            Some(code @ ("LEDGER_BEHIND" | "LEDGER_CHECK_UNREAD"))
                if super::behind::to_tell(ledger, code)
        )
    }) {
        log(json!({
            "event": "fx_plan_stopped", "auto": true, "pair": plan.plan["pair"],
            "action": plan.plan["action"], "code": stopped["code"],
        }));
    }
    Ok(())
}

/// Says so (once, when its steps were taken) when an exit's market order did not close the
/// position: the stop that rested was taken off before it, so the position may have none.
fn failed(plan: &PlanState, log: &dyn Fn(Value)) {
    let not_closed = plan.plan["auto"]["role"] == "exit"
        && (plan.stopped.is_some()
            || plan.steps.iter().any(|s| {
                s["kind"] == "MARKET"
                    && matches!(
                        s["state"].as_str(),
                        Some("REJECTED" | "EXPIRED" | "UNKNOWN")
                    )
            }));
    if not_closed {
        log(json!({
            "event": "fx_auto_exit_failed", "pair": plan.plan["pair"],
            "strategy": plan.plan["auto"]["strategy"]["id"],
            "code": plan.stopped.as_ref().map(|s| s["code"].clone()),
        }));
    }
}

/// Brings what is at the broker to what the calls written down say: the limit of an entry
/// whose time has ended, or whose record has moved on, is taken off (only while it is not
/// filled); a position whose record has moved on is closed at the market, its resting stop
/// taken off first. `record`: the last call written down of a Strategy of a pair (whether an
/// entry, and when decided). The caller holds the work.
fn settle(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    record: Record<'_>,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let mut book = Book::of(&ledger.lines()?);
    if part_unsettled(account, ledger, venue, &book, now, log)? {
        book = Book::of(&ledger.lines()?);
    }
    let mut held_now: Option<Vec<Position>> = None;
    for entry in book.role("entry") {
        let stands = book.stands(entry);
        // Nothing is known of an unsettled entry: no position to close, no limit to take off.
        if matches!(stands, Stands::Over | Stands::Unsettled) {
            continue;
        }
        let pair = entry.plan["pair"].as_str().unwrap_or_default();
        let strategy = entry.plan["auto"]["strategy"]["id"]
            .as_str()
            .unwrap_or_default();
        let decided = entry.plan["auto"]["decided"].as_i64().unwrap_or(0);
        // A record that cannot be read says nothing: the position is kept (its stop is with
        // the broker), and only a last call that is another one moves it on.
        // (A lot added is of the trade whose first entry was decided at its `series`: it is
        // kept while that entry is still the record's last, as the first entry itself is.)
        let series = entry.plan["auto"]["series"].as_i64().unwrap_or(decided);
        let kept = record(pair, strategy).is_none_or(|last| last == (true, series));
        let step = &entry.steps[0];
        let auto = |role: &str| {
            json!({"role": role, "of": entry.id(), "strategy": entry.plan["auto"]["strategy"],
                "decided": decided, "series": series})
        };
        // One at a time, and after one that did not go through, only after a while.
        let busy = |role: &'static str| {
            let before = book.after(role, entry.id()).count() as u32;
            let gap = AGAIN_MS
                .saturating_mul(1_i64 << before.saturating_sub(1).min(20))
                .min(AGAIN_MOST_MS);
            book.after(role, entry.id())
                .any(|p| p.state() == "RUNNING" || now - p.plan["at"].as_i64().unwrap_or(0) < gap)
        };
        if stands == Stands::Entering {
            let over = now > entry.plan["auto"]["until"].as_i64().unwrap_or(i64::MAX);
            // Sent and resting: taken off when its time has ended or its record moved on.
            let resting = matches!(step["state"].as_str(), Some("PENDING"));
            if !resting || !(over || !kept) || busy("cancel") {
                continue;
            }
            // What it is at the broker now: one filled meanwhile is held, not taken off.
            if let Some(record) = looked_up(venue, account, &step["client_id"])
                && record["state"] != "PENDING"
            {
                let mut entry = entry.clone();
                seen(ledger, &mut entry, 1, now, of_record(&record))?;
                wake_auto();
                continue;
            }
            let plan_id = new_plan_id(now);
            let line = json!({
                "kind": "plan", "plan_id": plan_id, "account": account.account_id,
                "pair": pair, "action": "cancel", "pressed_at": now, "confirmed_at": now,
                "steps": [{"n": 1, "kind": "CANCEL", "cancel": step["client_id"],
                    "entry_only": step["protect"].is_object(), "when": "NOW",
                    "state": "PLANNED",
                    "client_id": client_id(ledger.head, &plan_id, 1, 0)}],
                "auto": auto("cancel"),
                "at_send": {"why": if kept { "TIME_ENDED" } else { "RECORD_MOVED_ON" }},
            });
            send(account, ledger, venue, line, now, log)?;
            continue;
        }
        // A close sent with no known result: asked about at every look, the person told at the first, and the
        // stop that was taken off for it put again; no other close is sent while it is not known.
        if book
            .after("exit", entry.id())
            .any(|p| unknown_close(p).is_some())
            && let Some(id) = step["position"].as_str()
        {
            if held_now.is_none() {
                held_now = Some(positions(venue, account)?);
            }
            if let Some(position) = held_now
                .iter()
                .flatten()
                .find(|p| p.id == id && p.pair == pair)
                && unsettled_close(
                    account, ledger, venue, &book, entry, position, pair, now, log,
                )?
            {
                continue;
            }
        }
        // While the market is closed for the weekend the position stays as it is, its stop
        // with the broker: taking the stop off for a close that cannot be filled would leave
        // the position without it until the market opens. The first look after the open
        // closes it.
        if kept || busy("exit") || crate::fx_live::pair_closed_for_the_weekend(pair, now) {
            continue;
        }
        let Some(id) = step["position"].as_str() else {
            // Filled, and the record came without its fill: the position is asked for at the
            // reading of every [`REREAD_EVERY_MS`]. Nothing can be closed until it is known,
            // which is said once since the Service started.
            let told = {
                let mut told = lock(&NO_POSITION_TOLD);
                if told.len() > NO_POSITION_TOLD_MOST {
                    told.clear();
                }
                told.insert(format!("{}/{}", account.account_id, entry.id()))
            };
            if told {
                log(json!({
                    "event": "fx_auto_exit_failed", "pair": pair, "strategy": strategy,
                    "code": "NO_POSITION",
                }));
            }
            continue;
        };
        // What is left of the position at the broker (one call, shared by the exits of a look).
        if held_now.is_none() {
            held_now = Some(positions(venue, account)?);
        }
        let left = held_now
            .iter()
            .flatten()
            .find(|p| p.id == id && p.pair == pair);
        let Some(position) = left else {
            ledger.append(
                now,
                json!({"kind": "gone", "plan_id": entry.id(), "position": id}),
            )?;
            log(json!({"event": "fx_auto_gone", "pair": pair, "strategy": strategy}));
            continue;
        };
        let plan_id = new_plan_id(now);
        let mut steps: Vec<Value> = Vec::new();
        for guard in guards(&book.plans, id) {
            steps.push(json!({
                "n": steps.len() + 1, "kind": "CANCEL", "cancel": guard["client_id"],
                "position": id, "when": "NOW", "state": "PLANNED",
            }));
        }
        steps.push(json!({
            "n": steps.len() + 1, "kind": "MARKET", "position_effect": "CLOSE",
            "side": opposite(&position.side), "size": text(position.size), "position": id,
            "when": "NOW", "state": "PLANNED",
        }));
        for step in &mut steps {
            let n = step["n"].as_u64().unwrap_or(0);
            step["client_id"] = json!(client_id(ledger.head, &plan_id, n, 0));
        }
        let quote = venue.quote(pair);
        let line = json!({
            "kind": "plan", "plan_id": plan_id, "account": account.account_id,
            "pair": pair, "action": "close", "pressed_at": now, "confirmed_at": now,
            "quote_pressed": quote.map(|q| q.json()),
            "steps": steps, "auto": auto("exit"),
            "at_send": {
                "spread_pips": quote.map(|q| text(((q.ask - q.bid) / pip_of(pair)).round_dp(2))),
                "rate_age_ms": quote.map(|q| now - q.at),
                "record": record(pair, strategy).map(|(entry, decided)| json!({"entry": entry, "decided": decided})),
            },
        });
        send(account, ledger, venue, line, now, log)?;
    }
    // After the looks above: a position that is no more (written gone just now) may leave a stop put while its close was not known.
    later_known_told(
        account,
        ledger,
        venue,
        &Book::of(&ledger.lines()?),
        now,
        log,
    )?;
    Ok(())
}

/// What the screen shows of a trade whose close is not known (null: none is): `kind`, `since` (the close's send, ms)
/// and the state of the stop (`stop`): `RESTING` (a stop rests, the one put again), `UNVERIFIED` (the one put again
/// was sent and its result is not known), `NONE` (the rules had none), `NOT_PLACEABLE` (its value is already past
/// the rate, so it was not put), `MISSING` (none rests).
fn exit_unsettled(book: &Book, entry: &PlanState, account_id: &str) -> Value {
    let stop = |since: i64, has_stop: bool| {
        let rests = entry.steps[0]["position"]
            .as_str()
            .is_some_and(|id| !resting_now(book, id).is_empty());
        // Only what was put since the close that is not known: an older plan's answer says nothing of this.
        let unverified = book
            .after("protect", entry.id())
            .filter(|p| p.plan["at"].as_i64().unwrap_or(0) >= since)
            .any(|p| {
                p.steps
                    .iter()
                    .any(|s| matches!(s["state"].as_str(), Some("SENT" | "UNKNOWN")))
            });
        if rests {
            "RESTING"
        } else if unverified {
            "UNVERIFIED"
        } else if !has_stop {
            "NONE"
        } else if lock(&CLOSE_STOP_PAST).contains(&format!("{account_id}/{}", entry.id())) {
            "NOT_PLACEABLE"
        } else if matches!(
            lock(&STOP_NOT_PUT)
                .get(&format!("{account_id}/{}", entry.id()))
                .copied(),
            Some("NO_POSITION_NUMBER" | "POSITION_DIFFERS" | "PROTECTION_UNKNOWN" | "SIZE_UNKNOWN")
        ) {
            // Not put, and whether one rests at the broker is not known: "none" is not said.
            "UNKNOWN"
        } else {
            "MISSING"
        }
    };
    // The size of the stop that was put again (of a protect plan written since the close, or for the part), and the
    // size of the position the last look read, with the time it read it: so the screen can say what the stop is for.
    let sizes = |part: Option<&str>, since: i64| {
        let put = book
            .after("protect", entry.id())
            .filter(|p| match part {
                Some(id) => p.plan["auto"]["part"] == id,
                None => p.plan["at"].as_i64().unwrap_or(0) >= since,
            })
            .find_map(|p| {
                p.steps
                    .iter()
                    .find_map(|s| s["size"].as_str().map(str::to_owned))
            });
        let read = lock(&POSITION_READ)
            .get(&format!("{account_id}/{}", entry.id()))
            .cloned();
        json!({
            "stop_size": put,
            "position_size": read.as_ref().map(|(size, _)| size),
            "position_checked_at": read.as_ref().map(|(_, at)| at),
        })
    };
    let with = |mut row: Value, more: Value| {
        for (key, value) in more.as_object().cloned().unwrap_or_default() {
            row[key.as_str()] = value;
        }
        row
    };
    if let Some(close) = book
        .after("exit", entry.id())
        .find_map(|p| unknown_close(p).map(|i| p.steps[i].clone()))
    {
        let since = close["sent_at"].as_i64().unwrap_or(0);
        return with(
            json!({"kind": "CLOSE_UNKNOWN", "since": close["sent_at"],
                "stop": stop(since, entry.steps[0]["stop_price"].as_str().is_some()),
                "stop_not_put": lock(&STOP_NOT_PUT).get(&format!("{account_id}/{}", entry.id())).copied()}),
            sizes(None, since),
        );
    }
    if let Some((part, close)) = book
        .after("part", entry.id())
        .find_map(|p| unknown_close(p).map(|i| (p, p.steps[i].clone())))
    {
        let had = part.steps.iter().any(|s| s["when"] == "AFTER");
        let since = close["sent_at"].as_i64().unwrap_or(0);
        let mut row = with(
            json!({"kind": "PART_UNKNOWN", "since": close["sent_at"], "stop": stop(since, had),
                "stop_not_put": lock(&STOP_NOT_PUT).get(&format!("{account_id}/{}", entry.id())).copied(),
            }),
            sizes(Some(part.id()), since),
        );
        // A stop for less than the position (put for what the rules meant to leave while the list still shows the lot as it was): read
        // off the two sizes of the row, so that a start of the Service or a later list changes nothing by itself. The position not read
        // yet is taken as short, on the side of saying that some may have none.
        row["stop_short"] = match (dec(&row["stop_size"]), dec(&row["position_size"])) {
            (Some(stop), Some(held)) => json!(stop < held),
            (Some(_), None) => json!(true),
            _ => json!(false),
        };
        return row;
    }
    over_size(book, entry)
}

/// How long a stop put while a close was not known is looked after once the close is known.
const LATER_KNOWN_MS: i64 = 7 * 24 * 3_600_000;
/// How often the broker is asked about such a stop (per stop).
const LEFT_LOOK_MS: i64 = 60_000;
/// How long the worker keeps asking about such a stop after it was put.
const LEFT_WATCH_MS: i64 = 24 * 3_600_000;

/// What is known later of a close whose result was not known, when a stop was put for it meanwhile (`kind`):
///  - `STOP_LEFT`: the position is no more (the exit is known filled, or the list of positions does not show it), and the stop put
///    while the exit was not known may rest at the broker with no position;
///  - `STOP_SHORT`: a part is known not to have been filled (refused, cancelled, expired), and the stop put for it was for the
///    quantity the rules meant to leave, less than the position holds.
///
/// Nothing is put or cancelled for either: the person is told and the screen shows it, with the stop's size and where to look.
/// Null when neither. Read off the ledger alone.
fn later_known(book: &Book, entry: &PlanState, now: i64) -> Value {
    let recent = |p: &PlanState| p.plan["at"].as_i64().unwrap_or(0) >= now - LATER_KNOWN_MS;
    let open = |s: &Value| {
        matches!(s["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
            && s["position_effect"] != "OPEN"
            && matches!(
                s["state"].as_str(),
                Some("PENDING" | "PARTIALLY_FILLED" | "SENT" | "UNKNOWN")
            )
    };
    let state_of = |s: &Value| {
        if matches!(s["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED")) {
            "RESTING"
        } else {
            "UNVERIFIED"
        }
    };
    // Over: the close is known filled, or the position is no more (the list of positions does not show it, which is what a
    // close that was taken leaves).
    let closed = book.stands(entry) == Stands::Over;
    let protects = || {
        book.after("protect", entry.id())
            .filter(|p| recent(p))
            .filter_map(|p| p.steps.iter().find(|s| open(s)).map(|s| (p, s)))
    };
    if closed {
        let left = protects().find(|(p, _)| p.plan["at_send"]["why"] == "CLOSE_UNKNOWN");
        return left.map_or(Value::Null, |(p, s)| {
            json!({"kind": "STOP_LEFT", "since": p.plan["at"], "stop": state_of(s),
                "stop_size": s["size"], "position": s["position"], "stop_client_id": s["client_id"]})
        });
    }
    // The position as the ledger has it: the lot less the parts filled.
    let lot = lot_filled(&entry.steps[0]);
    let closed_parts: Decimal = book
        .after("part", entry.id())
        .flat_map(|p| p.steps.iter())
        .filter(|s| {
            s["kind"] == "MARKET" && s["position_effect"] == "CLOSE" && s["state"] == "FILLED"
        })
        .filter_map(|s| dec(&s["size"]))
        .sum();
    for part in book.after("part", entry.id()) {
        let not_filled = part.steps.iter().any(|s| {
            s["kind"] == "MARKET"
                && s["position_effect"] == "CLOSE"
                && matches!(
                    s["state"].as_str(),
                    Some("REJECTED" | "CANCELLED" | "EXPIRED" | "SKIPPED")
                )
        });
        if !not_filled {
            continue;
        }
        let short = protects()
            .filter(|(p, _)| p.plan["auto"]["part"] == part.id())
            .find_map(|(_, s)| {
                let stop = dec(&s["size"])?;
                let held = lot? - closed_parts;
                (stop < held).then_some((s, stop, held))
            });
        if let Some((s, stop, held)) = short {
            return json!({"kind": "STOP_SHORT", "since": part.plan["at"], "stop": state_of(s),
                "stop_size": text(stop), "position_size": text(held), "position": s["position"]});
        }
    }
    Value::Null
}

/// Looks, for a stop put while a close was not known that may still rest after the close is known, at what the broker says of it
/// (at most once a [`LEFT_LOOK_MS`]), and tells the person once of each (`fx_auto_stop_left`, `fx_auto_stop_short`). A stop
/// the broker shows ended is written as such, and is no more told. Nothing is cancelled or put.
fn later_known_told(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<bool, Response> {
    let mut written = false;
    for entry in book.role("entry") {
        let row = later_known(book, entry, now);
        let Some(kind) = row["kind"].as_str() else {
            continue;
        };
        let key = format!("{}/{}/{kind}", account.account_id, entry.id());
        if kind == "STOP_LEFT" {
            let checked = {
                let mut looked = lock(&LEFT_LOOKED);
                let due = looked
                    .get(&key)
                    .is_none_or(|last| now - last >= LEFT_LOOK_MS);
                due.then(|| looked.insert(key.clone(), now))
            };
            if checked.is_some()
                && let Lookup::Found(record) = lookup(venue, account, &row["stop_client_id"])
                && !matches!(
                    record["state"].as_str(),
                    Some("PENDING" | "PARTIALLY_FILLED" | "SENT" | "UNKNOWN")
                )
                && let Some(plan) = book.after("protect", entry.id()).find(|p| {
                    p.steps
                        .iter()
                        .any(|s| s["client_id"] == row["stop_client_id"])
                })
            {
                let n = plan
                    .steps
                    .iter()
                    .find(|s| s["client_id"] == row["stop_client_id"])
                    .and_then(|s| s["n"].as_u64())
                    .unwrap_or(1);
                let mut plan = plan.clone();
                seen(ledger, &mut plan, n, now, of_record(&record))?;
                written = true;
                continue;
            }
        }
        if lock(&CLOSE_TOLD).insert(key) {
            log(json!({
                "event": if kind == "STOP_LEFT" { "fx_auto_stop_left" } else { "fx_auto_stop_short" },
                "pair": entry.plan["pair"], "strategy": entry.plan["auto"]["strategy"]["id"],
            }));
        }
    }
    Ok(written)
}

/// A part closed that was not sent for being more than the lots held (`OVER_SIZE`), while it stands: the trade
/// is not over and no later close of the binding (a part or an exit decided after the call) was made. `wanted` is
/// what the rules asked to close, `held` what the ledger's fills leave of the binding's lots (the lots' sizes less
/// the parts filled; the broker's own count is not kept, so it may differ if a position was changed outside).
fn over_size(book: &Book, entry: &PlanState) -> Value {
    let strategy = &entry.plan["auto"]["strategy"]["id"];
    let pair = &entry.plan["pair"];
    let latest = book
        .over
        .iter()
        .filter(|s| s["strategy"]["id"] == *strategy && s["pair"] == *pair)
        .max_by_key(|s| s["decided"].as_i64().unwrap_or(0));
    let Some(call) = latest else {
        return Value::Null;
    };
    let decided = call["decided"].as_i64().unwrap_or(0);
    let later = book.plans.iter().any(|p| {
        matches!(p.plan["auto"]["role"].as_str(), Some("part" | "exit"))
            && p.plan["auto"]["strategy"]["id"] == *strategy
            && p.plan["pair"] == *pair
            && p.plan["auto"]["decided"].as_i64().unwrap_or(0) > decided
    });
    if later {
        return Value::Null;
    }
    let wanted = dec(&call["size"])
        .zip(
            call["qty"]
                .as_f64()
                .and_then(|q| Decimal::from_str(&q.to_string()).ok()),
        )
        .map(|(size, qty)| size * qty);
    let held: Decimal = book
        .role("entry")
        .filter(|p| {
            of_binding(
                p,
                strategy.as_str().unwrap_or_default(),
                pair.as_str().unwrap_or_default(),
            )
        })
        .filter(|p| book.stands(p) == Stands::Held)
        .map(|lot| {
            let size = lot_filled(&lot.steps[0]).unwrap_or_default();
            let closed: Decimal = book
                .after("part", lot.id())
                .flat_map(|p| p.steps.iter())
                .filter(|s| s["kind"] == "MARKET" && s["state"] == "FILLED")
                .filter_map(|s| dec(&s["size"]))
                .sum();
            (size - closed).max(Decimal::ZERO)
        })
        .sum();
    json!({"kind": "OVER_SIZE", "since": decided, "stop": Value::Null,
        "wanted": wanted.map(text), "held": text(held)})
}

/// The stops and take-profits the ledger shows resting on the position, less the ones a cancel of the ledger took
/// off (a cancel that went through is known even while the broker's list cannot be read to show it).
fn resting_now<'a>(book: &'a Book, position: &str) -> Vec<&'a Value> {
    let cancelled: std::collections::BTreeSet<&str> = book
        .plans
        .iter()
        .flat_map(|p| &p.steps)
        .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED")
        .filter_map(|s| s["cancel"].as_str())
        .collect();
    guards(&book.plans, position)
        .into_iter()
        .filter(|g| {
            !g["client_id"]
                .as_str()
                .is_some_and(|id| cancelled.contains(id))
        })
        .collect()
}

/// The step of a plan that closes at the market and has no known result (sent, or sent with no answer).
fn unknown_close(plan: &PlanState) -> Option<usize> {
    plan.steps.iter().position(|s| {
        s["kind"] == "MARKET"
            && s["position_effect"] == "CLOSE"
            && matches!(s["state"].as_str(), Some("SENT" | "UNKNOWN"))
    })
}

/// Whether a close sent for the entry `entry` with no known result is still not known (so that no other is sent).
/// Each look asks the broker about it; what is found is written to the ledger. A close found at the broker or
/// filled is not sent again; one found refused, cancelled or expired did not close, and the next may be sent. No
/// record, or a list that is not read, is not "not taken" (a list may leave out the orders that are filled, and
/// how late one shows is not written): nothing is sent, however long it takes. While it is not known the person is
/// told at the first look, and the stop taken off for it is put again (see [`put_stop_again`]).
/// `position` is the one held now.
#[allow(clippy::too_many_arguments)]
fn unsettled_close(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    entry: &PlanState,
    position: &Position,
    pair: &str,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<bool, Response> {
    let mut waiting = false;
    for old in book.after("exit", entry.id()) {
        let Some(index) = unknown_close(old) else {
            continue;
        };
        let close = old.steps[index].clone();
        let n = close["n"].as_u64().unwrap_or(0);
        let sent = close["sent_at"].as_i64().unwrap_or(now);
        let mut old = old.clone();
        // Whether the broker's own record of the close was read (it stands or is filled): what it says is known, so no stop is put
        // for a position that is being closed or is closed. Only a close of which the broker says nothing (no record, or a record
        // that cannot be read) is put a stop again for.
        let mut record_read = false;
        let here = match lookup(venue, account, &close["client_id"]) {
            Lookup::Found(record) => {
                let changed = of_record(&record);
                let state = changed["state"].as_str().unwrap_or_default().to_owned();
                seen(ledger, &mut old, n, now, changed)?;
                record_read = true;
                !matches!(state.as_str(), "REJECTED" | "CANCELLED" | "EXPIRED")
            }
            Lookup::Absent | Lookup::Failed => true,
        };
        if !here {
            continue;
        }
        waiting = true;
        lock(&POSITION_READ).insert(
            format!("{}/{}", account.account_id, entry.id()),
            (text(position.size), now),
        );
        // The stop that was taken off is put again only when the broker says nothing of the close (no record, or one that cannot be
        // read) and everything [`put_stop_again`] asks is so; otherwise it is not put, and the person is told why (below).
        let tried = if record_read {
            Ok(StopPut::NotPut("CLOSE_KNOWN"))
        } else {
            put_stop_again(
                account,
                ledger,
                venue,
                book,
                entry,
                position,
                (sent, dec(&close["size"])),
                now,
                log,
            )
        };
        let key = format!("{}/{}", account.account_id, entry.id());
        match &tried {
            Ok(StopPut::NotPut(why)) => {
                lock(&STOP_NOT_PUT).insert(key.clone(), why);
            }
            _ => {
                lock(&STOP_NOT_PUT).remove(&key);
            }
        }
        // The person is told once the stop is (not) put, with what became of it: and once more when a stop that was put is no
        // longer known to rest.
        let state = match (&tried, Book::of(&ledger.lines()?)) {
            (Ok(StopPut::Put), fresh) => stop_state(&fresh, entry, &account.account_id),
            (Ok(_), _) => stop_state(book, entry, &account.account_id),
            (Err(_), _) => "UNKNOWN",
        };
        tell_stop(
            (&account.account_id, old.id()),
            "fx_auto_exit_unsettled",
            (
                &Value::String(pair.to_owned()),
                &entry.plan["auto"]["strategy"]["id"],
            ),
            state,
            log,
        );
        tried?;
    }
    Ok(waiting)
}

/// While a close is not known, the stop taken off for it is put again, by the position's number, at the value it
/// had (the entry's own), once for each such close. If the close is still alive at the broker its size is held and
/// the broker refuses the stop; if it was filled the position is gone and the broker refuses it: either way nothing
/// is opened (an order that closes a position by its number opens none). A value the rate has already passed is not
/// put (the broker would take it at once as a close): the screen says so.
#[allow(clippy::too_many_arguments)]
fn put_stop_again(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    entry: &PlanState,
    position: &Position,
    (since, close_size): (i64, Option<Decimal>),
    now: i64,
    log: &dyn Fn(Value),
) -> Result<StopPut, Response> {
    let key = format!("{}/{}", account.account_id, entry.id());
    lock(&CLOSE_STOP_PAST).remove(&key);
    // The rules had no stop: none was taken off.
    let Some(price) = entry.steps[0]["stop_price"]
        .as_str()
        .and_then(|p| dec(&json!(p)))
    else {
        return Ok(StopPut::NoStop);
    };
    // One rests already, or one was put for this close (once for each close that is not known, whatever the looks or a restart: the
    // plan of it is in the ledger before anything is sent).
    if !resting_now(book, &position.id).is_empty()
        || book
            .after("protect", entry.id())
            .any(|p| p.plan["at"].as_i64().unwrap_or(0) >= since)
    {
        return Ok(StopPut::Has);
    }
    // Only a close of a position by its number, of the position the stop was on: the same account, pair, side, number and size. A
    // stop with no number would close a quantity of whatever is held (a sale with no position to close could open a new one).
    if position.id.is_empty() || entry.steps[0]["position"] != position.id.as_str() {
        return Ok(StopPut::NotPut("NO_POSITION_NUMBER"));
    }
    if position.pair != entry.plan["pair"] || position.side != entry.steps[0]["side"] {
        return Ok(StopPut::NotPut("POSITION_DIFFERS"));
    }
    // The stop goes on the quantity the close was for, which is what the stop that was taken off guarded. A position that holds
    // another quantity now (the close may be filled in part, and the rest of it may still fill) gets no stop of that quantity: one
    // for what is read now would be left on a position that is gone when the rest of the close fills. The screen says none rests.
    if close_size != Some(position.size) {
        log(json!({"event": "fx_auto_stop_not_put_size_differs", "pair": position.pair}));
        return Ok(StopPut::NotPut("SIZE_DIFFERS"));
    }
    let long = position.side == "BUY";
    let passed = venue
        .quote(&position.pair)
        .is_some_and(|q| if long { price >= q.bid } else { price <= q.ask });
    if passed {
        lock(&CLOSE_STOP_PAST).insert(key);
        return Ok(StopPut::NotPut("NOT_PLACEABLE"));
    }
    // Nothing else closes the position at the broker (the stop that was taken off may rest still: its cancel was answered as done).
    // What cannot be read is not "none": nothing is sent blind.
    if guard_rests_at_broker(
        venue,
        account,
        &json!({"position": position.id}),
        &BTreeSet::new(),
    ) != Some(false)
    {
        return Ok(StopPut::NotPut("PROTECTION_UNKNOWN"));
    }
    send_protect(
        account,
        ledger,
        venue,
        entry,
        position,
        position.size,
        (Some(json!({"price": text(price)})), None),
        ("CLOSE_UNKNOWN", None),
        now,
        log,
    )?;
    Ok(StopPut::Put)
}

/// What came of the stop for a close that is not known, at one look.
#[derive(Debug, PartialEq)]
enum StopPut {
    /// Sent now.
    Put,
    /// One rests already, or one was put for this close before.
    Has,
    /// The rules had no stop.
    NoStop,
    /// Not put, and why (`NO_POSITION_NUMBER`, `POSITION_DIFFERS`, `SIZE_DIFFERS`, `NOT_PLACEABLE`, `PROTECTION_UNKNOWN`, `CLOSE_KNOWN`).
    NotPut(&'static str),
}

/// Why the stop for a close that is not known was not put, by `"{account}/{entry plan}"`, as the last look left it (memory only: the
/// next look asks again). The screen says it (`stop_not_put`), and whether the state of the stop is known (`UNKNOWN`).
static STOP_NOT_PUT: Mutex<std::collections::BTreeMap<String, &'static str>> =
    Mutex::new(std::collections::BTreeMap::new());
/// What the person was last told of the stop of a close that is not known, by `"{account}/{exit plan}"` (memory only).
static STOP_TOLD: Mutex<std::collections::BTreeMap<String, &'static str>> =
    Mutex::new(std::collections::BTreeMap::new());

/// The quantity of the stop put for a part of a close, and whether it is short of the position (the list still shows what it was
/// before the part, and the stop is for what would be left). `meant` is what the rules meant to leave and `part` what the part
/// was, both the plan's (where one is not read nothing is made up from the list, or the comparison would always hold); `listed` is the
/// quantity the list of positions shows; `known`: the part is known to be filled, refused or not sent.
///  - the list shows `meant`: `meant`;
///  - the list shows `meant` + the part (as before the part): not known, `meant` and short; known, what the list shows;
///  - any other quantity: none.
///
/// The quantity is decided here, and only here (one place to change).
pub(super) fn part_stop_size(
    meant: Option<Decimal>,
    part: Option<Decimal>,
    listed: Decimal,
    known: bool,
) -> Result<(Decimal, bool), &'static str> {
    let Some(meant) = meant else {
        return Err("SIZE_UNKNOWN");
    };
    if listed == meant {
        Ok((meant, false))
    } else if part.is_some_and(|part| meant + part == listed) {
        Ok(if known {
            (listed, false)
        } else {
            (meant, true)
        })
    } else {
        Err("SIZE_DIFFERS")
    }
}

/// What the screen says of a stop that was not put, by why (`UNKNOWN`: whether one rests at the broker is not known).
fn not_put_state(why: &str) -> &'static str {
    match why {
        "NO_POSITION_NUMBER" | "POSITION_DIFFERS" | "PROTECTION_UNKNOWN" | "SIZE_UNKNOWN" => {
            "UNKNOWN"
        }
        "NOT_PLACEABLE" => "NOT_PLACEABLE",
        _ => "MISSING",
    }
}

/// Tells the person (a line of the currency log that the notifier takes) that a close or a part of it is not known, and what became
/// of the stop that was taken off for it (`stop`: the state the screen says). Once for each; and once more when a stop that was put
/// is no longer known to rest.
fn tell_stop(
    (account_id, plan_id): (&str, &str),
    event: &str,
    (pair, strategy): (&Value, &Value),
    state: &'static str,
    log: &dyn Fn(Value),
) {
    let before = lock(&STOP_TOLD).insert(format!("{account_id}/{plan_id}"), state);
    let rests = |state: &str| state.starts_with("RESTING");
    if before.is_none() || (before.is_some_and(rests) && !rests(state)) {
        log(json!({"event": event, "pair": pair, "strategy": strategy, "stop": state}));
    }
}

/// The state of the stop of an entry whose close is not known, as the screen says it (`exit_unsettled`'s `stop`).
fn stop_state(book: &Book, entry: &PlanState, account_id: &str) -> &'static str {
    let row = exit_unsettled(book, entry, account_id);
    match row["stop"].as_str() {
        Some("RESTING") if row["stop_short"] == true => "RESTING_SHORT",
        Some("RESTING") => "RESTING",
        Some("UNVERIFIED") => "UNVERIFIED",
        Some("NONE") => "NONE",
        Some("NOT_PLACEABLE") => "NOT_PLACEABLE",
        Some("UNKNOWN") => "UNKNOWN",
        _ => "MISSING",
    }
}

/// A stop (and take-profit) put on the position by its number, as a plan of its own (`role: protect`) of the
/// entry `entry`: `size` of it, `levels` the stop and the take. `why`: what it is for, and the plan of the part
/// whose close is not known when it is for that.
#[allow(clippy::too_many_arguments)]
fn send_protect(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    entry: &PlanState,
    position: &Position,
    size: Decimal,
    levels: (Option<Value>, Option<Value>),
    why: (&str, Option<&str>),
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let plan_id = new_plan_id(now);
    let mut step = guard_step(1, &position.side, size, levels.0, levels.1);
    step["position"] = json!(position.id);
    step["when"] = json!("NOW");
    step["client_id"] = json!(client_id(ledger.head, &plan_id, 1, 0));
    let mut auto = json!({"role": "protect", "of": entry.id(), "strategy": entry.plan["auto"]["strategy"],
        "decided": entry.plan["auto"]["decided"], "series": entry.plan["auto"]["series"]});
    if let Some(part) = why.1 {
        auto["part"] = json!(part);
    }
    let line = json!({
        "kind": "plan", "plan_id": plan_id, "account": account.account_id,
        "pair": position.pair, "action": "protect", "pressed_at": now, "confirmed_at": now,
        "steps": [step],
        "auto": auto,
        "at_send": {"why": why.0},
    });
    send(account, ledger, venue, line, now, log)
}

/// A part of the trade closed (`scale_out`, a lot's `max_bars`): `qty` times the first
/// entry's size, from the oldest lot on, at the market, as the close by hand is (the lot's
/// resting stop and take-profit taken off first, and put again, at the same prices, on what is
/// left of it). A lot that was closed by the stop or the take-profit left with the broker is
/// not closed again: the order that rests there did it. A part that cannot be sent now is
/// written off, not tried again: the next calls are counted from the trade as the trial has
/// it, and a part sent late would be one the trial did not make. The caller holds the work.
fn part(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    signal: &Value,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let pair = signal["pair"].as_str().unwrap_or_default();
    let strategy = signal["strategy"]["id"].as_str().unwrap_or_default();
    let decided = signal["decided"].as_i64().unwrap_or(0);
    let skip = |reason: &str| {
        log(
            json!({"event": "fx_auto_skip", "pair": pair, "strategy": strategy,
            "decided": decided, "reason": reason, "call": "part", "late_ms": now - decided}),
        );
        ledger.append(
            now,
            json!({"kind": "skip", "id": signal["id"], "reason": reason}),
        )
    };
    // A level of a lot left with the broker (the stop, the take-profit) is its own to fill.
    if matches!(signal["reason"].as_str(), Some("STOP" | "TAKE")) {
        return skip("BROKER_LEVEL");
    }
    if crate::fx_live::pair_closed_for_the_weekend(pair, now) {
        return skip("MARKET_CLOSED");
    }
    let (Some(size), Some(qty)) = (
        dec(&signal["size"]),
        signal["qty"]
            .as_f64()
            .and_then(|qty| Decimal::from_str(&qty.to_string()).ok()),
    ) else {
        return skip("INVALID_MARK");
    };
    let unit = venue.spec().ok().and_then(|spec| terms(&spec).unit);
    let mut rest = size * qty;
    if unit.is_none_or(|unit| rest <= Decimal::ZERO || !(rest % unit).is_zero()) {
        return skip("UNIT");
    }
    let held = positions(venue, account)?;
    // What the binding holds is not known while an entry of it has no known result, or a close of one of its lots
    // has none: nothing is closed on a guess (a part is never tried again, so it is not sent now).
    let binding: Vec<&PlanState> = book
        .role("entry")
        .filter(|p| of_binding(p, strategy, pair))
        .collect();
    if binding.iter().any(|p| book.stands(p) == Stands::Unsettled) {
        return skip("ORDER_UNSETTLED");
    }
    // The lots held of the binding, the oldest first (the plans are in the order written).
    let mut lots: Vec<&PlanState> = binding
        .into_iter()
        .filter(|p| book.stands(p) == Stands::Held)
        .collect();
    if lots.iter().any(|p| close_unknown_of(book, p).is_some()) {
        return skip("CLOSE_UNSETTLED");
    }
    lots.sort_by_key(|p| p.plan["auto"]["decided"].as_i64().unwrap_or(0));
    // More than the lots hold is not closed "up to what is held": nothing is sent, no stop is taken off, and the
    // person is told (the rules' own numbers and the broker's no longer agree, which the trial cannot show).
    let on_hand: Vec<&Position> = lots
        .iter()
        .filter_map(|lot| {
            let id = lot.steps[0]["position"].as_str()?;
            held.iter().find(|p| p.id == id && p.pair == pair)
        })
        .collect();
    if on_hand.is_empty() {
        return skip("NO_LOT");
    }
    if rest > on_hand.iter().map(|p| p.size).sum::<Decimal>() {
        log(
            json!({"event": "fx_auto_part_over", "pair": pair, "strategy": strategy,
            "decided": decided}),
        );
        return skip("OVER_SIZE");
    }
    let mut sent = false;
    for lot in lots {
        if rest <= Decimal::ZERO {
            break;
        }
        let Some(id) = lot.steps[0]["position"].as_str() else {
            continue;
        };
        let Some(position) = held.iter().find(|p| p.id == id && p.pair == pair) else {
            continue;
        };
        let size = rest.min(position.size);
        rest -= size;
        let plan_id = new_plan_id(now);
        let mut steps: Vec<Value> = Vec::new();
        let resting = guards(&book.plans, id);
        for guard in &resting {
            steps.push(json!({
                "n": steps.len() + 1, "kind": "CANCEL", "cancel": guard["client_id"],
                "position": id, "when": "NOW", "state": "PLANNED",
            }));
        }
        let close = steps.len() as u64 + 1;
        steps.push(json!({
            "n": close, "kind": "MARKET", "position_effect": "CLOSE",
            "side": opposite(&position.side), "size": text(size), "position": id,
            "when": "NOW", "state": "PLANNED",
        }));
        // What guarded the lot guards what is left of it, at the same prices.
        if let Some(guard) = resting.first().filter(|_| size < position.size) {
            let price = |key: &str| guard[key].as_str().map(|price| json!({"price": price}));
            let mut step = guard_step(
                close + 1,
                &position.side,
                position.size - size,
                price("stop_price"),
                price("take_price"),
            );
            step["position"] = json!(id);
            step["when"] = json!("AFTER");
            step["of"] = json!(close);
            steps.push(step);
        }
        for step in &mut steps {
            let n = step["n"].as_u64().unwrap_or(0);
            step["client_id"] = json!(client_id(ledger.head, &plan_id, n, 0));
        }
        let quote = venue.quote(pair);
        let line = json!({
            "kind": "plan", "plan_id": plan_id, "account": account.account_id,
            "pair": pair, "action": "close", "pressed_at": now, "confirmed_at": now,
            "quote_pressed": quote.map(|q| q.json()),
            "steps": steps,
            "auto": {"role": "part", "of": lot.id(), "signal": signal["id"],
                "strategy": signal["strategy"], "decided": decided,
                "series": lot.plan["auto"]["series"], "qty": signal["qty"]},
            "at_send": {
                "spread_pips": quote.map(|q| text(((q.ask - q.bid) / pip_of(pair)).round_dp(2))),
                "rate_age_ms": quote.map(|q| now - q.at),
                "late_ms": now - decided, "reason": signal["reason"],
            },
        });
        send(account, ledger, venue, line, now, log)?;
        sent = true;
    }
    if !sent {
        return skip("NO_LOT");
    }
    Ok(())
}

/// The close of the lot `entry` that has no known result, if one has: its exit, or a part of it (the step).
fn close_unknown_of(book: &Book, entry: &PlanState) -> Option<Value> {
    ["exit", "part"].into_iter().find_map(|role| {
        book.after(role, entry.id())
            .find_map(|p| unknown_close(p).map(|i| p.steps[i].clone()))
    })
}

/// A part closed whose result is not known (the plan stopped for want of an answer): its stop and take-profit were
/// taken off before it and the plan, stopped, never puts them back, so the lot is left with none, whether the part
/// was taken or not. They are put again here, once for each such part, by the position's number, at the same
/// values, for what is left of the lot if the part was taken and never for more than the position holds: the size
/// the plan meant (the lot less the part) while the part is not known, the position's own once it is. The part
/// itself is never sent again. The person is told at the first look. Returns whether the ledger was written.
fn part_unsettled(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    book: &Book,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<bool, Response> {
    let mut written = false;
    let mut held: Option<Vec<Position>> = None;
    for old in book.role("part") {
        let Some(after) = old
            .steps
            .iter()
            .find(|s| s["when"] == "AFTER" && s["state"] == "PLANNED")
            .cloned()
        else {
            continue;
        };
        // Only a plan that has stopped before it put the stop back.
        if old.state() == "RUNNING" {
            continue;
        }
        let Some(close) = old
            .steps
            .iter()
            .position(|s| s["kind"] == "MARKET")
            .map(|i| old.steps[i].clone())
        else {
            continue;
        };
        let Some(entry) = book.plans.iter().find(|p| p.id() == old.plan["auto"]["of"]) else {
            continue;
        };
        if book.stands(entry) != Stands::Held {
            continue;
        }
        let mut old = old.clone();
        let mut known = false;
        if matches!(close["state"].as_str(), Some("SENT" | "UNKNOWN")) {
            if let Lookup::Found(record) = lookup(venue, account, &close["client_id"]) {
                let n = close["n"].as_u64().unwrap_or(0);
                seen(ledger, &mut old, n, now, of_record(&record))?;
                written = true;
                known = !matches!(
                    record["state"].as_str(),
                    Some("SENT" | "UNKNOWN" | "PENDING")
                );
            }
        } else {
            // Not sent, or refused: known.
            known = true;
        }
        // The person is told of a part that is not known once what became of its stop is (not) put (see [`tell_stop`]).
        let told_as = |state: &'static str| {
            if !known {
                tell_stop(
                    (&account.account_id, old.id()),
                    "fx_auto_part_unsettled",
                    (&old.plan["pair"], &entry.plan["auto"]["strategy"]["id"]),
                    state,
                    log,
                );
            }
        };
        let positions = match &held {
            Some(held) => held.clone(),
            None => {
                let read = positions(venue, account)?;
                held = Some(read.clone());
                read
            }
        };
        let Some(id) = after["position"].as_str() else {
            told_as("UNKNOWN");
            continue;
        };
        let Some(position) = positions.iter().find(|p| p.id == id) else {
            told_as("UNKNOWN");
            continue;
        };
        if !known {
            lock(&POSITION_READ).insert(
                format!("{}/{}", account.account_id, entry.id()),
                (text(position.size), now),
            );
        }
        if !resting_now(book, id).is_empty()
            || book
                .after("protect", entry.id())
                .any(|p| p.plan["auto"]["part"] == old.id())
        {
            told_as(stop_state(book, entry, &account.account_id));
            continue;
        }
        // What the rules meant to leave (`meant`) and what the part was (`part`) are the plan's: where one is not read, nothing is made up
        // from what the list of positions says (it would make the comparison below always hold), and no stop is put.
        let meant = dec(&after["size"]);
        let part = dec(&close["size"]);
        let not_put_key = format!("{}/{}", account.account_id, entry.id());
        let decided = part_stop_size(meant, part, position.size, known);
        if !known {
            // The same the other conditions of [`put_stop_again`] ask: the position by its number, the same pair and side, and no order
            // of the broker's that closes it.
            let why = if position.id.is_empty()
                || entry.steps[0]["position"] != position.id.as_str()
            {
                Some("NO_POSITION_NUMBER")
            } else if position.pair != entry.plan["pair"] || position.side != entry.steps[0]["side"]
            {
                Some("POSITION_DIFFERS")
            } else if let Err(why) = decided {
                Some(why)
            } else if guard_rests_at_broker(
                venue,
                account,
                &json!({"position": position.id}),
                &BTreeSet::new(),
            ) != Some(false)
            {
                Some("PROTECTION_UNKNOWN")
            } else {
                None
            };
            if let Some(why) = why {
                lock(&STOP_NOT_PUT).insert(not_put_key, why);
                told_as(not_put_state(why));
                continue;
            }
        } else if let Err(why) = decided {
            lock(&STOP_NOT_PUT).insert(not_put_key, why);
            continue;
        }
        let Ok((size, _short)) = decided else {
            continue;
        };
        lock(&STOP_NOT_PUT).remove(&not_put_key);
        let level = |key: &str| after[key].as_str().map(|price| json!({"price": price}));
        let (stop, take) = (level("stop_price"), level("take_price"));
        // A stop the rate has already passed is not put (the broker would take it as a close at once).
        let long = position.side == "BUY";
        let passed = stop
            .as_ref()
            .and_then(|s| dec(&s["price"]))
            .is_some_and(|price| {
                venue
                    .quote(&position.pair)
                    .is_some_and(|q| if long { price >= q.bid } else { price <= q.ask })
            });
        let past_key = format!("{}/{}", account.account_id, entry.id());
        lock(&CLOSE_STOP_PAST).remove(&past_key);
        if passed {
            lock(&CLOSE_STOP_PAST).insert(past_key);
            told_as("NOT_PLACEABLE");
            continue;
        }
        send_protect(
            account,
            ledger,
            venue,
            entry,
            position,
            size,
            (stop, take),
            ("PART_UNKNOWN", Some(old.id())),
            now,
            log,
        )?;
        written = true;
        if !known {
            let fresh = Book::of(&ledger.lines()?);
            told_as(stop_state(&fresh, entry, &account.account_id));
        }
    }
    Ok(written)
}

/// The entries whose exit could not be sent for want of their position, as told since the
/// Service started (account and plan; emptied when it has grown past any use).
static NO_POSITION_TOLD: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());
const NO_POSITION_TOLD_MOST: usize = 4_096;
/// When the broker was last asked about a stop that may rest with no position ([`later_known_told`]), by account, plan and kind.
static LEFT_LOOKED: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());
/// The stops put while a close was not known that the person was told of once the close is known ([`later_known_told`]), as told
/// since the Service started.
static CLOSE_TOLD: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());
/// The trades whose stop could not be put again while a close is not known, because its value is already past the
/// rate (account and plan of the entry; read by the screen's field, rebuilt at every look).
/// The size of the position of a trade whose close is not known, as the last look read it, and when (UTC ms), by
/// `"{account}/{entry plan}"`: what the screen shows beside the stop that was put again. Memory only.
static POSITION_READ: Mutex<std::collections::BTreeMap<String, (String, i64)>> =
    Mutex::new(std::collections::BTreeMap::new());

static CLOSE_STOP_PAST: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());

/// Whether anything of the ledger still needs a look: a signal neither ordered for nor
/// written off, a plan on its way, a limit resting, a position held.
fn open(book: &Book, now: i64) -> bool {
    !book.waiting.is_empty()
        || book.plans.iter().any(|p| p.state() == "RUNNING")
        || book.role("entry").any(|p| {
            book.stands(p) != Stands::Over
                // A stop put while the exit was not known that may still rest is asked about for a day after it was put.
                || later_known(book, p, now)["since"]
                    .as_i64()
                    .is_some_and(|since| now - since < LEFT_WATCH_MS)
        })
}

/// An entry sent with no known result is let go: the `gone` line a position found missing at
/// the broker gets (nothing is read of it again), and a line of the currency log with why.
fn let_go(
    ledger: &Ledger,
    plan: &PlanState,
    why: &str,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    ledger.append(
        now,
        json!({"kind": "gone", "plan_id": plan.id(), "position": plan.steps[0]["position"]}),
    )?;
    log(json!({
        "event": "fx_auto_gone", "pair": plan.plan["pair"],
        "strategy": plan.plan["auto"]["strategy"]["id"], "reason": why,
    }));
    Ok(())
}

/// The entries whose holding back was told since the Service started (account and plan).
static UNSETTLED_TOLD: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());

/// How long before an entry was sent a position may have been opened (by the broker's clock) to be taken for the
/// entry's: the machine's clock and the broker's are not the same, and a machine whose clock is ahead (its time not
/// kept) sends an entry at a time after the broker's own for the fill. Ten minutes, the time a "no record" waits.
const OPENED_BEFORE_SEND_MS: i64 = NO_RECORD_FOR_MS;

/// What the broker's positions show of an entry sent with no known result ([`appeared`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Appeared {
    /// A position of the entry's pair and side stands that was opened since the entry was sent and is in no plan of
    /// the ledger: it may be the entry's fill.
    Yes,
    /// Positions were read and none is such.
    No,
    /// The positions could not be read.
    Unread,
}

/// What the looks at an unsettled entry found of the broker's positions (account and plan): the screen's reading of
/// the entry ([`read`]) and the time the positions have not been read for. Held in memory: it is made again by the
/// first look after a start, so no more is written down.
#[derive(Clone, Copy, Default)]
struct Reading {
    /// The last time the positions were read, and what they showed ([`Appeared::Yes`] or [`Appeared::No`]).
    read: Option<(i64, Appeared)>,
    /// When the first look since the last reading found the positions unreadable; none while they are read.
    unread_since: Option<i64>,
}

static APPEARED: Mutex<std::collections::BTreeMap<String, Reading>> =
    Mutex::new(std::collections::BTreeMap::new());

/// The entries whose positions have not been read for [`NO_RECORD_FOR_MS`] and whose person was told so, since the
/// Service started (account and plan).
static UNREAD_TOLD: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());

fn appeared_key(account: &str, plan: &PlanState) -> String {
    format!("{account}/{}", plan.id())
}

/// Whether a position of the pair and side of the entry `plan` stands that was opened since it was
/// sent ([`OPENED_BEFORE_SEND_MS`] before it, for the clocks) and is in no plan of the ledger: the broker may
/// have filled the entry though its list shows no record of it.
fn appeared(held: Option<&[Position]>, book: &Book, plan: &PlanState) -> Appeared {
    let Some(held) = held else {
        return Appeared::Unread;
    };
    let known: std::collections::BTreeSet<&str> = book
        .plans
        .iter()
        .flat_map(|p| p.steps.iter())
        .filter_map(|step| step["position"].as_str())
        .collect();
    let sent = plan.plan["at"].as_i64().unwrap_or(0);
    let side = plan.steps[0]["side"].as_str().unwrap_or_default();
    // A time that cannot be read is counted: it is not shown to be before the send.
    let any = held.iter().any(|p| {
        p.pair == plan.plan["pair"].as_str().unwrap_or_default()
            && p.side == side
            && !known.contains(p.id.as_str())
            && ms_of(&p.opened_at)
                .as_i64()
                .is_none_or(|opened| opened >= sent - OPENED_BEFORE_SEND_MS)
    });
    if any { Appeared::Yes } else { Appeared::No }
}

/// A person took the mark of a binding off (or moved it to another account) at the screen: the
/// entries of it that were sent with no known result are let go, so that a mark put on again
/// starts from what the person saw at the broker. The caller holds nothing.
pub(crate) fn released(
    data_root: &Path,
    account_id: &str,
    (pair, strategy): (&str, &str),
    now: i64,
) -> Result<(), Response> {
    let ledger = ledger(data_root, account_id);
    let _work = lock(&WORK);
    let book = Book::of(&ledger.lines()?);
    for plan in book.role("entry") {
        if of_binding(plan, strategy, pair) && book.stands(plan) == Stands::Unsettled {
            let_go(&ledger, plan, "RELEASED_BY_PERSON", now, &|line| {
                crate::fx_view::fx_log(data_root, line)
            })?;
        }
    }
    Ok(())
}

/// One look at an account's ledger: the next steps of its plans, the orders that rest read
/// again (every [`REREAD_EVERY_MS`], and at once the first time since the Service started:
/// what was left open when it stopped is found here), the entries that waited, and
/// [`settle`]. Whether anything is still open, and whether a plan stopped in this look.
pub(crate) fn tick(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    record: Record<'_>,
    log: &dyn Fn(Value),
) -> Result<bool, Response> {
    let ledger = ledger(data_root, &account.account_id);
    let _work = lock(&WORK);
    let now = venue.now();
    if !open(&Book::of(&ledger.lines()?), now) {
        return Ok(false);
    }
    let due = {
        let mut read = lock(&REREAD);
        let last = read.get(&ledger.dir).copied();
        let due = last.is_none_or(|at| now - at >= REREAD_EVERY_MS);
        if due {
            read.insert(ledger.dir.clone(), now);
        }
        due
    };
    let (mut plans, _) = fold(&ledger.lines()?);
    if due {
        reread(account, &ledger, venue, now)?;
        // An entry sent with no known result: its record may show later (the broker took it
        // after all), and is taken up then. Asked for as long as it stands.
        let book = Book::of(&ledger.lines()?);
        let unsettled = |plan: &PlanState| {
            plan.plan["auto"]["role"] == "entry" && book.stands(plan) == Stands::Unsettled
        };
        // The positions are read once for the entries of the account (what each says of them is told from it).
        let held: Option<Vec<Position>> = plans
            .iter()
            .any(&unsettled)
            .then(|| positions(venue, account).ok())
            .flatten();
        for plan in &mut plans {
            if !unsettled(plan) {
                continue;
            }
            let key = appeared_key(&account.account_id, plan);
            let sent = plan.plan["at"].as_i64().unwrap_or(now);
            let step = plan.steps[0].clone();
            let answer = lookup(venue, account, &step["client_id"]);
            if let Lookup::Found(record) = &answer {
                seen(&ledger, plan, 1, now, of_record(record))?;
                continue;
            }
            // The provider has no record of it, or did not answer. A list that leaves out the orders that are
            // filled says "no record" of one that was: the positions are looked at too, at every look (the screen
            // says what they show), and one that stands since the send and is in no plan of the ledger keeps the entry.
            let found = appeared(held.as_deref(), &book, plan);
            let unread_for = {
                let mut looked = lock(&APPEARED);
                let one = looked.entry(key.clone()).or_default();
                match found {
                    Appeared::Unread => {
                        one.unread_since.get_or_insert(now);
                    }
                    shown => {
                        one.read = Some((now, shown));
                        one.unread_since = None;
                    }
                }
                // Not read since the last reading (or the send, when there was none).
                matches!(found, Appeared::Unread).then(|| now - one.read.map_or(sent, |(at, _)| at))
            };
            // The person is told once that the positions are not known: an entry that stands may have no stop.
            if unread_for.is_some_and(|time| time >= UNREAD_TELLS_MS)
                && lock(&UNREAD_TOLD).insert(key.clone())
            {
                log(json!({
                    "event": "fx_auto_unsettled_unread", "pair": plan.plan["pair"],
                    "strategy": plan.plan["auto"]["strategy"]["id"],
                }));
            }
            // Let go, or told of a position, only of an entry the provider answered about, a while after it was
            // sent: it did not take it (or it is not to be found).
            if matches!(answer, Lookup::Absent) && now - sent >= NO_RECORD_FOR_MS {
                // The positions were read at the start of the look, before the list was asked: an order filled in
                // between shows in neither. Before one is let go of, they are read once more (after the list).
                let found = match found {
                    Appeared::No => {
                        appeared(positions(venue, account).ok().as_deref(), &book, plan)
                    }
                    other => other,
                };
                match found {
                    Appeared::Yes => {
                        if lock(&UNSETTLED_TOLD).insert(key) {
                            log(json!({
                                "event": "fx_auto_unsettled_position",
                                "pair": plan.plan["pair"],
                                "strategy": plan.plan["auto"]["strategy"]["id"],
                            }));
                        }
                    }
                    // Not read: not let go of, and nothing is said of a position.
                    Appeared::Unread => {}
                    Appeared::No => let_go(&ledger, plan, "NO_RECORD", now, log)?,
                }
            }
        }
        // What was found of the entries that no longer stand unsettled is not kept.
        let book = Book::of(&ledger.lines()?);
        let prefix = format!("{}/", account.account_id);
        let standing: std::collections::BTreeSet<String> = book
            .role("entry")
            .filter(|p| book.stands(p) == Stands::Unsettled)
            .map(|p| appeared_key(&account.account_id, p))
            .collect();
        lock(&APPEARED).retain(|key, _| !key.starts_with(&prefix) || standing.contains(key));
        plans = fold(&ledger.lines()?).0;
    }
    for plan in plans.iter_mut().filter(|p| p.state() == "RUNNING") {
        advance(account, &ledger, venue, plan, now, log)?;
        if let Some(stopped) = &plan.stopped {
            log(json!({
                "event": "fx_plan_stopped", "auto": true, "pair": plan.plan["pair"],
                "action": plan.plan["action"], "code": stopped["code"],
            }));
        }
        if plan.state() != "RUNNING" {
            failed(plan, log);
        }
    }
    // The entries that waited, each against the ledger as the one before left it.
    let waiting: Vec<Value> = Book::of(&ledger.lines()?).waiting;
    // The marks as they are now: an entry that waited is not sent once its mark is off.
    // A mark file that cannot be read is an error: it is not "no mark" (the entries that waited would be written off as
    // UNMARKED, for good, for a file that was only not read).
    let watch = if waiting.is_empty() {
        None
    } else {
        Some(crate::fx_watch::read_watch(data_root)?)
    };
    for signal in &waiting {
        let book = Book::of(&ledger.lines()?);
        let marked = watch.as_ref().is_some_and(|watch| {
            watch
                .pairs
                .get(signal["pair"].as_str().unwrap_or_default())
                .into_iter()
                .flatten()
                .any(|b| {
                    signal["strategy"]["id"] == b.strategy.id.as_str()
                        && b.auto
                            .as_ref()
                            .is_some_and(|auto| auto.account == account.account_id)
                })
        });
        attempt(account, &ledger, venue, &book, (signal, marked), now, log)?;
    }
    settle(account, &ledger, venue, record, venue.now(), log)?;
    Ok(open(&Book::of(&ledger.lines()?), venue.now()))
}

/// When the resting orders of each ledger were last read again, since the Service started.
static REREAD: Mutex<BTreeMap<PathBuf, i64>> = Mutex::new(BTreeMap::new());
/// Whether a ledger may have something open (true at the start: every ledger is looked at
/// once, which is how what was left open is taken up again).
static AWAKE: AtomicBool = AtomicBool::new(true);
static AUTO_WAKES: AtomicU64 = AtomicU64::new(0);

/// The calls of marked bindings written down and not yet looked at, and who waits for one.
static SIGNALS: (Mutex<Vec<Handed>>, std::sync::Condvar) =
    (Mutex::new(Vec::new()), std::sync::Condvar::new());

/// A call of a marked binding was written down: the worker looks at it at once
/// ([`wait`]). Nothing is asked of the broker on the caller's thread.
pub(crate) fn signalled(data_root: &Path, auto: &Auto, signal: Signal) {
    lock(&SIGNALS.0).push((data_root.to_path_buf(), auto.clone(), signal));
    wake_auto();
    SIGNALS.1.notify_all();
}

/// The calls handed over and not yet looked at, taken out.
#[cfg(test)]
pub(crate) fn taken() -> Vec<(Auto, Signal)> {
    std::mem::take(&mut *lock(&SIGNALS.0))
        .into_iter()
        .map(|(_, auto, signal)| (auto, signal))
        .collect()
}

/// The Service is started again: nothing it kept in memory is left (the tests of a restart).
#[cfg(test)]
pub(crate) fn restarted() {
    lock(&REREAD).clear();
    lock(&APPEARED).clear();
    lock(&UNREAD_TOLD).clear();
    lock(&CLOSE_TOLD).clear();
    lock(&LEFT_LOOKED).clear();
    lock(&STOP_NOT_PUT).clear();
    lock(&STOP_TOLD).clear();
    lock(&CLOSE_STOP_PAST).clear();
    lock(&POSITION_READ).clear();
    lock(&UNSETTLED_TOLD).clear();
    lock(&SIGNALS.0).clear();
    AWAKE.store(true, Ordering::SeqCst);
}

/// Waits until a call is there to look at, `most` at the longest.
pub(crate) fn wait(most: std::time::Duration) {
    let waiting = lock(&SIGNALS.0);
    if waiting.is_empty() {
        drop(
            SIGNALS
                .1
                .wait_timeout(waiting, most)
                .unwrap_or_else(|e| e.into_inner()),
        );
    }
}

/// Something a look reads has changed (a call written down by a rate): the worker looks now.
pub(crate) fn nudge() {
    wake_auto();
    SIGNALS.1.notify_all();
}

/// What the worker keeps for the process ([`AWAKE`], the calls handed over) is one for the
/// Service; the tests of one process run together, and a test that wakes the worker (a mark
/// written down, an entry sent) would put another's look at "nothing open" off. Each test that
/// wakes it, or looks at whether it sleeps, takes this first.
#[cfg(test)]
pub(crate) fn one_worker() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the worker looks at the ledgers at its next turn (for the tests).
#[cfg(test)]
pub(crate) fn awake() -> bool {
    AWAKE.load(Ordering::SeqCst)
}

fn wake_auto() {
    AUTO_WAKES.fetch_add(1, Ordering::SeqCst);
    AWAKE.store(true, Ordering::SeqCst);
}

pub(crate) const STOPPED_AUTO_SUBJECT: &str = "QuantsDig 為替の自動の注文が途中で止まりました";
/// Told once when an entry the broker shows no record of has a position that may be its fill ([`appeared_since`]): QuantsDig does
/// not follow a position it has no plan for, so it has no stop and no close from the rules.
pub(crate) const UNSETTLED_AUTO_SUBJECT: &str = "QuantsDig 為替の自動の注文の結果が分かりません";
pub(crate) const UNSETTLED_AUTO_TEXT: &str = "為替の自動の新規の注文の結果が分からないまま、取引先に建玉が見つかりました。その建玉は QuantsDig が追えないので、規則の損切りや手じまいは出ません。同じ結び付けの新しい新規は送りません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";

/// Told once when an entry's result is not known and the positions could not be read for [`UNREAD_TELLS_MS`]: a
/// position the entry may have opened is then not known, and has no stop and no close from the rules.
pub(crate) const CLOSE_UNSETTLED_AUTO_SUBJECT: &str =
    "QuantsDig 為替の自動の決済の結果が分かりません";
pub(crate) const CLOSE_UNSETTLED_AUTO_TEXT: &str = "為替の自動の決済の注文を送りましたが、結果が分かりません。結果が分かるまで、新しい決済は送りません（時間が経っても、送りません）。外した損切りは、付け直せる時は付け直します。建玉が残っていると、損切りのない状態かもしれません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";
pub(crate) const PART_UNSETTLED_AUTO_SUBJECT: &str =
    "QuantsDig 為替の自動の一部決済の結果が分かりません";
pub(crate) const PART_UNSETTLED_AUTO_TEXT: &str = "為替の自動の一部決済の注文を送りましたが、結果が分かりません。結果が分かるまで、新しい決済は送りません（時間が経っても、送りません）。外した損切り・利確は、付け直せる時は付け直します。建玉が残っていると、損切りのない状態かもしれません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";
/// What is told of a close, or a part of it, whose result is not known, by what became of the stop that was taken off for it (the
/// `stop` of the event, as the screen's field says it). Said apart: the close's result is not confirmed; a stop was sent, or
/// accepted; and how far the unprotected reaches.
macro_rules! unsettled_words {
    ($what:literal, $middle:literal) => {
        concat!(
            "為替の自動の",
            $what,
            "の注文を送りましたが、結果を確かめられていません。",
            $what,
            "が済んだとは限りません。",
            $middle,
            "新しい決済は送らず、確かめ続けます。取引先の画面で、建玉と注文を確かめてください。"
        )
    };
}
const CLOSE_SAID: [(&str, &str); 6] = [
    (
        "RESTING",
        unsettled_words!(
            "決済",
            "外した損切りは付け直し、取引先が受け付けました。決済が済んでいた時は、その損切りの注文が取引先に残ることがあります。"
        ),
    ),
    (
        "UNVERIFIED",
        unsettled_words!(
            "決済",
            "損切りを付け直す注文は送りましたが、取引先が受け付けたかは確かめられていません。最大で建玉の全量が、損切りのない状態かもしれません。"
        ),
    ),
    (
        "UNKNOWN",
        unsettled_words!(
            "決済",
            "損切りが付いているかは、確かめられていません。最大で建玉の全量が、損切りのない状態かもしれません。"
        ),
    ),
    (
        "MISSING",
        unsettled_words!(
            "決済",
            "外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。"
        ),
    ),
    (
        "NOT_PLACEABLE",
        unsettled_words!(
            "決済",
            "外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。"
        ),
    ),
    (
        "NONE",
        unsettled_words!(
            "決済",
            "規則に損切りが無いので、付け直す損切りはありません。"
        ),
    ),
];
const PART_SAID: [(&str, &str); 7] = [
    (
        "RESTING",
        unsettled_words!(
            "一部決済",
            "損切りは、この決済の後に残るはずの数量の分だけ付け直し、取引先が受け付けました。"
        ),
    ),
    (
        "RESTING_SHORT",
        unsettled_words!(
            "一部決済",
            "損切りは、この決済の後に残るはずの数量の分だけ付け直し、取引先が受け付けました。ただ、一部決済の数量の分には、損切りが付いていないかもしれません。"
        ),
    ),
    (
        "UNVERIFIED",
        unsettled_words!(
            "一部決済",
            "損切りを付け直す注文は送りましたが、取引先が受け付けたかは確かめられていません。最大で建玉の全量が、損切りのない状態かもしれません。"
        ),
    ),
    (
        "UNKNOWN",
        unsettled_words!(
            "一部決済",
            "損切りが付いているかは、確かめられていません。最大で建玉の全量が、損切りのない状態かもしれません。"
        ),
    ),
    (
        "MISSING",
        unsettled_words!(
            "一部決済",
            "外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。"
        ),
    ),
    (
        "NOT_PLACEABLE",
        unsettled_words!(
            "一部決済",
            "外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。"
        ),
    ),
    (
        "NONE",
        unsettled_words!(
            "一部決済",
            "規則に損切りが無いので、付け直す損切りはありません。"
        ),
    ),
];
pub(crate) const STOP_LEFT_AUTO_SUBJECT: &str =
    "QuantsDig 為替の自動の建玉が見えなくなりました。損切りが残っているかもしれません";
pub(crate) const STOP_LEFT_AUTO_TEXT: &str = "為替の自動の決済は、結果が分からないままでしたが、建玉の一覧から建玉が見えなくなりました（一覧が遅れているだけの事もあります）。その間に付け直した損切りは、建玉が無いまま取引先に残っているかもしれません。QuantsDig はこの損切りを取り消しません。取引先の画面で、建玉が無い事を確かめてから、残っている損切りを取り消してください。建玉が残っていれば、その損切りは要るので、取り消さないでください。";
pub(crate) const STOP_SHORT_AUTO_SUBJECT: &str =
    "QuantsDig 為替の自動の一部決済は済んでいませんでした。損切りが足りません";
pub(crate) const STOP_SHORT_AUTO_TEXT: &str = "為替の自動の一部決済は、結果が分からないままでしたが、済んでいなかったことが分かりました。その間に付け直した損切りは、残るはずだった数量の分だけで、建玉の全量には付いていません。QuantsDig は損切りを重ねて付けません。取引先の画面で建玉と注文を確かめ、必要なら損切りを付け直してください。";
pub(crate) const PART_OVER_AUTO_SUBJECT: &str = "QuantsDig 為替の自動の一部決済を送りませんでした";
pub(crate) const PART_OVER_AUTO_TEXT: &str = "規則の一部決済の数量が、QuantsDig が建てて持っている建玉の合計より多いので、送りませんでした（持っている分だけ閉じる、という扱いはしません）。損切り・利確はそのままです。取引先の建玉が、QuantsDig の記録と合っているか、取引先の画面で確かめてください。";
/// Told once when a ledger of orders has not been readable for [`super::LEDGER_UNREAD_TELLS_MS`] (manual or for signals): what
/// is decided from it, new orders and the looks at plans, is stopped meanwhile.
pub(crate) const LEDGER_DAMAGED_SUBJECT: &str = "QuantsDig 為替の注文の記録に壊れた行があります";
pub(crate) const LEDGER_DAMAGED_TEXT: &str = "為替の注文の記録に、壊れた行があります。待っても直りません。新しい注文も、決済も、送った注文の見回りも止めています。止めている間、QuantsDig は、取引先に置いた損切り・利確の注文を取り消しも付け直しもしません。損切りの無い建玉があるかもしれないので、取引先の画面で、建玉と注文を確かめてください。どの月のファイルの何行目かは、QuantsDig の為替の画面に出ています。月のファイルは、データの場所の下の fx/manual/ か fx/auto/ の、口座のフォルダの中にあります。再開するには、その月のファイルを別の場所へ移し、画面から記録を作り直します。作り直すと、その月の注文は QuantsDig の管理から外れ、全自動が新しく注文を出すことがあります。作り直す前に、取引先の建玉と注文を確かめてください。";
pub(crate) const LEDGER_UNREAD_SUBJECT: &str = "QuantsDig 為替の注文の記録を読めていません";
pub(crate) const LEDGER_UNREAD_TEXT: &str = "為替の注文の記録を、しばらく読めていません。読めるまで、新しい注文も、決済も、送った注文の見回りも止めています。読めない間、QuantsDig は、取引先に置いた損切り・利確の注文を取り消しも付け直しもしません。損切りの無い建玉があるかもしれないので、取引先の画面で、建玉と注文を確かめてください。";
pub(crate) const LEDGER_MISSING_SUBJECT: &str = "QuantsDig 為替の注文の記録が見つかりません";
pub(crate) const LEDGER_MISSING_TEXT: &str = "為替の注文の記録が、あったはずなのに見つかりません。見つかるまで、新しい注文も、決済も、送った注文の見回りも止めています。止めている間、QuantsDig は、取引先に置いた損切り・利確の注文を取り消しも付け直しもしません。損切りの無い建玉があるかもしれないので、取引先の画面で、建玉と注文を確かめてください。確かめた後、QuantsDig の画面で、記録を作り直して再開できます。";
pub(crate) const UNREAD_AUTO_SUBJECT: &str =
    "QuantsDig 為替の自動の注文で、建玉を確認できていません";
pub(crate) const UNREAD_AUTO_TEXT: &str = "為替の自動の新規の注文の結果が分からないまま、取引先の建玉を、しばらく確認できていません。その新規が建っていると、規則の損切りや手じまいは出ません。同じ結び付けの新しい新規は送りません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";

/// What the Service tells the person (by LINE and mail) of a line of the currency log: the subject and the text, or
/// nothing. No pair, price, size, account or position goes out with it.
pub(crate) fn told_of(line: &Value) -> Option<(&'static str, &'static str)> {
    match line["event"].as_str() {
        Some("fx_plan_stopped" | "fx_auto_exit_failed") => {
            Some((STOPPED_AUTO_SUBJECT, STOPPED_AUTO_TEXT))
        }
        Some("fx_auto_unsettled_position") => Some((UNSETTLED_AUTO_SUBJECT, UNSETTLED_AUTO_TEXT)),
        Some("fx_auto_unsettled_unread") => Some((UNREAD_AUTO_SUBJECT, UNREAD_AUTO_TEXT)),
        Some("fx_ledger_unreadable_long") => Some((LEDGER_UNREAD_SUBJECT, LEDGER_UNREAD_TEXT)),
        Some("fx_ledger_missing_long") => Some((LEDGER_MISSING_SUBJECT, LEDGER_MISSING_TEXT)),
        Some("fx_ledger_damaged_long") => Some((LEDGER_DAMAGED_SUBJECT, LEDGER_DAMAGED_TEXT)),
        Some("fx_auto_exit_unsettled") => Some((
            CLOSE_UNSETTLED_AUTO_SUBJECT,
            said(&CLOSE_SAID, line, CLOSE_UNSETTLED_AUTO_TEXT),
        )),
        Some("fx_auto_part_unsettled") => Some((
            PART_UNSETTLED_AUTO_SUBJECT,
            said(&PART_SAID, line, PART_UNSETTLED_AUTO_TEXT),
        )),
        Some("fx_auto_stop_left") => Some((STOP_LEFT_AUTO_SUBJECT, STOP_LEFT_AUTO_TEXT)),
        Some("fx_auto_stop_short") => Some((STOP_SHORT_AUTO_SUBJECT, STOP_SHORT_AUTO_TEXT)),
        Some("fx_auto_part_over") => Some((PART_OVER_AUTO_SUBJECT, PART_OVER_AUTO_TEXT)),
        _ => None,
    }
}

/// The words for the `stop` of an event, or `otherwise` for one that has none.
fn said(
    words: &[(&'static str, &'static str)],
    line: &Value,
    otherwise: &'static str,
) -> &'static str {
    let stop = line["stop"].as_str();
    words
        .iter()
        .find(|(state, _)| Some(*state) == stop)
        .map_or(otherwise, |(_, text)| text)
}

pub(crate) const STOPPED_AUTO_TEXT: &str = "為替の自動の注文の並びが、終わる前に止まりました。その並びはこれ以上送りません。損切りのない建玉や、かかったままの注文が残っているかもしれません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";

/// One look of the worker at every account that has a ledger of its signals' orders, of
/// each data root of the Service (its own, and the made-up pair's place). The worker sleeps
/// only when none of them has anything open.
pub(crate) fn look(desks: &[Looked<'_>], live: &crate::fx_live::FxLive) {
    if !AWAKE.load(Ordering::SeqCst) && lock(&SIGNALS.0).is_empty() {
        return;
    }
    let wakes = AUTO_WAKES.load(Ordering::SeqCst);
    let mut still = false;
    for (data_root, hub, tell) in desks {
        still |= look_at(data_root, hub, live, tell);
    }
    if !still {
        let _work = lock(&WORK);
        if AUTO_WAKES.load(Ordering::SeqCst) == wakes {
            AWAKE.store(false, Ordering::SeqCst);
        }
    }
}

/// The tick of one account, and what it says of its ledger (the lines of the log, and the person's being told, are the caller's):
/// whether it is to be looked at again. The ledger is the one the tick reads, so that a look that failed for another reason
/// after it was read is a look that read it.
pub(super) fn tick_and_say(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    record: Record<'_>,
    log: &dyn Fn(Value),
    now: i64,
) -> bool {
    super::Found::start();
    let looked = tick(data_root, account, venue, record, log);
    let key = format!("auto/{}/{}", data_root.display(), account.account_id);
    let dir = ledger(data_root, &account.account_id).dir.clone();
    let (lines, open) = super::ledger_look(&key, super::Found::of(&looked, &dir), now);
    for line in lines {
        log(line);
    }
    // While the time the ledger could not be read is open, the looks go on: its end is said by a look.
    looked.unwrap_or(true) || open
}

/// The look at one data root; whether it is to be looked at again.
fn look_at(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
    tell: &dyn Fn(&str, &str),
) -> bool {
    let Ok(accounts) = qrp_strategy::live::AccountStore::new(data_root).list() else {
        return true;
    };
    let mut still = false;
    for account in accounts {
        let qrp_strategy::live::Account::Bound(account) = account else {
            continue;
        };
        // A look that panics at one account does not keep the looks at the others from being made.
        still |= super::guarded_look(
            &format!("auto/{}/{}", data_root.display(), account.account_id),
            tell,
            &|line| crate::fx_view::fx_log(data_root, line),
            || look_account(data_root, hub, live, tell, &account),
        );
    }
    // A call for an account that is not there (unbound since the mark): nothing is sent.
    let orphans: Vec<Handed> = {
        let mut waiting = lock(&SIGNALS.0);
        let (orphans, others) = std::mem::take(&mut *waiting)
            .into_iter()
            .partition(|(root, _, _)| root == data_root);
        *waiting = others;
        orphans
    };
    for (_, _, signal) in orphans {
        crate::fx_view::fx_log(
            data_root,
            json!({"event": "fx_auto_error", "pair": signal.pair,
                "strategy": signal.strategy.0, "code": "ACCOUNT_NOT_FOUND"}),
        );
    }
    still
}

/// The look at one account of a data root; whether it is to be looked at again.
fn look_account(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
    tell: &dyn Fn(&str, &str),
    account: &BoundAccount,
) -> bool {
    // A ledger that was made and is gone is looked at too (its mark is there): the look says it cannot be read. So is the
    // account of a call that was handed over when nothing of its ledger is there (the folder and the mark gone together, the
    // Service started again): the first order of it is compared with the broker ([`super::behind`]), not left to be dropped.
    let dir = ledger(data_root, &account.account_id).dir.clone();
    let called_for = lock(&SIGNALS.0)
        .iter()
        .any(|(root, auto, _)| root == data_root && auto.account == account.account_id);
    let venue = HubVenue {
        hub,
        live,
        provider: &account.provider,
        data_root,
    };
    // The fills of the last day are read now, for every account of a provider with currency pairs (with or without a ledger:
    // the first order is not to wait for them).
    super::behind::read_ahead(
        &ledger(data_root, &account.account_id),
        account,
        &venue,
        crate::clock::now_millis() as i64,
        &|line| crate::fx_view::fx_log(data_root, line),
    );
    if !dir.is_dir() && !super::made(&dir).unwrap_or(true) && !called_for {
        return false;
    }
    // What is to be told after the look: the first of each look (a stopped plan before the others).
    let told: std::cell::Cell<Option<(&str, &str)>> = std::cell::Cell::new(None);
    let log = |line: Value| {
        if let Some(one) = told_of(&line)
            && told
                .get()
                .is_none_or(|first| first.0 != STOPPED_AUTO_SUBJECT)
        {
            told.set(Some(one));
        }
        crate::fx_view::fx_log(data_root, line);
    };
    let record = |pair: &str, id: &str| crate::fx_watch::last_call(data_root, pair, id);
    // The calls of marked bindings written down since the last look, first.
    let mine: Vec<(Auto, Signal)> = {
        let mut waiting = lock(&SIGNALS.0);
        let (mine, others) = std::mem::take(&mut *waiting)
            .into_iter()
            .partition(|(root, auto, _)| root == data_root && auto.account == account.account_id);
        *waiting = others;
        mine.into_iter()
            .map(|(_, auto, signal)| (auto, signal))
            .collect()
    };
    for (auto, signal) in &mine {
        if let Err(error) = called(data_root, account, &venue, auto, signal, &record, &log) {
            log(json!({"event": "fx_auto_error", "pair": signal.pair,
                "strategy": signal.strategy.0, "code": code_of(&error)}));
        }
    }
    // A look that failed (the ledger not written or not read, the broker not reached) is made again.
    let now = crate::clock::now_millis() as i64;
    let still = tick_and_say(data_root, account, &venue, &record, &log, now);
    // No pair, price or size goes out with it.
    if let Some((subject, text)) = told.get() {
        tell(subject, text);
    }
    still
}

#[path = "fx_auto_outcomes.rs"]
mod outcomes;
pub(crate) use outcomes::read as outcomes;

/// `GET /api/fx/auto?account=&day=`: what the signals' orders of the account stand at (the
/// positions held and the limits resting), and the signals, plans and reasons of `day` (UTC).
pub(crate) fn read(
    data_root: &Path,
    account: &BoundAccount,
    day: Option<&str>,
    now: i64,
) -> Answer {
    let lines = ledger(data_root, &account.account_id).lines()?;
    let book = Book::of(&lines);
    // A day asked for is a day in Japan (it changes at 0:00 there). No day asked for: the last 24 hours, and what is not settled
    // whatever its day (`at_hand` below).
    let day_asked = day.map(str::to_owned);
    let day = day_asked.clone().unwrap_or_else(|| day_in_japan(now));
    let on_day = |line: &Value| {
        line["at"].as_i64().is_some_and(|at| match &day_asked {
            Some(day) => day_in_japan(at) == *day,
            None => at >= now - LATELY_MS,
        })
    };
    let manual_dir = Ledger::new(data_root, &account.account_id).dir.clone();
    let standing: Vec<Value> = book
        .role("entry")
        .filter_map(|p| {
            let stands = book.stands(p);
            let later = later_known(&book, p, now);
            (stands != Stands::Over || !later.is_null()).then(|| {
                let looked = (stands == Stands::Unsettled)
                    .then(|| {
                        lock(&APPEARED)
                            .get(&appeared_key(&account.account_id, p))
                            .copied()
                    })
                    .flatten()
                    .unwrap_or_default();
                // What the last reading showed, while the positions are read (not since they could not be).
                let held_unlisted = looked
                    .read
                    .filter(|_| looked.unread_since.is_none())
                    .and_then(|(at, found)| match found {
                        Appeared::Yes => Some((at, true)),
                        Appeared::No => Some((at, false)),
                        Appeared::Unread => None,
                    });
                let exit_row = match exit_unsettled(&book, p, &account.account_id) {
                    _ if stands == Stands::Over => later,
                    Value::Null => later,
                    row => row,
                };
                json!({"plan_id": p.id(), "pair": p.plan["pair"],
                "strategy": p.plan["auto"]["strategy"],
                "decided": p.plan["auto"]["decided"],
                "stands": match stands {
                    Stands::Held => "HELD",
                    Stands::Unsettled => "UNSETTLED",
                    Stands::Over => "OVER",
                    _ => "ENTERING",
                },
                // What the broker's positions showed at the last look (`checked_at`, ms): whether one
                // stands that may be the fill of an entry whose result is not known (true), none
                // does (false); null: of an entry that is not unsettled, or not looked at since the
                // Service started, or the positions could not be read.
                "held_unlisted": held_unlisted.as_ref().map(|(_, found)| *found),
                "checked_at": held_unlisted.as_ref().map(|(at, _)| *at),
                // The positions could not be read at the last look, since when (the first look that could
                // not, after the last that could).
                "positions_unread": looked.unread_since.is_some(),
                "unread_since": looked.unread_since,
                "step": p.steps[0],
                "exit_unsettled": exit_row})
            })
        })
        .collect();
    // Not settled, so that it is here whatever its day: one that is running, one that stands (an entry held, entering, or of an
    // unknown result), and one that stopped with an order of no known result or a new order filled with no stop, or a close refused
    // with the stop not put again, until the person has said they looked (`POST /api/fx/orders/checked`).
    let at_hand = |plan: &PlanState| {
        day_asked.is_none()
            && (plan.state() == "RUNNING"
                || standing.iter().any(|s| s["plan_id"] == plan.id())
                || held::lingers(&book.plans, plan) && !held::is_checked(&manual_dir, plan))
    };
    let kinds = |kind: &str| -> Vec<&Value> {
        lines
            .iter()
            .filter(|l| l["kind"] == kind && on_day(l))
            .collect()
    };
    Ok(Response::json(
        200,
        &json!({
            "account": account.account_id, "day": day, "standing": standing,
            "signals": kinds("signal"), "skips": kinds("skip"), "adopts": kinds("adopt"),
            "plans": book.plans.iter().filter(|p| on_day(&p.plan) || at_hand(p)).map(|p| {
                let mut plan = p.json();
                plan["auto"] = p.plan["auto"].clone();
                plan["at_send"] = p.plan["at_send"].clone();
                plan
            }).collect::<Vec<_>>(),
        }),
    ))
}
