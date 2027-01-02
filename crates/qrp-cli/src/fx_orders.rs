//! Currency orders pressed for by hand at this machine's screen (design 2026-11-28-fx-manual-orders,
//! the user's permission 2026-11-27).
//!
//! - **Only what was shown is sent.** `POST /api/fx/orders` with `dry_run` makes the orders one
//!   press would send (the *steps*) and keeps them for [`PLAN_FOR_MS`] under a `plan_id`; the
//!   second press sends `{plan_id, human_confirmed, pressed_at}` and nothing else, so the
//!   screen cannot change a quantity or a price between the two.
//! - One press allows the whole of its steps: the market order, and the stop put on the
//!   position once it is filled (the provider takes them after the fill, `attach: AFTER_FILL`).
//!   No order outside the steps is ever sent; a step that cannot be done stops the plan and
//!   says so.
//! - An order whose answer did not come is `UNKNOWN`: it is never sent again, and is looked up
//!   by its `client_id` (provider.md §5.3).
//! - The provider's answers are what holds: positions and the balance are asked for each time
//!   and never worked out from QRP's records.
//! - The ledger (`<data root>/fx/manual/<account>/<YYYY-MM>.ndjson`, appended only, outside the
//!   Data Plane) is the person's record of what was shown, sent and filled. It holds prices, so
//!   it is read only at this machine's screen; the currency log gets times and pips, no price.
//! - The person's own orders have no fixed size or leverage limit (2026-12-30, the user: "手動の為替注文の
//!   固定上限2つは外して良いです"): the size is what the person types, in whole units of the venue's
//!   `min_unit` (a unit that cannot be read is refused, not guessed); a new position with no stop is warned
//!   of; whether a position may be opened against one of the other side is the account's setting
//!   (`hedging`). The account's budget, where it has one, is the most the positions after a new order may
//!   need as margin (one in [`MARGIN_ONE_IN`] of what they are worth, 2026-12-18). No count of orders and no
//!   loss of a day is limited. What an AI may send is not loosened: it keeps the two limits the person's
//!   orders had ([`AI_SIZE_MAX`], [`AI_LEVERAGE_MAX_WITHOUT_STOP`]), asked at its press.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use qrp_engine::Decimal;
use qrp_strategy::live::BoundAccount;
use serde_json::{Map, Value, json};

use crate::http::Response;

type Answer = Result<Response, Response>;

/// The most of the base currency one order an AI sends may be for (the person's own orders have no such limit).
pub const AI_SIZE_MAX: u64 = 100;
/// A new position with no stop that an AI sends is refused when the positions after it would be worth more than
/// this many times the account (the person's own orders have no such limit).
pub const AI_LEVERAGE_MAX_WITHOUT_STOP: u64 = 2;
/// The part of what the positions are worth that is their margin: one in this many (the
/// leverage of a person's currency account in Japan, 25).
pub const MARGIN_ONE_IN: u64 = 25;
/// How long the steps made by a dry run may be pressed for.
pub const PLAN_FOR_MS: i64 = 30_000;
/// A rate older than this is not one to press on.
const QUOTE_FRESH_MS: i64 = 10_000;
/// A plan that is not through this long after its press is stopped (nothing more is sent).
const PLAN_MOST_MS: i64 = 120_000;
/// How long an order with no answer is looked for before the plan stops.
const UNKNOWN_FOR_MS: i64 = 15_000;
/// For how long the position of a new order read as filled without its fill is asked for.
const POSITION_LOOK_MS: i64 = 86_400_000;
/// How long a new limit (IFD・IFDOCO) is looked at before its plan leaves it resting: one
/// filled in this while is timed like a market order.
const ENTRY_LOOK_MS: i64 = 5_000;
/// How often putting the stop on is tried, and how long between.
const PROTECT_TRIES: u64 = 3;
const PROTECT_GAP_MS: i64 = 5_000;
/// The wait before a protective order refused for the company's rate (`RATE_LIMITED`) is sent
/// again: the position goes without its stop meanwhile, and the company takes one order a second.
const PROTECT_RATE_GAP_MS: i64 = 1_500;
const _: () = assert!(PROTECT_RATE_GAP_MS < PROTECT_GAP_MS);

/// What a call of the provider came to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Called {
    Ok(Value),
    /// The provider or the broker said no; nothing is open because of this call.
    Refused(String),
    /// The same, with the provider's own class of the refusal (`error.detail["x-class"]`: `VALUE`, `POSITION`,
    /// `TEMPORARY`, `CLOCK`, `OTHER`).
    RefusedAs(String, String),
    /// Nothing was handed over (not connected, busy): the same call may be made again.
    Later(String),
    /// Handed over, and no answer: whether it took effect is not known.
    Unknown(String),
}

/// The latest rate of a pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quote {
    pub bid: Decimal,
    pub ask: Decimal,
    /// UTC ms the rate came.
    pub at: i64,
    /// The rate's own time (the venue's clock, UTC ms).
    pub source_t: i64,
}

impl Quote {
    /// As the ledger keeps it: `t` is when it came, `source_t` the venue's own time of it.
    pub(crate) fn json(&self) -> Value {
        json!({"bid": text(self.bid), "ask": text(self.ask), "t": self.at,
            "source_t": self.source_t})
    }
}

/// The provider and the rates, as the orders need them.
pub(crate) trait Venue {
    fn spec(&self) -> Result<Value, Response>;
    fn call(&self, method: &str, params: &Value) -> Called;
    fn quote(&self, pair: &str) -> Option<Quote>;
    /// UTC ms now (read again after a call, for the time its answer took).
    fn now(&self) -> i64;
    /// The hours of the day the pair's spread is widest in the history, when it holds enough.
    fn wide_spread(&self, pair: &str) -> Option<Wide>;
}

/// The time of day a pair's spread is widest, measured from the bars of the history: nothing
/// here is a fixed figure. `from` and `to` are minutes of the day in Japan (`to` is the last
/// minute of it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Wide {
    /// The spread at the widest minute of the day, in pips (the median over the days).
    pub pips: Decimal,
    pub from: u32,
    pub to: u32,
    /// The days it was measured over.
    pub days: usize,
}

/// The days a pair's widest spread is measured over, and the fewest that make a measure.
pub(crate) const WIDE_DAYS: i64 = 10;
const WIDE_DAYS_AT_LEAST: usize = 3;

/// [`Wide`] from one-minute bars `(open time UTC ms, spread at the close in pips)`: for each
/// minute of the day in Japan the median of its spreads over the days; the widest minute, and
/// the minutes around it whose median is at least half of that. None when fewer than
/// [`WIDE_DAYS_AT_LEAST`] days have that minute.
pub(crate) fn wide_of(bars: &[(i64, f64)]) -> Option<Wide> {
    const DAY_MIN: usize = 1440;
    let mut by_minute: Vec<Vec<f64>> = vec![Vec::new(); DAY_MIN];
    for (open, spread) in bars {
        if spread.is_finite() {
            let minute = (open + 9 * 3_600_000)
                .div_euclid(60_000)
                .rem_euclid(DAY_MIN as i64);
            by_minute[minute as usize].push(*spread);
        }
    }
    let median = |values: &Vec<f64>| -> Option<f64> {
        let mut sorted = values.clone();
        sorted.sort_by(f64::total_cmp);
        (sorted.len() >= WIDE_DAYS_AT_LEAST).then(|| sorted[sorted.len() / 2])
    };
    let medians: Vec<Option<f64>> = by_minute.iter().map(median).collect();
    let (peak, widest) = medians
        .iter()
        .enumerate()
        .filter_map(|(minute, m)| Some((minute, (*m)?)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let wide = |minute: usize| medians[minute % DAY_MIN].is_some_and(|m| m >= widest / 2.0);
    // Outward from the widest minute while the minutes stay wide (two narrow minutes end it).
    let reach = |step: usize| {
        let mut at = peak;
        for _ in 0..DAY_MIN {
            let (one, two) = ((at + step) % DAY_MIN, (at + 2 * step) % DAY_MIN);
            if wide(one) {
                at = one;
            } else if wide(two) {
                at = two;
            } else {
                break;
            }
        }
        at as u32
    };
    Some(Wide {
        pips: Decimal::from_str(&format!("{widest:.1}")).ok()?,
        from: reach(DAY_MIN - 1),
        to: reach(1),
        days: by_minute[peak].len(),
    })
}

fn clock_text(minute: u32) -> String {
    format!("{}:{:02}", minute / 60, minute % 60)
}

impl Wide {
    fn json(&self) -> Value {
        json!({"pips": text(self.pips), "from": clock_text(self.from),
            "to": clock_text((self.to + 1) % 1440), "days": self.days})
    }

    /// The warning for a stop `distance` pips away, when it is no further than the spread
    /// gets (the user's line is a warning, never a refusal).
    fn warning(&self, distance: Decimal) -> Option<String> {
        (distance <= self.pips).then(|| {
            format!(
                "日本時間 {}〜{} ごろは、スプレッドが約 {} pips に広がります（取り込んだ足の直近{}日の実測）。損切りまで {} pips なので、相場が動かなくても、広がっただけで損切りが約定することがあります",
                clock_text(self.from),
                clock_text((self.to + 1) % 1440),
                text(self.pips),
                self.days,
                text(distance.round_dp(1)),
            )
        })
    }
}

fn refuse(status: u16, code: &str, message: &str) -> Response {
    Response::error(status, code, message)
}

fn dec(value: &Value) -> Option<Decimal> {
    match value {
        Value::String(text) => Decimal::from_str(text.trim()).ok(),
        Value::Number(n) => Decimal::from_str(&n.to_string()).ok(),
        _ => None,
    }
}

fn text(value: Decimal) -> String {
    value.normalize().to_string()
}

fn pip_of(pair: &str) -> Decimal {
    if pair.ends_with("_JPY") {
        Decimal::new(1, 2)
    } else {
        Decimal::new(1, 4)
    }
}

/// A price of the pair, to a tenth of a pip.
fn price_of(pair: &str, value: Decimal) -> Decimal {
    value.round_dp(if pair.ends_with("_JPY") { 3 } else { 5 })
}

/// A price the rules or the person's distances make (not one the person put in: that is refused when it is off the
/// grid), fitted to the grid of a tenth of a pip toward `up` or down, never to the nearer. The direction is always the
/// one that is not worse for the one who orders: a limit and a bound toward the rate, a stop toward the entry price
/// (the loss is no larger than asked), a take-profit toward the entry price (it is reached no later than asked).
/// Off the grid only when the rate or the fill itself is.
fn price_toward(pair: &str, value: Decimal, up: bool) -> Decimal {
    let places = if pair.ends_with("_JPY") { 3 } else { 5 };
    let scale = Decimal::new(10_i64.pow(places), 0);
    let scaled = value * scale;
    (if up { scaled.ceil() } else { scaled.floor() }) / scale
}

/// The step of the prices of the pair as a number (a tenth of a pip).
fn price_step(pair: &str) -> Decimal {
    Decimal::new(1, if pair.ends_with("_JPY") { 3 } else { 5 })
}

/// A value the person put in, in pips, that is not whole tenths of a pip is refused, never rounded: it would be
/// sent as another price than the one asked for.
fn pip_step_check(name: &'static str, key: &str, pips: Option<Decimal>) -> Option<Check> {
    let pips = pips?;
    Some(
        Check::of(
            name,
            pips.round_dp(1) == pips,
            &format!("{key} は 0.1 pip の刻みです（丸めずにお断りします）"),
        )
        .with("step", json!("0.1")),
    )
}

/// A price the person put in that is not on the grid of the pair is refused, never rounded.
fn price_step_check(pair: &str, key: &str, price: Option<Decimal>) -> Option<Check> {
    let price = price?;
    let step = price_step(pair);
    Some(
        Check::of(
            "price_step",
            price_of(pair, price) == price,
            &format!("{key} は {} の刻みです（丸めずにお断りします）", text(step)),
        )
        .with("step", json!(text(step))),
    )
}

/// UTC ms of a provider's time (`YYYY-MM-DDTHH:MM:SS[.fff]Z`); the value as it is when it is
/// not such a text.
fn ms_of(at: &Value) -> Value {
    let parsed = at.as_str().and_then(|text| {
        let whole = text.strip_suffix('Z')?;
        let (seconds, fraction) = whole.split_once('.').unwrap_or((whole, "0"));
        let ms = format!("{fraction:0<3}").get(..3)?.parse::<i64>().ok()?;
        Some(crate::clock::parse_utc_timestamp(&format!("{seconds}Z"))? * 1000 + ms)
    });
    parsed.map_or_else(|| at.clone(), |ms| json!(ms))
}

fn opposite(side: &str) -> &'static str {
    if side == "BUY" { "SELL" } else { "BUY" }
}

fn side_text(side: &str) -> &'static str {
    if side == "BUY" { "買う" } else { "売る" }
}

// ---------------------------------------------------------------------------------------
// The ledger.

/// The ledger of one QRP account: of the orders pressed for by hand, or of the orders sent
/// for its signals ([`auto::ledger`]).
pub(crate) struct Ledger {
    dir: PathBuf,
    /// The first letter of the `client_id` of its orders: `q` pressed for by hand, `a` sent
    /// for a signal. Whose an order is, is read from the ledger that holds it, not from this.
    head: &'static str,
    /// The file that holds lines written and not yet made durable ([`Ledger::append_behind`]).
    behind: std::cell::RefCell<Option<(PathBuf, std::fs::File)>>,
}

/// One writer at a time, and one plan advanced at a time (a step is never sent twice because
/// the press and the worker both looked at it).
static WORK: Mutex<()> = Mutex::new(());

/// What the person is told when a plan stopped while nobody pressed (the notification
/// channels of the Settings): that it happened, and nothing of the order itself.
const STOPPED_SUBJECT: &str = "QuantsDig 為替の手動注文が途中で止まりました";
const STOPPED_TEXT: &str = "為替の手動注文の並びが、終わる前に止まりました。これ以上は何も送りません。損切りのない建玉や、かかったままの注文が残っているかもしれません。QuantsDig を動かしている機械の画面で、建玉と注文を確かめてください。";

/// Whether a plan may still have a step to take (the worker looks only then).
static RUNNING: AtomicBool = AtomicBool::new(true);
/// How many times the worker was told to look ([`wake`]): a look that ends while it was told
/// again does not put the worker to rest.
static WAKES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Tells the worker that a plan may have a step to take.
fn wake() {
    WAKES.fetch_add(1, Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
}

fn month_of(ms: i64) -> String {
    crate::clock::utc_timestamp(ms.div_euclid(1000))[..7].to_owned()
}

fn day_of(ms: i64) -> String {
    crate::clock::utc_timestamp(ms.div_euclid(1000))[..10].to_owned()
}

impl Ledger {
    pub fn new(data_root: &Path, account_id: &str) -> Ledger {
        Ledger::at(data_root.join("fx").join("manual").join(account_id), "q")
    }

    /// The ledger kept in `dir`, of the orders whose `client_id` begins with `head`.
    pub(crate) fn at(dir: PathBuf, head: &'static str) -> Ledger {
        Ledger {
            dir,
            head,
            behind: Default::default(),
        }
    }

    /// Adds a line and makes it durable, with the lines written behind it in the same file.
    fn append(&self, now: i64, line: Value) -> Result<(), Response> {
        let done = self.append_inner(now, line);
        self.note_write(now, done.is_ok());
        done
    }

    /// What the last line written says of whether this ledger can be written: the time of the first that could not be, until one is.
    /// Memory only.
    fn note_write(&self, now: i64, written: bool) {
        let mut since = lock(&NOT_WRITTEN_SINCE);
        if written {
            since.remove(&self.dir);
        } else {
            since.entry(self.dir.clone()).or_insert(now);
        }
    }

    fn append_inner(&self, now: i64, line: Value) -> Result<(), Response> {
        let (path, file) = self.written(now, line)?;
        file.sync_data().map_err(not_written)?;
        // Syncing a file makes all of it durable: the lines behind in the same file are.
        match self.behind.borrow_mut().take() {
            Some((behind, file)) if behind != path => file.sync_data().map_err(not_written),
            _ => Ok(()),
        }
    }

    /// Adds a line that is made durable with the next line added, or when this ledger is
    /// let go of: for a line the order's `SENT` follows at once (the signal taken up, the
    /// plan). Each sync is one full flush of the disk on a Mac (about 5 ms alone, and one
    /// after another when several are asked for at once, as measured 2026-12-07); a line
    /// each was three of them before an order left. The line is in the file at once for
    /// whoever reads the ledger; it is `SENT` that must be durable before the order is sent,
    /// and its sync covers these.
    fn append_behind(&self, now: i64, line: Value) -> Result<(), Response> {
        let done = self.append_behind_inner(now, line);
        if done.is_err() {
            self.note_write(now, false);
        }
        done
    }

    fn append_behind_inner(&self, now: i64, line: Value) -> Result<(), Response> {
        let (path, file) = self.written(now, line)?;
        let before = self.behind.borrow_mut().replace((path.clone(), file));
        match before {
            // Lines of the month before, left behind as the month turned.
            Some((behind, file)) if behind != path => file.sync_data().map_err(not_written),
            _ => Ok(()),
        }
    }

    /// After the line that says an order is sent, and before it is: the month of `now` is a month of the ledger in the mark (it is
    /// no longer `pending`), with the length the month file has now (it was synced with that line) as the least it is to have.
    /// `pending`, and no file, can then be dropped as "nothing was sent for it". An error when that cannot be done.
    fn seal(&self, now: i64) -> std::io::Result<()> {
        if mark_of(&self.dir).is_none() {
            return Ok(());
        }
        let month = month_of(now);
        // The length is taken first and the file synced after it: lines written behind (by an append that holds no lock of the mark)
        // are not synced yet, and a length taken after a sync could count one that a power cut takes away. What is held is never
        // more than the file keeps.
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join(format!("{month}.ndjson")))?;
        let length = file.metadata()?.len();
        file.sync_data()?;
        let _marks = lock(&MARKS);
        let Some(mut mark) = mark_state(&self.dir)? else {
            return Err(std::io::Error::other("the ledger has no mark"));
        };
        mark.pending.remove(&month);
        let least = mark.months.entry(month).or_insert(0);
        *least = (*least).max(length);
        put_mark(&self.dir, &mark)
    }

    fn written(&self, now: i64, mut line: Value) -> Result<(PathBuf, std::fs::File), Response> {
        #[cfg(test)]
        if FAIL_WRITES.with(|fails| {
            let (goes_through, fails_then) = fails.get();
            if goes_through > 0 {
                fails.set((goes_through - 1, fails_then));
                false
            } else if fails_then > 0 {
                fails.set((0, fails_then - 1));
                true
            } else {
                false
            }
        }) {
            return Err(not_written(std::io::Error::other(
                "No space left on device (os error 28)",
            )));
        }
        line["at"] = json!(now);
        // A ledger that was made and is gone (or a month of it) is not made again by a line written to it: that would take the stop
        // away without the person's word (a mark of a binding is a line too). Only the person's restart makes it again. A ledger
        // that was written or read here and is gone is not written to either (what it held is not known).
        if let Err(error) = self.months() {
            return Err(
                if error.get_ref().is_some_and(|inner| inner.is::<Missing>()) {
                    missing()
                } else {
                    unread(error)
                },
            );
        }
        // The first line of a month: the month is put in the mark as `pending` before the line (a stop between the two leaves a
        // month with no line, which is dropped when it is found; nothing was sent for it), and made a month of the ledger after
        // it. A mark that cannot be put there leaves no line for the looks to send from.
        let month = month_of(now);
        let first = announce_month(&self.dir, &month, now).map_err(not_written)?;
        std::fs::create_dir_all(&self.dir).map_err(not_written)?;
        lock(&KEEP).known.insert(self.dir.clone());
        let path = self.dir.join(format!("{month}.ndjson"));
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(not_written)?;
        // A line cut off by a stop while it was written (the file ends without a newline) is
        // closed first: this line is not joined to it, and reading leaves only the cut one
        // out. Nothing of the file is taken away.
        let cut = if ends_cut(&mut file).map_err(not_written)? {
            "\n"
        } else {
            ""
        };
        file.write_all(format!("{cut}{line}\n").as_bytes())
            .map_err(not_written)?;
        if line["kind"] == "plan"
            && let Some(id) = line["plan_id"].as_str()
        {
            lock(&KEEP).fresh.insert(id.to_owned());
        }
        if first {
            // Not needed for the line or for any order: a failure here is made good when the mark is next looked at.
            let _ = settle_month(&self.dir, &month);
        }
        Ok((path, file))
    }

    /// The lines of every month, in the order written. Every month, not the last ones only:
    /// a position held for longer than a month is still QRP's, and its stop still its guard.
    ///
    /// The ledger of the orders sent for signals grows with every signal and is read before
    /// every order, so the lines read once are kept ([`Keep`]) and only what was added to the
    /// files since is read and parsed (an order with 10,000 lines in the ledger spent 24 ms
    /// of its 54 ms reading them again, as measured 2026-12-08 with made-up lines). What is
    /// returned is what reading every file again returns.
    ///
    /// A file that cannot be read is an error, not an absent file and not an empty one: out of open files, a refused
    /// permission, a directory that cannot be listed. What is not read cannot be told from what is not there, and the orders
    /// sent, the plans waiting and the orders whose outcome is unknown are all in these lines (2026-12-31: with the ledger
    /// unread, a second market order went out while the first was unsettled). The only absence that is an empty ledger is the
    /// directory of a ledger nothing was written to or read from in this process (the first start): once lines were written or
    /// read here, a directory that is gone is an error too.
    fn lines(&self) -> Result<Arc<Vec<Value>>, Response> {
        let lines = self.read_lines().map_err(|error| {
            if error.get_ref().is_some_and(|inner| inner.is::<Missing>()) {
                missing()
            } else {
                unread(error)
            }
        })?;
        READ_HERE.with(|read| read.borrow_mut().insert(self.dir.clone()));
        Ok(lines)
    }

    /// The lines for a look that does not wait for the work on the orders ([`WORK`]): a line may be half written while it reads. That
    /// line is not there yet (the next look has it), and it is not noted as cut off by a stop ([`Ledger::has_cut`]), nor is the
    /// ledger noted as read by the worker: nothing an order is decided by is changed. What cannot be read, a damaged line
    /// included, is the error [`lines`] gives: it is not read as a ledger without the line.
    fn glance(&self) -> Result<Arc<Vec<Value>>, Response> {
        let read = || -> std::io::Result<Arc<Vec<Value>>> {
            let months = self.months()?;
            let kept = lock(&KEEP).read(&self.dir, &months)?;
            match kept {
                Some(lines) => Ok(lines),
                None => read_whole(&months).map(|(lines, _)| Arc::new(lines)),
            }
        };
        read().map_err(|error| {
            if error.get_ref().is_some_and(|inner| inner.is::<Missing>()) {
                missing()
            } else {
                unread(error)
            }
        })
    }

    /// Whether the ledger can be read: a ledger that is kept is read as [`lines`] reads it. A larger one is only looked at: the
    /// files of its months are listed (a ledger that is gone is found as `lines` finds it) and each is opened and read at its first
    /// byte, nothing is parsed or kept, and [`KEEP`] is held only to note that the ledger was seen, so that no other read waits for
    /// it. What that finds is what `lines` finds of a file that cannot be opened or read at all; a line that is not JSON is not
    /// looked at there.
    fn readable(&self) -> Result<(), Response> {
        use std::io::Read;
        let checked = || -> std::io::Result<()> {
            let months = self.months()?;
            if !months.is_empty() {
                lock(&KEEP).known.insert(self.dir.clone());
            }
            // A ledger that is kept is read as the orders read it (what was added since, a line that cannot be read included): not
            // more than a look at the files' ends. One too large to be kept is not read through here (each look would hold every
            // other read up for as long as reading it takes, [`KEPT_BYTES_MOST`]): a line of it that is damaged is found by the
            // next read of the orders and of the worker.
            let size: u64 = months
                .iter()
                .map(|m| std::fs::metadata(m).map_or(0, |meta| meta.len()))
                .sum();
            if size <= KEPT_BYTES_MOST {
                return self.read_lines_of(&months).map(|_| ());
            }
            for month in &months {
                let mut first = [0u8; 1];
                // How many bytes came is not asked: an empty month has none.
                let _came = std::fs::File::open(month)?.read(&mut first)?;
            }
            Ok(())
        };
        checked().map_err(|error| {
            if error.get_ref().is_some_and(|inner| inner.is::<Missing>()) {
                missing()
            } else {
                unread(error)
            }
        })?;
        READ_HERE.with(|read| read.borrow_mut().insert(self.dir.clone()));
        Ok(())
    }

    /// Whether a line cut off by a stop was found in this ledger and left out: what was written behind it may be the line that says
    /// an order is sent, and the order may be out.
    fn has_cut(&self) -> bool {
        lock(&KEEP).cut.contains(&self.dir)
    }

    /// Whether the line of the plan was written by this process and nothing of it is sent yet.
    fn is_fresh(&self, plan_id: &str) -> bool {
        lock(&KEEP).fresh.contains(plan_id)
    }

    fn read_lines(&self) -> std::io::Result<Arc<Vec<Value>>> {
        self.read_lines_of(&self.months()?)
    }

    /// The lines of the files of `months` (as [`Ledger::months`] lists them).
    fn read_lines_of(&self, months: &[PathBuf]) -> std::io::Result<Arc<Vec<Value>>> {
        let mut keep = lock(&KEEP);
        match keep.read(&self.dir, months)? {
            Some(lines) => Ok(lines),
            None => {
                let (lines, cut) = read_whole(months)?;
                if cut.any {
                    keep.cut.insert(self.dir.clone());
                }
                Ok(Arc::new(lines))
            }
        }
    }

    /// The files of the months, in the order of the months. A month the mark says lines were written to, and whose file is not
    /// there, makes the ledger [`Missing`] (a ledger whose mark is there and that has no month at all is the whole of it).
    fn months(&self) -> std::io::Result<Vec<PathBuf>> {
        let listing = match std::fs::read_dir(&self.dir) {
            Ok(listing) => listing,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Not known in this process: made before (its mark is there), or never written (the first start). A mark that
                // cannot be looked at is an error: it is not known which. Written or read here before: gone all the same.
                let known = lock(&KEEP).known(&self.dir);
                return match mark_state(&self.dir)? {
                    Some(mark) if mark.legacy || !mark.months.is_empty() => Err(
                        std::io::Error::other(Missing(mark.months.into_keys().collect())),
                    ),
                    _ if known => Err(error),
                    _ => Ok(Vec::new()),
                };
            }
            Err(error) => return Err(error),
        };
        let mut months = Vec::new();
        for entry in listing {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "ndjson") {
                months.push(path);
            }
        }
        // "YYYY-MM.ndjson": the names sort as the months do.
        months.sort();
        check_months(&self.dir, &months)?;
        Ok(months)
    }
}

/// What the mark of a ledger says (`ledger-made/<manual|auto>-<account>.json`): that it was made, and the months lines were
/// written to (`months`), and the month a first line is being written to (`pending`). A mark of the form before months were
/// kept (`legacy`) has no list.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Mark {
    made_at: i64,
    /// The month, and the least its file is to be long (bytes; 0: not known to have more than nothing).
    months: BTreeMap<String, u64>,
    pending: BTreeSet<String>,
    legacy: bool,
}

impl Mark {
    fn json(&self) -> Value {
        json!({"made_at": self.made_at, "months": self.months, "pending": self.pending})
    }

    fn parse(text: &str) -> Option<Mark> {
        let value: Value = serde_json::from_str(text).ok()?;
        let made_at = value["made_at"].as_i64()?;
        let pending = match &value["pending"] {
            Value::Null => BTreeSet::new(),
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            _ => return None,
        };
        let months = match &value["months"] {
            Value::Null => BTreeMap::new(),
            Value::Object(items) => items
                .iter()
                .map(|(month, least)| Some((month.clone(), least.as_u64()?)))
                .collect::<Option<_>>()?,
            _ => return None,
        };
        Some(Mark {
            made_at,
            months,
            pending,
            legacy: value.get("months").is_none(),
        })
    }
}

/// The mark of a ledger of the Service's own: `<data root>/ledger-made/<manual|auto>-<account>.json`, outside `fx/` (where the
/// ledgers are) so that a ledger's folder gone or put back from elsewhere does not take it. `None` for a ledger that is not one
/// of the Service's own (a test's).
fn mark_of(dir: &Path) -> Option<PathBuf> {
    let account = dir.file_name()?.to_str()?;
    let kind_dir = dir.parent()?;
    let kind = kind_dir.file_name()?.to_str()?;
    if !matches!(kind, "manual" | "auto") {
        return None;
    }
    let fx = kind_dir.parent()?;
    if fx.file_name()?.to_str()? != "fx" {
        return None;
    }
    Some(
        fx.parent()?
            .join("ledger-made")
            .join(format!("{kind}-{account}.json")),
    )
}

/// Serialises the changes of the marks (not their reads).
static MARKS: Mutex<()> = Mutex::new(());

/// The mark of the ledger of `dir`: kept in memory once seen (a mark taken away while the Service runs does not make the ledger
/// new), else read from the file. `None`: no mark (or not a ledger with one). An error when that cannot be looked at, and for a
/// mark that cannot be read (it is not "no mark").
fn mark_state(dir: &Path) -> std::io::Result<Option<Mark>> {
    let Some(path) = mark_of(dir) else {
        return Ok(None);
    };
    if let Some(mark) = lock(&KEEP).marks.get(dir) {
        return Ok(Some(mark.clone()));
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // "Not found" is "not made" only where the folder of the marks is a folder or is not there: a file of that name
            // answers "not found" for what is under it on Windows (and "not a directory" elsewhere), and that is not knowing.
            return match path.parent().map(std::fs::metadata) {
                Some(Ok(folder)) if !folder.is_dir() => Err(std::io::Error::other(
                    "the place of the marks of the ledgers is not a folder",
                )),
                Some(Err(error)) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(None),
            };
        }
        Err(error) => return Err(error),
    };
    let mark = Mark::parse(&text)
        .ok_or_else(|| std::io::Error::other("the mark of the ledger cannot be read"))?;
    lock(&KEEP).marks.insert(dir.to_owned(), mark.clone());
    Ok(Some(mark))
}

/// Whether the ledger of `dir` was made (its mark is there). An error when that cannot be looked at.
pub(crate) fn made(dir: &Path) -> std::io::Result<bool> {
    mark_state(dir).map(|mark| mark.is_some())
}

/// How long a mark that another program holds open for a moment (a scan, an indexer) is waited for: tries, and the time between.
const BUSY_TRIES: u32 = 7;
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// Whether the error is the file being held by another program for a moment (on Windows a rename of a file that is open without
/// sharing for delete fails with "access denied" or a sharing violation).
fn busy(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32))
}

/// Tries again, some 120 ms at most in all, while the error is [`busy`]; any other error, or the last one, is returned. The marks'
/// lock is held meanwhile: nothing else of the marks goes on, and the plan waits for this mark (its time is the one it had, not moved
/// by the wait; the plan's own two minutes are far longer than the wait).
fn retried_while_busy<T>(
    mut attempt: impl FnMut() -> std::io::Result<T>,
    sleep: &dyn Fn(std::time::Duration),
) -> std::io::Result<T> {
    let mut tried = 1;
    loop {
        match attempt() {
            Err(error) if busy(&error) && tried < BUSY_TRIES => {
                tried += 1;
                sleep(BUSY_WAIT);
            }
            other => return other,
        }
    }
}

/// Puts the mark in place of the one there (a temporary file, synced, then renamed over it: a stop in between leaves the one or
/// the other whole), and in memory.
fn put_mark(dir: &Path, mark: &Mark) -> std::io::Result<()> {
    let Some(path) = mark_of(dir) else {
        return Ok(());
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(format!("{}\n", mark.json()).as_bytes())?;
        file.sync_all()?;
    }
    retried_while_busy(|| std::fs::rename(&temporary, &path), &|d| {
        std::thread::sleep(d)
    })?;
    // The folder's entry too (a directory cannot be opened to be synced on Windows).
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        std::fs::File::open(folder)?.sync_all()?;
    }
    lock(&KEEP).marks.insert(dir.to_owned(), mark.clone());
    Ok(())
}

/// Before the first line of `month`: the month is `pending` in the mark (the mark is made if it is not there). `true` when
/// that was done (the month is to be made one of the ledger's after the line, [`settle_month`]).
fn announce_month(dir: &Path, month: &str, now: i64) -> std::io::Result<bool> {
    if mark_of(dir).is_none() {
        return Ok(false);
    }
    let _marks = lock(&MARKS);
    let mut mark = mark_state(dir)?.unwrap_or(Mark {
        made_at: now,
        ..Mark::default()
    });
    if mark.months.contains_key(month) || mark.pending.contains(month) {
        return Ok(false);
    }
    mark.pending.insert(month.to_owned());
    put_mark(dir, &mark)?;
    Ok(true)
}

/// After the first line of `month`: the month is one of the ledger's.
fn settle_month(dir: &Path, month: &str) -> std::io::Result<()> {
    let _marks = lock(&MARKS);
    let Some(mut mark) = mark_state(dir)? else {
        return Ok(());
    };
    if mark.pending.remove(month) {
        mark.months.entry(month.to_owned()).or_insert(0);
        put_mark(dir, &mark)?;
    }
    Ok(())
}

/// Sets the mark against the month files found: a month of the mark that has no file makes the ledger [`Missing`]; what is not
/// in the mark is added (a ledger made before the mark, a month put back, a month whose first line was written and not settled),
/// and a month that was only to be written (`pending`, no file) is dropped. The mark is only added to here: only the person's
/// restart takes a month out.
fn check_months(dir: &Path, files: &[PathBuf]) -> std::io::Result<()> {
    // The mark is read and, when it is added to, put back under one hold of the lock: a change made at the same time (the
    // length of a month after an order, a month made one) is not taken back to what was read before it.
    let _marks = lock(&MARKS);
    // A place of a month that is not a file (a folder) or cannot be looked at has no length to compare: it is not "short", it is not
    // read (the lengths of a folder are 4096 here, about 64 on a Mac and 0 on Windows, and none of them is the length of a month).
    let mut lengths: BTreeMap<String, u64> = BTreeMap::new();
    let mut unreadable: Option<std::io::Error> = None;
    for file in files {
        let Some(month) = file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        match std::fs::metadata(file) {
            Ok(meta) if meta.is_file() => {
                lengths.insert(month.to_owned(), meta.len());
            }
            Ok(_) => {
                unreadable = Some(std::io::Error::other(format!(
                    "{} is not a file",
                    file.display()
                )));
            }
            Err(error) => unreadable = Some(error),
        }
    }
    let Some(mark) = mark_state(dir)? else {
        // A ledger made before the marks were has its mark made now, from the months it has. Not being able to is not an error
        // here (a line is not written without it).
        if !files.is_empty() {
            let found = Mark {
                made_at: crate::clock::now_millis() as i64,
                months: lengths.keys().map(|month| (month.clone(), 0)).collect(),
                ..Mark::default()
            };
            let _ = put_mark(dir, &found);
        }
        return Ok(());
    };
    // With a mark, a month that is not a file (or cannot be looked at) is not read, and not "short" either.
    if let Some(error) = unreadable {
        return Err(error);
    }
    if mark.legacy {
        // The form before months were kept: all it says is that the ledger was made.
        if lengths.is_empty() {
            return Err(std::io::Error::other(Missing(BTreeSet::new())));
        }
    } else {
        // A month whose file is not there, or is shorter than it was known to be (a copy of an earlier time, a file emptied).
        let gone: BTreeSet<String> = mark
            .months
            .iter()
            .filter(|(month, least)| lengths.get(*month).is_none_or(|length| length < least))
            .map(|(month, _)| month.clone())
            .collect();
        if !gone.is_empty() {
            return Err(std::io::Error::other(Missing(gone)));
        }
    }
    let mut next = mark.clone();
    next.legacy = false;
    for month in lengths.keys() {
        next.months.entry(month.clone()).or_insert(0);
    }
    next.pending.clear();
    if next != mark {
        let _ = put_mark(dir, &next);
    }
    // Not missing: a restart that waited for a read of the broker is not waited for after this.
    let mut reads = lock(&RESTART_READS);
    if !reads.is_empty() {
        reads.remove(dir);
    }
    Ok(())
}

/// The ledger was made and months of it (or all of it: none named) are gone.
#[derive(Debug)]
struct Missing(BTreeSet<String>);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the mark of the ledger is there and the ledger (or a month of it) is not")
    }
}

impl std::error::Error for Missing {}

/// The ledger was made and is not there: nothing is decided from it until the person has looked at the broker's positions and
/// orders and made it again ([`restart`]).
pub(crate) fn missing() -> Response {
    refuse(
        503,
        "FX_LEDGER_MISSING",
        "為替の注文の記録が見つかりません。記録があったはずなのに、いまは無いので、新しい注文も、決済も、送った注文の見回りも止めています。取引先の画面で建玉と注文を確かめた後、QuantsDig の画面から記録を作り直して再開できます",
    )
}

/// Whether the file has bytes and its last is not a newline.
fn ends_cut(file: &mut std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0_u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

/// The lines of the files, each read whole: what the kept lines must equal, and what is
/// returned when they cannot be kept.
fn read_whole(months: &[PathBuf]) -> std::io::Result<(Vec<Value>, Cut)> {
    let mut lines = Vec::new();
    let mut cut = Cut::default();
    for (at, month) in months.iter().enumerate() {
        let (read, mut cut_here) = parsed(&std::fs::read(month)?, month, true)?;
        lines.extend(read);
        // What is cut off at the end of a month that is not the last has the next month's lines after it.
        if cut_here.any && at + 1 < months.len() && !cut_here.inside {
            cut_here.inside = true;
            cut_here.month = Some(file_name_of(month));
        }
        cut = cut.or(cut_here);
    }
    if cut.inside && !Refs::default().take(&lines) {
        return Err(std::io::Error::other(Damaged::Orphan {
            month: cut.month.clone().unwrap_or_default(),
            kind: kind_of(months.first().map_or(Path::new(""), PathBuf::as_path)),
        }));
    }
    Ok((lines, cut))
}

/// Lines left out of a file as cut off by a stop: `any`, and `inside`: with a line ended after one (not at the end of the file).
#[derive(Clone, Debug, Default)]
struct Cut {
    any: bool,
    inside: bool,
    /// The file of the first one `inside`.
    month: Option<String>,
}

impl Cut {
    fn or(self, other: Cut) -> Cut {
        Cut {
            any: self.any || other.any,
            inside: self.inside || other.inside,
            month: self.month.or(other.month),
        }
    }
}

/// Whose ledger a file or a folder of it is: `auto` when `fx/auto/` is in its path, else `manual`.
fn kind_of(path: &Path) -> &'static str {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str()).collect();
    if parts.windows(2).any(|w| w[0] == "fx" && w[1] == "auto") {
        "auto"
    } else {
        "manual"
    }
}

/// The name of a month's file.
fn file_name_of(month: &Path) -> String {
    month
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A line of a ledger that is not JSON and is not one cut off by a stop: the file was changed or damaged from outside. Nothing is
/// decided from a ledger with such a line (a plan or an order line left out would send the same order again, or leave a position
/// out of what QuantsDig keeps an eye on), so it cannot be read ([`unread`]). Says where, and nothing of the line.
#[derive(Debug)]
enum Damaged {
    /// A line that is not JSON and not a cut one. `line`: its number in the file, when the lines read are the file's from its start.
    Line {
        month: String,
        line: Option<usize>,
        /// `manual` or `auto`: whose ledger (its files are under `fx/<kind>/`).
        kind: &'static str,
    },
    /// A line cut off in the middle of the ledger (which a damaged line is taken for: the end of a line changed) and lines that
    /// refer to what it may have been: a plan or a signal there is no line of.
    Orphan { month: String, kind: &'static str },
}

impl Damaged {
    /// The file and the line (when it is said) the ledger is damaged at.
    fn place(&self) -> (&str, Option<usize>, &'static str) {
        match self {
            Damaged::Line { month, line, kind } => (month, *line, kind),
            Damaged::Orphan { month, kind } => (month, None, kind),
        }
    }
}

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Damaged::Line { month, line, kind } => {
                match line {
                    Some(line) => write!(f, "{month} の {line} 行目が壊れています")?,
                    None => write!(f, "{month} に、後から足された壊れた行があります")?,
                }
                write!(
                    f,
                    "（書き途中で止まった行ではありません）。そのファイルは、データの場所の下の fx/{kind}/ の、口座のフォルダの中にあります。その月のファイルを別の場所へ移すと「見つからない」状態になり、作り直して再開できます"
                )
            }
            Damaged::Orphan { month, kind } => write!(
                f,
                "{month} に、書き途中で止まったように見える行が途中にあり、その行にあったはずの計画や合図を指す行が残っています（行の終わりが壊れた形かもしれません）。そのファイルは、データの場所の下の fx/{kind}/ の、口座のフォルダの中にあります。その月のファイルを別の場所へ移すと「見つからない」状態になり、作り直して再開できます"
            ),
        }
    }
}

impl std::error::Error for Damaged {}

/// Whether `raw` is a line cut off while it was written: the start of a JSON text, ended early (a line cut inside a character too).
/// Zeros at its end are what a power cut leaves (a file that is longer than what was written through), and are left out first
/// (this is a reading of how file systems behave, not something that was measured here). Any line that is not the start of JSON
/// is not.
fn cut_off(raw: &[u8]) -> bool {
    // What a power cut leaves of a block not written through: zeros after the start of the line (or only zeros).
    let end = raw.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1);
    if end == 0 {
        return !raw.is_empty();
    }
    let raw = &raw[..end];
    let text = match std::str::from_utf8(raw) {
        Ok(text) => text,
        // Ended inside a character: what is before it. Bytes that are not text in the middle are not a cut line.
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&raw[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return false,
    };
    serde_json::from_str::<Value>(text).is_err_and(|error| error.is_eof())
}

/// Whether a line read is a plan with no steps: `kind` is `plan` and `steps` is not an array with a step in it.
fn plan_without_steps(line: &Value) -> bool {
    line["kind"] == "plan" && line["steps"].as_array().is_none_or(Vec::is_empty)
}

/// One line as JSON, and whether it is a plan with no steps.
fn read_line_bytes(raw: &[u8]) -> Result<(Value, bool), serde_json::Error> {
    serde_json::from_slice::<Value>(raw).map(|line| {
        let plan = plan_without_steps(&line);
        (line, plan)
    })
}

/// The same for a line that is known to be text: its strings are not checked to be text again.
fn read_text_line(raw: &str) -> Result<(Value, bool), serde_json::Error> {
    serde_json::from_str::<Value>(raw).map(|line| {
        let plan = plan_without_steps(&line);
        (line, plan)
    })
}

/// The lines that are JSON values, each line by itself. A line that is empty or was cut off by a stop while it was written (the
/// start of a JSON text, ended early: the last line of a file a stop came in, or one a later line closed) is left out. Any other
/// line that is not JSON is [`Damaged`], so that the ledger cannot be read. `from_start`: the bytes are the file from its first
/// line (the number of the line is then said).
fn parsed(bytes: &[u8], month: &Path, from_start: bool) -> std::io::Result<(Vec<Value>, Cut)> {
    let mut taking = Taking {
        bytes,
        month,
        from_start,
        lines: Vec::new(),
        cut: Cut::default(),
    };
    match std::str::from_utf8(bytes) {
        // The whole of it is text (all but a line cut off inside a character): each line is read as text, which is not checked again
        // string by string.
        Ok(text) => {
            for (at, raw) in text.split('\n').enumerate() {
                taking.take(at, raw.as_bytes(), read_text_line(raw))?;
            }
        }
        Err(_) => {
            for (at, raw) in bytes.split(|&b| b == b'\n').enumerate() {
                taking.take(at, raw, read_line_bytes(raw))?;
            }
        }
    }
    Ok((taking.lines, taking.cut))
}

/// The lines taken so far of the bytes of a file, and what was left out as cut off.
struct Taking<'a> {
    bytes: &'a [u8],
    month: &'a Path,
    from_start: bool,
    lines: Vec<Value>,
    cut: Cut,
}

impl Taking<'_> {
    fn damaged(&self, at: usize) -> std::io::Error {
        std::io::Error::other(Damaged::Line {
            month: file_name_of(self.month),
            line: self.from_start.then_some(at + 1),
            kind: kind_of(self.month),
        })
    }

    /// The line `at` (its bytes `raw`, inside the file's bytes), read as `read` says.
    fn take(
        &mut self,
        at: usize,
        raw: &[u8],
        read: Result<(Value, bool), serde_json::Error>,
    ) -> std::io::Result<()> {
        // The lines are nearly all JSON: what is not is looked at after it failed to be read.
        if let Ok((line, plan_without_steps)) = read {
            // A plan is written with its steps (at least the one). One with none is a line whose words were changed (the key of
            // its steps, a bracket): the looks take its first step, and one that is not there stopped them at every look.
            if plan_without_steps {
                return Err(self.damaged(at));
            }
            self.lines.push(line);
        } else if raw.iter().all(u8::is_ascii_whitespace) {
        } else if cut_off(raw) {
            // Cut off, with a line ended after it (not the end of the file a stop came in): this is what a damaged line looks like
            // too when the end of it changed, so what refers to it is looked for ([`Refs`]).
            let from = raw.as_ptr() as usize - self.bytes.as_ptr() as usize;
            self.cut.any = true;
            if from + raw.len() < self.bytes.len() && !self.cut.inside {
                self.cut.inside = true;
                self.cut.month = Some(file_name_of(self.month));
            }
        } else {
            return Err(self.damaged(at));
        }
        Ok(())
    }
}

/// What the lines of a ledger that has a cut line in its middle refer to. A line cut off by a stop is left out, and nothing was sent
/// for it (what is written before an order is sent is not left half written: the order is not sent when it is). A damaged line
/// whose end changed looks the same, and leaving it out would leave out a plan whose order was sent, or a signal taken. Lines that
/// refer to a plan (its steps, a note, a position gone) or to a signal (the plan of its entry) with no line of it say that.
#[derive(Default)]
struct Refs {
    plans: HashSet<String>,
    signals: HashSet<String>,
}

impl Refs {
    /// Takes the lines in the order written. `false`: one refers to a plan or a signal none of the lines before it is of.
    fn take(&mut self, lines: &[Value]) -> bool {
        let mut whole = true;
        for line in lines {
            match line["kind"].as_str() {
                Some("plan") => {
                    self.plans.insert(line["plan_id"].to_string());
                    let auto = &line["auto"];
                    if auto["role"] == "entry"
                        && !auto["signal"].is_null()
                        && !self.signals.contains(&auto["signal"].to_string())
                    {
                        whole = false;
                    }
                    if !auto["of"].is_null() && !self.plans.contains(&auto["of"].to_string()) {
                        whole = false;
                    }
                }
                Some("signal") => {
                    self.signals.insert(line["id"].to_string());
                }
                Some("step" | "note" | "gone")
                    if !line["plan_id"].is_null()
                        && !self.plans.contains(&line["plan_id"].to_string()) =>
                {
                    whole = false;
                }
                _ => {}
            }
        }
        whole
    }
}

/// The most bytes of ledger files whose lines are kept, of all ledgers together (the parsed
/// lines took 4 to 12 times that in memory, as measured 2026-12-08 on Linux with made-up
/// lines: about 50 MB at the most). The ledger read least lately is let go of first; a
/// ledger larger than this alone is read whole each time.
const KEPT_BYTES_MOST: u64 = 4 << 20;
/// The most ledgers kept (an account that is gone leaves its key behind until then).
const KEPT_LEDGERS_MOST: usize = 64;
/// How many of the last bytes read of a file are compared before more is read behind them.
const KEPT_SEAM_BYTES: usize = 64;

#[cfg(test)]
thread_local! {
    /// How many times this thread read the kept lines (for the tests: the other threads' reads are not counted).
    static KEEP_READS_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The lines of the ledgers as last read, by the directory of the ledger.
static KEEP: Mutex<Keep> = Mutex::new(Keep {
    ledgers: BTreeMap::new(),
    reads: 0,
    known: BTreeSet::new(),
    marks: BTreeMap::new(),
    cut: BTreeSet::new(),
    fresh: BTreeSet::new(),
});

struct Keep {
    ledgers: BTreeMap<PathBuf, Kept>,
    /// Counts the reads: which ledger was read least lately.
    reads: u64,
    /// The directories of ledgers that had a line written or read in this process: one of them that cannot be listed is
    /// unreadable, not a ledger nothing was written to. (Kept apart from `ledgers`, which lets go of a ledger that is too
    /// large; a few paths a ledger.)
    known: BTreeSet<PathBuf>,
    /// The marks of the ledgers (by their folders) this process has seen there or put there.
    marks: BTreeMap<PathBuf, Mark>,
    /// The ledgers (by their folders) a line cut off by a stop was found in, and left out, since this process read them.
    cut: BTreeSet<PathBuf>,
    /// The plans whose line was written by this process and whose first order is not sent yet: what it is to send, it sends.
    fresh: BTreeSet<String>,
}

struct Kept {
    months: Vec<KeptMonth>,
    lines: Arc<Vec<Value>>,
    read_at: u64,
    /// What the lines refer to, kept once a line cut off in the middle was found (and only then).
    refs: Option<Refs>,
}

/// A file as far as it was read: its lines are in [`Kept::lines`].
struct KeptMonth {
    path: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// The last bytes read (at most [`KEPT_SEAM_BYTES`]).
    seam: Vec<u8>,
}

impl KeptMonth {
    /// The lines added to the file since it was read this far, and the file as far as read
    /// now. `None`: the file cannot be read on from here (not there, rewritten, its end not
    /// a whole line), and the ledger is read whole.
    fn more(&self) -> std::io::Result<Option<(Vec<Value>, Cut, KeptMonth)>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(&self.path)?;
        let Some(at) = self.len.checked_sub(self.seam.len() as u64) else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(at))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let Ok(modified) = file.metadata()?.modified() else {
            // No modification time on this system: the file cannot be told rewritten, so it is read whole.
            return Ok(None);
        };
        let modified = Some(modified);
        let Some((seam, added)) = bytes.split_at_checked(self.seam.len()) else {
            return Ok(None);
        };
        let rewritten = self.len > 0 && added.is_empty() && modified != self.modified;
        if seam != self.seam || rewritten {
            return Ok(None);
        }
        if !(added.is_empty() || added.ends_with(b"\n")) {
            return Ok(None);
        }
        let from = bytes.len().saturating_sub(KEPT_SEAM_BYTES);
        let month = KeptMonth {
            path: self.path.clone(),
            len: self.len + added.len() as u64,
            modified,
            seam: bytes[from..].to_vec(),
        };
        let (lines, cut) = parsed(added, &self.path, self.len == 0)?;
        Ok(Some((lines, cut, month)))
    }

    fn new(path: &Path) -> KeptMonth {
        KeptMonth {
            path: path.to_owned(),
            len: 0,
            modified: None,
            seam: Vec::new(),
        }
    }
}

impl Keep {
    /// Whether a line was written or read in the ledger of `dir` in this process.
    fn known(&self, dir: &Path) -> bool {
        self.known.contains(dir)
    }

    /// The lines of the ledger in `dir`, whose files are `months` now. `None` when they
    /// cannot be kept (then nothing of this ledger is); an error when a file cannot be read.
    fn read(&mut self, dir: &Path, months: &[PathBuf]) -> std::io::Result<Option<Arc<Vec<Value>>>> {
        self.reads += 1;
        #[cfg(test)]
        KEEP_READS_HERE.with(|n| n.set(n.get() + 1));
        if !months.is_empty() {
            self.known.insert(dir.to_owned());
        }
        let kept = self.ledgers.remove(dir);
        // The files read before are the first of the files now, or everything is read again.
        let kept = kept.filter(|kept| {
            kept.months.len() <= months.len()
                && kept.months.iter().zip(months).all(|(a, b)| &a.path == b)
        });
        let mut kept = kept.unwrap_or_else(|| Kept {
            months: Vec::new(),
            lines: Arc::default(),
            read_at: 0,
            refs: None,
        });
        let mut added = Vec::new();
        let mut cut = Cut::default();
        let mut now = Vec::with_capacity(months.len());
        for (at, path) in months.iter().enumerate() {
            let before = kept.months.get(at);
            let read = match before {
                Some(before) => before.more()?,
                None => KeptMonth::new(path).more()?,
            };
            let (lines, cut_here, month) = match read {
                Some(read) => read,
                // Read before and no longer as it was: once more, with nothing kept.
                None if !kept.months.is_empty() => return self.read(dir, months),
                None => return Ok(None),
            };
            // Only the last file read before, and the files after it, may have more.
            if !lines.is_empty() && at + 1 < kept.months.len() {
                return self.read(dir, months);
            }
            added.extend(lines);
            cut = cut.or(cut_here);
            now.push(month);
        }
        // Once a line was found cut off in the middle, what the lines refer to is looked at as they come (what was kept before is
        // only taken in: a ledger from an older form may hold lines that refer to nothing).
        if cut.any {
            self.cut.insert(dir.to_owned());
        }
        if cut.inside || kept.refs.is_some() {
            let fresh = kept.refs.is_none();
            let mut refs = kept.refs.take().unwrap_or_default();
            if fresh {
                refs.take(&kept.lines);
            }
            if !refs.take(&added) {
                return Err(std::io::Error::other(Damaged::Orphan {
                    month: cut.month.clone().unwrap_or_default(),
                    kind: kind_of(dir),
                }));
            }
            kept.refs = Some(refs);
        }
        if !added.is_empty() {
            // Whoever still holds the lines read before keeps them as they were.
            Arc::make_mut(&mut kept.lines).extend(added);
        }
        kept.months = now;
        kept.read_at = self.reads;
        let lines = kept.lines.clone();
        // A ledger too large alone is not kept (and lets go of no other for its sake).
        if kept.months.iter().map(|m| m.len).sum::<u64>() <= KEPT_BYTES_MOST {
            self.ledgers.insert(dir.to_owned(), kept);
            self.trim();
        }
        Ok(Some(lines))
    }

    fn bytes(&self) -> u64 {
        let of = |kept: &Kept| kept.months.iter().map(|m| m.len).sum::<u64>();
        self.ledgers.values().map(of).sum()
    }

    /// Lets go of the ledgers read least lately while there are too many or too much.
    fn trim(&mut self) {
        while self.ledgers.len() > KEPT_LEDGERS_MOST || self.bytes() > KEPT_BYTES_MOST {
            let oldest = self
                .ledgers
                .iter()
                .min_by_key(|(_, kept)| kept.read_at)
                .map(|(dir, _)| dir.clone());
            let Some(oldest) = oldest else { return };
            self.ledgers.remove(&oldest);
        }
    }
}

/// A Service started again, as far as the ledger of `dir` goes: nothing of it is kept and it is not known to have been there
/// (tests; of one ledger, since the tests run side by side).
#[cfg(test)]
pub(crate) fn forgotten(dir: &Path) {
    let mut keep = lock(&KEEP);
    keep.ledgers.remove(dir);
    keep.known.remove(dir);
    keep.marks.remove(dir);
    keep.cut.remove(dir);
    let head = format!("{}|", dir.display());
    lock(&CANCEL_HANDED).retain(|key| !key.starts_with(&head));
}

/// Nothing of the ledger of `dir` is kept in memory, and it is not known to have been there: as a Service started again would
/// have it (the person has made the ledger again, [`restart`]).
fn forget(dir: &Path) {
    let mut keep = lock(&KEEP);
    keep.ledgers.remove(dir);
    keep.known.remove(dir);
    keep.marks.remove(dir);
    keep.cut.remove(dir);
}

/// How long an account's ledger may stay unread, as the looks of the worker find it, before the person is told (once): two
/// minutes (the worker looks each second while it has a plan open, and a read that is held up by a scan or a sync is tried again
/// for 120 ms, so a ledger unread for two minutes is not a moment's). The state of the ledger says `UNREADABLE` from the first look.
pub(crate) const LEDGER_UNREAD_TELLS_MS: i64 = 120_000;

/// How long the ledger must be read at every look, with none found unreadable, for the time it was unreadable to be over: a
/// ledger read once between two looks that cannot read it is not read again.
pub(crate) const LEDGER_READ_AGAIN_MS: i64 = 300_000;

/// One time the ledger could not be read, from the first look that found it so to the looks that read it for long enough.
struct Unreadable {
    began: i64,
    last_unread: i64,
    /// The first of the looks that read it since the last that could not.
    read_since: Option<i64>,
    told: bool,
}

/// Each ledger the worker looks at (by its key) that has been found unreadable, and not yet read again for long enough.
static UNREAD_LOOKS: Mutex<BTreeMap<String, Unreadable>> = Mutex::new(BTreeMap::new());

/// The ledgers (by their folders) the looks found damaged, and where: the file's name and the line.
/// Where a ledger is damaged: the file's name, the line, and whose ledger (`manual` or `auto`).
type DamagedAt = (String, Option<usize>, String);

static DAMAGED: Mutex<BTreeMap<PathBuf, DamagedAt>> = Mutex::new(BTreeMap::new());

/// Where the answer says the ledger is damaged (`words_values`), when it does.
fn damaged_in(response: &Response) -> Option<DamagedAt> {
    let body: Value = serde_json::from_slice(&response.body).ok()?;
    let error = &body["error"];
    (error["words_code"] == "LEDGER_DAMAGED").then(|| {
        (
            error["words_values"]["month"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            error["words_values"]["line"]
                .as_u64()
                .and_then(|line| usize::try_from(line).ok()),
            error["words_values"]["kind"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    })
}

fn code_is(response: &Response, code: &str) -> bool {
    serde_json::from_slice::<Value>(&response.body).is_ok_and(|body| body["error"]["code"] == code)
}

fn is_unread(response: &Response) -> bool {
    code_is(response, "FX_LEDGER_UNREADABLE")
}

fn is_missing(response: &Response) -> bool {
    code_is(response, "FX_LEDGER_MISSING")
}

/// What a look of the worker found of a ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// The look read it (a look that was made through).
    Read,
    /// It could not be read.
    Unread,
    /// It was made (its mark is there) and its lines are gone: it cannot be read either, and is told as another thing to the person.
    Missing,
    /// It cannot be read because a line of it is damaged (waiting does not mend it): told as another thing to the person, with the
    /// file and the line (see [`DAMAGED`]).
    Damaged,
    /// The look failed for another reason (the broker not reached, a write): nothing is known of whether it was read.
    Unknown,
}

thread_local! {
    /// The ledgers (by their folders) this thread has read through since [`Found::start`]: a look that failed for another
    /// reason (the broker not reached) failed before the ledger was read, or after.
    static READ_HERE: std::cell::RefCell<BTreeSet<PathBuf>> = const { std::cell::RefCell::new(BTreeSet::new()) };
}

impl Found {
    /// Before a look of the worker at the ledger: what was read of it so far is not of this look.
    pub(crate) fn start() {
        READ_HERE.with(|read| read.borrow_mut().clear());
    }

    /// What the look found of the ledger in `dir`: read (the look was made through, or failed for another reason after the
    /// ledger was read), not readable, or failed for another reason before it was read, so that nothing is known.
    pub(crate) fn of<T>(looked: &Result<T, Response>, dir: &Path) -> Found {
        match looked {
            Ok(_) => {
                let mut damaged = lock(&DAMAGED);
                if !damaged.is_empty() {
                    damaged.remove(dir);
                }
                Found::Read
            }
            Err(response) if is_unread(response) => match damaged_in(response) {
                Some(place) => {
                    lock(&DAMAGED).insert(dir.to_owned(), place);
                    Found::Damaged
                }
                None => Found::Unread,
            },
            Err(response) if is_missing(response) => Found::Missing,
            Err(_) if READ_HERE.with(|read| read.borrow().contains(dir)) => Found::Read,
            Err(_) => Found::Unknown,
        }
    }
}

/// What the looks at a ledger say of its being readable, as lines of the currency log, and whether the time it was not
/// readable is still open (so that the worker goes on looking). The time begins at the first look that finds it unreadable
/// (`fx_ledger_unreadable`, state `begin`), and is over when the looks have read it for [`LEDGER_READ_AGAIN_MS`] with none
/// finding it unreadable between (state `end`, `for_ms` up to the last look that could not read it). If it is still unreadable
/// [`LEDGER_UNREAD_TELLS_MS`] after it began, `fx_ledger_unreadable_long` (`fx_ledger_missing_long` for a ledger that was made and is gone) is said once for the whole time: it is what the
/// person is told of, however many times it was read for a moment inside. A look that found nothing out (`Unknown`) counts
/// for neither, and the looks that read it must follow one another (it sets that time back). Not one line at every look, and no account, pair or path in any: `key` tells the ledgers apart in the
/// memory only. What orders and looks wait for while it is unread is in [`Ledger::lines`].
pub(crate) fn ledger_look(key: &str, found: Found, now: i64) -> (Vec<Value>, bool) {
    let mut all = lock(&UNREAD_LOOKS);
    let mut lines = Vec::new();
    match found {
        // Nothing is known of it: not a look that read it, so the time it has been read for starts again.
        Found::Unknown => {
            if let Some(time) = all.get_mut(key) {
                time.read_since = None;
            }
        }
        Found::Unread | Found::Missing | Found::Damaged => {
            // The ledger was made and is gone (its mark is there), or a line of it is damaged, or it cannot be read: told apart in
            // the log and to the person.
            let gone = found == Found::Missing;
            let damaged = found == Found::Damaged;
            let time = all.entry(key.to_owned()).or_insert_with(|| {
                lines.push(if gone {
                    json!({"event": "fx_ledger_unreadable", "state": "begin", "why": "missing"})
                } else if damaged {
                    json!({"event": "fx_ledger_unreadable", "state": "begin", "why": "damaged"})
                } else {
                    json!({"event": "fx_ledger_unreadable", "state": "begin"})
                });
                Unreadable {
                    began: now,
                    last_unread: now,
                    read_since: None,
                    told: false,
                }
            });
            time.last_unread = now;
            time.read_since = None;
            if !time.told && now - time.began >= LEDGER_UNREAD_TELLS_MS {
                time.told = true;
                lines.push(json!({"event": if gone {
                    "fx_ledger_missing_long"
                } else if damaged {
                    "fx_ledger_damaged_long"
                } else {
                    "fx_ledger_unreadable_long"
                }}));
            }
        }
        Found::Read => {
            if let Some(time) = all.get_mut(key) {
                let since = *time.read_since.get_or_insert(now);
                if now - since >= LEDGER_READ_AGAIN_MS {
                    lines.push(json!({"event": "fx_ledger_unreadable", "state": "end",
                        "for_ms": time.last_unread - time.began}));
                    all.remove(key);
                }
            }
        }
    }
    (lines, all.contains_key(key))
}

/// The ledger cannot be read: nothing is decided from it (no order is sent, no plan is judged) until it can.
pub(crate) fn unread(error: std::io::Error) -> Response {
    // A line that is damaged is not read by waiting: the file and the line are said, as words of their own for the screen.
    if let Some(damaged) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Damaged>())
    {
        let (month, line, kind) = damaged.place();
        return Response::json(
            503,
            &json!({"error": {
                "code": "FX_LEDGER_UNREADABLE",
                "message": format!("為替の注文の記録に壊れた行があり、読めません。待っても直りません。新しい注文も、決済も、送った注文の見回りも止めています: {error}。作り直す前に、取引先の画面で建玉と注文を確かめてください（作り直すと、全自動が新しく注文を出すことがあります）"),
                "words_code": "LEDGER_DAMAGED",
                "words_values": {"month": month, "line": line, "kind": kind},
            }}),
        );
    }
    refuse(
        503,
        "FX_LEDGER_UNREADABLE",
        &format!(
            "為替の注文の記録を読めません。読めるようになるまで、注文も見回りの判断も止めます: {error}"
        ),
    )
}

// (test) The lines of a ledger (of this thread) that still go through, and then the ones that fail as a full disk does.
#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_WRITES: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

thread_local! {
    /// The call that was handed over to the provider in `advance` and whose result the ledger does not say yet: `place` or
    /// `cancel`.
    static HANDED: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    /// Whether a call was handed over to the provider in `advance` (whether or not its result is written).
    static ANY_HANDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The call is made; from here until a line of its result is written the order may be at the broker.
fn handed(venue: &dyn Venue, method: &'static str, params: &Value) -> Called {
    let called = venue.call(method, params);
    HANDED.with(|handed| {
        handed.set(Some(if method == "orders.cancel" {
            "cancel"
        } else {
            "place"
        }))
    });
    ANY_HANDED.with(|any| any.set(true));
    called
}

/// What fails after something was handed over to the provider: `FX_ORDER_SENT_UNRECORDED`, whatever failed (the ledger could not take
/// a line or be read, the account could not be read). The words do not say the order was sent, nor that it was not: it was handed
/// over, and whether it arrived is known at the broker. `unwritten` is what was handed over and has no result in the ledger.
fn after_handing(unwritten: Option<&str>, error: &Response) -> Response {
    let body: Value = serde_json::from_slice(&error.body).unwrap_or(Value::Null);
    let cause = body["error"]["code"].as_str().unwrap_or_default();
    let detail = body["error"]["message"].as_str().unwrap_or_default();
    let (message, words_code, what) = match unwritten {
        Some(what) => {
            let subject = if what == "cancel" {
                "取り消しを"
            } else {
                "注文を"
            };
            let later = if cause == "FX_LEDGER_NOT_WRITTEN" {
                "記録に書けるようになると、次の見回りが取引先の記録を読んで結果を書きます。"
            } else {
                ""
            };
            (
                format!(
                    "{subject}取引先へ渡しましたが、結果を記録に書けなかったため、届いたか分かりません。取引先の画面で確かめてください。{later}（{detail}）"
                ),
                "SENT_NOT_WRITTEN",
                what,
            )
        }
        None => (
            format!(
                "注文を取引先へ渡しました。結果は記録に書けましたが、そのあとの段を進められませんでした。取引先の画面で注文と建玉を確かめてください。（{detail}）"
            ),
            "SENT_THEN_STOPPED",
            "place",
        ),
    };
    Response::json(
        500,
        &json!({"error": {
            "code": "FX_ORDER_SENT_UNRECORDED",
            "message": message,
            "words_code": words_code,
            "words_values": {"what": what, "cause": cause},
        }}),
    )
}

fn not_written(error: std::io::Error) -> Response {
    // Where nothing was handed over before it (`advance` says it otherwise when something was): the order was not sent.
    Response::json(
        500,
        &json!({"error": {
            "code": "FX_LEDGER_NOT_WRITTEN",
            "message": format!("為替の注文の記録に書けません: {error}"),
            "words_code": "ORDER_NOT_SENT",
        }}),
    )
}

impl Drop for Ledger {
    /// The lines written behind that no other line followed are made durable here.
    fn drop(&mut self) {
        if let Some((path, file)) = self.behind.get_mut().take()
            && let Err(error) = file.sync_data()
        {
            eprintln!("fx ledger {}: not synced: {error}", path.display());
        }
    }
}

/// A plan as the ledger's lines leave it.
#[derive(Clone, Debug)]
pub(crate) struct PlanState {
    pub plan: Value,
    pub steps: Vec<Value>,
    pub stopped: Option<Value>,
}

/// Whether a step needs nothing more for its plan to go on: an order that rests (a stop, a
/// limit) is through once the broker has it.
fn settled(step: &Value) -> bool {
    // A new limit (IFD・IFDOCO) that waits for its price also rests, once it has been looked
    // at for a while (`ENTRY_LOOK_MS`, then `left_resting`) so that one filled at once is timed.
    let rests = matches!(step["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
        && (!step["protect"].is_object() || step["left_resting"] == true);
    match step["state"].as_str() {
        Some("FILLED" | "CANCELLED" | "REJECTED" | "EXPIRED" | "SKIPPED") => true,
        Some("PENDING" | "PARTIALLY_FILLED") => rests,
        _ => false,
    }
}

impl PlanState {
    pub fn id(&self) -> &str {
        self.plan["plan_id"].as_str().unwrap_or_default()
    }

    pub fn state(&self) -> &'static str {
        if self.stopped.is_some() {
            "STOPPED"
        } else if self.steps.iter().all(settled) {
            "DONE"
        } else {
            "RUNNING"
        }
    }

    /// [`json`](Self::json), and for a plan that is over with its close refused (it is not "stopped", so no words of a
    /// stop come with it) the same words a stopped plan would carry about the stop that was taken off, as `notice`
    /// (the state of the plan is not changed; the screen shows the field as it is).
    fn json_in(&self, plans: Option<&[PlanState]>) -> Value {
        let mut plan = self.json();
        let refused = self.steps.iter().any(|s| {
            s["kind"] == "MARKET" && s["position_effect"] == "CLOSE" && s["state"] == "REJECTED"
        });
        if refused
            && self.state() == "DONE"
            && let Some(words) = notice_of(plans, self)
        {
            plan["notice"] = json!(words);
            if words == PROTECT_UNREAD_WORDS {
                plan["words_code"] = json!(LEDGER_UNREAD_WORDS_CODE);
            }
        }
        plan
    }

    fn json(&self) -> Value {
        let mut plan = json!({
            "plan_id": self.plan["plan_id"], "at": self.plan["at"], "pair": self.plan["pair"],
            "action": self.plan["action"], "state": self.state(), "stopped": self.stopped,
            "steps": self.steps,
        });
        if self.stopped.as_ref().is_some_and(|stopped| {
            stopped["message"]
                .as_str()
                .is_some_and(|message| message.ends_with(PROTECT_UNREAD_WORDS))
        }) {
            plan["words_code"] = json!(LEDGER_UNREAD_WORDS_CODE);
        }
        if let Some(code) = self.stopped.as_ref().and_then(|s| s["words_code"].as_str()) {
            plan["words_code"] = json!(code);
            plan["words_values"] = self
                .stopped
                .as_ref()
                .map_or(json!({}), |s| s["words_values"].clone());
        }
        // Who sent it, when not the person (an AI by a tool of the screen).
        if self.plan["by"].is_string() {
            plan["by"] = self.plan["by"].clone();
        }
        plan
    }
}

/// The plans of the lines, in the order pressed, and the fills.
fn fold(lines: &[Value]) -> (Vec<PlanState>, Vec<Value>) {
    let mut plans: Vec<PlanState> = Vec::new();
    let mut fills = Vec::new();
    // Where the first plan of each id is, and the ids of the fills noted: looked up by the
    // id as written (its JSON text), not by going through all of them for every line.
    let mut first: HashMap<String, usize> = HashMap::new();
    let mut noted: HashSet<String> = HashSet::new();
    for line in lines {
        let plan =
            |first: &HashMap<String, usize>| first.get(&line["plan_id"].to_string()).copied();
        match line["kind"].as_str() {
            Some("plan") => {
                first
                    .entry(line["plan_id"].to_string())
                    .or_insert(plans.len());
                plans.push(PlanState {
                    plan: line.clone(),
                    steps: line["steps"].as_array().cloned().unwrap_or_default(),
                    stopped: None,
                })
            }
            Some("step") => {
                if let Some(at) = plan(&first) {
                    let found = plans[at].steps.iter_mut().find(|s| s["n"] == line["n"]);
                    if let (Some(step), Some(changed)) = (found, line["set"].as_object()) {
                        for (key, value) in changed {
                            step[key.as_str()] = value.clone();
                        }
                        step["updated_at"] = line["at"].clone();
                    }
                }
            }
            Some("note") if line["stopped"].is_object() => {
                if let Some(at) = plan(&first) {
                    plans[at].stopped = Some(line["stopped"].clone());
                }
            }
            // A fill noted twice (once more as outside while the month before was not read,
            // 2026-12-01) is the first one noted.
            Some("fill")
                if line["fill_id"].is_null() || noted.insert(line["fill_id"].to_string()) =>
            {
                fills.push(line.clone())
            }
            _ => {}
        }
    }
    (plans, fills)
}

// ---------------------------------------------------------------------------------------
// What the provider holds.

fn params_of(account: &BoundAccount) -> Value {
    let mut params = json!({});
    if !account.account.is_empty() {
        params["account"] = json!(account.account);
    }
    params
}

fn unavailable(what: &str, called: &Called) -> Response {
    let why = match called {
        Called::Refused(code)
        | Called::RefusedAs(code, _)
        | Called::Later(code)
        | Called::Unknown(code) => code.as_str(),
        Called::Ok(_) => "INVALID_ANSWER",
    };
    refuse(
        409,
        "FX_ACCOUNT_UNAVAILABLE",
        &format!("{what}を読めませんでした（{why}）。何も送りません"),
    )
}

/// A position as the provider gives it.
#[derive(Clone, Debug, PartialEq)]
struct Position {
    id: String,
    pair: String,
    side: String,
    size: Decimal,
    avg_price: Option<Decimal>,
    opened_at: Value,
}

fn positions(venue: &dyn Venue, account: &BoundAccount) -> Result<Vec<Position>, Response> {
    let called = venue.call("account.positions", &params_of(account));
    let Called::Ok(answer) = &called else {
        return Err(unavailable("建玉", &called));
    };
    let rows = answer["positions"]
        .as_array()
        .ok_or_else(|| unavailable("建玉", &Called::Ok(Value::Null)))?;
    rows.iter()
        .map(|row| {
            Some(Position {
                id: row["position_id"].as_str()?.to_owned(),
                pair: row["instrument"]["symbol"].as_str()?.to_owned(),
                side: row["side"].as_str()?.to_owned(),
                size: dec(&row["quantity"])?,
                avg_price: dec(&row["avg_price"]),
                opened_at: row["opened_at"].clone(),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| unavailable("建玉", &Called::Ok(Value::Null)))
}

/// The balance row of the account's currency.
fn balance(venue: &dyn Venue, account: &BoundAccount) -> Result<Value, Response> {
    let mut params = params_of(account);
    params["refresh"] = json!(true);
    let called = venue.call("account.balance", &params);
    let Called::Ok(answer) = &called else {
        return Err(unavailable("口座の残高", &called));
    };
    answer["balances"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["currency"] == account.currency.as_str())
        .cloned()
        .ok_or_else(|| unavailable("口座の残高", &Called::Ok(Value::Null)))
}

/// The margin ratio the provider gives, while some margin is held. With none held there is
/// nothing to divide by, and what a provider sends then is a filler, not a ratio (GMO Coin
/// sent the largest number it can hold, 2026-12-04): none.
fn margin_ratio(row: &Value) -> Value {
    match dec(&row["x-margin"]) {
        Some(margin) if margin > Decimal::ZERO => row["x-margin_ratio"].clone(),
        _ => Value::Null,
    }
}

/// What the account is worth: its net value where the provider gives it, else its cash.
fn equity(row: &Value) -> Option<Decimal> {
    dec(&row["net_liquidation"])
        .or_else(|| dec(&row["cash"]))
        .filter(|v| *v > Decimal::ZERO)
}

/// What `size` of `pair` is worth in the account's currency (yen), at the middle of the
/// rates; none when a rate it needs is not there.
fn worth(
    venue: &dyn Venue,
    pair: &str,
    size: Decimal,
    fallback: Option<Decimal>,
) -> Option<Decimal> {
    let middle = |pair: &str| {
        venue
            .quote(pair)
            .map(|q| (q.bid + q.ask) / Decimal::from(2))
    };
    let price = middle(pair).or(fallback)?;
    let (_, quoted) = pair.split_once('_')?;
    let to_yen = if quoted == "JPY" {
        Decimal::ONE
    } else {
        middle(&format!("{quoted}_JPY"))?
    };
    Some(size * price * to_yen)
}

/// The terms of ordering the provider declares for the currency market.
pub(crate) struct Terms {
    /// The size of one unit of the base currency the venue takes (`min_unit`); none when it is not given or not a
    /// positive number: no unit is made up for it.
    pub(crate) unit: Option<Decimal>,
    kinds: Vec<(String, String)>,
    effects: bool,
    /// The protective kinds a new LIMIT order takes with it (`attach: AT_ENTRY`): IFD, IFDOCO.
    pub(crate) at_entry: Vec<String>,
}

pub(crate) fn terms(spec: &Value) -> Terms {
    let declared = [
        &spec["markets"]["FX"]["orders.place"],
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
    let effects = first("position_effects");
    Terms {
        unit: dec(&first("min_unit")).filter(|u| *u > Decimal::ZERO),
        kinds: first("order_types")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some((
                    t["kind"].as_str()?.to_owned(),
                    t["position_effect"].as_str()?.to_owned(),
                ))
            })
            .collect(),
        at_entry: first("order_types")
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| {
                t["kind"] == "LIMIT" && t["position_effect"] == "OPEN" && t["attach"] == "AT_ENTRY"
            })
            .flat_map(|t| t["protect"].as_array().cloned().unwrap_or_default())
            .filter_map(|k| k.as_str().map(str::to_owned))
            .collect(),
        effects: ["OPEN", "CLOSE"].iter().all(|e| {
            effects
                .as_array()
                .is_some_and(|all| all.iter().any(|v| v == e))
        }),
    }
}

/// The resting orders of the ledger that guard `position`: their steps.
fn guards<'a>(plans: &'a [PlanState], position: &str) -> Vec<&'a Value> {
    plans
        .iter()
        .flat_map(|p| &p.steps)
        .filter(|s| {
            s["position"] == position
                && (matches!(s["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
                    && s["position_effect"] != "OPEN"
                    && matches!(s["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
                    || guards_at_entry(s))
        })
        .collect()
}

/// A new limit filled with its stop (and take) in the same order (IFD・IFDOCO), whose
/// protective legs still rest at the broker. Without the legs in the record, the stop is
/// taken to rest (the provider took it with the order).
fn guards_at_entry(step: &Value) -> bool {
    if !step["protect"].is_object() || step["state"] != "FILLED" {
        return false;
    }
    match step["legs"].as_array() {
        None => true,
        Some(legs) => legs.iter().any(|leg| {
            leg["role"] != "entry"
                && matches!(
                    leg["status"].as_str(),
                    Some("WAITING" | "ORDERED" | "MODIFYING")
                )
        }),
    }
}

/// The orders the broker has that close (or may close) a position and that no line of the ledger names: put by hand at the
/// broker's screen, or by this program before its ledger was made again. `of_position`: the record names the position it closes
/// (`close.positions[].id`, or the position its fill opened for a limit with its stop that filled); `maybe`: it closes the other
/// way round on the pair, or has legs resting, and nothing in the record says which position it is for (the provider's order
/// record is not asked to; see `docs/spec/provider.md`). Nothing is cancelled for what is found: the person is told.
#[derive(Debug, Default, PartialEq)]
struct Strangers {
    of_position: usize,
    maybe: usize,
}

/// Whether the record of a filled limit with its stop (IFD・IFDOCO) says that a stop or take-profit leg still rests. Not when the
/// provider marks the record as one it kept in its memory (`x-from_memory: true`): what it remembers of legs may be of legs that were
/// taken off at the broker's screen since. A record with no mark is counted as it says (a provider that says its legs only in the
/// record of the parent order is counted too, on the safe side).
fn legs_wait(record: &Value) -> bool {
    record["x-from_memory"] != true
        && record["x-legs"].as_array().is_some_and(|legs| {
            legs.iter().any(|leg| {
                leg["role"] != "entry"
                    && matches!(
                        leg["status"].as_str(),
                        Some("WAITING" | "ORDERED" | "MODIFYING")
                    )
            })
        })
}

/// Whether `record` (an order of the provider's list) is a closing order for `position` that is not in `known`: `Some(true)` for
/// one that names the position, `Some(false)` for one that may be for it, `None` for any other.
fn stranger(record: &Value, position: &Position, known: &BTreeSet<String>) -> Option<bool> {
    if record["client_id"]
        .as_str()
        .is_some_and(|id| known.contains(id))
    {
        return None;
    }
    if record["instrument"]["symbol"]
        .as_str()
        .is_some_and(|symbol| symbol != position.pair)
    {
        return None;
    }
    let state = record["state"].as_str().unwrap_or("UNKNOWN");
    let legs_rest = legs_wait(record);
    // A limit with its stop (IFD・IFDOCO) that filled: its legs rest on the position the fill opened.
    if matches!(state, "FILLED" | "PARTIALLY_FILLED") && legs_rest {
        let opened: Vec<&str> = record["x-fills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|fill| fill["position_id"].as_str())
            .collect();
        return if !opened.is_empty() {
            opened.contains(&position.id.as_str()).then_some(true)
        } else if record["side"]
            .as_str()
            .is_none_or(|side| side == position.side)
        {
            Some(false)
        } else {
            None
        };
    }
    if !matches!(state, "PENDING" | "PARTIALLY_FILLED" | "UNKNOWN") {
        return None;
    }
    // The positions the order was sent to close (the record carries `close` as it was sent).
    let closes: Vec<&str> = record["close"]["positions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["id"].as_str())
        .collect();
    if !closes.is_empty() {
        return closes.contains(&position.id.as_str()).then_some(true);
    }
    if record["position_effect"] == "OPEN" {
        return None;
    }
    let kind = record["order_type"]["kind"]
        .as_str()
        .or_else(|| record["order_type"].as_str())
        .unwrap_or_default();
    (kind != "MARKET"
        && record["side"]
            .as_str()
            .is_none_or(|side| side == opposite(&position.side)))
    .then_some(false)
}

/// What the broker has resting for `position` that the ledger does not know. `None`: the list of orders could not be read (no
/// day: the orders that are open whichever day they were sent). The caller does not send on `None`.
fn strangers_of(
    venue: &dyn Venue,
    account: &BoundAccount,
    position: &Position,
    known: &BTreeSet<String>,
) -> Option<Strangers> {
    Some(strangers_in(&open_orders(venue, account)?, position, known))
}

/// The orders the broker lists (no day: the open ones, whichever day they were sent); `None` when they cannot be read.
fn open_orders(venue: &dyn Venue, account: &BoundAccount) -> Option<Vec<Value>> {
    let Called::Ok(answer) = venue.call("orders.list", &params_of(account)) else {
        return None;
    };
    answer["orders"].as_array().cloned()
}

fn strangers_in(rows: &[Value], position: &Position, known: &BTreeSet<String>) -> Strangers {
    let mut found = Strangers::default();
    for record in rows {
        match stranger(record, position, known) {
            Some(true) => found.of_position += 1,
            Some(false) => found.maybe += 1,
            None => {}
        }
    }
    found
}

/// How long the counts read for the answer about positions are kept (a screen asks for the positions every few seconds, and a
/// provider's list may take a request a page): one read for all the positions of an account.
const ORDERS_KEPT_MS: i64 = 10_000;

/// The most the kept counts take in memory, all accounts together, in bytes (an entry is the account's key and a number for each
/// position: a few hundred bytes). What would take more is not kept (and is read again at the next answer). The rows of the list
/// are not kept, only the counts.
const ORDERS_KEPT_BYTES: usize = 64 * 1024;

/// For each ledger (by its folder): when the counts were read, and for each position the closing orders that may be its own; `None`
/// when the orders could not be read.
type KeptCounts = BTreeMap<(PathBuf, String), (i64, Option<BTreeMap<String, usize>>)>;

static KEPT_ORDERS: Mutex<KeptCounts> = Mutex::new(BTreeMap::new());

fn kept_bytes(kept: &KeptCounts) -> usize {
    kept.iter()
        .map(|((dir, account), (_, counts))| {
            dir.as_os_str().len()
                + account.len()
                + 32
                + counts.as_ref().map_or(0, |counts| {
                    counts.keys().map(|id| id.len() + 24).sum::<usize>()
                })
        })
        .sum()
}

/// The kept counts are dropped (this Service sent something, or is about to: what it holds is no longer what the broker has).
fn forget_orders(data_root: &Path, account: &BoundAccount) {
    lock(&KEPT_ORDERS).remove(&(data_root.to_path_buf(), account.account_id.clone()));
}

/// How many closing orders of the broker's open orders may be `position`'s and are not in `known`; `None` when the orders could not
/// be read. The orders are read once for all `positions` of the account and the counts kept for [`ORDERS_KEPT_MS`]; what is kept
/// that is old is dropped whenever something is kept, and the whole is held to [`ORDERS_KEPT_BYTES`].
fn closing_orders_of(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    positions: &[Position],
    known: &BTreeSet<String>,
    position: &Position,
) -> Option<usize> {
    let key = (data_root.to_path_buf(), account.account_id.clone());
    if let Some((at, counts)) = lock(&KEPT_ORDERS).get(&key)
        && (0..ORDERS_KEPT_MS).contains(&(now - at))
    {
        // Not read at the time: not read again at once.
        let counts = counts.as_ref()?;
        if let Some(count) = counts.get(&position.id) {
            return Some(*count);
        }
    }
    let counts: Option<BTreeMap<String, usize>> = open_orders(venue, account).map(|rows| {
        positions
            .iter()
            .map(|p| {
                let found = strangers_in(&rows, p, known);
                (p.id.clone(), found.of_position + found.maybe)
            })
            .collect()
    });
    let count = counts
        .as_ref()
        .and_then(|counts| counts.get(&position.id).copied());
    let mut kept = lock(&KEPT_ORDERS);
    kept.retain(|_, (at, _)| (0..ORDERS_KEPT_MS).contains(&(now - *at)));
    kept.insert(key.clone(), (now, counts));
    if kept_bytes(&kept) > ORDERS_KEPT_BYTES {
        kept.remove(&key);
    }
    count
}

/// The client ids of every step of the plans.
fn ids_of(plans: &[PlanState]) -> BTreeSet<String> {
    plans
        .iter()
        .flat_map(|p| &p.steps)
        .filter_map(|s| s["client_id"].as_str().map(str::to_owned))
        .collect()
}

const GUARD_UNREAD: &str = "取引先の注文を読めなかったので、損切り・利確は付けません。取引先に何も出していません。少し待ってからもう一度どうぞ";

/// The way out when the provider remembers an order the person took off at the broker's screen (a provider's own memory of what it
/// sent lasts as long as its connection: the connection is stopped and started on the provider's screen, or the Service started again).
const FORGET_REMEMBERED: &str = "取引先の画面で取り消した後も同じ表示が出る時は、提供元の画面でこの接続を「接続を止める」→「始める」にしてください（止めている間は、手動の注文・損切り・利確は送れません）";

/// What is said when a stop or take-profit is not attached for an order the broker has (or may have) for the position: the
/// sentence, the code of the sentence for a screen that says it in another language (`words_code`) and the values in it
/// (`words_values`).
struct Words {
    message: String,
    code: &'static str,
    values: Value,
}

impl Words {
    fn unread() -> Words {
        Words {
            message: GUARD_UNREAD.to_owned(),
            code: "GUARD_UNREAD",
            values: json!({}),
        }
    }

    /// The error answer: the error's own code, and the words' beside it.
    fn refusal(&self, status: u16, code: &str) -> Response {
        Response::json(
            status,
            &json!({"error": {"code": code, "message": self.message,
                "words_code": self.code, "words_values": self.values}}),
        )
    }

    /// The same as a warning of a plan.
    fn warning(&self) -> Value {
        json!({"message": self.message, "words_code": self.code, "words_values": self.values})
    }
}

/// The sentence for a stop or take-profit that is not attached because the broker has an order that closes the position.
fn guard_at_broker(found: &Strangers) -> Words {
    if found.of_position > 0 {
        let count = found.of_position + found.maybe;
        Words {
            message: format!(
                "取引先で、この建玉の決済の注文（損切り・利確）が{count}件待っています。QuantsDig の記録にはありません。今付けると同じ建玉に2つになるので、付けていません（取り消しもしていません）。取引先の画面で取り消してから、付け直してください。{FORGET_REMEMBERED}"
            ),
            code: "GUARD_AT_BROKER_OF",
            values: json!({"count": count}),
        }
    } else {
        let count = found.maybe;
        Words {
            message: format!(
                "取引先で、この建玉の決済の注文かもしれない注文が{count}件待っています。QuantsDig の記録になく、どの建玉の注文かは取引先の答えから分かりません。付けていません（取り消しもしていません）。この建玉の物なら、取引先の画面で取り消してから付け直してください。別の建玉の物なら、この建玉の損切り・利確は取引先の画面で付けてください。{FORGET_REMEMBERED}"
            ),
            code: "GUARD_AT_BROKER_MAYBE",
            values: json!({"count": count}),
        }
    }
}

/// What a close is told when an order that may close the position rests at the broker, or when the list of orders was not read.
fn close_warning(found: Option<&Strangers>) -> Words {
    match found {
        None => Words {
            message: "取引先の注文を読めなかったので、この建玉に付いた損切り・利確があるか分かりません。決済のあと、取引先の画面で注文を確かめてください".to_owned(),
            code: "CLOSE_ORDERS_UNREAD",
            values: json!({}),
        },
        Some(found) => {
            let count = found.of_position + found.maybe;
            Words {
                message: format!(
                    "取引先に、この建玉の決済の注文（損切り・利確）かもしれない注文が{count}件待っています（QuantsDig の記録にはありません）。決済しても、その注文は取り消しません。決済のあと、取引先の画面で確かめてください"
                ),
                code: "CLOSE_GUARD_AT_BROKER",
                values: json!({"count": count}),
            }
        }
    }
}

/// When the broker may first cancel the resting guard of `step` by its own term (UTC ms), as
/// the provider said in the order's record (`expires_at`; of an IFD・IFDOCO, its resting
/// legs'). `None`: the provider gave none. No broker's term is written here: GMO Coin's 30
/// days are its own, and another broker's orders rest by another rule.
fn guard_expiry(step: &Value) -> Option<i64> {
    let at = |value: &Value| ms_of(value).as_i64();
    if guards_at_entry(step)
        && let Some(legs) = step["legs"].as_array()
    {
        return legs
            .iter()
            .filter(|leg| {
                leg["role"] != "entry"
                    && matches!(
                        leg["status"].as_str(),
                        Some("WAITING" | "ORDERED" | "MODIFYING")
                    )
            })
            .filter_map(|leg| at(&leg["expires_at"]))
            .min();
    }
    at(&step["expires_at"])
}

/// Whether the broker cancelled a guard of `position` by its term: a guard's step, or a leg
/// of an IFD・IFDOCO, that ended `EXPIRED`.
fn guard_expired(plans: &[PlanState], position: &str) -> bool {
    plans.iter().flat_map(|p| &p.steps).any(|s| {
        s["position"] == position
            && (matches!(s["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
                && s["position_effect"] != "OPEN"
                && s["state"] == "EXPIRED"
                || s["protect"].is_object()
                    && s["legs"].as_array().is_some_and(|legs| {
                        legs.iter()
                            .any(|leg| leg["role"] != "entry" && leg["status"] == "EXPIRED")
                    }))
    })
}

/// `ms` (UTC) as the day and minute in Japan, `YYYY-MM-DD HH:MM`.
fn jst_text(ms: i64) -> String {
    let minute = (ms + 9 * 3_600_000).div_euclid(60_000);
    let (day, of_day) = (minute.div_euclid(1440), minute.rem_euclid(1440));
    format!(
        "{} {:02}:{:02}",
        qrp_data::Date(day as i32),
        of_day / 60,
        of_day % 60
    )
}

/// How long before a guard's term the row warns and the person is told, and again.
const GUARD_SOON_MS: i64 = 3 * 86_400_000;
const GUARD_NEXT_DAY_MS: i64 = 86_400_000;

// ---------------------------------------------------------------------------------------
// Making the steps.

/// The steps a dry run made, waiting for their press.
#[derive(Clone)]
struct Draft {
    account: String,
    plan: Value,
    expires_at: i64,
}

static DRAFTS: Mutex<BTreeMap<String, Draft>> = Mutex::new(BTreeMap::new());
/// The account of each plan pressed since the Service started (the press names only the plan).
static PRESSED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Plans (by ledger and plan id) whose press was answered as not sent (nothing was handed over: the ledger could not take the line
/// of the order, or could not be read), so that the plan, whose line is in the ledger, goes on to send nothing: its stop is written
/// as soon as the ledger takes it. Memory only (a restart forgets it; see [`give_up`]).
static NOT_SENT: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// For each ledger (by its folder): since when a line could not be written to it (the time of the first that failed), until one is
/// written. Memory only: a restart forgets it. It is shown beside the ledger's state, and what the ledger says of a stop is not
/// taken for the whole of it while it is there.
static NOT_WRITTEN_SINCE: Mutex<BTreeMap<PathBuf, i64>> = Mutex::new(BTreeMap::new());

/// The cancels (by ledger folder and the client_id of the order they cancel) that were about to be handed to the broker while the
/// step that says so is still `PLANNED` in the ledger: the call may have been taken and its result not written (the ledger could not
/// take the line). Until the ledger has a line for it, the order is not known to rest ([`cancels_of`]). Memory only: a restart
/// forgets it (the plan is then stopped as one that no line says was sent, and the step says so).
static CANCEL_HANDED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn cancel_key(dir: &Path, client_id: &Value) -> String {
    format!(
        "{}|{}",
        dir.display(),
        client_id.as_str().unwrap_or_default()
    )
}

/// What the ledgers say of a cancel of a resting order of a position.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cancelled {
    /// No cancel was handed over for it: the ledger's word on it stands.
    No,
    /// The answer to the cancel was that it is gone (the order's own line may be behind: its record could not be read).
    Gone,
    /// A cancel was handed over (or may have been) and its result is not a known one: the order may be gone, whatever its own line
    /// says. The step is sent or not known, refused or ended without a word on the order, or is one a restart found with no line that
    /// says it was sent, or is still planned and was about to be handed over in this process.
    Maybe,
}

/// What the ledgers (`sets`: the plans and the ledger they are in) say of the cancels of the order `client_id`. A cancel still
/// `PLANNED` is doubted when it was about to be handed over in this process ([`CANCEL_HANDED`]), and when its plan is one that no line
/// says was sent and this process did not write (found after a restart, [`found_unstarted`]): the process that wrote it may have
/// handed the cancel over before it stopped, and the plan is not stopped (its steps are not `SKIPPED`) while the ledger cannot be
/// written. A plan that is going on in this process, with a cancel it has not come to, is not doubted.
fn cancels_of(sets: &[(&[PlanState], &Ledger)], client_id: &Value) -> Cancelled {
    let mut found = Cancelled::No;
    for (plans, ledger) in sets {
        for (plan, step) in plans
            .iter()
            .flat_map(|plan| plan.steps.iter().map(move |step| (plan, step)))
        {
            if step["kind"] != "CANCEL" || step["cancel"] != *client_id {
                continue;
            }
            let said = match step["state"].as_str().unwrap_or("PLANNED") {
                "CANCELLED" => Cancelled::Gone,
                "SENT" | "UNKNOWN" | "REJECTED" => Cancelled::Maybe,
                "SKIPPED" if step["reason"] == "NOT_SENT_RESTARTED" => Cancelled::Maybe,
                "PLANNED"
                    if lock(&CANCEL_HANDED).contains(&cancel_key(&ledger.dir, client_id))
                        || found_unstarted(ledger, plan) =>
                {
                    Cancelled::Maybe
                }
                _ => Cancelled::No,
            };
            if said == Cancelled::Maybe {
                return said;
            }
            if said == Cancelled::Gone {
                found = said;
            }
        }
    }
    found
}

/// When the list of fills was last read for a new order's stop that waits for its fills to be confirmed (`plan/step`, ms). Memory
/// only: a restart reads once more.
static FILLS_READ_AT: Mutex<BTreeMap<String, i64>> = Mutex::new(BTreeMap::new());

/// How often the list of fills is read while a stop waits for its fills to be confirmed (the list of positions is read at every look).
const FILLS_EVERY_MS: i64 = 10_000;

/// The words of the stop of a plan given up.
const GIVEN_UP_WORDS: &str = "この注文は、記録に書けなかったか、読めなかったので、取引先へは何も渡していません。もう一度構えてから押してください";

fn not_sent_key(ledger: &Ledger, plan: &PlanState) -> String {
    format!("{}|{}", ledger.dir.display(), plan.id())
}

/// (test) The Service started again: what it gave up for this ledger is forgotten.
#[cfg(test)]
fn forget_not_sent(ledger: &Ledger) {
    let prefix = format!("{}|", ledger.dir.display());
    lock(&NOT_SENT).retain(|key| !key.starts_with(&prefix));
    // A Service that started again did not write the plans of the ledger.
    if let Ok(lines) = ledger.lines() {
        for plan in fold(&lines).0 {
            lock(&KEEP).fresh.remove(plan.id());
        }
    }
}

/// A press that is answered as not sent (nothing was handed over to the provider) leaves the plan's line in the ledger: the plan is
/// not to be sent later by a look, for the one who pressed has been told that it was not (and would press again, and a second order
/// would go). It is written stopped (`PLAN_NOT_SENT`); when the ledger cannot take that line either, it is kept in memory, the plan
/// sends nothing, and the line is written at a look once the ledger can. What a restart forgets: the plan, if its line is all the
/// ledger has of it, is sent at the first look within the two minutes it is good for (R70).
fn give_up(ledger: &Ledger, plan: &mut PlanState, now: i64) {
    lock(&NOT_SENT).insert(not_sent_key(ledger, plan));
    write_given_up(ledger, plan, now);
}

/// Writes the stop of a plan given up, when the ledger takes it (else it stays for the next look).
fn write_given_up(ledger: &Ledger, plan: &mut PlanState, now: i64) {
    if plan.stopped.is_some() {
        lock(&NOT_SENT).remove(&not_sent_key(ledger, plan));
        return;
    }
    // Nothing was sent, so no step is to be: they are left out first (the stop's words do not say of a position that no order made).
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        if set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "NOT_SENT_ANSWERED"}),
        )
        .is_err()
        {
            return;
        }
    }
    if stop_with(
        ledger,
        plan,
        now,
        "PLAN_NOT_SENT",
        GIVEN_UP_WORDS,
        json!({"words_code": "ORDER_NOT_SENT"}),
    )
    .is_ok()
    {
        lock(&NOT_SENT).remove(&not_sent_key(ledger, plan));
    }
}
static COUNTER: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn base36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A new plan's id: letters and digits only (it is the head of the orders' `client_id`).
fn new_plan_id(now: i64) -> String {
    let count = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!(
        "{}{}{}",
        base36(now.unsigned_abs()),
        base36(u64::from(std::process::id()) % 1296 + 1296),
        base36(count % 1296 + 1296)
    )
}

/// The `client_id` of a step's order: at most 36 letters and digits (provider.md §4.6).
/// `head`: whose order it is ([`Ledger::head`]).
fn client_id(head: &str, plan_id: &str, n: u64, attempt: u64) -> String {
    format!("{head}{plan_id}s{n}t{attempt}")
}

struct Check {
    name: &'static str,
    ok: bool,
    message: Option<String>,
    warning: Option<String>,
    more: Map<String, Value>,
}

impl Check {
    fn of(name: &'static str, ok: bool, message: &str) -> Check {
        Check {
            name,
            ok,
            message: (!ok).then(|| message.to_owned()),
            warning: None,
            more: Map::new(),
        }
    }

    fn with(mut self, key: &str, value: Value) -> Check {
        self.more.insert(key.to_owned(), value);
        self
    }

    fn json(&self) -> Value {
        let mut out = self.more.clone();
        out.insert("name".into(), json!(self.name));
        out.insert("ok".into(), json!(self.ok));
        if let Some(message) = &self.message {
            out.insert("message".into(), json!(message));
        }
        if let Some(warning) = &self.warning {
            out.insert("warning".into(), json!(warning));
        }
        Value::Object(out)
    }
}

fn invalid(message: &str) -> Response {
    refuse(400, "INVALID_FX_ORDER", message)
}

/// The size must be whole units of the venue's `min_unit`; a venue that gives none (or one that is not a positive
/// number) is not guessed at: the order is refused, since no unit it takes is known.
fn unit_check(terms: &Terms, size: Decimal) -> Check {
    match terms.unit {
        Some(unit) => Check::of(
            "unit",
            (size % unit).is_zero(),
            &format!("数量は {} 通貨の倍数です", text(unit)),
        )
        .with("step", json!(text(unit))),
        None => Check::of(
            "unit",
            false,
            "取引先が数量の単位（min_unit）を示していないか、読めません。単位が分からないので、送りません",
        ),
    }
}

/// What the screen shows beside the positions: the unit of the size the venue takes (`size_unit`, the provider's
/// `min_unit` as a string, or null when it is not given or cannot be read: no unit is guessed), and the account's
/// settings. No fixed most of the size and no most of the leverage is given for the person's orders.
fn limits(account: &BoundAccount, venue: &dyn Venue) -> Value {
    let unit = venue
        .spec()
        .ok()
        .and_then(|spec| terms(&spec).unit)
        .map(text);
    json!({
        "size_unit": unit,
        "hedging": account.hedging,
        "ai_trading": account.ai_trading,
        "new_orders_open": account.stage >= 2,
    })
}

/// The protective order of a position: a stop, a limit, or both as one.
fn guard_step(
    n: u64,
    side: &str,
    size: Decimal,
    stop: Option<Value>,
    take: Option<Value>,
) -> Value {
    let kind = match (&stop, &take) {
        (Some(_), Some(_)) => "OCO",
        (Some(_), None) => "STOP",
        _ => "LIMIT",
    };
    let mut step = json!({
        "n": n, "kind": kind, "position_effect": "CLOSE", "side": opposite(side),
        "size": text(size), "state": "PLANNED", "attempts": 0,
    });
    for (key, value) in [("stop", stop), ("take", take)] {
        if let Some(Value::Object(fields)) = value {
            for (name, v) in fields {
                step[format!("{key}_{name}")] = v;
            }
        }
    }
    step
}

fn guard_text(step: &Value) -> String {
    let part = |key: &str, what: &str, toward: &str| {
        if let Some(pips) = step[format!("{key}_pips")].as_str() {
            Some(format!("約定の値から {pips} pips {toward}に{what}"))
        } else {
            step[format!("{key}_price")]
                .as_str()
                .map(|price| format!("{price} に{what}"))
        }
    };
    // The position's own side is the other side of the order that closes it.
    let long = step["side"] == "SELL";
    let stop = part("stop", "損切り", if long { "下" } else { "上" });
    let take = part("take", "利確", if long { "上" } else { "下" });
    let both: Vec<String> = [stop, take].into_iter().flatten().collect();
    format!(
        "{}を置く（{} 通貨）",
        both.join("、"),
        step["size"].as_str().unwrap_or("?")
    )
}

/// What a dry run answers: the plan's steps, the checks and the estimates; or the refusal
/// with the checks that did not pass.
fn draft(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    request: &Value,
    now: i64,
) -> Result<Value, Response> {
    let field = |key: &str| request.get(key).filter(|v| !v.is_null());
    let pair = field("pair")
        .and_then(Value::as_str)
        .and_then(|name| crate::fx_synthetic::pair_of_account(&account.account_id, name))
        .ok_or_else(|| invalid("pair は表の通貨ペアです"))?;
    let action = field("action")
        .and_then(Value::as_str)
        .filter(|a| ["open", "add", "close", "protect", "cancel"].contains(a))
        .ok_or_else(|| invalid("action は open・add・close・protect・cancel のどれかです"))?;
    let positive = |key: &str| -> Result<Option<Decimal>, Response> {
        match field(key) {
            None => Ok(None),
            Some(value) => dec(value)
                .filter(|v| *v > Decimal::ZERO)
                .map(Some)
                .ok_or_else(|| invalid(&format!("{key} は 0 より大きい数です"))),
        }
    };
    let spec = venue.spec()?;
    let terms = terms(&spec);
    let held = positions(venue, account)?;
    let (plans, _) = fold(&ledger.lines()?);
    let quote = venue.quote(pair);
    let pip = pip_of(pair);
    // Facts about the position that do not stop the plan but are told with it.
    let mut warnings: Vec<Value> = Vec::new();
    let mut checks = vec![
        Check::of(
            "stage",
            account.stage >= 2,
            "この口座は注文の段階（2以上）になっていません",
        ),
        Check::of(
            "busy",
            !plans.iter().any(|p| p.state() == "RUNNING"),
            "前の注文がまだ終わっていません",
        ),
        Check::of(
            "provider",
            terms.effects,
            "プロバイダーが新規と決済の区別（position_effects）を宣言していません",
        ),
    ];
    let declares =
        |kind: &str, effect: &str| terms.kinds.iter().any(|(k, e)| k == kind && e == effect);
    let mut steps: Vec<Value> = Vec::new();
    let mut estimates = json!({});
    // Why an AI may not send this plan (the person's own press is not asked this); none: it may.
    let mut ai_refused: Option<String> = None;
    match action {
        "open" | "add" => {
            let side = field("side")
                .and_then(Value::as_str)
                .filter(|s| ["BUY", "SELL"].contains(s))
                .ok_or_else(|| invalid("side は BUY か SELL です"))?;
            let size = positive("size")?.ok_or_else(|| invalid("size が要ります"))?;
            let bound_pips = positive("bound_pips")?;
            let (stop, take) = (positive("stop_pips")?, positive("take_pips")?);
            // How the new position is entered: at the market, the stop put on once it is
            // filled; or IFD・IFDOCO, a limit with its stop (and take) in the one order.
            let entry = match field("entry").and_then(Value::as_str) {
                None | Some("MARKET") => "MARKET",
                Some("IFDOCO") => "IFDOCO",
                Some(_) => return Err(invalid("entry は MARKET か IFDOCO です")),
            };
            let bound_pips = match (entry, bound_pips) {
                ("MARKET", None) => return Err(invalid("bound_pips が要ります")),
                (_, b) => b.unwrap_or(Decimal::ZERO),
            };
            let limit_pips = match field("limit_pips") {
                None => Decimal::ZERO,
                Some(value) => dec(value)
                    .filter(|v| *v >= Decimal::ZERO)
                    .ok_or_else(|| invalid("limit_pips は 0 以上の数です"))?,
            };
            // What the person put in is on the grid of a tenth of a pip, or the order is refused (not rounded).
            for (key, pips) in [
                ("bound_pips", Some(bound_pips)),
                ("limit_pips", Some(limit_pips)),
                ("stop_pips", stop),
                ("take_pips", take),
            ] {
                checks.extend(pip_step_check("pip_step", key, pips));
            }
            let guard_kind = match (stop, take) {
                (Some(_), Some(_)) => "OCO",
                (Some(_), None) => "STOP",
                _ => "LIMIT",
            };
            let same: Decimal = held
                .iter()
                .filter(|p| p.pair == pair && p.side == side)
                .map(|p| p.size)
                .sum();
            let against = held.iter().any(|p| p.pair == pair && p.side != side);
            if action == "add" && same.is_zero() {
                checks.push(Check::of(
                    "position",
                    false,
                    "同じ向きの建玉がありません（買い増し・売り増しは建玉があるときだけです）",
                ));
            }
            checks.push(Check::of(
                "hedge",
                account.hedging || !against,
                "反対の向きの建玉があります。この口座は両建てをしない設定です（決済は建玉から出します）",
            ));
            checks.push(unit_check(&terms, size));
            if entry == "IFDOCO" {
                checks.push(Check::of(
                    "entry_stop",
                    stop.is_some(),
                    "IFD・IFDOCO で入るときは損切りが要ります",
                ));
                checks.push(Check::of(
                    "order_type",
                    declares("LIMIT", "OPEN") && terms.at_entry.iter().any(|k| k == guard_kind),
                    "プロバイダーが、損切り付きの新規の指値（IFD・IFDOCO）を宣言していません",
                ));
            } else {
                checks.push(Check::of(
                    "order_type",
                    declares("MARKET", "OPEN")
                        && (stop.is_none() && take.is_none() || declares(guard_kind, "CLOSE")),
                    "プロバイダーがこの種類の注文を宣言していません",
                ));
            }
            let fresh = quote.filter(|q| now - q.at <= QUOTE_FRESH_MS);
            checks.push(Check::of(
                "quote",
                fresh.is_some(),
                "今のレートが届いていません（10秒以内のレートが要ります）",
            ));
            // What the positions would be worth after this order, against the account.
            let row = balance(venue, account)?;
            let after = held
                .iter()
                .map(|p| worth(venue, &p.pair, p.size, p.avg_price))
                .chain([worth(venue, pair, size, None)])
                .sum::<Option<Decimal>>();
            let leverage = after
                .zip(equity(&row))
                .map(|(worth, equity)| (worth / equity).round_dp(2));
            // The leverage after the order is told, and a new position with no stop is warned of (`stop_present`); it
            // is no longer refused for it (2026-12-30). What an AI may send keeps the old limit, asked at its press.
            let mut guard = Check::of("leverage", true, "");
            if let Some(l) = leverage {
                guard = guard.with("effective", json!(text(l)));
                if stop.is_none() {
                    guard.warning = Some(format!(
                        "損切りがなく、送った後の実効レバレッジは {} 倍です",
                        text(l)
                    ));
                }
            }
            checks.push(guard);
            // What an AI would be refused for (it keeps the two limits the person's orders had); the person's
            // own press is not asked this.
            let ai_limit = if size > Decimal::from(AI_SIZE_MAX) {
                Some(format!("AI が1回に送れる数量は {AI_SIZE_MAX} 通貨までです"))
            } else if stop.is_none()
                && !leverage.is_some_and(|l| l <= Decimal::from(AI_LEVERAGE_MAX_WITHOUT_STOP))
            {
                Some(format!(
                    "損切りがなく、送った後の実効レバレッジが {AI_LEVERAGE_MAX_WITHOUT_STOP} 倍を超えるか計算できないので、AI は送れません。損切りを付けるか、数量を減らしてください"
                ))
            } else {
                None
            };
            ai_refused = ai_limit;
            // The account's budget is the most its positions may need as margin (the user,
            // 2026-12-18): the person's order and an AI's alike. An account with no budget
            // is not looked at here (an AI cannot send for one: `post`).
            if let Some(budget) = account.budget.as_deref() {
                let budget = Decimal::from_str(budget)
                    .ok()
                    .filter(|_| account.currency == "JPY");
                let margin = after.map(|worth| (worth / Decimal::from(MARGIN_ONE_IN)).round_dp(0));
                let mut within = Check::of(
                    "margin_limit",
                    margin
                        .zip(budget)
                        .is_some_and(|(margin, budget)| margin <= budget),
                    &match (margin, budget) {
                        (Some(margin), Some(budget)) => format!(
                            "送った後の建玉の必要証拠金（想定元本の {MARGIN_ONE_IN} 分の1）が {} 円で、口座の予算 {} 円を超えます。数量を減らすか、口座の予算を見直してください",
                            text(margin),
                            text(budget)
                        ),
                        (_, None) => {
                            "口座の予算が円の数として読めず、必要証拠金と比べられません".to_owned()
                        }
                        (None, _) => "必要証拠金を計算できません（レートが読めません）".to_owned(),
                    },
                );
                if let Some(budget) = budget {
                    within = within.with("limit", json!(text(budget)));
                }
                if let Some(margin) = margin {
                    within = within.with("effective", json!(text(margin)));
                }
                checks.push(within);
            }
            let mut present = Check::of("stop_present", true, "");
            if stop.is_none() {
                present.warning = Some("損切りが付いていません".to_owned());
            }
            checks.push(present);
            let wide = venue.wide_spread(pair);
            if let Some(stop) = stop {
                let mut hours = Check::of("spread_window", true, "");
                hours.warning = wide.and_then(|w| w.warning(stop));
                checks.push(hours.with("stop_pips", json!(text(stop))));
            }
            if let (Some(q), "IFDOCO") = (fresh, entry) {
                // The limit from the rate shown, toward the side that is better for the one who
                // orders; the stop and the take from that limit, so their distances are as set.
                let limit = match side {
                    "BUY" => price_toward(pair, q.ask - limit_pips * pip, false),
                    _ => price_toward(pair, q.bid + limit_pips * pip, true),
                };
                let long = side == "BUY";
                let away = |pips: Decimal, below: bool| {
                    text(price_toward(
                        pair,
                        if below {
                            limit - pips * pip
                        } else {
                            limit + pips * pip
                        },
                        below,
                    ))
                };
                let stop_price = stop.map(|p| away(p, long));
                let take_price = take.map(|p| away(p, !long));
                let mut protect = json!({"kind": guard_kind});
                if let Some(price) = &stop_price {
                    protect["stop_price"] = json!(price);
                }
                if let Some(price) = &take_price {
                    protect["limit_price"] = json!(price);
                }
                let name = if take.is_some() { "IFDOCO" } else { "IFD" };
                let mut step = json!({
                    "n": 1, "kind": "LIMIT", "position_effect": "OPEN", "side": side,
                    "size": text(size), "price": text(limit), "protect": protect,
                    "entry": name, "when": "NOW", "state": "PLANNED",
                    "text": format!("{name}：指値 {} で {} 通貨を{}、約定したら {}{}", text(limit), text(size), side_text(side),
                        stop_price.as_deref().map(|p| format!("{p} に損切り")).unwrap_or_default(),
                        take_price.as_deref().map(|p| format!("・{p} に利確")).unwrap_or_default()),
                });
                if let Some(price) = stop_price {
                    step["stop_price"] = json!(price);
                }
                if let Some(price) = take_price {
                    step["take_price"] = json!(price);
                }
                steps.push(step);
            } else if let Some(q) = fresh {
                let bound = match side {
                    "BUY" => price_toward(pair, q.ask + bound_pips * pip, false),
                    _ => price_toward(pair, q.bid - bound_pips * pip, true),
                };
                steps.push(json!({
                    "n": 1, "kind": "MARKET", "position_effect": "OPEN", "side": side,
                    "size": text(size), "bound": text(bound), "when": "NOW", "state": "PLANNED",
                    "text": format!("成行で {} 通貨を{}（{} まで）", text(size), side_text(side), text(bound)),
                }));
                if stop.is_some() || take.is_some() {
                    let pips = |v: Option<Decimal>| v.map(|v| json!({"pips": text(v)}));
                    let mut step = guard_step(2, side, size, pips(stop), pips(take));
                    step["when"] = json!("AFTER_FILL");
                    step["of"] = json!(1);
                    step["text"] = json!(format!("約定したら、{}", guard_text(&step)));
                    steps.push(step);
                }
            }
            estimates = json!({
                "leverage_after": leverage.map(text),
                "worth_after_jpy": after.map(|w| text(w.round_dp(0))),
                "stop_loss_jpy": stop
                    .and_then(|pips| worth(venue, pair, size, None).zip(quote).map(|(w, q)| {
                        text((w * pips * pip / ((q.bid + q.ask) / Decimal::from(2))).round_dp(0))
                    })),
                "margin_jpy": Value::Null,
                "wide_spread": wide.map(|w| w.json()),
            });
        }
        "close" | "protect" => {
            let id = field("position")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("position（建玉の番号）が要ります"))?;
            let found = held.iter().find(|p| p.id == id && p.pair == pair);
            checks.push(Check::of(
                "position",
                found.is_some(),
                "その建玉は、いまの口座にありません",
            ));
            let Some(position) = found else {
                return Err(refused(&checks));
            };
            // A position opened for a signal is the signals' to see through: by hand it is
            // closed whole only (what would be left, or a guard put by hand, is not in the
            // signals' ledger, and its exit could not take it off). Its stop is taken off
            // first, as the signals' own exit does.
            let for_signals = auto::plans_beside(ledger)?;
            let by_signal = auto::entry_of(&for_signals, id).is_some();
            let whole = action == "close"
                && field("size")
                    .and_then(dec)
                    .is_some_and(|size| size == position.size);
            if by_signal && !whole {
                return Err(Response::error(
                    409,
                    "FX_AUTO_POSITION",
                    "この建玉は、合図から自動で建てたものです。手では全部の決済だけができます（半分の決済・損切りの付け直しは、印を付けた規則が見届けます）",
                ));
            }
            let mut resting = guards(&plans, id);
            resting.extend(guards(&for_signals, id));
            let mut n = 0;
            let mut next = || {
                n += 1;
                n
            };
            let mut cancels = |steps: &mut Vec<Value>| {
                for guard in &resting {
                    steps.push(json!({
                        "n": next(), "kind": "CANCEL", "cancel": guard["client_id"],
                        "position": id, "when": "NOW", "state": "PLANNED",
                        "text": "かかっている損切り・利確の注文を取り消す",
                    }));
                }
            };
            if action == "close" {
                let size = positive("size")?.ok_or_else(|| invalid("size が要ります"))?;
                if field("order_type").is_some_and(|t| t != "MARKET") {
                    return Err(invalid(
                        "決済は成行だけです（指値の利確は protect で置きます）",
                    ));
                }
                checks.push(Check::of(
                    "size_limit",
                    size <= position.size,
                    "数量が建玉より多いです",
                ));
                // The whole of the position is closed whatever the unit (a position the broker shows with an odd
                // quantity after a partial fill, or a unit that cannot be read, must not keep it open); a part is
                // asked to be whole units.
                if size != position.size {
                    checks.push(unit_check(&terms, size));
                }
                checks.push(Check::of(
                    "order_type",
                    declares("MARKET", "CLOSE"),
                    "プロバイダーが決済の成行を宣言していません",
                ));
                // Closing is never held back for an order the ledger does not know (it only lowers the risk); it is told that one
                // rests (what the broker does with it when the position is gone is not known here).
                let mut known = ids_of(&plans);
                known.extend(ids_of(&for_signals));
                match strangers_of(venue, account, position, &known) {
                    None => warnings.push(close_warning(None).warning()),
                    Some(found) if found != Strangers::default() => {
                        warnings.push(close_warning(Some(&found)).warning())
                    }
                    Some(_) => {}
                }
                cancels(&mut steps);
                let close = next();
                steps.push(json!({
                    "n": close, "kind": "MARKET", "position_effect": "CLOSE",
                    "side": opposite(&position.side), "size": text(size), "position": id,
                    "when": "NOW", "state": "PLANNED",
                    "text": format!("成行で {} 通貨を決済する", text(size)),
                }));
                // What guarded the position guards what is left of it, at the same prices.
                if let Some(guard) = resting.first().filter(|_| size < position.size) {
                    let price =
                        |key: &str| guard[key].as_str().map(|price| json!({"price": price}));
                    let mut step = guard_step(
                        next(),
                        &position.side,
                        position.size - size,
                        price("stop_price"),
                        price("take_price"),
                    );
                    step["position"] = json!(id);
                    step["when"] = json!("AFTER");
                    step["of"] = json!(close);
                    step["text"] = json!(format!("残りの建玉に、{}", guard_text(&step)));
                    steps.push(step);
                }
            } else {
                let level =
                    |pips: &str, price: &str, below: bool| -> Result<Option<Value>, Response> {
                        if let Some(price) = positive(price)? {
                            // On the grid (checked above): as it was put in.
                            return Ok(Some(json!({"price": text(price)})));
                        }
                        let Some(pips) = positive(pips)? else {
                            return Ok(None);
                        };
                        let from = position.avg_price.ok_or_else(|| {
                            invalid("建値が読めないので、値（price）で指定してください")
                        })?;
                        let moved = if below {
                            from - pips * pip
                        } else {
                            from + pips * pip
                        };
                        Ok(Some(
                            json!({"price": text(price_toward(pair, moved, below))}),
                        ))
                    };
                for key in ["stop_pips", "take_pips"] {
                    checks.extend(pip_step_check("pip_step", key, positive(key)?));
                }
                for key in ["stop_price", "take_price"] {
                    checks.extend(price_step_check(pair, key, positive(key)?));
                }
                let long = position.side == "BUY";
                let stop = level("stop_pips", "stop_price", long)?;
                let take = level("take_pips", "take_price", !long)?;
                // A closing order the broker has and the ledger does not know is not put beside (and not taken off for the
                // person: what they put in, or what was put before the record was made again, is theirs to take off).
                if stop.is_some() || take.is_some() {
                    let mut known = ids_of(&plans);
                    known.extend(ids_of(&for_signals));
                    match strangers_of(venue, account, position, &known) {
                        None => return Err(Words::unread().refusal(503, "FX_ORDERS_UNREAD")),
                        Some(found) if found != Strangers::default() => {
                            return Err(guard_at_broker(&found).refusal(409, "FX_GUARD_AT_BROKER"));
                        }
                        Some(_) => {}
                    }
                }
                cancels(&mut steps);
                if stop.is_some() || take.is_some() {
                    let mut step = guard_step(next(), &position.side, position.size, stop, take);
                    checks.push(Check::of(
                        "order_type",
                        declares(step["kind"].as_str().unwrap_or_default(), "CLOSE"),
                        "プロバイダーがこの種類の注文を宣言していません",
                    ));
                    step["position"] = json!(id);
                    step["when"] = json!("NOW");
                    step["text"] = json!(guard_text(&step));
                    steps.push(step);
                }
                if steps.is_empty() {
                    return Err(invalid("外す注文も、置く損切り・利確もありません"));
                }
            }
        }
        _ => {
            let ids = field("client_ids")
                .and_then(Value::as_array)
                .filter(|ids| !ids.is_empty())
                .ok_or_else(|| invalid("client_ids（取り消す注文の番号）が要ります"))?;
            for (n, id) in ids.iter().enumerate() {
                let target = plans.iter().flat_map(|p| &p.steps).find(|s| {
                    s["client_id"] == *id
                        && matches!(s["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
                });
                let ours = target.is_some();
                // A new limit with its stop (IFD・IFDOCO): only the unfilled limit is taken off.
                let entry_only = target.is_some_and(|s| s["protect"].is_object());
                checks.push(Check::of(
                    "order",
                    ours,
                    "その注文は、QuantsDig が出して今かかっている注文ではありません",
                ));
                let mut step = json!({
                    "n": n + 1, "kind": "CANCEL", "cancel": id, "when": "NOW",
                    "state": "PLANNED", "text": "注文を取り消す",
                });
                if entry_only {
                    step["entry_only"] = json!(true);
                    step["text"] = json!(
                        "約定していない指値（IFD・IFDOCO）を取り消す（約定していたら、損切り・利確は残す）"
                    );
                }
                steps.push(step);
            }
        }
    }
    if checks.iter().any(|c| !c.ok) {
        return Err(refused(&checks));
    }
    let plan_id = new_plan_id(now);
    for step in &mut steps {
        let n = step["n"].as_u64().unwrap_or(0);
        step["client_id"] = json!(client_id(ledger.head, &plan_id, n, 0));
    }
    Ok(json!({
        "plan_id": plan_id,
        "expires_at": now + PLAN_FOR_MS,
        "account": account.account_id,
        "pair": pair,
        "action": action,
        "quote": quote.map(|q| q.json()),
        "steps": steps,
        "checks": checks.iter().map(Check::json).collect::<Vec<_>>(),
        "estimates": estimates,
        "ai_refused": ai_refused,
        "warnings": warnings,
        "dry_run_only": false,
    }))
}

fn refused(checks: &[Check]) -> Response {
    let first = checks
        .iter()
        .find(|c| !c.ok)
        .and_then(|c| c.message.clone())
        .unwrap_or_default();
    Response::json(
        409,
        &json!({
            "error": {"code": "FX_ORDER_REFUSED", "message": first},
            "checks": checks.iter().map(Check::json).collect::<Vec<_>>(),
        }),
    )
}

// ---------------------------------------------------------------------------------------
// Taking the steps.

fn set(
    ledger: &Ledger,
    plan: &mut PlanState,
    n: u64,
    now: i64,
    changed: Value,
) -> Result<(), Response> {
    ledger.append(
        now,
        json!({"kind": "step", "plan_id": plan.plan["plan_id"], "n": n, "set": changed}),
    )?;
    // What became of a call that was handed over is written: the ledger says it (a line that says SENT is not a result).
    if changed["state"] != "SENT" {
        HANDED.with(|handed| handed.set(None));
    }
    if changed["sent_at"].is_i64() || changed["state"] == "SENT" {
        lock(&KEEP).fresh.remove(plan.id());
    }
    if let Some(step) = plan.steps.iter_mut().find(|s| s["n"] == n) {
        for (key, value) in changed.as_object().into_iter().flatten() {
            step[key.as_str()] = value.clone();
        }
        step["updated_at"] = json!(now);
    }
    Ok(())
}

/// What is added to the words of a stop of a plan of the person's own when the position it touched is left without a
/// stop or a take-profit: said only then. After a new order that was to have its stop put on the fill, the position
/// (if the order opened one) has none; after a close that took the stop off first and is not done (or whose stop for
/// what is left is still unput), the position has none until the person puts one, unless another one still rests on it.
///
/// `plans` are the plans of the ledger, or `None` when the ledger cannot be read: whether another stop still rests on the
/// position is then not known, and the words say so (not that none was put, and not that one rests).
/// What is said of the stop of a plan whose close was refused: what was done to put it again when a plan was made for that
/// ([`put_back`]), else [`protect_not_put`].
fn notice_of(plans: Option<&[PlanState]>, plan: &PlanState) -> Option<String> {
    let base = protect_not_put(plans, plan);
    let Some(plans) = plans else {
        return base.map(str::to_owned);
    };
    let Some(put) = put_back_of(plans, plan).first().copied() else {
        return base.map(str::to_owned);
    };
    let dropped = put.plan["at_send"]["take_dropped"]
        .as_str()
        .map(|price| {
            format!("利確の値 {price} は、QuantsDig が最後に受け取ったレート（古いことがあります）が越えていたので、付け直していません。")
        })
        .unwrap_or_default();
    let states: Vec<&str> = put
        .steps
        .iter()
        .filter_map(|s| s["state"].as_str())
        .collect();
    // Not sent because the stop that was taken off still rests at the broker: said as what it is (not "put again", not "no stop").
    if put
        .stopped
        .as_ref()
        .is_some_and(|s| s["code"] == "CLOSE_REFUSED_GUARD_REMAINS")
    {
        return Some(format!(
            "決済が断られました。取引先に前の損切り・利確が残っている見込みなので、付け直していません。取引先の画面で建玉と注文を確かめてください。{dropped}"
        ));
    }
    if put.stopped.is_none()
        && put.steps.iter().all(|s| {
            s["state"] == "PLANNED"
                && s["sent_at"].is_null()
                && s["attempts"].as_u64().unwrap_or(0) == 0
        })
    {
        return Some(format!(
            "決済が断られました。取引先に前の損切り・利確が残っている見込みなので、消えるのを待っています。付け直しの注文はまだ送っていません。{dropped}"
        ));
    }
    // What a plan of the ledger cancelled is not resting any more.
    let cancelled = |id: &Value| {
        plans
            .iter()
            .flat_map(|p| &p.steps)
            .any(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED" && s["cancel"] == *id)
    };
    let resting = put.steps.iter().any(|s| {
        matches!(s["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
            && !cancelled(&s["client_id"])
    });
    if resting {
        return Some(format!(
            "決済が断られたので、外した損切り・利確を付け直しました。{dropped}"
        ));
    }
    if states.contains(&"FILLED") {
        return None;
    }
    // Not resting: the words of the stop not put again stand for as long as a position may be left (another stop, or a later
    // close, take them away), told as what was done.
    base?;
    let words = if put.stopped.is_some()
        || states
            .iter()
            .any(|s| matches!(*s, "REJECTED" | "CANCELLED" | "EXPIRED"))
    {
        "決済が断られたので、外した損切り・利確を付け直そうとしましたが、置けませんでした。建玉が残っていれば、損切りのない状態です。"
    } else {
        "決済が断られたので、外した損切り・利確を付け直しました。ただ、置けたか分かりません。建玉に損切りがあるか、証券会社の画面で確かめてください。"
    };
    Some(format!("{words}{dropped}"))
}

/// What is said of the stop when the ledger could not be read ([`protect_not_put`]); the plan's JSON carries `words_code`
/// [`LEDGER_UNREAD_WORDS_CODE`] beside it, for a screen that says it in another language (read off the words, so nothing is
/// stored for it).
const PROTECT_UNREAD_WORDS: &str = "台帳を読めないので、ほかの損切り・利確が建玉に残っているかは分かりません。外した損切り・利確は付け直していません。";
const LEDGER_UNREAD_WORDS_CODE: &str = "LEDGER_UNREAD";

fn protect_not_put(plans: Option<&[PlanState]>, plan: &PlanState) -> Option<&'static str> {
    if !plan.plan["auto"].is_null() {
        return None;
    }
    let waits = |when: &str| {
        plan.steps.iter().any(|s| {
            matches!(s["kind"].as_str(), Some("STOP" | "LIMIT" | "OCO"))
                && s["position_effect"] == "CLOSE"
                && s["when"] == when
                && s["state"] == "PLANNED"
        })
    };
    if waits("AFTER_FILL") {
        return Some("損切り・利確は置いていません。建玉ができていれば、損切りのない状態です。");
    }
    // Something was taken off, and the close that was to follow it is not done (refused, not known, expired, not sent),
    // or a stop to put on what is left is still unput: the position has none, unless another one still rests on it.
    let position = plan
        .steps
        .iter()
        .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED")
        .find_map(|s| s["position"].as_str())?;
    let close_done = plan.steps.iter().any(|s| {
        s["kind"] == "MARKET" && s["position_effect"] == "CLOSE" && s["state"] == "FILLED"
    });
    // A stop for the rest that was not sent because the position held another quantity leaves the position without one.
    let size_changed = plan
        .steps
        .iter()
        .any(|s| s["when"] == "AFTER" && s["reason"] == "SIZE_CHANGED");
    if close_done && !waits("AFTER") && !size_changed {
        return None;
    }
    let Some(plans) = plans else {
        return Some(PROTECT_UNREAD_WORDS);
    };
    // What is cancelled by any plan of the ledger (and by this one, as it stands) is not resting any more.
    let gone: Vec<&Value> = plans
        .iter()
        .chain(std::iter::once(plan))
        .flat_map(|p| &p.steps)
        .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED")
        .map(|s| &s["cancel"])
        .collect();
    let others = guards(plans, position)
        .iter()
        .any(|g| !gone.contains(&&g["client_id"]));
    if others || closed_since(plans, plan, position) {
        return None;
    }
    Some("外した損切り・利確は付け直していません。建玉が残っていれば、損切りのない状態です。")
}

/// Whether a plan made after this one closed the position this one was to close, as the ledger shows: the closes
/// (a market close, or a stop or limit that was reached) of the same position that are filled add up to at least
/// what this plan's close was for. Only for a close of the whole position (no stop for the rest is planned after it):
/// a part of it cannot tell what is left. A close that was refused, cancelled, is not known, or is only a part of
/// the size does not count, so the words stay while a position may still be left without a stop. A position closed
/// at the broker's own screen is not in the ledger, and the words stay.
fn closed_since(plans: &[PlanState], plan: &PlanState, position: &str) -> bool {
    if plan.steps.iter().any(|s| s["when"] == "AFTER") {
        return false;
    }
    let Some(wanted) = plan
        .steps
        .iter()
        .find(|s| s["kind"] == "MARKET" && s["position_effect"] == "CLOSE")
        .and_then(|s| dec(&s["size"]))
        .filter(|n| *n > Decimal::ZERO)
    else {
        return false;
    };
    let Some(at) = plans.iter().position(|p| p.id() == plan.id()) else {
        return false;
    };
    let closed: Decimal = plans[at + 1..]
        .iter()
        .flat_map(|p| &p.steps)
        .filter(|s| {
            s["position"] == position
                && s["position_effect"] == "CLOSE"
                && s["state"] == "FILLED"
                && s["kind"] != "CANCEL"
        })
        .filter_map(|s| {
            dec(&s["filled"])
                .filter(|n| *n > Decimal::ZERO)
                .or_else(|| dec(&s["size"]))
        })
        .sum();
    closed >= wanted
}

/// What a plan that was stopped for a mark of the ledger that could not be written says: only said when nothing of the plan
/// was sent to the broker (the mark is made before the first thing is sent, and a plan is stopped for it only then).
fn mark_not_written(error: &std::io::Error) -> String {
    format!(
        "注文の記録の印を書けないので、何も送っていません（{error}）。取引先には何も出していません"
    )
}

/// Whether any step of the plan was sent to the broker.
fn sent_before(plan: &PlanState) -> bool {
    plan.steps.iter().any(|s| !s["sent_at"].is_null())
}

/// The mark is made ready for what is sent now (the month of the ledger is in it, with the length written so far). Before the first
/// thing a plan sends to the broker (a cancel is one) it is required: when it cannot be done nothing is sent and the plan is
/// stopped (`Some`), so that no cancel goes out without the close that follows it. After that it is not (the month is in the mark
/// since the first, and a close reads the broker's positions again before it is sent): a failure is said in the log and the
/// person is told, and what the plan sends goes on (`None`).
fn seal_for_send(
    ledger: &Ledger,
    plan: &mut PlanState,
    n: u64,
    now: i64,
    first: bool,
    log: &dyn Fn(Value),
) -> Option<Result<(), Response>> {
    match ledger.seal(now) {
        Ok(()) => None,
        Err(error) if first => Some((|| {
            // The step may have its `SENT` line already (written before the mark is: the line first, so that what is sent is always
            // in the ledger). Nothing was sent, and it is said in the ledger: a line after it settles the step as not sent (a step
            // whose last line is `SENT` in a stopped plan is an order of which the result is not known, and holds the next one back).
            set(
                ledger,
                plan,
                n,
                now,
                json!({"state": "SKIPPED", "reason": "NOT_SENT_MARK_NOT_WRITTEN"}),
            )?;
            stop(
                ledger,
                plan,
                now,
                "LEDGER_MARK_NOT_WRITTEN",
                &mark_not_written(&error),
            )
        })()),
        Err(_) => {
            log(json!({"event": "fx_ledger_mark_not_written"}));
            None
        }
    }
}

fn stop(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    code: &str,
    message: &str,
) -> Result<(), Response> {
    stop_with(ledger, plan, now, code, message, json!({}))
}

/// [`stop`], with more fields in the stop (`words_code` and `words_values`, for a screen that says the words in another language).
fn stop_with(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    code: &str,
    message: &str,
    more: Value,
) -> Result<(), Response> {
    stop_as(ledger, plan, now, code, message, more, true)
}

/// [`stop_with`]; `with_notice` false: the words say by themselves what is known of the stop, and nothing is added to them.
fn stop_as(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    code: &str,
    message: &str,
    more: Value,
    with_notice: bool,
) -> Result<(), Response> {
    let mut message = message.to_owned();
    // The sentence of the stop is told with the ledger as it can be read: unread, it says so (the note is written all the same).
    let plans = ledger.lines().map(|lines| fold(&lines).0);
    if with_notice && let Some(more) = notice_of(plans.as_ref().ok().map(Vec::as_slice), plan) {
        // Some words end without a full stop: the sentence added is not run on to them.
        if !message.ends_with(['。', '！', '？']) {
            message.push('。');
        }
        message.push_str(&more);
    }
    let mut stopped = json!({"code": code, "message": message});
    for (key, value) in more.as_object().into_iter().flatten() {
        stopped[key] = value.clone();
    }
    ledger.append(
        now,
        json!({"kind": "note", "plan_id": plan.plan["plan_id"], "stopped": stopped}),
    )?;
    plan.stopped = Some(stopped);
    Ok(())
}

/// The ledger's line of a fill the provider gave.
fn fill_line(fill: &Value, plan: Option<&str>) -> Value {
    json!({
        "kind": "fill", "fill_id": fill["fill_id"], "filled_at": fill["at"],
        "pair": fill["instrument"]["symbol"], "side": fill["side"],
        "position_effect": fill["position_effect"], "size": fill["quantity"],
        "price": fill["price"], "fee": fill["fee"],
        "realized_pnl": fill["realized_pnl"], "position": fill["position_id"],
        "client_id": fill["client_id"], "plan_id": plan,
        "origin": if plan.is_some() { "qrp" } else { "outside" },
    })
}

/// [`set`] with what a record of the provider says, and the fills the record carried written
/// to the ledger once each.
fn seen(
    ledger: &Ledger,
    plan: &mut PlanState,
    n: u64,
    now: i64,
    changed: Value,
) -> Result<(), Response> {
    let fills = changed["fills"].as_array().cloned().unwrap_or_default();
    set(ledger, plan, n, now, changed)?;
    if fills.is_empty() {
        return Ok(());
    }
    let (_, known) = fold(&ledger.lines()?);
    for fill in fills {
        if !fill["fill_id"].is_null() && !known.iter().any(|f| f["fill_id"] == fill["fill_id"]) {
            ledger.append(now, fill_line(&fill, Some(plan.id())))?;
        }
    }
    Ok(())
}

/// What a provider's record of an order sets on its step.
fn of_record(record: &Value) -> Value {
    let state = record["state"].as_str().unwrap_or("UNKNOWN");
    let mut changed = json!({"state": state});
    // The quantity filled is not made up: a record with none, or one that is not a number (or that the provider
    // says it could not read: `x-filled_quantity_unknown`), has no `filled`, and a state that says how much was
    // done (filled, partly filled, cancelled, expired) is then not known: the order stays unsettled and is looked
    // up again until the number comes. A pending or refused order did nothing yet that a number would tell.
    let filled = filled_quantity(record);
    match &filled {
        Some(number) => changed["filled"] = json!(number),
        None if matches!(
            state,
            "FILLED" | "PARTIALLY_FILLED" | "CANCELLED" | "EXPIRED"
        ) =>
        {
            changed["state"] = json!("UNKNOWN");
        }
        None => {}
    }
    for (ours, theirs) in [
        ("avg_price", "avg_price"),
        ("reason", "reason"),
        ("broker_order_id", "broker_order_id"),
        ("timing", "x-timing"),
        ("fills", "x-fills"),
        ("broker_ordered_at", "x-broker_ordered_at"),
        ("filled_at", "x-filled_at"),
        ("legs", "x-legs"),
        ("expires_at", "expires_at"),
    ] {
        if !record[theirs].is_null() {
            changed[ours] = record[theirs].clone();
        }
    }
    if let Some(position) = record["x-fills"][0]["position_id"].as_str() {
        changed["position"] = json!(position);
    }
    if filled.is_none() && changed["state"] == "UNKNOWN" && state != "UNKNOWN" {
        changed["reason"] = json!("FILLED_QUANTITY_UNREADABLE");
    }
    changed
}

/// Whether the cancelled order had been partly filled before it was cancelled (a number above zero is filled).
fn part_filled(record: &Value) -> bool {
    filled_quantity(record)
        .and_then(|n| dec(&json!(n)))
        .is_some_and(|n| n > Decimal::ZERO)
}

/// A cancelled order's step with what was filled of it before it was cancelled, when the record says it (a number,
/// zero too); nothing is written when the number is not known (no zero is made up).
fn with_filled(mut changed: Value, record: &Value) -> Value {
    if let Some(number) = filled_quantity(record) {
        changed["filled"] = json!(number);
    }
    changed
}

/// Whether a step after `index` is still to be taken.
fn something_follows(plan: &PlanState, index: usize) -> bool {
    plan.steps[index + 1..]
        .iter()
        .any(|s| s["state"] == "PLANNED")
}

/// An order cancelled for a close had been partly filled: the position is not the one the plan was made for, and the
/// close is not sent at the size it was pressed for (the size is not cut down for the person). The person's plan asks
/// them to look and press again; an automatic one reads what is left and decides again (the next look).
fn stop_for_part_filled(ledger: &Ledger, plan: &mut PlanState, now: i64) -> Result<(), Response> {
    let again = if plan.plan["auto"].is_null() {
        "建玉の数量を確かめて、もう一度押してください。"
    } else {
        "建玉の数量を読み直して、あとで出し直します。"
    };
    stop(
        ledger,
        plan,
        now,
        "CANCEL_PART_FILLED",
        &format!("取り消した注文が一部約定していたので、決済は送っていません。{again}"),
    )
}

/// What to tell when an order was cancelled and the number of what was filled of it is not known.
const FILLED_UNKNOWN_AFTER_CANCEL: &str = "かかっていた注文は取り消されましたが、約定した数量が分からないので、続きは送りません。建玉の数量を証券会社の画面で確かめてください";

/// Whether the record is of an order cancelled (or expired) outright (not an IFD・IFDOCO, whose legs are read from the
/// list) that has no readable number of what was filled.
fn cancelled_without_a_number(record: &Value) -> bool {
    matches!(record["state"].as_str(), Some("CANCELLED" | "EXPIRED"))
        && !has_legs(record)
        && filled_quantity(record).is_none()
}

fn has_legs(record: &Value) -> bool {
    record["x-legs"].as_array().is_some_and(|l| !l.is_empty())
}

/// What the answer of `orders.cancel` says of the order `target`: `Some(true)` when it is the record of that order,
/// cancelled, with a number of what was filled; `Some(false)` when cancelled with no number; `None` when it does not
/// say so (still resting, on its way, its legs of an IFD・IFDOCO, which only the list is read for, or no record).
fn cancelled_by(answer: &Value, target: &Value) -> Option<bool> {
    if answer["client_id"] != *target || has_legs(answer) {
        return None;
    }
    matches!(answer["state"].as_str(), Some("CANCELLED" | "EXPIRED"))
        .then(|| filled_quantity(answer).is_some())
}

/// The quantity a record says is filled, as the number's text: a decimal string (or a JSON number) that is not
/// below zero. None when it is missing, empty, not a number, or flagged unknown by the provider.
fn filled_quantity(record: &Value) -> Option<String> {
    if record["x-filled_quantity_unknown"] == true {
        return None;
    }
    let given = &record["filled_quantity"];
    let number = dec(given)?;
    (number >= Decimal::ZERO).then(|| match given {
        Value::String(written) => written.trim().to_owned(),
        _ => text(number),
    })
}

/// The order of a step, as `orders.place` takes it.
fn order_of(account: &BoundAccount, pair: &str, step: &Value, now: i64) -> Value {
    let mut kind = json!({"kind": step["kind"]});
    if step["protect"].is_object() {
        // A new limit with its stop (and take) in the one order: IFD・IFDOCO (provider.md §4.6).
        kind["price"] = step["price"].clone();
        let mut order = params_of(account);
        order["client_id"] = step["client_id"].clone();
        order["instrument"] = json!({"market": "FX", "symbol": pair});
        order["side"] = step["side"].clone();
        order["quantity"] = step["size"].clone();
        order["order_type"] = kind;
        order["position_effect"] = step["position_effect"].clone();
        order["protect"] = step["protect"].clone();
        order["decision_day"] = json!(day_of(now));
        return order;
    }
    for (ours, theirs) in [
        // A new limit with no stop of its own (a signal's entry whose rules give none).
        ("price", "price"),
        ("bound", "bound"),
        ("stop_price", "stop_price"),
        (
            "take_price",
            if step["kind"] == "OCO" {
                "limit_price"
            } else {
                "price"
            },
        ),
    ] {
        if let Some(value) = step[ours].as_str() {
            kind[theirs] = json!(value);
        }
    }
    let mut order = params_of(account);
    order["client_id"] = step["client_id"].clone();
    order["instrument"] = json!({"market": "FX", "symbol": pair});
    order["side"] = step["side"].clone();
    order["quantity"] = step["size"].clone();
    order["order_type"] = kind;
    order["position_effect"] = step["position_effect"].clone();
    order["decision_day"] = json!(day_of(now));
    if let Some(position) = step["position"].as_str() {
        order["close"] = json!({"positions": [{"id": position, "quantity": step["size"]}]});
    }
    order
}

/// The methods that change something at the broker: what they came to is read with care (see [`read_call`]).
fn writes(method: &str) -> bool {
    matches!(method, "orders.place" | "orders.cancel" | "orders.amend")
}

/// The codes with which a provider plainly says that it did not take the call (the broker or the provider refused
/// it; nothing is open because of it).
const PLAIN_REFUSALS: &[&str] = &[
    "ORDER_NOT_ALLOWED",
    "CANCEL_NOT_ALLOWED",
    "AMEND_NOT_ALLOWED",
    "AMEND_LIMIT",
    "BROKER_REJECTED",
    "READ_ONLY_STAGE",
    "ACCOUNT_AMBIGUOUS",
    "AUTH_REQUIRED",
    "TRADE_LOCK",
    "TERMS_ACCEPT_REQUIRED",
    "INVALID_PARAMS",
    "METHOD_NOT_FOUND",
    "PROTOCOL_MISMATCH",
];

/// The codes of a call that never left the provider (it was not connected, busy, or limited): the same call may be
/// made again.
const NOT_HANDED_OVER: &[&str] = &["CONNECT", "NOT_READY", "SESSION_BUSY", "RATE_LIMITED"];

/// What a call of the provider came to. A call that changes something at the broker (`orders.place`,
/// `orders.cancel`, `orders.amend`) is read as "not taken" only when the provider plainly says so; whatever else
/// comes back (`INTERNAL`, a code no one knows, a time-out, a connection that ended, a line that was cut, an answer
/// that is not the record of the order) leaves open that the broker took it, and is [`Called::Unknown`]: the order
/// is looked up, never sent again, and a position it may have opened is not forgotten. A call that only reads keeps
/// the plain reading (retryable: later; otherwise a refusal).
pub(crate) fn read_call(
    method: &str,
    params: &Value,
    result: Result<Value, qrp_provider::session::CallError>,
) -> Called {
    use qrp_provider::session::CallError;
    let write = writes(method);
    match result {
        Ok(answer) => {
            // The record of the order that was sent: its own name and a state. Another shape is not an answer.
            let shapeless = matches!(method, "orders.place" | "orders.cancel" | "orders.amend")
                && !(answer["client_id"].is_string()
                    && answer["client_id"] == params["client_id"]
                    && answer["state"].is_string());
            if shapeless {
                Called::Unknown("BAD_ANSWER".to_owned())
            } else {
                Called::Ok(answer)
            }
        }
        // The provider's own word for "sent, and no answer" (provider.md §5.3).
        Err(CallError::Provider(e)) if e.code == "TIMEOUT" => Called::Unknown(e.code),
        Err(CallError::Provider(e)) if !write && e.retryable => Called::Later(e.code),
        Err(CallError::Provider(e)) if !write => refusal(e.code, e.detail.as_ref()),
        Err(CallError::Provider(e))
            if e.retryable && NOT_HANDED_OVER.contains(&e.code.as_str()) =>
        {
            Called::Later(e.code)
        }
        Err(CallError::Provider(e))
            if !e.retryable && PLAIN_REFUSALS.contains(&e.code.as_str()) =>
        {
            refusal(e.code, e.detail.as_ref())
        }
        Err(CallError::Provider(e)) => Called::Unknown(e.code),
        Err(CallError::Timeout) => Called::Unknown("TIMEOUT".to_owned()),
        Err(CallError::Closed(_)) => Called::Unknown("CONNECTION_CLOSED".to_owned()),
    }
}

/// A refusal of the provider, with its own class of it when it gave one (`detail["x-class"]`, a string): no
/// class is not guessed from the code.
fn refusal(code: String, detail: Option<&Value>) -> Called {
    match detail.and_then(|d| d["x-class"].as_str()) {
        Some(class) => Called::RefusedAs(code, class.to_owned()),
        None => Called::Refused(code),
    }
}

/// What the provider says of the order `client_id` when asked for it.
pub(crate) enum Lookup {
    /// Its record.
    Found(Value),
    /// The provider answered, and has no record of it.
    Absent,
    /// There was no answer (a time-out, a refusal, a reply that is not a list): nothing is known.
    Failed,
}

/// Asks the provider for the order `client_id`; "has no record" and "could not be asked" are
/// not the same thing.
pub(crate) fn lookup(venue: &dyn Venue, account: &BoundAccount, client_id: &Value) -> Lookup {
    let mut params = params_of(account);
    params["client_id"] = client_id.clone();
    match venue.call("orders.list", &params) {
        Called::Ok(answer) => match answer["orders"].as_array() {
            Some(orders) => orders
                .iter()
                .find(|o| o["client_id"] == *client_id)
                .cloned()
                .map_or(Lookup::Absent, Lookup::Found),
            None => Lookup::Failed,
        },
        _ => Lookup::Failed,
    }
}

/// The provider's record of the order `client_id`, when it has one.
fn looked_up(venue: &dyn Venue, account: &BoundAccount, client_id: &Value) -> Option<Value> {
    match lookup(venue, account, client_id) {
        Lookup::Found(record) => Some(record),
        Lookup::Absent | Lookup::Failed => None,
    }
}

/// Before the first thing a hand-made plan that puts a stop or take-profit on a position sends (a cancel is one): the broker's
/// orders are read again, and when one that the ledger does not know closes the position (put since the plan was made, or not
/// seen then) nothing is sent: no cancel goes out for a guard the ledger knows and then no new one after it. Nothing is
/// cancelled for the one found. An orders list that cannot be read is the same: nothing is sent.
fn not_beside_a_stranger(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
) -> Result<(), Response> {
    if plan.stopped.is_some()
        || !plan.plan["auto"].is_null()
        || plan.plan["action"] != "protect"
        || sent_before(plan)
    {
        return Ok(());
    }
    let Some(position) = plan
        .steps
        .iter()
        .find(|s| {
            matches!(s["kind"].as_str(), Some("STOP" | "LIMIT" | "OCO"))
                && s["position_effect"] == "CLOSE"
                && s["when"] == "NOW"
                && s["state"] == "PLANNED"
        })
        .and_then(|s| s["position"].as_str().map(str::to_owned))
    else {
        return Ok(());
    };
    // The positions not read is not the position gone: with it gone the plan goes on (the broker refuses a stop for a position
    // that is not there, and the plan stops at that), with it not read nothing is sent.
    let (code, words) = match positions(venue, account) {
        Err(_) => ("GUARD_UNREAD", Words::unread()),
        Ok(held) => {
            let Some(position) = held.into_iter().find(|p| p.id == position) else {
                return Ok(());
            };
            let mut known = ids_of(&fold(&ledger.lines()?).0);
            known.extend(ids_of(&auto::plans_beside(ledger)?));
            match strangers_of(venue, account, &position, &known) {
                None => ("GUARD_UNREAD", Words::unread()),
                Some(found) if found != Strangers::default() => {
                    ("GUARD_AT_BROKER", guard_at_broker(&found))
                }
                Some(_) => return Ok(()),
            }
        }
    };
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "NOT_SENT_GUARD_AT_BROKER"}),
        )?;
    }
    stop_with(
        ledger,
        plan,
        now,
        code,
        &words.message,
        json!({"words_code": words.code, "words_values": words.values}),
    )
}

/// Whether the step is a new order that was cancelled or expired with something filled (a record that says none of what was
/// filled is not read as cancelled at all: the step stays unknown and is looked up again).
pub(crate) fn part_filled_open(step: &Value) -> bool {
    matches!(step["state"].as_str(), Some("CANCELLED" | "EXPIRED"))
        && step["position_effect"] == "OPEN"
        && dec(&step["filled"]).is_some_and(|filled| filled > Decimal::ZERO)
}

/// A new order that was cancelled or expired after part of it was filled, with a stop asked for: no stop is put (the part that was
/// filled is not the order's quantity, and the stop is not changed to fit it), the steps that are left are skipped, and the plan says
/// how much was filled and that the position has no stop. An AI's new orders are held ([`held::unprotected`]).
fn stop_part_filled_open(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    of: &Value,
) -> Result<(), Response> {
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "NEW_ORDER_PART_FILLED"}),
        )?;
    }
    let filled = dec(&of["filled"]).map(text);
    let told = match &filled {
        Some(filled) => {
            format!("{filled} だけ約定し、残りは取り消されました（または期限が切れました）")
        }
        None => {
            "約定した数量が分からないまま、取り消されました（または期限が切れました）".to_owned()
        }
    };
    let message = format!(
        "新規の注文は{told}。注文の数量と違う数量で損切り・利確を付けることはしないので、損切り・利確は付けていません。建玉には損切りが付いていません。取引先の画面で建玉を確かめてください。"
    );
    stop_as(
        ledger,
        plan,
        now,
        "PROTECT_PART_FILLED",
        &message,
        json!({"words_code": "PROTECT_PART_FILLED", "words_values": {"filled": filled}}),
        false,
    )
}

/// The words of a plan stopped because the position holds another quantity than the rest the plan said. When the stop that was taken off
/// is thought to still rest (its cancel was answered as done, or the orders could not be read) the position is not said to be bare:
/// a person who believed it would put a second stop on. The phrase of the old stop that rests is the one of [`part_closed_words`].
/// `rests` is what the broker's orders said of the position (`guard_rests_at_broker`): `None` when the position or the orders could not
/// be read. The words then do not say either that the position has no stop or that one rests: they say that it is not known. The same
/// goes where the quantity left could not be read. The answer is `Some(true)` (one rests), `Some(false)` (none), `None` (not known).
fn size_changed_state(left: Option<Decimal>, rests: Option<bool>) -> Option<bool> {
    match (rests, left) {
        (Some(true), _) => Some(true),
        (Some(false), Some(_)) => Some(false),
        _ => None,
    }
}

fn size_changed_words(planned: Decimal, left: Option<Decimal>, old_rests: Option<bool>) -> String {
    let left_told = left.map_or("読めませんでした".to_owned(), text);
    if old_rests.is_none() {
        format!(
            "決済のあとの建玉の数量が、決めていた残りの数量（{}）と違い（{}）、損切り・利確は付けていません。注文の数量は変えません。建玉に損切りが付いているかは分かりません。取引先の画面で建玉と注文を確かめてください。",
            text(planned),
            left_told
        )
    } else if old_rests == Some(true) {
        format!(
            "決済のあとの建玉の数量が、決めていた残りの数量（{}）と違い（{}）、損切り・利確は付けていません（注文の数量は変えません）。取引先に、前の損切り・利確が残っている見込みです（取り消したと答えたのに消えていないか、読めませんでした）。その数量は建玉の残りと合わない事があるので、取引先の画面で建玉と注文を確かめてください。",
            text(planned),
            left_told
        )
    } else {
        format!(
            "決済のあとの建玉の数量が、決めていた残りの数量（{}）と違い（{}）、損切り・利確は付けていません。注文の数量は変えません。建玉に損切りが付いていません。取引先の画面で建玉と注文を確かめてください。",
            text(planned),
            left_told
        )
    }
}

/// The stop for what is left of a position after a part was closed, whose size is not what the plan said (the position holds another
/// quantity when the stop is to be sent): it is not sent, at the position's size or at any other, the steps that are left are skipped,
/// and the plan says which sizes there were.
fn stop_after_size(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    n: u64,
    planned: Decimal,
    left: Option<Decimal>,
    rests: Option<bool>,
) -> Result<(), Response> {
    let old_rests = size_changed_state(left, rests);
    set(
        ledger,
        plan,
        n,
        now,
        json!({"state": "SKIPPED", "reason": "SIZE_CHANGED"}),
    )?;
    let message = size_changed_words(planned, left, old_rests);
    stop_as(
        ledger,
        plan,
        now,
        "PROTECT_SIZE_CHANGED",
        &message,
        json!({"words_code": "PROTECT_SIZE_CHANGED", "words_values": {"planned": text(planned), "left": left.map(text), "old_rests": old_rests}}),
        false,
    )
}

/// Whether an order that closes the position of `step` rests at the broker (whoever made it: the stop that was taken off and is said to
/// be gone counts). `None`: the position or the orders cannot be read (the stop goes as it did: the broker refuses what is too much).
/// An unread list is not "none rest" here either: it is `Some(true)` so that the stop is not sent blind, and the plan stops at its
/// time.
fn guard_rests_at_broker(
    venue: &dyn Venue,
    account: &BoundAccount,
    step: &Value,
    own: &BTreeSet<String>,
) -> Option<bool> {
    let id = step["position"].as_str()?;
    let here = positions(venue, account)
        .ok()?
        .into_iter()
        .find(|p| p.id == id)?;
    let Some(rows) = open_orders(venue, account) else {
        return Some(true);
    };
    let found = strangers_in(&rows, &here, own);
    Some(found != Strangers::default())
}

/// The orders of the plan that were handed over and close the position (its own stop and take-profit): they are not the old stop that may
/// still rest, and are left out when the broker is asked what rests.
fn own_guards(plan: &PlanState) -> BTreeSet<String> {
    plan.steps
        .iter()
        .filter(|s| s["kind"] != "CANCEL" && s["state"].as_str().unwrap_or("PLANNED") != "PLANNED")
        .filter_map(|s| s["client_id"].as_str().map(str::to_owned))
        .collect()
}

/// The stop put again after a refused close, with another stop of the position still resting at the broker when the time was over: it is
/// not sent (two would close the position twice), the step is skipped, and the plan says so. `close_done`: the close was done in
/// part (the stop is for what is left of the position) and the stop that was taken off still rests.
fn stop_guard_remains(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    close_done: bool,
) -> Result<(), Response> {
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "GUARD_REMAINS"}),
        )?;
    }
    if close_done {
        return stop_as(
            ledger,
            plan,
            now,
            "CLOSE_DONE_GUARD_REMAINS",
            "一部の決済は済みましたが、取引先に、この建玉の前の損切り・利確が残っている見込みなので（取り消したと答えたのに消えていないか、読めませんでした）、残りの数量の損切りは付けていません。2つ付くと決済が2回になるためです。取引先の画面で建玉と注文を確かめてください。",
            json!({"words_code": "CLOSE_DONE_GUARD_REMAINS", "words_values": {}}),
            false,
        );
    }
    stop_as(
        ledger,
        plan,
        now,
        "CLOSE_REFUSED_GUARD_REMAINS",
        "決済が断られました。取引先に、この建玉の決済の注文がまだ残っている見込みなので（外した損切りが消えていないか、読めませんでした）、損切りは付け直していません。前の損切りが残っている見込みです。取引先の画面で確かめてください。",
        json!({"words_code": "CLOSE_REFUSED_GUARD_REMAINS", "words_values": {}}),
        false,
    )
}

/// "建玉 p0（50）・p1（50）" of the positions a new order's fills say it opened (a quantity not read is left out).
fn positions_told(opened: &[Opened]) -> String {
    opened
        .iter()
        .map(|o| match o.size {
            Some(size) => format!("{}（{}）", o.position, text(size)),
            None => o.position.clone(),
        })
        .collect::<Vec<_>>()
        .join("・")
}

/// The stop of a new order whose fills could not be confirmed in the plan's two minutes (one position read, its quantity not what the
/// order filled): nothing is put (a stop for a quantity that may be more or less than the position holds is refused, or guards part of
/// it with the screen saying all), the steps that are left are skipped, and the plan says it. An AI's new orders are held
/// ([`opened_positions`]).
fn stop_unconfirmed(
    ledger: &Ledger,
    plan: &mut PlanState,
    now: i64,
    opened: &[Opened],
    total: Option<Decimal>,
) -> Result<(), Response> {
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "FILLS_UNCONFIRMED"}),
        )?;
    }
    let told = if opened.is_empty() {
        "読めませんでした".to_owned()
    } else {
        positions_told(opened)
    };
    let message = format!(
        "新規の注文の約定が、決めた時間の中で確かめられなかったので、損切り・利確は付けていません。読めた建玉: {told}{}。建玉には損切りが付いていません。取引先の画面で建玉と注文を確かめてください。",
        match total {
            Some(total) => format!("（注文の約定は合計 {}）", text(total)),
            None => String::new(),
        }
    );
    stop_as(
        ledger,
        plan,
        now,
        "PROTECT_PARTIAL",
        &message,
        json!({"words_code": "PROTECT_UNCONFIRMED", "words_values": {"positions": told, "filled": total.map(text)}}),
        false,
    )
}

/// A new order that filled into more than one position, whose stop was asked for: no stop is put on any of them (the steps are
/// skipped, [`advance_plan`]), and the plan is stopped and says which positions and quantities are without one (`PROTECT_PARTIAL`).
/// Not over with no word, and the hold of an AI's new orders sees the positions that have no stop ([`opened_positions`]) whether or
/// not this line can be written.
fn partial_stop(ledger: &Ledger, plan: &mut PlanState, now: i64) {
    if plan.stopped.is_some() || !plan.steps.iter().all(settled) {
        return;
    }
    for step in plan
        .steps
        .iter()
        .filter(|s| s["position_effect"] == "OPEN" && s["state"] == "FILLED")
    {
        let asked = plan.steps.iter().any(|g| {
            g["of"] == step["n"] && g["position_effect"] == "CLOSE" && g["when"] == "AFTER_FILL"
        });
        let (opened, _) = opened_in(&step["fills"], step);
        if !asked || opened.len() <= 1 {
            continue;
        }
        let put: Vec<&str> = plan
            .steps
            .iter()
            .filter(|g| {
                g["of"] == step["n"]
                    && g["position_effect"] == "CLOSE"
                    && matches!(
                        g["state"].as_str(),
                        Some("PENDING" | "PARTIALLY_FILLED" | "FILLED")
                    )
            })
            .filter_map(|g| g["position"].as_str())
            .collect();
        let told = positions_told(&opened);
        let (code, message) = if put.is_empty() {
            (
                "PROTECT_SPLIT",
                format!(
                    "新規の注文が複数の建玉に分かれて約定したので、損切り・利確はどの建玉にも付けていません。建玉 {told} には損切りが付いていません。もう一度押さず、取引先の画面で建玉と注文を確かめてください。"
                ),
            )
        } else {
            // A stop that was put before (an order that was not read as split then): it is told as it stands.
            (
                "PROTECT_SPLIT_SOME",
                format!(
                    "新規の注文が複数の建玉に分かれて約定しました（建玉 {told}）。損切り・利確は建玉 {} にだけ付いています。残りの建玉には付いていません。取引先の画面で建玉と注文を確かめてください。",
                    put.join("・")
                ),
            )
        };
        let _ = stop_as(
            ledger,
            plan,
            now,
            "PROTECT_PARTIAL",
            &message,
            json!({"words_code": code, "words_values": {"positions": told}}),
            false,
        );
        return;
    }
}

/// Takes every step of `plan` that can be taken now. Nothing is sent twice: a step is written
/// as `SENT` before its call, and a step found `SENT` or `UNKNOWN` is only looked up.
pub(crate) fn advance(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    // A call inside another (a step that goes on into the next) only adds to what the outer one has handed over; the outer one says it.
    let inside = Inside::enter();
    let result = advance_steps(account, ledger, venue, plan, now, log);
    if result.is_ok() {
        partial_stop(ledger, plan, now);
    }
    if !inside.outermost {
        return result;
    }
    let unwritten = HANDED.with(std::cell::Cell::take);
    let handed_any = ANY_HANDED.with(std::cell::Cell::take);
    match result {
        // Whatever fails after a call was handed over to the provider, the order (or the cancel) may be at the broker: that is said,
        // and not that it was not sent. A failure before anything was handed over is the answer as it was.
        Err(error) if handed_any => Err(after_handing(unwritten, &error)),
        other => other,
    }
}

/// Whether this `advance` is the outermost on the thread (it starts what was handed over from nothing, and is the one that says it).
struct Inside {
    outermost: bool,
}

thread_local! {
    static ADVANCING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

impl Inside {
    fn enter() -> Inside {
        let depth = ADVANCING.with(|depth| depth.replace(depth.get() + 1));
        if depth == 0 {
            HANDED.with(|handed| handed.set(None));
            ANY_HANDED.with(|any| any.set(false));
        }
        Inside {
            outermost: depth == 0,
        }
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        ADVANCING.with(|depth| depth.set(depth.get() - 1));
    }
}

fn advance_steps(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    // A plan whose press was answered as not sent sends nothing, whatever the ledger has of it.
    if lock(&NOT_SENT).contains(&not_sent_key(ledger, plan)) {
        write_given_up(ledger, plan, now);
        return Ok(());
    }
    advance_plan(account, ledger, venue, plan, now, log)?;
    // A close that the broker answered as not done, after the stop was taken off for it: the stop is put again (once).
    if plan.stopped.is_none() {
        put_back(account, ledger, venue, plan, now, log)?;
    }
    Ok(())
}

fn advance_plan(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let pair = plan.plan["pair"].as_str().unwrap_or_default().to_owned();
    let pressed = plan.plan["pressed_at"].as_i64().unwrap_or(now);
    not_beside_a_stranger(account, ledger, venue, plan, now)?;
    behind::not_behind_the_broker(account, ledger, venue, plan, now, log)?;
    for index in 0..plan.steps.len() {
        if plan.stopped.is_some() {
            return Ok(());
        }
        let step = plan.steps[index].clone();
        let n = step["n"].as_u64().unwrap_or(0);
        let state = step["state"].as_str().unwrap_or("PLANNED").to_owned();
        if settled(&step) {
            continue;
        }
        // Past the two minutes nothing more is sent. A step sent before is read first: what
        // it became while nobody looked (the Service was down, say) is not a plan that did
        // not end, and only one whose record still leaves it open is stopped.
        let late = now - pressed > PLAN_MOST_MS;
        let timed_out = |ledger: &Ledger, plan: &mut PlanState| {
            stop(
                ledger,
                plan,
                now,
                "PLAN_TIMED_OUT",
                "押してから2分たっても終わらなかったので止めました。これ以上は送りません。建玉と注文を確かめてください",
            )
        };
        // The stop put again after a refused close: the order that was taken off may still rest at the broker (its cancel was answered as
        // done, and the list has not caught up, or the answer was wrong). A second stop on the position is then one too many, so it is
        // not sent while one rests: the broker is read again at each look, until the plan's own two minutes are over.
        // The same for the stop that follows a close done in part: the stop of what is left of the position goes on only when the stop
        // that was taken off for the close is gone (it may rest still: its cancel was answered as done). Waited for, at one more read
        // of the broker at each look, until the plan's two minutes are over.
        let after_a_close_done = step["when"] == "AFTER"
            && plan
                .steps
                .iter()
                .any(|s| s["n"] == step["of"] && s["state"] == "FILLED");
        if state == "PLANNED"
            && (plan.plan["at_send"]["why"] == CLOSE_REFUSED || after_a_close_done)
            && matches!(step["kind"].as_str(), Some("STOP" | "LIMIT" | "OCO"))
            && step["sent_at"].is_null()
            && let Some(rests) = guard_rests_at_broker(venue, account, &step, &own_guards(plan))
            && rests
        {
            if late {
                return stop_guard_remains(ledger, plan, now, after_a_close_done);
            }
            return Ok(());
        }
        if late && state == "PLANNED" {
            // A stop that waited for its fills to be confirmed for the two minutes and was not: it says what was read, and that no
            // stop was put.
            if step["reason"] == "FILLS_UNCONFIRMED" && step["when"] == "AFTER" {
                let left = positions(venue, account).ok().and_then(|held| {
                    held.into_iter()
                        .find(|p| step["position"] == p.id.as_str())
                        .map(|p| p.size)
                });
                let planned = dec(&step["size"]).unwrap_or(Decimal::ZERO);
                let rests = guard_rests_at_broker(venue, account, &step, &own_guards(plan));
                return stop_after_size(ledger, plan, now, n, planned, left, rests);
            }
            if step["reason"] == "FILLS_UNCONFIRMED"
                && let Some(of) = plan.steps.iter().find(|s| s["n"] == step["of"]).cloned()
            {
                let (opened, _) = opened_in(&of["fills"], &of);
                let total = dec(&of["filled"]).or_else(|| dec(&of["size"]));
                return stop_unconfirmed(ledger, plan, now, &opened, total);
            }
            return timed_out(ledger, plan);
        }
        if state != "PLANNED" {
            // Sent before: only its record is read.
            let since = step["sent_at"].as_i64().unwrap_or(pressed);
            if step["kind"] == "CANCEL" {
                let raw = looked_up(venue, account, &step["cancel"]);
                // Cancelled (or expired) with no number of what was filled: the order is gone, and how much of it
                // was taken is not known, so no size is guessed for what follows (a position it may have changed).
                if raw.as_ref().is_some_and(cancelled_without_a_number) {
                    set(
                        ledger,
                        plan,
                        n,
                        now,
                        json!({"state": "CANCELLED", "reason": "FILLED_QUANTITY_UNREADABLE"}),
                    )?;
                    return stop(
                        ledger,
                        plan,
                        now,
                        "CANCEL_FILLED_UNKNOWN",
                        FILLED_UNKNOWN_AFTER_CANCEL,
                    );
                }
                let seen = raw.as_ref().map(of_record);
                // An IFD・IFDOCO whose new limit was filled: what is cancelled is its legs.
                let legs_gone = seen.as_ref().is_some_and(|r| {
                    r["state"] == "FILLED"
                        && r["legs"].as_array().is_some_and(|legs| {
                            legs.iter().filter(|l| l["role"] != "entry").all(|l| {
                                matches!(l["status"].as_str(), Some("CANCELED" | "EXPIRED"))
                            })
                        })
                });
                // The broker took the cancel and has not finished it: the record reads as
                // neither resting nor gone (a provider says `UNKNOWN` for a state it has no
                // word for), or the legs of a filled IFD・IFDOCO still read as resting with
                // none filled. Looked at again for as long as a lost answer is; a leg that
                // was filled is not waited for.
                let on_its_way = seen.as_ref().is_some_and(|r| {
                    let legs = || {
                        r["legs"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|l| l["role"] != "entry")
                    };
                    r["state"] == "UNKNOWN"
                        || r["state"] == "FILLED"
                            && legs().next().is_some()
                            && !legs().any(|l| l["status"] == "EXECUTED")
                });
                match seen
                    .as_ref()
                    .and_then(|r| r["state"].as_str())
                    .filter(|_| !legs_gone)
                    .or(legs_gone.then_some("CANCELLED"))
                {
                    Some("CANCELLED" | "EXPIRED") => {
                        let part = !legs_gone && raw.as_ref().is_some_and(part_filled);
                        // What was filled before it was cancelled, when the record says it (not for the legs of
                        // a filled order: its own fill is not what was filled before they were cancelled).
                        let changed = match raw.as_ref().filter(|_| !legs_gone) {
                            Some(record) => with_filled(json!({"state": "CANCELLED"}), record),
                            None => json!({"state": "CANCELLED"}),
                        };
                        set(ledger, plan, n, now, changed)?;
                        if part && something_follows(plan, index) {
                            return stop_for_part_filled(ledger, plan, now);
                        }
                        continue;
                    }
                    Some("PENDING") | None if now - since <= UNKNOWN_FOR_MS && !late => {
                        return Ok(());
                    }
                    Some(_) if on_its_way && now - since <= UNKNOWN_FOR_MS && !late => {
                        return Ok(());
                    }
                    // The record cannot be read (or reads as no word for the state): whether the order was
                    // cancelled is not known, which is not the same as "it was not cancelled".
                    None | Some("UNKNOWN") => {
                        set(ledger, plan, n, now, json!({"state": "REJECTED"}))?;
                        return stop(
                            ledger,
                            plan,
                            now,
                            "CANCEL_UNCONFIRMED",
                            "かかっていた注文を取り消せたか確かめられません（取り消せているかもしれません。もう約定したかもしれません）。続きは送りません。証券会社の画面で注文と建玉を確かめてください",
                        );
                    }
                    _ => {
                        set(ledger, plan, n, now, json!({"state": "REJECTED"}))?;
                        return stop(
                            ledger,
                            plan,
                            now,
                            "CANCEL_NOT_DONE",
                            "かかっていた注文を取り消せませんでした（もう約定したかもしれません）。続きは送りません。建玉を確かめてください",
                        );
                    }
                }
            }
            match looked_up(venue, account, &step["client_id"]) {
                Some(record) => {
                    let changed = of_record(&record);
                    if changed["state"] != state.as_str() || changed["filled"] != step["filled"] {
                        seen(ledger, plan, n, now, changed)?;
                    }
                    if let Some(more) = noted(plan, index, pressed, now, &pair, log) {
                        set(ledger, plan, n, now, more)?;
                    }
                    if entry_waits(&plan.steps[index], now) {
                        return Ok(());
                    }
                    if !settled(&plan.steps[index]) && is_entry_pending(&plan.steps[index]) {
                        set(ledger, plan, n, now, json!({"left_resting": true}))?;
                    }
                    if !settled(&plan.steps[index]) {
                        if late {
                            return timed_out(ledger, plan);
                        }
                        return Ok(());
                    }
                }
                None => {
                    if matches!(state.as_str(), "SENT" | "UNKNOWN") && now - since > UNKNOWN_FOR_MS
                    {
                        // The stop put on a position of the person's own (after its new order filled, or for what a close left):
                        // its result is not known, so the position may have none.
                        let protect = plan.plan["auto"].is_null()
                            && matches!(step["kind"].as_str(), Some("STOP" | "LIMIT" | "OCO"))
                            && step["position_effect"] == "CLOSE"
                            && matches!(step["when"].as_str(), Some("AFTER_FILL" | "AFTER"));
                        return stop(
                            ledger,
                            plan,
                            now,
                            "ORDER_UNKNOWN",
                            if protect {
                                "送った注文の結果が分かりません。送り直しはしません。証券会社の画面で注文と建玉を確かめてください。建玉に損切りが付いていないかもしれません。"
                            } else {
                                "送った注文の結果が分かりません。送り直しはしません。証券会社の画面で注文と建玉を確かめてください"
                            },
                        );
                    }
                    if late {
                        return timed_out(ledger, plan);
                    }
                    return Ok(());
                }
            }
            continue;
        }
        // A plan that is not sent yet, read from a ledger a line was left out of as cut off, and whose line this process did not write:
        // the line that says it was sent may be the one that is gone (its end damaged), and the order may be out. It is not sent
        // again (the same name is no refusal to a market order that was filled, and a search that finds nothing does not say that
        // nothing was taken): it is read as sent, and what became of it is looked for as for any order whose answer was lost.
        if !sent_before(plan) && ledger.has_cut() && !ledger.is_fresh(plan.id()) {
            log(json!({"event": "fx_sent_line_not_found"}));
            set(
                ledger,
                plan,
                n,
                now,
                json!({"state": "SENT", "sent_at": now}),
            )?;
            return advance_plan(account, ledger, venue, plan, now, log);
        }
        // Not sent yet. What it waits for:
        let mut changed = json!({});
        if matches!(step["when"].as_str(), Some("AFTER_FILL" | "AFTER")) {
            let of = plan
                .steps
                .iter()
                .find(|s| s["n"] == step["of"])
                .cloned()
                .unwrap_or(Value::Null);
            if !settled(&of) {
                return Ok(());
            }
            if step["when"] == "AFTER_FILL" {
                if of["state"] != "FILLED" {
                    // A new order that was cancelled or expired after part of it was filled: a position exists and no stop goes on it
                    // (the stop is not put for the part, and never for the order's whole quantity). Nothing filled: as it was.
                    if part_filled_open(&of) {
                        return stop_part_filled_open(ledger, plan, now, &of);
                    }
                    set(ledger, plan, n, now, json!({"state": "SKIPPED"}))?;
                    continue;
                }
                // The position the fill opened, and the prices from the fill's own.
                // While the fills are waited for to be confirmed, the list of fills (which costs the broker many reads) is read once in
                // [`FILLS_EVERY_MS`]; the looks between read only the list of positions (below), and what the last read of the fills
                // left on the order's step.
                let read_key = format!("{}/{n}", plan.id());
                let recently = step["reason"] == "FILLS_UNCONFIRMED"
                    && lock(&FILLS_READ_AT)
                        .get(&read_key)
                        .is_some_and(|at| now - at < FILLS_EVERY_MS);
                let found = if recently {
                    Some(opened_in(&of["fills"], &of)).filter(|o| !o.0.is_empty())
                } else {
                    {
                        let mut read = lock(&FILLS_READ_AT);
                        read.retain(|_, at| now - *at < 10 * PLAN_MOST_MS);
                        read.insert(read_key.clone(), now);
                    }
                    opened_by(venue, account, &of)
                };
                let Some((opened, _)) = found else {
                    // Nothing of the fills is read yet: the step says it waits to be confirmed (the plan is stopped at the two minutes).
                    if step["reason"] != "FILLS_UNCONFIRMED" {
                        set(
                            ledger,
                            plan,
                            n,
                            now,
                            json!({"state": "PLANNED", "reason": "FILLS_UNCONFIRMED"}),
                        )?;
                    }
                    return Ok(());
                };
                let Some(first) = opened.first() else {
                    return Ok(());
                };
                let position = first.position.clone();
                let Some(price) = dec(&of["avg_price"]).or(first.price) else {
                    return Ok(());
                };
                // The stop goes on only where the quantity it guards is confirmed: all of what the order filled is in one position (the
                // fills say it, or the broker's list of positions does). The order's own quantity is never changed to fit what is
                // read, and nothing is put on part of the fills.
                let total = dec(&of["filled"]).or_else(|| dec(&of["size"]));
                let sure = opened.len() == 1
                    && total.is_some()
                    && first.size == total
                    && dec(&step["size"]).is_none_or(|size| Some(size) == total);
                let confirmed = sure
                    || opened.len() == 1
                        && total.is_some()
                        && dec(&step["size"]).is_none_or(|size| Some(size) == total)
                        && positions(venue, account).ok().is_some_and(|list| {
                            list.iter()
                                .any(|p| p.id == first.position && Some(p.size) == total)
                        });
                if !sure {
                    // What is read of the fills is written on the order's step (the field its record has), so that the hold of an AI's new
                    // orders sees every position.
                    let read: Vec<Value> = opened.iter().flat_map(|o| o.fills.clone()).collect();
                    if of["fills"].as_array() != Some(&read) {
                        set(
                            ledger,
                            plan,
                            of["n"].as_u64().unwrap_or(0),
                            now,
                            json!({"fills": read}),
                        )?;
                    }
                }
                if opened.len() > 1 {
                    // Split over more than one position: no stop goes on any of them (one for the first one's quantity would leave the
                    // rest bare while the screen says it is guarded). The plan stops and says which are bare ([`partial_stop`]).
                    set(
                        ledger,
                        plan,
                        n,
                        now,
                        json!({"state": "SKIPPED", "reason": "SPLIT_FILLS_NO_STOP"}),
                    )?;
                    continue;
                }
                if !confirmed {
                    // Not confirmed yet (the list of fills may be behind): read again until the plan's two minutes are over. What is
                    // shown meanwhile is the step's reason.
                    if now - pressed < PLAN_MOST_MS {
                        if step["reason"] != "FILLS_UNCONFIRMED" {
                            set(
                                ledger,
                                plan,
                                n,
                                now,
                                json!({"state": "PLANNED", "reason": "FILLS_UNCONFIRMED"}),
                            )?;
                        }
                        return Ok(());
                    }
                    return stop_unconfirmed(ledger, plan, now, &opened, total);
                }
                let pip = pip_of(&pair);
                let long = of["side"] == "BUY";
                changed["position"] = json!(position);
                for (key, below) in [("stop", long), ("take", !long)] {
                    if let Some(pips) = dec(&step[format!("{key}_pips")]) {
                        let moved = if below {
                            price - pips * pip
                        } else {
                            price + pips * pip
                        };
                        changed[format!("{key}_price")] =
                            json!(text(price_toward(&pair, moved, below)));
                    }
                }
            } else {
                // What is left of the position now; nothing to guard when it is gone.
                let left = positions(venue, account)?
                    .into_iter()
                    .find(|p| step["position"] == p.id.as_str())
                    .map(|p| p.size)
                    .unwrap_or(Decimal::ZERO);
                if left.is_zero() {
                    set(ledger, plan, n, now, json!({"state": "SKIPPED"}))?;
                    continue;
                }
                // The stop goes on what the plan said it would (the size the person was shown, or the rules' own). A position that holds
                // another quantity now (the close was filled in part, or not at all, or the position changed in between) gets no
                // stop of another size: never cut down, never grown.
                if let Some(planned) = dec(&step["size"])
                    && planned != left
                {
                    let closed_nothing = of["state"] != "FILLED"
                        && dec(&of["filled"]).is_none_or(|filled| filled.is_zero());
                    if closed_nothing {
                        // The close did not go through: the stop that was taken off is put back as it was, at its own size, after the
                        // broker is read ([`put_back`]), not at a size made up here.
                        set(
                            ledger,
                            plan,
                            n,
                            now,
                            json!({"state": "SKIPPED", "reason": "CLOSE_NOT_DONE"}),
                        )?;
                        continue;
                    }
                    // The list of positions may be behind: it still says what the position was before the close (the rest the
                    // person was shown plus what the close filled). That is waited for, as the fills of a new order are, until the
                    // plan's two minutes are over (the step says it waits, and nothing is sent).
                    let before_the_close = dec(&of["filled"]).map(|filled| planned + filled);
                    if of["state"] == "FILLED"
                        && before_the_close == Some(left)
                        && now - pressed < PLAN_MOST_MS
                    {
                        if step["reason"] != "FILLS_UNCONFIRMED" {
                            set(
                                ledger,
                                plan,
                                n,
                                now,
                                json!({"state": "PLANNED", "reason": "FILLS_UNCONFIRMED"}),
                            )?;
                        }
                        return Ok(());
                    }
                    let rests = guard_rests_at_broker(venue, account, &step, &own_guards(plan));
                    return stop_after_size(ledger, plan, now, n, planned, Some(left), rests);
                }
            }
        }
        if step["retry_at"].as_i64().is_some_and(|at| now < at) {
            return Ok(());
        }
        if step["kind"] == "CANCEL" {
            // Taking off an IFD・IFDOCO filled in the meantime would take its stop off too, so
            // it is taken off only when its record says it still waits (fail closed: a record
            // that cannot be read is asked for again, and the plan stops when it never is).
            if step["entry_only"] == true {
                let record = looked_up(venue, account, &step["cancel"]);
                let state = record
                    .as_ref()
                    .and_then(|r| r["state"].as_str().map(str::to_owned));
                match state.as_deref() {
                    Some("PENDING") => {}
                    // Already gone (taken off elsewhere, or expired): nothing is left to cancel.
                    Some("CANCELLED" | "EXPIRED") => {
                        set(
                            ledger,
                            plan,
                            n,
                            now,
                            with_filled(
                                json!({"state": "CANCELLED", "reason": "ALREADY_GONE"}),
                                record.as_ref().unwrap_or(&Value::Null),
                            ),
                        )?;
                        continue;
                    }
                    None if now - pressed <= UNKNOWN_FOR_MS => return Ok(()),
                    Some("FILLED" | "PARTIALLY_FILLED") => {
                        set(ledger, plan, n, now, json!({"state": "SKIPPED"}))?;
                        return stop(
                            ledger,
                            plan,
                            now,
                            "ENTRY_FILLED",
                            "指値はもう約定していたので、取り消していません。損切り・利確はかかったままです。建玉を確かめてください",
                        );
                    }
                    other => {
                        set(ledger, plan, n, now, json!({"state": "SKIPPED"}))?;
                        let message = match other {
                            None => "指値の今の状態が読めなかったので、取り消していません。証券会社の画面で注文と建玉を確かめてください".to_owned(),
                            Some(state) => format!("指値が取り消せる状態ではなかったので（{state}）、取り消していません。証券会社の画面で注文と建玉を確かめてください"),
                        };
                        return stop(ledger, plan, now, "ENTRY_UNKNOWN", &message);
                    }
                }
            }
            // The mark before the first thing sent to the broker (a cancel is one): no cancel goes out that the close after it
            // cannot follow.
            let first = !sent_before(plan);
            if let Some(stopped) = seal_for_send(ledger, plan, n, now, first, log) {
                return stopped;
            }
            let mut params = params_of(account);
            params["client_id"] = step["cancel"].clone();
            // Asking twice to cancel does no harm, so a call that was not handed over is made
            // again; what became of the order is read from its record on the next look.
            // Before the call: the result line may not be written (see [`CANCEL_HANDED`]).
            lock(&CANCEL_HANDED).insert(cancel_key(&ledger.dir, &step["cancel"]));
            let reason = match handed(venue, "orders.cancel", &params) {
                Called::Ok(answer) => match cancelled_by(&answer, &step["cancel"]) {
                    // The answer is the record of the order, cancelled: it is gone, without waiting for the list
                    // to show it (the list may not be readable, or may not hold a cancelled order).
                    Some(true) => {
                        set(
                            ledger,
                            plan,
                            n,
                            now,
                            with_filled(json!({"state": "CANCELLED", "sent_at": now}), &answer),
                        )?;
                        if part_filled(&answer) && something_follows(plan, index) {
                            return stop_for_part_filled(ledger, plan, now);
                        }
                        continue;
                    }
                    // Cancelled, and no number of what was filled: not guessed at.
                    Some(false) => {
                        set(
                            ledger,
                            plan,
                            n,
                            now,
                            json!({"state": "CANCELLED", "sent_at": now,
                                "reason": "FILLED_QUANTITY_UNREADABLE"}),
                        )?;
                        return stop(
                            ledger,
                            plan,
                            now,
                            "CANCEL_FILLED_UNKNOWN",
                            FILLED_UNKNOWN_AFTER_CANCEL,
                        );
                    }
                    None => Value::Null,
                },
                Called::Refused(code) | Called::RefusedAs(code, _) => json!(code),
                Called::Later(_) => return Ok(()),
                // Asked, and no answer: whether it was cancelled is read from the order's record, as for a
                // cancel the broker took and has not finished (it is not asked again).
                Called::Unknown(code) => json!(code),
            };
            // Read at once whether it is gone (a refusal says it was no longer there to cancel).
            let since = if reason.is_null() {
                now
            } else {
                now - UNKNOWN_FOR_MS
            };
            set(
                ledger,
                plan,
                n,
                now,
                json!({"state": "SENT", "sent_at": since, "reason": reason}),
            )?;
            return advance_plan(account, ledger, venue, plan, now, log);
        }
        let first = !sent_before(plan);
        changed["state"] = json!("SENT");
        changed["sent_at"] = json!(now);
        set(ledger, plan, n, now, changed)?;
        // After the line that says it is sent (synced) and before it is sent: the mark has the month and the length of the month
        // file as far as it is written. Required before the first thing the plan sends (see `seal_for_send`); the line that says
        // SENT is then read as an order of which nothing is known, as one whose answer was lost.
        if let Some(stopped) = seal_for_send(ledger, plan, n, now, first, log) {
            return stopped;
        }
        let mut order = order_of(account, &pair, &plan.steps[index], now);
        // This client_id was written SENT in the ledger just now and is never sent again (a
        // lost answer is looked up, not sent twice): the provider may skip asking the company
        // whether it already has it (gmo-fx 0.6.2, about a quarter second).
        order["x-first_send"] = json!(true);
        let guard = step["position_effect"] == "CLOSE" && step["kind"] != "MARKET";
        match handed(venue, "orders.place", &order) {
            Called::Ok(record) => {
                let mut changed = of_record(&record);
                if guard
                    && matches!(
                        changed["state"].as_str(),
                        Some("REJECTED" | "CANCELLED" | "EXPIRED")
                    )
                {
                    // A record of a refusal has no class of it: not sent again. One that says the order was cancelled or expired
                    // as it was placed is the same: the position has no stop.
                    set(ledger, plan, n, now, changed)?;
                    let said = not_attached(venue, account, plan, n, &step);
                    return stop(ledger, plan, now, "PROTECT_NOT_ATTACHED", said);
                }
                changed["ack_ms"] = json!(venue.now() - pressed);
                seen(ledger, plan, n, now, changed)?;
                if let Some(more) = noted(plan, index, pressed, now, &pair, log) {
                    set(ledger, plan, n, now, more)?;
                }
                if guard && step["when"] == "AFTER_FILL" {
                    guarded(plan, index, pressed, venue.now(), &pair, log);
                }
                if entry_waits(&plan.steps[index], now) {
                    return Ok(());
                }
            }
            // A protective order is sent again, with the same values and a name of its own, only when it is plain
            // that the broker did not take it (nothing is open because of the call) and that sending it later may be
            // taken: the provider says the call may be made again (`retryable`), or the broker refused it and its
            // own class of the refusal is `TEMPORARY` (maintenance, a crowd, out of hours). A refusal of any other
            // class, or of none, is not sent again (the values, the position, a consent or a right is in the way):
            // the plan stops at once and the person is told. A call with no answer is looked up, never sent again.
            Called::Later(code) => {
                if guard {
                    again(venue, account, ledger, plan, n, now, &json!(code))?;
                    continue;
                }
                set(
                    ledger,
                    plan,
                    n,
                    now,
                    json!({"state": "REJECTED", "reason": code}),
                )?;
            }
            Called::RefusedAs(code, class) if guard && class == "TEMPORARY" => {
                again(venue, account, ledger, plan, n, now, &json!(code))?;
                continue;
            }
            Called::Refused(code) | Called::RefusedAs(code, _) if guard => {
                set(
                    ledger,
                    plan,
                    n,
                    now,
                    json!({"state": "REJECTED", "reason": code}),
                )?;
                let said = not_attached(venue, account, plan, n, &step);
                return stop(ledger, plan, now, "PROTECT_NOT_ATTACHED", said);
            }
            Called::Refused(code) | Called::RefusedAs(code, _) => {
                set(
                    ledger,
                    plan,
                    n,
                    now,
                    json!({"state": "REJECTED", "reason": code}),
                )?;
            }
            Called::Unknown(code) => {
                set(
                    ledger,
                    plan,
                    n,
                    now,
                    json!({"state": "UNKNOWN", "reason": code}),
                )?;
                return Ok(());
            }
        }
        if !settled(&plan.steps[index]) {
            return Ok(());
        }
    }
    Ok(())
}

/// `at_send.why` of a plan made to put the stop (and take-profit) again that a close that was refused had taken off.
const CLOSE_REFUSED: &str = "CLOSE_REFUSED";

/// The plans of `plans` made to put again what `plan`'s refused close had taken off (at most one is ever made).
fn put_back_of<'a>(plans: &'a [PlanState], plan: &PlanState) -> Vec<&'a PlanState> {
    plans
        .iter()
        .filter(|p| {
            p.plan["at_send"]["why"] == CLOSE_REFUSED
                && p.plan["at_send"]["plan"] == plan.plan["plan_id"]
        })
        .collect()
}

/// A close that the broker answered as not done (refused, cancelled, expired: by its answer or its record, never a close
/// whose result is not known) when the stop and take-profit of the position were taken off for it: they are put again,
/// once, as a plan of their own (`at_send.why` = [`CLOSE_REFUSED`], `at_send.plan` = this plan), at the values the ledger has
/// for the orders that were taken off, by the position's number (so nothing opens), on what is left of the position.
///
/// * A stop the rate has already passed is not put (the broker would take it at once, as the close that was refused),
///   and a take-profit the rate has passed is left out of the order; the plan says so and the person is told.
/// * The once is the ledger's: a plan that was made for this close is never made again, whatever restarted.
/// * A position a stop or a take-profit already guards (put by hand, or put again while the close was not known) is left
///   as it is. A plan with a stop put after its close (a part of the position) has its own.
/// * A stop or take-profit whose values the ledger does not have is not put: the plan says it is not.
fn put_back(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<(), Response> {
    let Some(close) = plan
        .steps
        .iter()
        .find(|s| {
            s["kind"] == "MARKET"
                && s["position_effect"] == "CLOSE"
                && matches!(
                    s["state"].as_str(),
                    Some("REJECTED" | "CANCELLED" | "EXPIRED")
                )
        })
        .cloned()
    else {
        return Ok(());
    };
    if plan
        .steps
        .iter()
        .any(|s| s["when"] == "AFTER" && s["reason"] != "CLOSE_NOT_DONE")
    {
        return Ok(());
    }
    let Some(position) = close["position"].as_str().map(str::to_owned) else {
        return Ok(());
    };
    // Past the two minutes nothing more is sent (a plan read from the ledger long after is not put back to).
    if now - plan.plan["pressed_at"].as_i64().unwrap_or(now) > PLAN_MOST_MS {
        return Ok(());
    }
    let taken: Vec<Value> = plan
        .steps
        .iter()
        .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED" && s["position"] == position)
        .map(|s| s["cancel"].clone())
        .collect();
    if taken.is_empty() {
        return Ok(());
    }
    // The ledger says whether it was done before: a ledger that cannot be read says nothing, and nothing is put (the words of
    // the plan say the stop was not put again).
    let Ok(lines) = ledger.lines() else {
        return Ok(());
    };
    let mut plans = fold(&lines).0;
    plans.extend(auto::plans_beside(ledger).unwrap_or_default());
    if !put_back_of(&plans, plan).is_empty() {
        return Ok(());
    }
    let gone: Vec<Value> = plans
        .iter()
        .chain(std::iter::once(&*plan))
        .flat_map(|p| &p.steps)
        .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED")
        .map(|s| s["cancel"].clone())
        .collect();
    let covered = plans.iter().flat_map(|p| &p.steps).any(|s| {
        s["position"] == position
            && s["position_effect"] != "OPEN"
            && matches!(s["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
            && matches!(
                s["state"].as_str(),
                Some("PENDING" | "PARTIALLY_FILLED" | "SENT" | "UNKNOWN")
            )
            && !gone.contains(&s["client_id"])
    }) || guards(&plans, &position)
        .iter()
        .any(|g| !gone.contains(&g["client_id"]));
    if covered {
        return Ok(());
    }
    // The values the orders that were taken off had.
    let (mut stop_at, mut take_at) = (None, None);
    for id in &taken {
        if let Some(step) = plans
            .iter()
            .flat_map(|p| &p.steps)
            .find(|s| s["client_id"] == *id)
        {
            stop_at = stop_at.or(dec(&step["stop_price"]));
            take_at = take_at.or(dec(&step["take_price"]));
        }
    }
    if stop_at.is_none() && take_at.is_none() {
        return Ok(());
    }
    let pair = plan.plan["pair"].as_str().unwrap_or_default().to_owned();
    // Before anything is sent the broker is read: what it has decides whether the stop is put again, and for what quantity
    // (never more than the order that was taken off had, and nothing when less of the position is left than that).
    let quantity = match looked_at_broker(
        account, ledger, venue, plan, &close, &position, &pair, &taken, &plans, now, log,
    ) {
        Ok(quantity) => quantity,
        Err(stopped) => return stopped,
    };
    let long = close["side"] == "SELL";
    let quote = venue.quote(&pair);
    let past = |price: Decimal, is_stop: bool| {
        quote.is_some_and(|q| match (long, is_stop) {
            (true, true) => price >= q.bid,
            (true, false) => price <= q.bid,
            (false, true) => price <= q.ask,
            (false, false) => price >= q.ask,
        })
    };
    let not_put = |what: &str, price: Decimal| {
        format!(
            "決済が断られました。外した{what}の値 {} は、QuantsDig が最後に受け取ったレート（古いことがあります）が越えていたので、置くとすぐ約定することがあります。建玉を確かめて、決済し直すか、証券会社の画面で対処してください",
            text(price)
        )
    };
    if let Some(price) = stop_at
        && past(price, true)
    {
        log(json!({"event": "fx_close_refused_stop_past", "pair": pair}));
        return stop(
            ledger,
            plan,
            now,
            "CLOSE_REFUSED_STOP_PAST",
            &not_put("損切り", price),
        );
    }
    let take = take_at.filter(|price| !past(*price, false));
    if stop_at.is_none()
        && take.is_none()
        && let Some(price) = take_at
    {
        return stop(
            ledger,
            plan,
            now,
            "CLOSE_REFUSED_TAKE_PAST",
            &not_put("利確", price),
        );
    }
    let plan_id = new_plan_id(now);
    let mut step = guard_step(
        1,
        opposite(close["side"].as_str().unwrap_or_default()),
        quantity,
        stop_at.map(|p| json!({"price": text(p)})),
        take.map(|p| json!({"price": text(p)})),
    );
    step["position"] = json!(position);
    step["when"] = json!("NOW");
    step["client_id"] = json!(client_id(ledger.head, &plan_id, 1, 0));
    step["text"] = json!(guard_text(&step));
    let mut at_send = json!({"why": CLOSE_REFUSED, "plan": plan.plan["plan_id"]});
    if take_at.is_some() && take.is_none() {
        at_send["take_dropped"] = json!(take_at.map(text));
    }
    let mut line = json!({
        "kind": "plan", "plan_id": plan_id, "account": account.account_id,
        "pair": pair, "action": "protect", "pressed_at": now, "confirmed_at": now,
        "steps": [step],
        "auto": Value::Null,
        "at_send": at_send,
    });
    if plan.plan["auto"].is_object() {
        let mut auto = plan.plan["auto"].clone();
        auto["role"] = json!("protect");
        line["auto"] = auto;
    }
    plan_line(ledger, now, &line)?;
    log(
        json!({"event": "fx_close_refused_stop_again", "pair": pair, "auto": plan.plan["auto"].is_object()}),
    );
    line["at"] = json!(now);
    let mut again = PlanState {
        steps: line["steps"].as_array().cloned().unwrap_or_default(),
        plan: line,
        stopped: None,
    };
    advance(account, ledger, venue, &mut again, now, log)
}

/// The quantity of the orders that a refused close took off (the ledger's, of the stop and the take-profit: the same for both),
/// `None` when the ledger does not have one or they differ.
fn taken_size(plans: &[PlanState], taken: &[Value]) -> Option<Decimal> {
    let mut sizes = taken.iter().filter_map(|id| {
        plans
            .iter()
            .flat_map(|p| &p.steps)
            .find(|s| s["client_id"] == *id)
            .map(|s| dec(&s["size"]))
    });
    let first = sizes.next()??;
    (first > Decimal::ZERO && sizes.all(|size| size == Some(first))).then_some(first)
}

/// The words of a stop that is not put again because a part of the position was closed: `rests` when the stop taken off still rests at
/// the broker (it is for more than what is left, so the position is not bare but a close by that stop would be too much).
fn part_closed_words(left: Decimal, asked: Decimal, rests: bool) -> String {
    let what = format!(
        "取引先の建玉の数量（{}）が、外した損切り・利確の数量（{}）より少なく、一部だけ決済された見込みなので、付け直していません（注文の数量は変えません）。",
        text(left),
        text(asked)
    );
    if rests {
        format!(
            "{what}取引先に、前の損切り・利確が残っている見込みです（取り消したと答えたのに消えていないか、読めませんでした）。その数量は建玉の残りより大きいままなので、取引先の画面で建玉と注文を確かめ、残りの数量に合わせて付け直してください。"
        )
    } else {
        format!(
            "{what}この建玉に損切りは付いていない見込みです。取引先の画面で建玉を確かめ、損切りを付けるなら数量を決めて付けてください。"
        )
    }
}

/// What is read of the broker before the stop taken off for a refused close is put again, and what comes of it: `Ok(quantity)` to
/// put it again (the quantity the orders taken off had: more is left of the position, it is not put for more; less is left, or
/// a part of it was closed, nothing is put), or the plan stopped with what is known said (`Err`, the stop written).
/// The broker's answer is not taken as all: the position must be there, on the side the close was for, the fills must not show a
/// close of it, and no order that may be a stop of it may rest there that the ledger does not know.
#[allow(clippy::too_many_arguments)]
fn looked_at_broker(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plan: &mut PlanState,
    close: &Value,
    position: &str,
    pair: &str,
    taken: &[Value],
    plans: &[PlanState],
    now: i64,
    log: &dyn Fn(Value),
) -> Result<Decimal, Result<(), Response>> {
    let pressed = plan.plan["pressed_at"].as_i64().unwrap_or(now);
    let mut halt = |code: &'static str, message: String, values: Value| {
        log(json!({"event": "fx_close_refused_not_put_again", "pair": pair, "code": code}));
        Err(stop_as(
            ledger,
            plan,
            now,
            code,
            &format!("決済が断られました。{message}"),
            json!({"words_code": code, "words_values": values}),
            false,
        ))
    };
    let Some(asked) = taken_size(plans, taken) else {
        return halt(
            "CLOSE_REFUSED_SIZE_UNKNOWN",
            "外した損切り・利確の数量が記録から分からないので、付け直していません。この建玉に損切りが付いているか分かりません。取引先の画面で確かめてください。".to_owned(),
            json!({}),
        );
    };
    let held = match positions(venue, account) {
        Ok(held) => held,
        Err(_) => {
            return halt(
                "CLOSE_REFUSED_POSITION_UNREAD",
                "建玉を読めなかったので、外した損切り・利確は付け直していません。この建玉に損切りが付いているか分かりません。取引先の画面で確かめてください。".to_owned(),
                json!({}),
            );
        }
    };
    let Some(here) = held.into_iter().find(|p| p.id == position) else {
        return halt(
            "CLOSE_REFUSED_POSITION_GONE",
            "取引先にその建玉がありません。決済が済んでいる見込みなので、外した損切り・利確は付け直していません。取引先の画面で建玉と約定を確かめてください。".to_owned(),
            json!({}),
        );
    };
    if here.side != opposite(close["side"].as_str().unwrap_or_default()) || here.pair != pair {
        return halt(
            "CLOSE_REFUSED_POSITION_DIFFERS",
            "取引先のその建玉は、決済しようとした建玉と向きか通貨ペアが合いません。付け直していません。この建玉に損切りが付いているか分かりません。取引先の画面で確かめてください。".to_owned(),
            json!({}),
        );
    }
    // What a close of it the broker has filled since the press (the list is the latest of the pair): the list of positions may be
    // late, or the answer that the close was refused wrong.
    let closed = match venue.call("fills.list", &params_of(account)) {
        Called::Ok(answer) => answer["fills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| {
                f["position_id"] == position
                    && f["position_effect"] == "CLOSE"
                    && ms_of(&f["at"]).as_i64().is_none_or(|at| at >= pressed)
            })
            .filter_map(|f| dec(&f["quantity"]))
            .sum::<Decimal>(),
        _ => Decimal::ZERO,
    };
    // The stop that was taken off may still rest (its cancel was answered as done): then the position is not bare, and the words say
    // that the order that rests is for more than what is left.
    let old_rests = || {
        guard_rests_at_broker(
            venue,
            account,
            &json!({"position": position}),
            &BTreeSet::new(),
        ) == Some(true)
    };
    if closed > Decimal::ZERO || dec(&close["filled"]).is_some_and(|f| f > Decimal::ZERO) {
        let (code, message) = if here.size >= asked {
            (
                "CLOSE_REFUSED_CLOSED_SEEN",
                "取引先に、この建玉の決済の約定があります。建玉の読みと食い違うので、外した損切り・利確は付け直していません。決済が済んでいる見込みですが、建玉が残っているなら損切りは付いていません。取引先の画面で建玉と約定を確かめてください。".to_owned(),
            )
        } else {
            (
                "CLOSE_REFUSED_PART_CLOSED",
                part_closed_words(here.size, asked, old_rests()),
            )
        };
        return halt(
            code,
            message,
            json!({"size": text(here.size), "asked": text(asked)}),
        );
    }
    if here.size < asked {
        return halt(
            "CLOSE_REFUSED_PART_CLOSED",
            part_closed_words(here.size, asked, old_rests()),
            json!({"size": text(here.size), "asked": text(asked)}),
        );
    }
    let mut known = ids_of(plans);
    known.extend(
        auto::plans_beside(ledger)
            .map(|p| ids_of(&p))
            .unwrap_or_default(),
    );
    match strangers_of(venue, account, &here, &known) {
        None => {
            return halt(
                "CLOSE_REFUSED_ORDERS_UNREAD",
                "取引先の注文を読めなかったので、外した損切り・利確は付け直していません。この建玉に損切りが付いているか分かりません。取引先の画面で確かめてください。".to_owned(),
                json!({}),
            );
        }
        Some(found) if found != Strangers::default() => {
            let count = found.of_position + found.maybe;
            return halt(
                "CLOSE_REFUSED_GUARD_AT_BROKER",
                format!(
                    "取引先に、この建玉の損切り・利確かもしれない注文が{count}件あります（QuantsDig の記録にはありません）。付け直していません。損切りは付いているかもしれません。取引先の画面で確かめてください。"
                ),
                json!({"count": count}),
            );
        }
        Some(_) => {}
    }
    Ok(asked)
}

/// Whether a new limit (IFD・IFDOCO) sent a moment ago is still to be looked at.
fn entry_waits(step: &Value, now: i64) -> bool {
    is_entry_pending(step)
        && step["sent_at"]
            .as_i64()
            .is_some_and(|at| now - at < ENTRY_LOOK_MS)
}

fn is_entry_pending(step: &Value) -> bool {
    step["protect"].is_object()
        && matches!(step["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
}

/// The currency log's line when the stop put on a filled market order is taken: how long the
/// position went without one (`unguarded_ms`, from when QRP saw the fill).
fn guarded(
    plan: &PlanState,
    index: usize,
    pressed: i64,
    now: i64,
    pair: &str,
    log: &dyn Fn(Value),
) {
    let step = &plan.steps[index];
    let of = plan.steps.iter().find(|s| s["n"] == step["of"]);
    let fill_seen = of.and_then(|s| s["ms"]["press_to_fill"].as_i64());
    log(json!({
        "event": "fx_order_protect", "pair": pair, "kind": step["kind"],
        "press_to_protect_ack_ms": now - pressed,
        "unguarded_ms": fill_seen.map(|f| now - pressed - f),
        "attempts": step["attempts"],
    }));
}

/// What is said when a protective order could not be put on: whether the position is still there decides how it is
/// put (a position that is gone needs no stop). The positions are read once; not read: the person is asked to look.
fn not_attached(
    venue: &dyn Venue,
    account: &BoundAccount,
    plan: &PlanState,
    n: u64,
    step: &Value,
) -> &'static str {
    // The step as the plan has it now (the position of a stop that follows an entry is put in when it is sent).
    let step = plan.steps.iter().find(|s| s["n"] == n).unwrap_or(step);
    match positions(venue, account) {
        Ok(held) if held.iter().any(|p| step["position"] == p.id.as_str()) => {
            "損切り・利確の注文を付けられませんでした。建玉は守られていません。建玉の行から付け直すか、決済してください"
        }
        Ok(_) => {
            "損切り・利確の注文を付けられませんでした。その建玉はもう取引先にないようです。取引先の画面で確かめてください"
        }
        Err(_) => {
            "損切り・利確の注文を付けられませんでした。建玉が残っているか、守られているかを読めませんでした。取引先の画面で確かめてください"
        }
    }
}

/// A protective order that was not taken: tried again after a while with a new `client_id`,
/// and the plan stops after [`PROTECT_TRIES`].
fn again(
    venue: &dyn Venue,
    account: &BoundAccount,
    ledger: &Ledger,
    plan: &mut PlanState,
    n: u64,
    now: i64,
    reason: &Value,
) -> Result<(), Response> {
    let step = plan
        .steps
        .iter()
        .find(|s| s["n"] == n)
        .cloned()
        .unwrap_or(Value::Null);
    let attempts = step["attempts"].as_u64().unwrap_or(0) + 1;
    if attempts >= PROTECT_TRIES {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "REJECTED", "reason": reason, "attempts": attempts}),
        )?;
        let said = not_attached(venue, account, plan, n, &step);
        return stop(ledger, plan, now, "PROTECT_NOT_ATTACHED", said);
    }
    let id = client_id(ledger.head, plan.id(), n, attempts);
    let gap = if reason == "RATE_LIMITED" {
        PROTECT_RATE_GAP_MS
    } else {
        PROTECT_GAP_MS
    };
    set(
        ledger,
        plan,
        n,
        now,
        json!({"state": "PLANNED", "reason": reason, "attempts": attempts,
            "client_id": id, "retry_at": now + gap}),
    )
}

/// A position that an order opened, as the fills of the order say it: the fills of one position are one.
struct Opened {
    position: String,
    size: Option<Decimal>,
    price: Option<Decimal>,
    fills: Vec<Value>,
}

/// The positions that the fills of `step`'s order opened (each fill once, the fills of one position together, in the order the fills
/// came), and whether they add up to what the order filled. They add up when the quantities are all known and their sum is what the
/// order filled; with a quantity missing (or nothing said of what the order filled) they do when they are of one position.
fn opened_in(fills: &Value, step: &Value) -> (Vec<Opened>, bool) {
    let mut ids = std::collections::BTreeSet::new();
    let mut opened: Vec<Opened> = Vec::new();
    for fill in fills.as_array().into_iter().flatten() {
        if fill["client_id"] != step["client_id"] {
            continue;
        }
        let Some(position) = fill["position_id"].as_str() else {
            continue;
        };
        if let Some(id) = fill["fill_id"].as_str()
            && !ids.insert(id.to_owned())
        {
            continue;
        }
        let size = dec(&fill["quantity"]);
        match opened.iter_mut().find(|o| o.position == position) {
            Some(one) => {
                one.size = one.size.zip(size).map(|(a, b)| a + b);
                one.fills.push(fill.clone());
            }
            None => opened.push(Opened {
                position: position.to_owned(),
                size,
                price: dec(&fill["price"]),
                fills: vec![fill.clone()],
            }),
        }
    }
    let whole = match dec(&step["filled"]) {
        _ if opened.is_empty() => true,
        Some(filled) if opened.iter().all(|o| o.size.is_some()) => {
            opened.iter().filter_map(|o| o.size).sum::<Decimal>() == filled
        }
        _ => opened.len() == 1,
    };
    (opened, whole)
}

/// What the new order `step` opened: its record's fills, and when they do not add up to what it filled, the provider's fills (one
/// call; the one that adds up, or else the one that shows more).
fn opened_by(
    venue: &dyn Venue,
    account: &BoundAccount,
    step: &Value,
) -> Option<(Vec<Opened>, bool)> {
    let own = opened_in(&step["fills"], step);
    if !own.0.is_empty() && own.1 {
        return Some(own);
    }
    // The provider's fills, a page at a time, and no more than it takes: the one that was just made is on the first page of a provider
    // that lists the latest first, and a page after it is asked for only when what is read does not add up to what the order filled.
    let mut all: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut listed = None;
    for _ in 0..behind::FILLS_PAGES {
        let mut params = params_of(account);
        if let Some(next) = &cursor {
            params["cursor"] = json!(next);
        }
        let Called::Ok(answer) = venue.call("fills.list", &params) else {
            break;
        };
        all.extend(answer["fills"].as_array().cloned().unwrap_or_default());
        let read = opened_in(&Value::Array(all.clone()), step);
        let done = !read.0.is_empty() && read.1;
        listed = Some(read);
        match answer["next_cursor"].as_str() {
            Some(next) if !done => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    let shown =
        |found: &(Vec<Opened>, bool)| found.0.iter().filter_map(|o| o.size).sum::<Decimal>();
    match (own, listed) {
        (own, Some(listed))
            if !listed.0.is_empty()
                && (listed.1 || own.0.is_empty() || shown(&listed) > shown(&own)) =>
        {
            Some(listed)
        }
        (own, _) if !own.0.is_empty() => Some(own),
        _ => None,
    }
}

/// The position the fill of the new order `step` opened, and its price (the first position of the order's fills).
fn filled_of(venue: &dyn Venue, account: &BoundAccount, step: &Value) -> Option<(String, Decimal)> {
    let (opened, _) = opened_by(venue, account, step)?;
    let first = opened.first()?;
    Some((
        first.position.clone(),
        dec(&step["avg_price"]).or(first.price)?,
    ))
}

/// The positions the fills of `step` (a new order that filled) say it opened, with the one its record named first, and whether they
/// add up to what it filled. Of the ledger alone.
pub(crate) fn opened_positions(step: &Value) -> (Vec<String>, bool) {
    let (opened, whole) = opened_in(&step["fills"], step);
    let mut positions: Vec<String> = opened.into_iter().map(|o| o.position).collect();
    if let Some(position) = step["position"].as_str()
        && !positions.iter().any(|p| p == position)
    {
        positions.insert(0, position.to_owned());
    }
    (positions, whole)
}

/// The line of the currency log of a market order that was just seen filled (times and pips, no
/// price), and what it sets on the step. None when the step is not such a one, or was noted.
fn noted(
    plan: &PlanState,
    index: usize,
    pressed: i64,
    now: i64,
    pair: &str,
    log: &dyn Fn(Value),
) -> Option<Value> {
    let step = &plan.steps[index];
    let entry = step["kind"] == "LIMIT" && step["position_effect"] == "OPEN";
    if step["state"] != "FILLED" || step["kind"] != "MARKET" && !entry || !step["ms"].is_null() {
        return None;
    }
    let quote = match &plan.plan["quote_pressed"] {
        Value::Null => &plan.plan["quote"],
        pressed => pressed,
    };
    // The fill against a rate, in pips, worse for the position being positive: a buy against
    // the ask, a sell against the bid (an entry and a close alike).
    let against = |quote: &Value| {
        let filled = dec(&step["avg_price"])?;
        let shown = dec(if step["side"] == "BUY" {
            &quote["ask"]
        } else {
            &quote["bid"]
        })?;
        let worse = if step["side"] == "BUY" {
            filled - shown
        } else {
            shown - filled
        };
        Some(text((worse / pip_of(pair)).round_dp(1)))
    };
    let slip = against(quote);
    // The rate when the signal was written down (the orders sent for signals): the fill
    // against what was seen when it was decided.
    let decided = &plan.plan["quote_decided"];
    let slip_decided = against(decided);
    // From a rate to the fill, by the two clocks apart: this machine's (when the rate came,
    // when the fill was seen) and the venue's (the rate's own time, its time of the fill).
    let filled_at = ms_of(&step["filled_at"]).as_i64();
    let since = |quote: &Value| {
        json!({
            "tick_received": quote["t"], "tick_source_t": quote["source_t"],
            "tick_to_sent_ms": quote["t"].as_i64().map(|t| pressed - t),
            "tick_to_fill_seen_ms": quote["t"].as_i64().map(|t| now - t),
            "source_tick_to_broker_fill_ms":
                quote["source_t"].as_i64().zip(filled_at).map(|(t, filled)| filled - t),
        })
    };
    let received = plan.plan["confirmed_at"].as_i64().unwrap_or(pressed) - pressed;
    let auto = &plan.plan["auto"];
    let mut line = json!({
        "origin": if auto.is_object() { "auto" } else { "manual" },
        "strategy": auto["strategy"]["id"], "role": auto["role"],
        "bar_decided": auto["decided"],
        "sent": pressed, "fill_seen": now,
        "provider_received_at": ms_of(&step["timing"]["received_at"]),
        "provider_sent_at": ms_of(&step["timing"]["sent_at"]),
        "provider_answered_at": ms_of(&step["timing"]["answered_at"]),
        "broker_ordered_at": ms_of(&step["broker_ordered_at"]),
        "broker_filled_at": filled_at,
        "at_send": since(quote),
        "slip_decided_pips": slip_decided,
        "at_decided": if decided.is_object() { since(decided) } else { Value::Null },
    });
    let more = json!({
        "event": "fx_order", "pair": pair, "side": step["side"], "size": step["size"],
        "position_effect": step["position_effect"],
        "press_to_received_ms": received, "press_to_ack_ms": step["ack_ms"],
        "press_to_fill_seen_ms": now - pressed,
        "provider_round_trip_ms": step["timing"]["round_trip_ms"],
        "provider_lookup_ms": step["timing"]["lookup_ms"],
        "slip_pips": slip,
        // How it was entered (MARKET, or IFD・IFDOCO with the stop in the same order).
        "entry": step["entry"].as_str().unwrap_or("MARKET"),
        "protect_with_entry": step["protect"].is_object(),
    });
    if let (Some(line), Some(more)) = (line.as_object_mut(), more.as_object()) {
        line.extend(more.clone());
    }
    log(line);
    Some(json!({
        // `press_to_fill` is to when QRP saw the fill (the broker's own times are in `timing`).
        "ms": {"press_to_received": received, "press_to_ack": step["ack_ms"],
            "press_to_fill": now - pressed},
        "slip_pips": slip,
        "slip_decided_pips": slip_decided,
    }))
}

// ---------------------------------------------------------------------------------------
// The screen's calls.

/// The most letters of the name an AI's order is sent under.
const BY_NAME_MOST: usize = 40;

/// Who a press says it is from, when not the person: `by: "webmcp:<name>"`, the name the
/// AI gives of itself (1 to [`BY_NAME_MOST`] of ASCII letters, digits, `-`, `_` and `.`). A
/// word of the caller, kept in the ledger as said; `None` for a press without it.
fn sender(body: &Value) -> Result<Option<String>, Response> {
    let Some(by) = body.get("by").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let named = by
        .as_str()
        .and_then(|by| by.strip_prefix("webmcp:"))
        .is_some_and(|name| {
            (1..=BY_NAME_MOST).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        });
    if !named {
        return Err(invalid(
            "by は webmcp:<名前> です（名前は英数字と - _ . の1〜40文字）",
        ));
    }
    if body.get("human_confirmed").is_some_and(|v| !v.is_null()) {
        return Err(invalid(
            "by と human_confirmed は一緒に送れません（本人の押しか、AI の道具かのどちらかです）",
        ));
    }
    Ok(by.as_str().map(str::to_owned))
}

/// `POST /api/fx/orders`: a dry run (`dry_run: true` with the intent) or the press
/// (`plan_id`, `human_confirmed: true`, `pressed_at`), or an AI's in the press's place
/// (`plan_id`, `by`, `pressed_at`) for an account that lets AIs send
/// (`BoundAccount::ai_trading`).
pub(crate) fn post(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    body: &Value,
    now: i64,
    log: &dyn Fn(Value),
) -> Answer {
    let ledger = Ledger::new(data_root, &account.account_id);
    forget_orders(data_root, account);
    if body["dry_run"] == Value::Bool(true) {
        // An AI's dry run says it is (`by`): what it would send is refused at once when a plan holds it (the press asks again).
        if sender(body)?.is_some() && matches!(body["action"].as_str(), Some("open" | "add")) {
            let (plans, _) = fold(&ledger.lines()?);
            held::not_held(
                account,
                &ledger,
                venue,
                &plans,
                body["pair"].as_str().unwrap_or_default(),
            )?;
        }
        // What guards a position is read again before it is planned around; a new position
        // needs no such look (it is the fast path).
        if !matches!(body["action"].as_str(), Some("open" | "add")) {
            let _work = lock(&WORK);
            reread(account, &ledger, venue, now)?;
        }
        let plan = draft(account, &ledger, venue, body, now)?;
        let mut drafts = lock(&DRAFTS);
        drafts.retain(|_, d| d.expires_at > now);
        drafts.insert(
            plan["plan_id"].as_str().unwrap_or_default().to_owned(),
            Draft {
                account: account.account_id.clone(),
                plan: plan.clone(),
                expires_at: now + PLAN_FOR_MS,
            },
        );
        return Ok(Response::json(200, &plan));
    }
    let id = body["plan_id"]
        .as_str()
        .ok_or_else(|| invalid("dry_run: true の意図か、plan_id が要ります"))?;
    // Who sends it: the person's own press (`human_confirmed`), or an AI the person works
    // with at the screen, by a tool of the screen, in the press's place (`by`). The second
    // only for an account the person has let AIs send for; never both.
    let by = sender(body)?;
    match &by {
        None if body["human_confirmed"] != Value::Bool(true) => {
            return Err(refuse(
                400,
                "HUMAN_CONFIRMATION_REQUIRED",
                "human_confirmed: true が必要です（本人が押した注文だけを送ります）",
            ));
        }
        Some(_) if !account.ai_trading => {
            return Err(refuse(
                403,
                "AI_TRADING_OFF",
                "この口座は AI の売買を許していません。本人が QuantsDig を動かしている機械の画面で許してから送れます",
            ));
        }
        Some(_) if account.budget.is_none() => {
            return Err(refuse(
                403,
                "AI_BUDGET_REQUIRED",
                "この口座には予算がありません。AI が送る注文は、口座の予算（必要証拠金の上限）を決めてから送れます",
            ));
        }
        _ => {}
    }
    let _work = lock(&WORK);
    let lines = ledger.lines()?;
    // Pressed before: what became of it, and nothing is sent again.
    if let Some(known) = fold(&lines).0.into_iter().find(|p| p.id() == id) {
        let (plans, _) = fold(&lines);
        return Ok(Response::json(200, &known.json_in(Some(&plans))));
    }
    let Some(held) = lock(&DRAFTS)
        .get(id)
        .filter(|d| d.account == account.account_id)
        .cloned()
    else {
        return Err(refuse(
            409,
            "FX_PLAN_EXPIRED",
            "この注文の構えは切れています。もう一度構えてください",
        ));
    };
    if held.expires_at <= now {
        lock(&DRAFTS).remove(id);
        return Err(refuse(
            409,
            "FX_PLAN_EXPIRED",
            "この注文の構えは切れています。もう一度構えてください",
        ));
    }
    // The account's stage may have been lowered since the plan was shown (the first press asked for stage 2): every
    // order a person or an AI presses, a close, a stop put again and a cancel included, is asked for it again, as the
    // first press is. Nothing is asked of the provider (the account is the record the Service holds). What is already
    // on its way is not stopped by this (a plan pressed at stage 2 goes on to put the stop on what it opened).
    if account.stage < 2 {
        lock(&DRAFTS).remove(id);
        return Err(refuse(
            409,
            "FX_STAGE_LOWERED",
            "この口座の注文の段階が2より下がったので送っていません。段階を戻してから、もう一度構えてください",
        ));
    }
    // What an AI may send keeps the limits the person's own orders had (size and the leverage of a position with no
    // stop): the person's press is not asked this. The plan stays for the person to press.
    if by.is_some()
        && let Some(why) = held.plan["ai_refused"].as_str()
    {
        return Err(refuse(403, "FX_AI_LIMIT", why));
    }
    // An AI's new order is not sent beside a plan of the pair that stopped and nobody has looked at (held.rs): the last place it is
    // stopped, whatever the dry run knew.
    if by.is_some()
        && held.plan["steps"]
            .as_array()
            .is_some_and(|steps| steps.iter().any(|s| s["position_effect"] == "OPEN"))
    {
        let (plans, _) = fold(&lines);
        held::not_held(
            account,
            &ledger,
            venue,
            &plans,
            held.plan["pair"].as_str().unwrap_or_default(),
        )?;
    }
    // Nothing is asked of the provider between the press and the order (the checks are those
    // of the first press, at most thirty seconds old; the broker has the last word on the
    // position and the margin). What is looked at again is what the Service holds itself:
    // that no other plan is on its way, and that the rate is fresh and within the bound shown.
    if fold(&lines).0.iter().any(|p| p.state() == "RUNNING") {
        return Err(refuse(
            409,
            "FX_PLAN_BUSY",
            "前の注文がまだ終わっていません。終わってから、もう一度構えてください",
        ));
    }
    let first = &held.plan["steps"][0];
    let moved = first["bound"].as_str().is_some_and(|bound| {
        let pair = held.plan["pair"].as_str().unwrap_or_default();
        let fresh = venue.quote(pair).filter(|q| now - q.at <= QUOTE_FRESH_MS);
        match (fresh, dec(&json!(bound))) {
            (Some(q), Some(bound)) if first["side"] == "BUY" => q.ask > bound,
            (Some(q), Some(bound)) => q.bid < bound,
            _ => true,
        }
    });
    if moved {
        lock(&DRAFTS).remove(id);
        return Err(refuse(
            409,
            "FX_PLAN_STALE",
            "構えたときからレートが動いたか、レートが届いていません。もう一度構えてください",
        ));
    }
    lock(&DRAFTS).remove(id);
    lock(&PRESSED).insert(id.to_owned(), account.account_id.clone());
    let mut line = held.plan.clone();
    line["kind"] = json!("plan");
    line["pressed_at"] = json!(body["pressed_at"].as_i64().unwrap_or(now));
    line["confirmed_at"] = json!(now);
    // Written only for an AI's: a plan without it is the person's own press.
    if let Some(by) = &by {
        line["by"] = json!(by);
    }
    // The rate the Service held when the press came: what the fill is measured against.
    let pair = held.plan["pair"].as_str().unwrap_or_default();
    line["quote_pressed"] = json!(venue.quote(pair).map(|q| q.json()));
    plan_line(&ledger, now, &line)?;
    line["at"] = json!(now);
    let mut plan = PlanState {
        steps: line["steps"].as_array().cloned().unwrap_or_default(),
        plan: line,
        stopped: None,
    };
    wake();
    if let Err(error) = advance(account, &ledger, venue, &mut plan, now, log) {
        // Answered as sent or not known (`FX_ORDER_SENT_UNRECORDED`), the order was handed over and a look finds what became of it;
        // answered as anything else, nothing was handed over: the plan is given up.
        let body: Value = serde_json::from_slice(&error.body).unwrap_or(Value::Null);
        if body["error"]["code"] != "FX_ORDER_SENT_UNRECORDED" {
            give_up(&ledger, &mut plan, now);
        }
        return Err(error);
    }
    // The order is sent and its steps are written: that the ledger cannot be read now does not make this answer an error
    // (the press would look as if nothing was sent). What it cannot tell is said so in the plan's `notice`.
    let plans = ledger.lines().map(|lines| fold(&lines).0);
    Ok(Response::json(
        200,
        &plan.json_in(plans.as_ref().ok().map(Vec::as_slice)),
    ))
}

/// Writes a plan's line before its steps are taken. A plan whose first step is an order is
/// written behind: that step is written `SENT`, durably, before anything is sent, and the
/// one sync covers both lines. One that begins by taking an order off calls the broker
/// before it writes the step, so its line is made durable first, as before.
pub(crate) fn plan_line(ledger: &Ledger, now: i64, line: &Value) -> Result<(), Response> {
    if line["steps"][0]["kind"] == "CANCEL" {
        ledger.append(now, line.clone())
    } else {
        ledger.append_behind(now, line.clone())
    }
}

/// Whether `plan` (a hand-made one) is one of which nothing was ever sent as the ledger has it, whose line was not written by this
/// process: a Service that started again found it so. A plan written by this process, or with a line of the ledger cut off
/// (the `SENT` line may be what is gone: [`advance`] looks for the order then), or given up in memory, is not.
fn unstarted_after_restart(ledger: &Ledger, plan: &PlanState) -> bool {
    plan.plan["auto"].is_null() && found_unstarted(ledger, plan)
}

/// [`unstarted_after_restart`] for a plan of either kind: one that no line says was sent and this process did not write.
fn found_unstarted(ledger: &Ledger, plan: &PlanState) -> bool {
    plan.stopped.is_none()
        && !plan.steps.is_empty()
        && !sent_before(plan)
        && plan
            .steps
            .iter()
            .all(|s| s["state"].as_str().unwrap_or("PLANNED") == "PLANNED")
        && !ledger.is_fresh(plan.id())
        && !ledger.has_cut()
        && !lock(&NOT_SENT).contains(&not_sent_key(ledger, plan))
}

/// The stop of [`unstarted_after_restart`]: nothing is sent, and what is not known is said (an order may have been handed over
/// before the Service was stopped and not written; the look of the ledger found no line that says so).
fn stop_after_restart(ledger: &Ledger, plan: &mut PlanState, now: i64) -> Result<(), Response> {
    let unsent: Vec<u64> = plan
        .steps
        .iter()
        .filter(|s| !settled(s))
        .filter_map(|s| s["n"].as_u64())
        .collect();
    for n in unsent {
        set(
            ledger,
            plan,
            n,
            now,
            json!({"state": "SKIPPED", "reason": "NOT_SENT_RESTARTED"}),
        )?;
    }
    let protect = plan.plan["action"] == "protect" || plan.plan["at_send"]["why"] == CLOSE_REFUSED;
    let message = format!(
        "押した後に QuantsDig が起動し直されたので、この注文はここから送りません。起動し直す前に取引先へ渡したかもしれないので、何も渡していないとは言い切れません。取引先の画面で注文と建玉を確かめてください。{}",
        if protect {
            "建玉に損切りが付いていないかもしれません。"
        } else {
            ""
        }
    );
    stop_as(
        ledger,
        plan,
        now,
        "PLAN_RESTARTED",
        &message,
        json!({"words_code": "PLAN_RESTARTED", "words_values": {"protect": protect}}),
        false,
    )
}

/// Takes the next steps of every plan of the account that is not through, reads again the
/// orders that rest, and notes the fills not noted yet. Whether a plan is still running.
pub(crate) fn tick(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    log: &dyn Fn(Value),
) -> Result<bool, Response> {
    let ledger = Ledger::new(data_root, &account.account_id);
    let _work = lock(&WORK);
    let (mut plans, _) = fold(&ledger.lines()?);
    let mut running = false;
    for plan in plans.iter_mut().filter(|p| p.state() == "RUNNING") {
        // A plan of the person's own that no line of the ledger says was sent, found by a look of a Service that did not write it
        // (started again since): not begun here. Its press was answered long ago, in the words of a Service that is gone, and
        // the answer may have been "not sent" (R70 before this).
        if unstarted_after_restart(&ledger, plan) {
            stop_after_restart(&ledger, plan, now)?;
        } else {
            advance(account, &ledger, venue, plan, now, log)?;
        }
        running |= plan.state() == "RUNNING";
        // Stopped here, with nobody pressing: the person may not be at the screen, and what
        // the plan left (a position without its stop) is theirs to see to ([`look`] tells them).
        if let Some(stopped) = &plan.stopped {
            log(json!({
                "event": "fx_plan_stopped", "pair": plan.plan["pair"],
                "action": plan.plan["action"], "code": stopped["code"],
            }));
        }
    }
    Ok(running)
}

/// Reads again the orders of the ledger that rest at the broker (a stop that was reached is
/// seen here). The caller holds the work.
fn reread(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    now: i64,
) -> Result<(), Response> {
    let (mut plans, _) = fold(&ledger.lines()?);
    for plan in &mut plans {
        for index in 0..plan.steps.len() {
            let step = plan.steps[index].clone();
            // A new order read as filled whose record came without its fill: the position
            // it opened is not known, so nothing can close it. Asked for again for a day.
            let unplaced = |step: &Value| {
                step["state"] == "FILLED"
                    && step["position_effect"] == "OPEN"
                    && step["position"].is_null()
                    && step["sent_at"]
                        .as_i64()
                        .is_some_and(|at| now - at < POSITION_LOOK_MS)
            };
            let rests = matches!(step["kind"].as_str(), Some("LIMIT" | "STOP" | "OCO"))
                && matches!(step["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
                || guards_at_entry(&step);
            if !rests && !unplaced(&step) {
                continue;
            }
            if let Some(record) = looked_up(venue, account, &step["client_id"]) {
                let mut changed = of_record(&record);
                // A fill is not taken back: a record that reads as less than the fill the
                // ledger has (the provider read another leg of the order, or could not read
                // the executions) leaves the step filled, and only tells of its legs.
                if step["state"] == "FILLED" && changed["state"] != "FILLED" {
                    changed["state"] = step["state"].clone();
                    changed["filled"] = step["filled"].clone();
                    for key in ["avg_price", "fills", "filled_at", "reason"] {
                        if let Some(object) = changed.as_object_mut() {
                            object.remove(key);
                        }
                    }
                }
                if changed["state"] != step["state"]
                    || changed["filled"] != step["filled"]
                    || changed["legs"] != step["legs"] && !changed["legs"].is_null()
                    || changed["expires_at"] != step["expires_at"]
                        && !changed["expires_at"].is_null()
                {
                    seen(ledger, plan, step["n"].as_u64().unwrap_or(0), now, changed)?;
                }
            }
            // The record still without it: from the provider's fills (one call).
            if unplaced(&plan.steps[index])
                && let Some((position, _)) = filled_of(venue, account, &plan.steps[index])
            {
                let n = step["n"].as_u64().unwrap_or(0);
                set(ledger, plan, n, now, json!({"position": position}))?;
            }
        }
        // A plan this reading left with a step to take is the worker's to go on with.
        if plan.state() == "RUNNING" {
            wake();
        }
    }
    Ok(())
}

/// What the provider's fills were read as: all of them, cut off (a page the provider marks as possibly cut off, more than it lists of
/// a pair, or a cursor left after the most pages), or not read (a call that failed). A cut off or unread list is not "no fills".
#[derive(Clone, Copy, PartialEq, Debug)]
enum FillsRead {
    All,
    CutOff,
    NotRead,
}

impl FillsRead {
    /// What the answer of [`orders`] says (`fills_unread`): nothing when all were read.
    fn said(self) -> Value {
        match self {
            FillsRead::All => Value::Null,
            FillsRead::CutOff => json!("CUT_OFF"),
            FillsRead::NotRead => json!("NOT_READ"),
        }
    }
}

/// The provider's fills, all the pages it has (up to [`behind::FILLS_PAGES`]), and how far they were read. Called with no lock held:
/// a provider may answer slowly (one request a pair), and a page read is not to keep the worker waiting.
fn read_fills(account: &BoundAccount, venue: &dyn Venue) -> (Vec<Value>, FillsRead) {
    let mut rows: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    let mut cut = false;
    for page in 1..=behind::FILLS_PAGES {
        let mut params = params_of(account);
        if let Some(next) = &cursor {
            params["cursor"] = json!(next);
        }
        let Called::Ok(answer) = venue.call("fills.list", &params) else {
            // What was read before the failure is kept, and said not to be all.
            return (rows, FillsRead::NotRead);
        };
        rows.extend(answer["fills"].as_array().into_iter().flatten().cloned());
        cut |= answer["x-possibly_truncated"] == true;
        match answer["next_cursor"].as_str() {
            Some(next) if page < behind::FILLS_PAGES => cursor = Some(next.to_owned()),
            Some(_) => cut = true,
            None => break,
        }
    }
    let mut per_pair: BTreeMap<&str, usize> = BTreeMap::new();
    for row in &rows {
        cut |= row["x-possibly_truncated"] == true;
        *per_pair
            .entry(row["instrument"]["symbol"].as_str().unwrap_or_default())
            .or_default() += 1;
    }
    cut |= per_pair.values().any(|n| *n >= behind::FILLS_PER_PAIR);
    (
        rows,
        if cut {
            FillsRead::CutOff
        } else {
            FillsRead::All
        },
    )
}

/// Notes the provider's fills the ledger does not have (those made outside QRP too), as read by [`read_fills`]: a fill is noted once
/// though a reading has it twice. Only the list of orders asks for them. The caller holds the work.
fn import_fills(ledger: &Ledger, rows: &[Value], now: i64) -> Result<(), Response> {
    let (plans, fills) = fold(&ledger.lines()?);
    let mut noted: BTreeSet<String> = BTreeSet::new();
    for fill in rows {
        if fill["fill_id"].is_null()
            || fills.iter().any(|f| f["fill_id"] == fill["fill_id"])
            || !noted.insert(fill["fill_id"].to_string())
        {
            continue;
        }
        let ours = plans.iter().find(|p| {
            p.steps
                .iter()
                .any(|s| !fill["client_id"].is_null() && s["client_id"] == fill["client_id"])
        });
        ledger.append(now, fill_line(fill, ours.map(PlanState::id)))?;
    }
    Ok(())
}

/// The day in Japan of an instant: what the person calls today (the files and the limits of a day go by [`day_of`], in UTC).
fn day_in_japan(ms: i64) -> String {
    crate::clock::jst_day_hour(ms.div_euclid(1000))
        .0
        .to_string()
}

/// How long the plans and fills are in the answer of [`orders`] when no day is asked for.
const LATELY_MS: i64 = 24 * 3_600_000;

/// Whether a plan is in the answer of [`orders`] when no day is asked for: pressed in the last day, or not over, however long ago
/// it was pressed (it is on its way, or its new order rests at the broker). A day of the calendar is not asked: whichever clock it
/// is cut by, a plan stopped just before it would leave the screen a moment later.
fn at_hand(plan: &PlanState, now: i64) -> bool {
    plan.plan["at"]
        .as_i64()
        .is_some_and(|at| at >= now - LATELY_MS)
        || plan.state() == "RUNNING"
        || plan.steps.iter().any(|s| {
            s["position_effect"] == "OPEN"
                && matches!(s["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED"))
        })
}

/// The plans of the answer of [`orders`]: those pressed on `day`, or without it those [`at_hand`] and those that stay until the person
/// has looked. The plans that hold an AI's new orders back are marked (the person lets go of them one by one).
fn plans_told(ledger: &Ledger, plans: &[PlanState], day: Option<&str>, now: i64) -> Vec<Value> {
    let holding = held::holds(ledger, plans);
    // What stays in the answer whatever its day until the person has said they looked (`POST /api/fx/orders/checked`): what holds an
    // AI's new orders back, and what left a position with no stop though it holds nothing back (held.rs).
    let lingers =
        |plan: &PlanState| held::lingers(plans, plan) && !held::is_checked(&ledger.dir, plan);
    plans
        .iter()
        .filter(|p| match day {
            Some(day) => p.plan["at"]
                .as_i64()
                .is_some_and(|at| day_in_japan(at) == day),
            None => at_hand(p, now) || lingers(p),
        })
        .map(|p| {
            let mut plan = p.json_in(Some(plans));
            if holding.iter().any(|(id, ..)| id == p.id()) {
                plan["holds_ai"] = json!(true);
            }
            // Given up and its stop not written yet (the ledger does not take it): it sends nothing, so it is not told as on its way.
            if p.stopped.is_none() && lock(&NOT_SENT).contains(&not_sent_key(ledger, p)) {
                plan["state"] = json!("STOPPED");
                plan["stopped"] = json!({"code": "PLAN_NOT_SENT", "message": GIVEN_UP_WORDS, "words_code": "ORDER_NOT_SENT"});
                plan["words_code"] = json!("ORDER_NOT_SENT");
            }
            plan
        })
        .collect()
}

/// `GET /api/fx/orders?account=&ledger_only=1`: the plans of [`orders`] as the ledger has them now, and nothing else. The provider is
/// not asked, [`WORK`] is not waited for, and nothing is written: the screen reads this again and again while a plan goes on, and
/// the stop the worker is to put on (or a press) never waits for it. [`orders`] holds the work while the provider reads the fills
/// pair by pair (some seconds).
pub(crate) fn orders_in_ledger(
    data_root: &Path,
    account: &BoundAccount,
    day: Option<&str>,
    now: i64,
) -> Answer {
    let ledger = Ledger::new(data_root, &account.account_id);
    let (plans, _) = fold(&ledger.glance()?);
    Ok(Response::json(
        200,
        &json!({"plans": plans_told(&ledger, &plans, day, now), "ledger_only": true, "as_of": now}),
    ))
}

/// `GET /api/fx/orders?account=&day=`: the plans pressed on `day` (in Japan; without it, those [`at_hand`]) with their steps, the
/// orders of the provider that are not QRP's, and the fills (without `day`, those of the last day).
pub(crate) fn orders(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    day: Option<&str>,
    now: i64,
) -> Answer {
    let ledger = Ledger::new(data_root, &account.account_id);
    // The fills are read before the work is taken (a read of pages may be slow, and what the worker does is not to wait for it).
    let (read, fills_read) = read_fills(account, venue);
    {
        let _work = lock(&WORK);
        reread(account, &ledger, venue, now)?;
        import_fills(&ledger, &read, now)?;
    }
    let in_days = |line: &Value| {
        line["at"].as_i64().is_some_and(|at| match day {
            Some(day) => day_in_japan(at) == day,
            None => at >= now - LATELY_MS,
        })
    };
    let (plans, fills) = fold(&ledger.lines()?);
    // The orders sent for signals, by their ids: said so beside what is not of this ledger.
    let for_signals = auto::plans_beside(&ledger)?;
    let by_signal = |client_id: &Value| {
        for_signals
            .iter()
            .find(|p| p.steps.iter().any(|s| s["client_id"] == *client_id))
            .map(|p| p.plan["auto"]["strategy"].clone())
    };
    let ours: Vec<&Value> = plans
        .iter()
        .flat_map(|p| &p.steps)
        .map(|s| &s["client_id"])
        .collect();
    // The provider's list of orders, of the days the answer covers: the day asked for, or (none asked) today and yesterday in Japan, so
    // that an order of 23:50 is still listed after midnight (the plans and fills of the answer are of the last 24 hours). Whether it was
    // read is said (`outside_unread`), for an empty list is not a list that was not read.
    let days: Vec<String> = match day {
        Some(day) => vec![day.to_owned()],
        None => vec![day_in_japan(now), day_in_japan(now - LATELY_MS)],
    };
    let mut outside_unread = Value::Null;
    let mut rows: Vec<Value> = Vec::new();
    for day in &days {
        let mut params = params_of(account);
        params["day"] = json!(day);
        match venue.call("orders.list", &params) {
            Called::Ok(answer) if answer["orders"].is_array() => {
                for order in answer["orders"].as_array().into_iter().flatten() {
                    // The same order in the lists of two days is one: by its `client_id`, and (an order made at the broker's own screen
                    // has none) by its `broker_order_id`. One that has neither is never taken for another.
                    let same = |seen: &Value| {
                        let by = |key: &str| !order[key].is_null() && seen[key] == order[key];
                        by("client_id") || (order["client_id"].is_null() && by("broker_order_id"))
                    };
                    if !rows.iter().any(same) {
                        rows.push(order.clone());
                    }
                }
            }
            _ => outside_unread = json!("NOT_READ"),
        }
    }
    let outside: Vec<Value> = rows
        .iter()
        .filter(|o| o["client_id"].is_null() || !ours.contains(&&o["client_id"]))
        .map(|o| {
            let strategy = by_signal(&o["client_id"]);
            json!({
                "origin": if strategy.is_some() { "auto" } else { "outside" },
                "strategy": strategy,
                "client_id": o["client_id"], "broker_order_id": o["broker_order_id"],
                "pair": o["instrument"]["symbol"], "kind": o["order_type"]["kind"],
                "side": o["side"], "size": o["quantity"], "state": o["state"],
                "updated_at": o["updated_at"],
            })
        })
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "plans": plans_told(&ledger, &plans, day, now),
            "outside": outside,
            "outside_unread": outside_unread,
            "fills": fills
                .into_iter()
                .filter(in_days)
                .map(|mut fill| {
                    // `at` is when it was filled; when the ledger noted it stays beside.
                    fill["noted_at"] = fill["at"].take();
                    fill["at"] = match ms_of(&fill["filled_at"]) {
                        Value::Number(ms) => Value::Number(ms),
                        _ => fill["noted_at"].clone(),
                    };
                    if let Some(strategy) = by_signal(&fill["client_id"]) {
                        fill["origin"] = json!("auto");
                        fill["strategy"] = strategy;
                    }
                    fill
                })
                .collect::<Vec<_>>(),
            "fills_unread": fills_read.said(),
            "as_of": now,
        }),
    ))
}

/// Whether a plan of the ledger took a stop or a take-profit off `position` (its cancel is done).
fn taken_off(plans: &[PlanState], position: &str) -> bool {
    plans
        .iter()
        .flat_map(|p| &p.steps)
        .any(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED" && s["position"] == position)
}

/// `GET /api/fx/positions?account=`: the positions the provider holds now, each with what
/// guards it, the balance and the limits.
pub(crate) fn held(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
) -> Answer {
    let ledger = Ledger::new(data_root, &account.account_id);
    {
        let _work = lock(&WORK);
        reread(account, &ledger, venue, now)?;
    }
    let (plans, fills) = fold(&ledger.lines()?);
    let for_signals = auto::plans_beside(&ledger)?;
    let opened: Vec<&Value> = fills
        .iter()
        .filter(|f| f["origin"] == "qrp" && f["position_effect"] == "OPEN")
        .map(|f| &f["position"])
        .collect();
    let known_ids = {
        let mut ids = ids_of(&plans);
        ids.extend(ids_of(&for_signals));
        ids
    };
    let held_positions = positions(venue, account)?;
    let written_not = {
        let since = lock(&NOT_WRITTEN_SINCE);
        since.contains_key(&ledger.dir)
            || since.contains_key(&auto::ledger(data_root, &account.account_id).dir)
    };
    let auto_ledger = auto::ledger(data_root, &account.account_id);
    let sets: [(&[PlanState], &Ledger); 2] = [(&plans, &ledger), (&for_signals, &auto_ledger)];
    // A cancel that was about to be handed over and has a line in the ledger now is not kept in memory.
    lock(&CANCEL_HANDED).retain(|key| {
        !key.starts_with(&format!("{}|", ledger.dir.display()))
            || plans.iter().flat_map(|p| &p.steps).any(|s| {
                s["kind"] == "CANCEL"
                    && s["state"].as_str().unwrap_or("PLANNED") == "PLANNED"
                    && *key == cancel_key(&ledger.dir, &s["cancel"])
            })
    });
    let rows: Vec<Value> = held_positions
        .iter()
        .map(|p| {
            // Opened for a signal: its guard is in the signals' ledger.
            let by_signal = auto::entry_of(&for_signals, &p.id);
            let mut resting = guards(&plans, &p.id);
            resting.extend(guards(&for_signals, &p.id));
            // What a cancel may have taken off is not counted as resting, though its own line says so (the record of it could not be
            // read and written): an order the broker answered as cancelled is gone; one whose cancel may have been taken is read
            // (one call) and counts only when the broker's record says it waits. Then the row does not say "covered", and it says
            // that whether there is a stop is not known (`stop_known: false`: the broker's open orders are then read).
            let mut may_be_gone = false;
            resting.retain(|s| match cancels_of(&sets, &s["client_id"]) {
                Cancelled::No => true,
                Cancelled::Gone => false,
                Cancelled::Maybe => {
                    let waits = looked_up(venue, account, &s["client_id"]).is_some_and(|record| {
                        matches!(
                            record["state"].as_str(),
                            Some("PENDING" | "PARTIALLY_FILLED")
                        )
                    });
                    may_be_gone |= !waits;
                    waits
                }
            });
            let covered: Decimal = resting
                .iter()
                .filter(|s| s["stop_price"].is_string())
                .filter_map(|s| dec(&s["size"]))
                .sum();
            let first = |key: &str| {
                resting
                    .iter()
                    .find_map(|s| s[key].as_str())
                    .map(str::to_owned)
            };
            let protect = if !resting.is_empty() {
                Some(json!({
                    "stop_price": first("stop_price"), "take_price": first("take_price"),
                    "size": text(resting.iter().filter_map(|s| dec(&s["size"])).max().unwrap_or_default()),
                    "client_ids": resting.iter().map(|s| s["client_id"].clone()).collect::<Vec<_>>(),
                    "covered": covered >= p.size,
                }))
            } else if taken_off(&plans, &p.id) && !guard_expired(&plans, &p.id) {
                // A stop the ledger took off and nothing rests on it now: it is said to be not covered (not "no word").
                Some(json!({
                    "stop_price": Value::Null, "take_price": Value::Null, "size": "0",
                    "client_ids": Vec::<Value>::new(), "covered": false,
                }))
            } else {
                None
            };
            let pip = pip_of(&p.pair);
            // How far the rate is from the stop, on the side the stop is judged by, against
            // the spread of the widest hours.
            let wide = venue.wide_spread(&p.pair);
            let distance = first("stop_price")
                .and_then(|stop| dec(&json!(stop)))
                .zip(venue.quote(&p.pair))
                .map(|(stop, q)| if p.side == "BUY" { q.bid - stop } else { stop - q.ask } / pip);
            // The broker's own term of the guards (what the provider said), and how near.
            let expires = resting.iter().filter_map(|s| guard_expiry(s)).min();
            let ours = opened.iter().any(|id| **id == p.id.as_str());
            let (stage, expiry_warning) = match (&protect, expires) {
                (Some(_), Some(at)) if at - now <= GUARD_SOON_MS => (
                    Some(if at - now <= GUARD_NEXT_DAY_MS { "NEXT_DAY" } else { "SOON" }),
                    Some(format!(
                        "この建玉の損切り・利確の注文は、{}（日本時間）から後に、会社の期限で取り消されます。その前に付け直してください",
                        jst_text(at)
                    )),
                ),
                (None, _) if ours && guard_expired(&plans, &p.id) => (
                    Some("EXPIRED"),
                    Some("この建玉の損切り・利確の注文は、会社の期限で取り消されました。いま損切りがありません".to_owned()),
                ),
                _ => (None, None),
            };
            let protect = protect.map(|mut protect| {
                protect["stop_distance_pips"] = json!(distance.map(|d| text(d.round_dp(1))));
                protect["spread_warning"] = json!(wide.zip(distance).and_then(|(w, d)| w.warning(d)));
                protect["expires_at"] = json!(expires);
                protect
            });
            let moved = venue.quote(&p.pair).zip(p.avg_price).map(|(q, avg)| {
                if p.side == "BUY" { q.bid - avg } else { avg - q.ask }
            });
            let to_yen = worth(venue, &p.pair, Decimal::ONE, p.avg_price)
                .zip(venue.quote(&p.pair).map(|q| (q.bid + q.ask) / Decimal::from(2)))
                .map(|(one, middle)| one / middle);
            let origin = match by_signal {
                Some(_) => "auto",
                None if ours => "qrp",
                None => "outside",
            };
            // Whether the ledger's word on the stop is the whole of it: a position that is not in the ledger (`outside`) with no stop
            // in it may have one at the broker (`stop_known: false`; it is not "no stop"). Then the broker's open orders are read
            // (once for all the positions, the counts kept for a few seconds) for the closing orders that may be this position's and that the
            // ledger does not know: how many, or null when they could not be read.
            let covered_now = protect
                .as_ref()
                .is_some_and(|protect| protect["covered"] == true);
            // Nor is the ledger's word the whole of it while it cannot be written: a stop that was put may be missing from it.
            let stop_known = !(origin == "outside" && !covered_now)
                && !(written_not && !covered_now)
                && !(may_be_gone && !covered_now);
            let at_broker = (!stop_known)
                .then(|| {
                    closing_orders_of(
                        data_root,
                        account,
                        venue,
                        now,
                        &held_positions,
                        &known_ids,
                        p,
                    )
                })
                .flatten();
            json!({
                "position": p.id, "pair": p.pair, "side": p.side, "size": text(p.size),
                "avg_price": p.avg_price.map(text), "opened_at": ms_of(&p.opened_at),
                "unrealized_pips": moved.map(|m| text((m / pip).round_dp(1))),
                "unrealized_pnl": moved.zip(to_yen).map(|(m, yen)| text((m * p.size * yen).round_dp(0))),
                "protect": &protect,
                "wide_spread": wide.map(|w| w.json()),
                // The row's one warning for the screen: the guard's term when it is near or
                // past, else the same text as the stop's.
                "warning": match &expiry_warning {
                    Some(text) => json!(text),
                    None => json!(protect.as_ref().map(|p| p["spread_warning"].clone())),
                },
                "guard_term": stage,
                "origin": origin,
                "stop_known": stop_known,
                "closing_orders_at_broker": at_broker,
                // The Strategy whose call it was opened for (null unless `auto`).
                "strategy": by_signal.map(|entry| entry.plan["auto"]["strategy"].clone()),
            })
        })
        .collect();
    let row = balance(venue, account)?;
    Ok(Response::json(
        200,
        &json!({
            "positions": rows,
            "balance": {
                "cash": row["cash"], "available": row["buying_power"],
                "net_liquidation": row["net_liquidation"],
                "margin": row["x-margin"], "margin_ratio": margin_ratio(&row),
            },
            "limits": limits(account, venue),
            "as_of": now,
        }),
    ))
}

// ---------------------------------------------------------------------------------------
// The Service's provider and rates.

/// The connected provider of an account, and the rates the Service receives.
pub(crate) struct HubVenue<'a> {
    pub hub: &'a crate::provider_hub::Hub,
    pub live: &'a crate::fx_live::FxLive,
    pub provider: &'a str,
    pub data_root: &'a Path,
}

/// The widest hours of each pair, measured once a UTC day (the day it was measured on).
static WIDE: Mutex<BTreeMap<String, (i64, Option<Wide>)>> = Mutex::new(BTreeMap::new());

/// [`wide_of`] the last [`WIDE_DAYS`] days of the history's one-minute bars of `pair`.
fn measured_wide(data_root: &Path, pair: &str, now: i64) -> Option<Wide> {
    const DAY_MS: i64 = 86_400_000;
    let view = crate::features::open_view(data_root).ok()?;
    let pair = crate::fx_synthetic::pair_under(data_root, pair)?;
    let bars = view.fx_bars(
        pair,
        qrp_data::FxFrame::M1,
        (now - WIDE_DAYS * DAY_MS) * 1_000,
        i64::MAX,
        0,
    );
    let pip = qrp_data::fx_pip_size(pair);
    let spreads: Vec<(i64, f64)> = bars
        .open_times
        .iter()
        .enumerate()
        .map(|(i, open)| (open / 1_000, (bars.ask[3][i] - bars.bid[3][i]) / pip))
        .collect();
    wide_of(&spreads)
}

impl Venue for HubVenue<'_> {
    fn spec(&self) -> Result<Value, Response> {
        self.hub.spec_of(self.provider)
    }

    fn call(&self, method: &str, params: &Value) -> Called {
        match self.hub.call(self.provider, method, params) {
            // A connection with no feature of an account is not "later": nothing was sent, and
            // the same call can never be answered there.
            Err(refused) if crate::provider_hub::is_no_account_connection(&refused) => {
                Called::Refused("NO_ACCOUNT_CONNECTION".to_owned())
            }
            Err(_) => Called::Later("PROVIDER_NOT_CONNECTED".to_owned()),
            Ok(result) => read_call(method, params, result),
        }
    }

    fn quote(&self, pair: &str) -> Option<Quote> {
        let (bid, ask, source_t, received) = self.live.last_rate(pair)?;
        let exact = |v: f64| Decimal::from_str(&v.to_string()).ok();
        Some(Quote {
            bid: exact(bid)?,
            ask: exact(ask)?,
            at: received,
            source_t,
        })
    }

    fn now(&self) -> i64 {
        crate::clock::now_millis() as i64
    }

    fn wide_spread(&self, pair: &str) -> Option<Wide> {
        let now = self.now();
        let day = now.div_euclid(86_400_000);
        if let Some((measured, wide)) = lock(&WIDE).get(pair)
            && *measured == day
        {
            return *wide;
        }
        let wide = measured_wide(self.data_root, pair, now);
        lock(&WIDE).insert(pair.to_owned(), (day, wide));
        wide
    }
}

fn query_of<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|part| part.split_once('='))
        .find(|(name, value)| *name == key && !value.is_empty())
        .map(|(_, value)| value)
}

/// The account a request of [`route`] is for (the QuantsDig account's id): the one it names,
/// or the one its plan was made for.
pub(crate) fn account_named(method: &str, query: &str, body: &Value) -> Option<String> {
    // The press names only its plan: the account is the one the plan was made for.
    let of_plan = || {
        let plan = body["plan_id"].as_str()?;
        let drafted = lock(&DRAFTS).get(plan).map(|d| d.account.clone());
        drafted.or_else(|| lock(&PRESSED).get(plan).cloned())
    };
    match method {
        "POST" => body["account"].as_str().map(str::to_owned).or_else(of_plan),
        _ => query_of(query, "account").map(str::to_owned),
    }
}

/// `/api/fx/orders` and `/api/fx/positions` (the caller has made sure the request is from this
/// machine's screen).
pub(crate) fn route(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
    method: &str,
    segments: &[&str],
    query: &str,
    body: &Value,
) -> Option<Answer> {
    let named = account_named(method, query, body);
    let account = || -> Result<BoundAccount, Response> {
        match &named {
            Some(id) => crate::accounts::bound(data_root, id),
            None if body["plan_id"].is_string() => Err(refuse(
                409,
                "FX_PLAN_EXPIRED",
                "この注文の構えは切れています。もう一度構えてください",
            )),
            None => Err(invalid("account（QuantsDig の口座の番号）が要ります")),
        }
    };
    let now = crate::clock::now_millis() as i64;
    let log = |line: Value| crate::fx_view::fx_log(data_root, line);
    Some(match (method, segments) {
        ("POST", ["orders"]) => account().and_then(|account| {
            let venue = HubVenue {
                hub,
                live,
                provider: &account.provider,
                data_root,
            };
            post(data_root, &account, &venue, body, now, &log)
        }),
        // The person has looked at a stopped plan that holds an AI's new orders back: that plan is let go of.
        ("POST", ["orders", "checked"]) => {
            account().and_then(|account| held::checked(data_root, &account, body))
        }
        ("GET", ["orders"]) => account().and_then(|account| {
            let venue = HubVenue {
                hub,
                live,
                provider: &account.provider,
                data_root,
            };
            let day = query_of(query, "day");
            if query_of(query, "ledger_only") == Some("1") {
                return orders_in_ledger(data_root, &account, day, now);
            }
            orders(data_root, &account, &venue, day, now)
        }),
        ("GET", ["auto"]) => account()
            .and_then(|account| auto::read(data_root, &account, query_of(query, "day"), now)),
        ("GET", ["auto", "outcomes"]) => account().and_then(|account| {
            let of = |key: &str| query_of(query, key);
            auto::outcomes(data_root, &account, (of("from"), of("to")), of("pair"), now)
        }),
        ("GET", ["book"]) => account().and_then(|account| {
            let of = |key: &str| query_of(query, key);
            book::read(data_root, &account, (of("from"), of("to")), of("pair"), now)
        }),
        // Whether the ledgers of the account are there, and (when one that was made is gone) making it again.
        ("GET", ["ledger"]) => account().map(|account| ledger_states(data_root, &account)),
        ("POST", ["ledger", "restart"]) => account().and_then(|account| {
            let venue = HubVenue {
                hub,
                live,
                provider: &account.provider,
                data_root,
            };
            ledger_restart(data_root, &account, &venue, body, now, &log)
        }),
        // The person has compared the broker with the ledgers (what is not explained by them): the new orders are sent.
        ("POST", ["ledger", "checked"]) => account().and_then(|account| {
            let venue = HubVenue {
                hub,
                live,
                provider: &account.provider,
                data_root,
            };
            behind::checked(data_root, &account, &venue, body, now, &log)
        }),
        ("GET", ["positions"]) => account().and_then(|account| {
            let venue = HubVenue {
                hub,
                live,
                provider: &account.provider,
                data_root,
            };
            held(data_root, &account, &venue, now)
        }),
        _ => return None,
    })
}

/// `GET /api/fx/ledger?account=`: whether each ledger of the account (`manual`: pressed for by hand, `auto`: sent for the
/// signals) is there. `OK`; `NEW` (none made yet: the first order makes it); `MISSING` (it was made, its mark is there, and its
/// lines are gone, or the file of a month the mark says lines were written to: nothing is decided from it until
/// [`ledger_restart`]; `missing_months` names the months, empty when the mark does not say which); `UNREADABLE` (it cannot be
/// read for now: its mark, its folder, or the list of its months).
fn ledger_states(data_root: &Path, account: &BoundAccount) -> Response {
    // `since`: when the worker first found it so (ms), and `null` when it has not looked yet (or it is not so).
    let state = |kind: &str, ledger: &Ledger| {
        let mut missing_months = Vec::new();
        let unread_now = || {
            let key = format!("{kind}/{}/{}", data_root.display(), account.account_id);
            lock(&UNREAD_LOOKS)
                .get(&key)
                .is_some_and(|time| time.read_since.is_none())
        };
        let state = match ledger.months() {
            // The folder lists but the lines cannot be read (the worker's last look could not): not `OK`.
            Ok(_) if unread_now() => "UNREADABLE",
            Ok(months) if months.is_empty() => "NEW",
            Ok(_) => "OK",
            Err(error) => match error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<Missing>())
            {
                Some(Missing(months)) => {
                    missing_months = months.iter().cloned().collect();
                    "MISSING"
                }
                None => "UNREADABLE",
            },
        };
        let since = matches!(state, "MISSING" | "UNREADABLE")
            .then(|| {
                let key = format!("{kind}/{}/{}", data_root.display(), account.account_id);
                lock(&UNREAD_LOOKS).get(&key).map(|time| time.began)
            })
            .flatten();
        let mut answer = json!({
            "state": state, "since": since,
            "not_written_since": lock(&NOT_WRITTEN_SINCE).get(&ledger.dir),
        });
        if state == "MISSING" {
            answer["missing_months"] = json!(missing_months);
        }
        // A damaged line: which file and which line (waiting does not mend it).
        if state == "UNREADABLE"
            && let Some((month, line, kind)) = lock(&DAMAGED).get(&ledger.dir)
        {
            answer["damaged"] = json!({"month": month, "line": line, "kind": kind});
        }
        answer
    };
    let manual = Ledger::new(data_root, &account.account_id);
    let auto = auto::ledger(data_root, &account.account_id);
    Response::json(
        200,
        &json!({"account": account.account_id,
            "ledgers": {"manual": state("manual", &manual), "auto": state("auto", &auto)}}),
    )
}

/// How long after the first read of the broker that went through since a ledger was found missing a restart may go through.
const RESTART_AFTER_READ_MS: i64 = 30_000;

/// For each ledger (by its folder) found missing: when a read of the broker first went through for a restart (memory only).
static RESTART_READS: Mutex<BTreeMap<PathBuf, i64>> = Mutex::new(BTreeMap::new());

/// What the broker holds now of the account: the positions and the orders that are open (`PENDING`, `PARTIALLY_FILLED`), as
/// counts, the pairs and the ids. An error when either cannot be read. It is all that is known: an order sent and not yet at the
/// broker, or a fill the broker no longer lists, is not seen.
#[derive(Debug, PartialEq)]
struct Holds {
    positions: usize,
    orders: usize,
    pairs: Vec<String>,
    /// `position:<id>` and `order:<client id>`, sorted.
    ids: Vec<String>,
    /// Filled limits with their stop (IFD・IFDOCO) whose stop or take-profit still rests: they hold a position's guard and are
    /// not among `orders` (the order is filled). It is told to the person and is not part of what `accept_open` must equal.
    guards: usize,
}

fn broker_holds(venue: &dyn Venue, account: &BoundAccount) -> Result<Holds, Response> {
    let unread = || {
        refuse(
            503,
            "FX_LEDGER_BROKER_UNREAD",
            "取引先の建玉と注文を読めなかったので、記録を作り直しません。取引先に何も出していません",
        )
    };
    let held = positions(venue, account).map_err(|_| unread())?;
    // No day: the orders that are open, whichever day they were sent (what the provider answers for a call with no day is asked of it
    // in `known-limits` R67: a provider that lists only the day's would not show an order left from before).
    let Called::Ok(answer) = venue.call("orders.list", &params_of(account)) else {
        return Err(unread());
    };
    let rows = answer["orders"].as_array().ok_or_else(unread)?;
    let open: Vec<&Value> = rows
        .iter()
        .filter(|o| matches!(o["state"].as_str(), Some("PENDING" | "PARTIALLY_FILLED")))
        .collect();
    let mut pairs: Vec<String> = held
        .iter()
        .map(|p| p.pair.clone())
        .chain(
            open.iter()
                .filter_map(|o| o["instrument"]["symbol"].as_str().map(str::to_owned)),
        )
        .collect();
    pairs.sort();
    pairs.dedup();
    let mut ids: Vec<String> = held
        .iter()
        .map(|p| format!("position:{}", p.id))
        .chain(open.iter().map(|o| {
            let id = o["client_id"]
                .as_str()
                .or_else(|| o["order_id"].as_str())
                .unwrap_or_default();
            format!("order:{id}")
        }))
        .collect();
    ids.sort();
    let guards = rows
        .iter()
        .filter(|o| o["state"] == "FILLED" && legs_wait(o))
        .count();
    Ok(Holds {
        positions: held.len(),
        orders: open.len(),
        pairs,
        ids,
        guards,
    })
}

/// What a person at the screen would say they had seen, as the broker holds it now (for the tests).
#[cfg(test)]
pub(crate) fn seen_now(venue: &dyn Venue, account: &BoundAccount) -> Value {
    let holds = broker_holds(venue, account)
        .ok()
        .expect("the broker is read");
    json!({"positions": holds.positions, "orders": holds.orders, "pairs": holds.pairs, "ids": holds.ids})
}

/// Whether what the person said they had seen (`accept_open: {positions, orders, pairs, ids?}`) is what the broker holds now. A
/// count, a pair or (when given) an id that is not the same is not accepted: what was seen is not what is there.
fn accepted(said: &Value, now: &Holds) -> bool {
    let strings = |value: &Value| -> Option<Vec<String>> {
        let mut all: Vec<String> = value
            .as_array()?
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<_>>()?;
        all.sort();
        all.dedup();
        Some(all)
    };
    said["positions"].as_u64() == Some(now.positions as u64)
        && said["orders"].as_u64() == Some(now.orders as u64)
        && strings(&said["pairs"]).is_some_and(|pairs| pairs == now.pairs)
        && (said["ids"].is_null() || strings(&said["ids"]).is_some_and(|ids| ids == now.ids))
}

/// `POST /api/fx/ledger/restart` `{account, kind: "manual"|"auto", human_confirmed: true, accept_open?: {positions, orders, pairs, ids?}}`: the person has looked
/// at the broker's positions and orders, and has the ledger made again without its missing months. Only for a ledger that was made
/// and is gone, or a month of it (`MISSING`). The Service reads the broker's positions and open orders first: not read, nothing is
/// made again (503 `FX_LEDGER_BROKER_UNREAD`); some held and `accept_open` not naming what is held now, nothing is made again (409
/// `FX_LEDGER_BROKER_HOLDS`, with the counts, pairs and ids: the person has seen them and says them again in `accept_open`); none held, or `accept_open` the same as what is held,
/// the months that are gone are taken out of the mark (the lines of the other months stay; with every month gone the mark goes).
/// What the broker holds from before is not the Service's to manage after this (no line of the ledger names it), and an automatic
/// entry may be ordered again. What is known is only what the broker holds now.
fn ledger_restart(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    body: &Value,
    now: i64,
    log: &dyn Fn(Value),
) -> Answer {
    if body["human_confirmed"] != true {
        return Err(invalid(
            "記録を作り直して再開するには、本人の確かめ（human_confirmed）が要ります",
        ));
    }
    let ledger = match body["kind"].as_str() {
        Some("manual") => Ledger::new(data_root, &account.account_id),
        Some("auto") => auto::ledger(data_root, &account.account_id),
        _ => return Err(invalid("kind は manual か auto です")),
    };
    let not_missing = || {
        refuse(
            409,
            "FX_LEDGER_NOT_MISSING",
            "この記録は、見つからない状態ではないので、作り直しません",
        )
    };
    let gone_of = |ledger: &Ledger| match ledger.months() {
        Err(error) => error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Missing>())
            .map(|Missing(months)| months.clone())
            .ok_or_else(not_missing),
        Ok(_) => Err(not_missing()),
    };
    if let Err(not) = gone_of(&ledger) {
        lock(&RESTART_READS).remove(&ledger.dir);
        return Err(not);
    }
    // What the person says they saw is a count, the pairs and the ids, not a yes: `true` does not say what it was.
    if !matches!(body["accept_open"], Value::Null | Value::Object(_)) {
        return Err(invalid(
            "accept_open は、見せた建玉と注文の件数・ペア・識別（positions, orders, pairs, ids）を添えます",
        ));
    }
    let holds = broker_holds(venue, account)?;
    // Orders on their way to the broker are not seen by a read: a restart goes through only some time after a read of the broker
    // went through after the stop (the first one is kept, the time counts from it).
    let first = *lock(&RESTART_READS)
        .entry(ledger.dir.clone())
        .or_insert(now);
    let ready_in_ms = (first + RESTART_AFTER_READ_MS - now).max(0);
    let shown = |code: &str, message: &str| {
        Response::json(
            409,
            &json!({"error": {"code": code, "message": message},
                "positions": holds.positions, "orders": holds.orders, "pairs": holds.pairs,
                "ids": holds.ids, "guards": holds.guards, "ready_in_ms": ready_in_ms}),
        )
    };
    // Held, and what the person accepted is not what is held now (nothing accepted, or something more, less or other since they
    // looked, the wait of the 30 seconds included): said again, with what is held now.
    if holds.positions + holds.orders > 0 && !accepted(&body["accept_open"], &holds) {
        return Err(shown(
            "FX_LEDGER_BROKER_HOLDS",
            "取引先に建玉または未約定の注文が残っています。作り直すと、これらは QuantsDig の管理から外れ、全自動は新しく注文を出す事があります。見せた件数と今の件数が同じ事を確かめた上で、accept_open にその件数を添えて、もう一度押してください。建玉に付いた損切り・利確（IFD・IFDOCO の脚）は「未約定の注文」の数に入れていません（guards に別に数えます。読めない取引先もあります）。付け直す前に、取引先の画面で確かめてください",
        ));
    }
    if ready_in_ms > 0 {
        return Err(shown(
            "FX_LEDGER_RESTART_WAIT",
            "取引先の建玉と注文を読みました。送ったばかりの注文が取引先に届くのを待つため、しばらくしてからもう一度押してください",
        ));
    }
    let (positions, orders) = (holds.positions, holds.orders);
    let _work = lock(&WORK);
    let gone = gone_of(&ledger)?;
    let files = existing_months(&ledger.dir);
    let _marks = lock(&MARKS);
    match mark_state(&ledger.dir).map_err(not_written)? {
        Some(mark) => {
            if files.is_empty() {
                if let Some(path) = mark_of(&ledger.dir) {
                    std::fs::remove_file(path).map_err(not_written)?;
                }
            } else {
                // Only the months that are gone go out, and a month that was shorter than it was known to be is taken as it is now;
                // the other months stay as they were.
                let kept = Mark {
                    made_at: mark.made_at,
                    months: files
                        .iter()
                        .map(|(month, length)| {
                            let least = mark.months.get(month).copied().unwrap_or(0);
                            (month.clone(), least.min(*length))
                        })
                        .collect(),
                    pending: BTreeSet::new(),
                    legacy: false,
                };
                put_mark(&ledger.dir, &kept).map_err(not_written)?;
            }
        }
        None => return Err(not_missing()),
    }
    forget(&ledger.dir);
    // The person has looked at what the broker holds, and said it (or it holds nothing): the ledgers are not compared again.
    behind::reviewed(&ledger);
    lock(&RESTART_READS).remove(&ledger.dir);
    log(
        json!({"event": "fx_ledger_restarted", "kind": body["kind"], "at": now,
        "missing_months": gone, "positions": positions, "orders": orders,
        "accept_open": body["accept_open"].is_object()}),
    );
    wake();
    Ok(Response::json(
        200,
        &json!({"account": account.account_id, "kind": body["kind"], "restarted": true,
            "missing_months": gone, "broker": {"positions": positions, "orders": orders},
            "checked": "NOW_AT_BROKER_ONLY"}),
    ))
}

/// The months of the ledger in `dir` that have a file, and how long each file is.
fn existing_months(dir: &Path) -> BTreeMap<String, u64> {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return BTreeMap::new();
    };
    listing
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "ndjson"))
        .filter_map(|path| {
            let month = path.file_stem()?.to_str()?.to_owned();
            let meta = std::fs::metadata(&path)
                .ok()
                .filter(std::fs::Metadata::is_file)?;
            Some((month, meta.len()))
        })
        .collect()
}

/// A data root whose orders a worker looks at, the hub its accounts' providers are reached
/// by, and how a person is told of a plan that stopped.
pub(crate) type Looked<'a> = (
    &'a Path,
    &'a crate::provider_hub::Hub,
    &'a dyn Fn(&str, &str),
);

/// One look of the worker: the next steps of the plans not through, of every account that has
/// a ledger, of each data root of the Service (its own first, then the made-up pair's
/// place). The worker sleeps only when none of them has a plan left open.
pub(crate) fn look(desks: &[Looked<'_>], live: &crate::fx_live::FxLive) {
    // The guards' terms are the real accounts': those of the Service's own data root.
    if let Some((data_root, hub, tell)) = desks.first() {
        guard_terms(data_root, hub, live, tell);
    }
    if !RUNNING.load(Ordering::SeqCst) {
        // No plan is open, so nothing reads the ledgers: that one of them cannot be read is found by a light look now and then.
        if probe_ledgers(desks) {
            wake();
        }
        return;
    }
    let wakes = WAKES.load(Ordering::SeqCst);
    let mut still = false;
    for (data_root, hub, tell) in desks {
        still |= look_at(data_root, hub, live, tell);
    }
    // A press (or a plan found open again) since this look began keeps the worker looking:
    // its plan was not in what the look read.
    if !still {
        let _work = lock(&WORK);
        if WAKES.load(Ordering::SeqCst) == wakes {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
}

/// How often the ledgers are read while the worker has nothing to look at (no plan open), so that one that cannot be read is
/// found, and is told of after [`LEDGER_UNREAD_TELLS_MS`] as when a plan is open.
const LEDGER_PROBE_EVERY_MS: i64 = 30_000;

/// When the ledgers are next read by [`probe_ledgers`] (UTC ms).
static LEDGER_PROBE_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// A light look, at most every [`LEDGER_PROBE_EVERY_MS`], at the ledgers of the accounts that have one while no plan is open (the
/// ledgers are not read through, and not whatever their size: [`Ledger::readable`]): it
/// says of each what a look of the worker says ([`ledger_look`]: the state, and the notice once after two minutes). Whether any
/// is unreadable for now (so that the worker goes on looking at each second, as it does with a plan open).
fn probe_ledgers(desks: &[Looked<'_>]) -> bool {
    let now = crate::clock::now_millis() as i64;
    if now < LEDGER_PROBE_AT.load(Ordering::SeqCst) {
        return false;
    }
    LEDGER_PROBE_AT.store(now + LEDGER_PROBE_EVERY_MS, Ordering::SeqCst);
    let mut open = false;
    for (data_root, _, tell) in desks {
        let Ok(accounts) = qrp_strategy::live::AccountStore::new(data_root).list() else {
            continue;
        };
        for account in accounts {
            let qrp_strategy::live::Account::Bound(account) = account else {
                continue;
            };
            open |= probe_account(data_root, &account, now, *tell, &|line| {
                crate::fx_view::fx_log(data_root, line)
            });
        }
    }
    open
}

/// One account of [`probe_ledgers`]: the manual ledger is read (an account with no ledger and no mark has nothing to read).
fn probe_account(
    data_root: &Path,
    account: &BoundAccount,
    now: i64,
    tell: &dyn Fn(&str, &str),
    write: &dyn Fn(Value),
) -> bool {
    let ledger = Ledger::new(data_root, &account.account_id);
    if !ledger.dir.is_dir() && !made(&ledger.dir).unwrap_or(true) {
        return false;
    }
    Found::start();
    let read = ledger.readable();
    let key = format!("manual/{}/{}", data_root.display(), account.account_id);
    let (lines, open) = ledger_look(&key, Found::of(&read, &ledger.dir), now);
    for line in lines {
        if line["event"] == "fx_ledger_unreadable_long" {
            tell(auto::LEDGER_UNREAD_SUBJECT, auto::LEDGER_UNREAD_TEXT);
        }
        if line["event"] == "fx_ledger_missing_long" {
            tell(auto::LEDGER_MISSING_SUBJECT, auto::LEDGER_MISSING_TEXT);
        }
        if line["event"] == "fx_ledger_damaged_long" {
            tell(auto::LEDGER_DAMAGED_SUBJECT, auto::LEDGER_DAMAGED_TEXT);
        }
        write(line);
    }
    open
}

/// For the tests: the manual worker is put to sleep (no plan open, the light look due at once), whether it is awake, and the state
/// of the ledgers of an account as the list answers.
#[cfg(test)]
pub(crate) fn sleep_for_test() {
    RUNNING.store(false, Ordering::SeqCst);
    LEDGER_PROBE_AT.store(0, Ordering::SeqCst);
    GUARD_LOOK_AT.store(i64::MAX, Ordering::SeqCst);
}

/// The worker's state as a start leaves it (awake, the guards' terms due).
#[cfg(test)]
pub(crate) fn reset_look_for_test() {
    RUNNING.store(true, Ordering::SeqCst);
    GUARD_LOOK_AT.store(0, Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn awake_for_test() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

#[cfg(test)]
pub(crate) fn ledger_states_for_test(data_root: &Path, account: &str) -> Value {
    let Ok(account) = crate::accounts::bound(data_root, account) else {
        panic!("no such account")
    };
    serde_json::from_slice(&ledger_states(data_root, &account).body).unwrap()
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
        // A ledger that was made and is gone is looked at too (its mark is there): the look says it cannot be read.
        let dir = Ledger::new(data_root, &account.account_id).dir.clone();
        let venue = HubVenue {
            hub,
            live,
            provider: &account.provider,
            data_root,
        };
        let now = crate::clock::now_millis() as i64;
        // The fills are read now, not at the first order (a provider may take some seconds for them): of every account of a
        // provider with currency pairs, with a ledger or without.
        behind::read_ahead(
            &Ledger::new(data_root, &account.account_id),
            &account,
            &venue,
            now,
            &|line| crate::fx_view::fx_log(data_root, line),
        );
        if !dir.is_dir() && !made(&dir).unwrap_or(true) {
            continue;
        }
        still |= guarded_look(
            &format!("manual/{}/{}", data_root.display(), account.account_id),
            tell,
            &|line| crate::fx_view::fx_log(data_root, line),
            || {
                look_account(data_root, &account, &venue, now, tell, &|line| {
                    crate::fx_view::fx_log(data_root, line)
                })
            },
        );
    }
    still
}

/// How long a look at one account may go on panicking before the person is told.
const LOOK_PANIC_TELLS_MS: i64 = 120_000;

/// Each account (by its key) whose look panics at every look: since when, how many looks, and whether the person was told.
static LOOK_PANICS: Mutex<BTreeMap<String, (i64, u64, bool)>> = Mutex::new(BTreeMap::new());

const LOOK_PANIC_SUBJECT: &str = "QuantsDig 為替の注文の見回りが、ある口座で失敗し続けています";
const LOOK_PANIC_TEXT: &str = "為替の注文の見回りが、ある口座で続けて失敗しています（QuantsDig の中のエラー）。その口座の建玉の管理（損切りの付け直し・決済など）が動いていないかもしれません。取引先に置いた損切り・利確の注文は、そのまま残っています。取引先の画面で、建玉と注文を確かめてください。";

/// The look at one account, so that a panic in it does not keep the looks at the accounts after it (the look goes through every
/// account in turn) from being made: the look is made again at the next, counted, and written to the log (the first time and then
/// every hundredth), and the person is told once when every look of it has panicked for [`LOOK_PANIC_TELLS_MS`]. No account, path
/// or word of the panic is in the line or the text. Whether it is to be looked at again.
pub(crate) fn guarded_look(
    key: &str,
    tell: &dyn Fn(&str, &str),
    write: &dyn Fn(Value),
    look: impl FnOnce() -> bool,
) -> bool {
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(look));
    let mut all = lock(&LOOK_PANICS);
    match panicked {
        Ok(again) => {
            if !all.is_empty() && all.remove(key).is_some() {
                write(json!({"event": "fx_look_panicked", "state": "end"}));
            }
            again
        }
        Err(_) => {
            let now = crate::clock::now_millis() as i64;
            let one = all.entry(key.to_owned()).or_insert((now, 0, false));
            one.1 += 1;
            if one.1 % 100 == 1 {
                write(json!({"event": "fx_look_panicked", "state": "begin", "looks": one.1}));
            }
            if !one.2 && now - one.0 >= LOOK_PANIC_TELLS_MS {
                one.2 = true;
                write(json!({"event": "fx_look_panicked_long"}));
                tell(LOOK_PANIC_SUBJECT, LOOK_PANIC_TEXT);
            }
            true
        }
    }
}

/// The look at one account: its plans are taken on, a look that failed is made again, and the person is told of a plan that
/// stopped and (once) of a ledger that has not been readable for minutes. Whether it is to be looked at again.
fn look_account(
    data_root: &Path,
    account: &BoundAccount,
    venue: &dyn Venue,
    now: i64,
    tell: &dyn Fn(&str, &str),
    write: &dyn Fn(Value),
) -> bool {
    let stopped = std::cell::Cell::new(false);
    let log = |line: Value| {
        stopped.set(stopped.get() || line["event"] == "fx_plan_stopped");
        write(line);
    };
    // A look that failed (the ledger not written or not read, the provider not reached) is made again.
    Found::start();
    let looked = tick(data_root, account, venue, now, &log);
    let key = format!("manual/{}/{}", data_root.display(), account.account_id);
    let dir = Ledger::new(data_root, &account.account_id).dir.clone();
    let (lines, open) = ledger_look(&key, Found::of(&looked, &dir), now);
    for line in lines {
        if line["event"] == "fx_ledger_unreadable_long" {
            tell(auto::LEDGER_UNREAD_SUBJECT, auto::LEDGER_UNREAD_TEXT);
        }
        if line["event"] == "fx_ledger_missing_long" {
            tell(auto::LEDGER_MISSING_SUBJECT, auto::LEDGER_MISSING_TEXT);
        }
        if line["event"] == "fx_ledger_damaged_long" {
            tell(auto::LEDGER_DAMAGED_SUBJECT, auto::LEDGER_DAMAGED_TEXT);
        }
        log(line);
    }
    // Once for a plan: its stop is written in the ledger, and a stopped plan is not
    // looked at again. No pair, price or size goes out with it.
    if stopped.get() {
        tell(STOPPED_SUBJECT, STOPPED_TEXT);
    }
    // While the time the ledger could not be read is open, the looks go on: its end is said by a look.
    looked.unwrap_or(true) || open
}

/// When the guards' terms are next looked at (UTC ms), and what the person was told since the
/// Service started (account, position and stage; emptied when it has grown past any use).
static GUARD_LOOK_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static GUARD_TOLD: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());
const GUARD_LOOK_EVERY_MS: i64 = 3_600_000;
const GUARD_TOLD_MOST: usize = 4_096;

const GUARD_SUBJECT: &str = "QuantsDig 為替の建玉の損切りを確かめてください";
const GUARD_SOON_TEXT: &str = "為替の建玉に、損切り・利確の注文が会社の期限でまもなく取り消されるものがあります。QuantsDig を動かしている機械の画面で建玉を確かめ、期限の前に付け直してください。";
const GUARD_EXPIRED_TEXT: &str = "為替の建玉に、損切り・利確の注文が会社の期限で取り消されたものがあります。いま損切りがありません。QuantsDig を動かしている機械の画面で建玉を確かめてください。";

/// The stages of `rows` (the positions of [`held`]) not told yet: each position's is told
/// once a stage, and marked in `told`.
fn guard_news(
    account: &str,
    rows: &[Value],
    told: &mut std::collections::BTreeSet<String>,
) -> Vec<String> {
    if told.len() > GUARD_TOLD_MOST {
        told.clear();
    }
    rows.iter()
        .filter_map(|row| {
            let stage = row["guard_term"].as_str()?;
            told.insert(format!("{account}/{}/{stage}", row["position"].as_str()?))
                .then(|| stage.to_owned())
        })
        .collect()
}

/// Once an hour, with nobody at the screen: reads the positions of every account that has a
/// ledger and tells the person of a guard whose term at the broker is near or past. It only
/// reads (the positions, the resting orders' records); nothing is ordered, and what is told
/// has no pair, price or size.
fn guard_terms(
    data_root: &Path,
    hub: &crate::provider_hub::Hub,
    live: &crate::fx_live::FxLive,
    tell: &dyn Fn(&str, &str),
) {
    let now = crate::clock::now_millis() as i64;
    if now < GUARD_LOOK_AT.load(Ordering::SeqCst) {
        return;
    }
    GUARD_LOOK_AT.store(now + GUARD_LOOK_EVERY_MS, Ordering::SeqCst);
    let Ok(accounts) = qrp_strategy::live::AccountStore::new(data_root).list() else {
        return;
    };
    for account in accounts {
        let qrp_strategy::live::Account::Bound(account) = account else {
            continue;
        };
        if !Ledger::new(data_root, &account.account_id).dir.is_dir() {
            continue;
        }
        let venue = HubVenue {
            hub,
            live,
            provider: &account.provider,
            data_root,
        };
        // A provider not reached now is asked again in an hour.
        let Ok(answer) = held(data_root, &account, &venue, now) else {
            continue;
        };
        let Ok(answer) = serde_json::from_slice::<Value>(&answer.body) else {
            continue;
        };
        let rows = answer["positions"].as_array().cloned().unwrap_or_default();
        let news = guard_news(&account.account_id, &rows, &mut lock(&GUARD_TOLD));
        if news.iter().any(|stage| stage == "EXPIRED") {
            tell(GUARD_SUBJECT, GUARD_EXPIRED_TEXT);
        }
        if news.iter().any(|stage| stage != "EXPIRED") {
            tell(GUARD_SUBJECT, GUARD_SOON_TEXT);
        }
        for stage in news {
            crate::fx_view::fx_log(
                data_root,
                json!({"event": "fx_guard_term", "account": account.account_id, "stage": stage}),
            );
        }
    }
}

#[path = "fx_auto.rs"]
pub(crate) mod auto;

#[path = "fx_book.rs"]
mod book;

#[path = "fx_orders_behind.rs"]
pub(crate) mod behind;

#[path = "fx_orders_held.rs"]
mod held;

#[cfg(test)]
#[path = "fx_orders_tests.rs"]
mod tests;
