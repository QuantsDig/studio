//! The orders sent for the signals of a marked binding, against the broker in memory. Every
//! rate here is made up; no order leaves the test.

use super::super::auto::{
    Auto, STOPPED_AUTO_SUBJECT, STOPPED_AUTO_TEXT, Signal, UNREAD_AUTO_SUBJECT, UNREAD_AUTO_TEXT,
    UNSETTLED_AUTO_SUBJECT, UNSETTLED_AUTO_TEXT, awake, called, ledger, look, nudge, tick, told_of,
};
use super::*;

const BAR: i64 = 900_000;

#[test]
fn an_entry_handed_over_whose_result_the_ledger_could_not_take_says_so() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.bind(Some(&mark()));
    m.record.set(Some((true, T0)));
    m.desk.fake.fail_writes_after_place.set(Some((0, 99)));
    let answer = called(
        m.desk.dir.path(),
        &m.desk.account,
        &m.desk.fake,
        &mark(),
        &signal(true, T0),
        &|_, _| m.record.get(),
        &|line| m.log.borrow_mut().push(line),
    );
    crate::fx_orders::FAIL_WRITES.with(|f| f.set((0, 0)));
    let Err(response) = answer else {
        panic!("the call did not fail")
    };
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(body["error"]["code"], "FX_ORDER_SENT_UNRECORDED", "{body}");
    assert_eq!(body["error"]["words_code"], "SENT_NOT_WRITTEN", "{body}");
    assert_eq!(m.desk.fake.placed().len(), 1);
}

/// How many new orders the broker has been handed.
fn new_orders(m: &Marked) -> usize {
    m.desk
        .fake
        .placed()
        .iter()
        .filter(|order| order["position_effect"] == "OPEN")
        .count()
}

#[test]
fn an_entry_whose_result_the_ledger_could_not_take_is_not_sent_again() {
    let _one = super::super::auto::one_worker();
    // The lines of the ledger that go through after the broker took the entry (none, the result only, and so on); then every line
    // fails, until the disk is there again or for good.
    for through in 0..=3u32 {
        for recovers in [true, false] {
            let m = Marked::new();
            m.bind(Some(&mark()));
            m.record.set(Some((true, T0)));
            m.desk.fake.fail_writes_after_place.set(Some((through, 99)));
            let signal = signal(true, T0);
            let call = |signal: &Signal| {
                called(
                    m.desk.dir.path(),
                    &m.desk.account,
                    &m.desk.fake,
                    &mark(),
                    signal,
                    &|_, _| m.record.get(),
                    &|line| m.log.borrow_mut().push(line),
                )
            };
            let label = format!("through={through} recovers={recovers}");
            // The first call fails while the ledger cannot take a line that follows the order; after the entry it writes three lines
            // (the result of the order, its fill, and the times noted on the step), so a ledger that takes three has nothing left to
            // fail at.
            let first = call(&signal);
            assert_eq!(first.is_err(), through < 3, "{label}");
            assert_eq!(new_orders(&m), 1, "{label}");
            if recovers {
                crate::fx_orders::FAIL_WRITES.with(|f| f.set((0, 0)));
            }
            for look in 0..6 {
                m.desk.later(30_000);
                let _ = tick(
                    m.desk.dir.path(),
                    &m.desk.account,
                    &m.desk.fake,
                    &|_, _| m.record.get(),
                    &|line| m.log.borrow_mut().push(line),
                );
                if look == 1 {
                    // The worker and a restart look at the same signal again.
                    let _ = call(&signal);
                }
            }
            // The next bar's signal, with the ledger written or not.
            m.desk.later(60_000);
            let _ = call(&super::super::auto::Signal {
                decided: T0 + BAR,
                ..signal.clone()
            });
            assert_eq!(new_orders(&m), 1, "after the looks: {label}");
            crate::fx_orders::FAIL_WRITES.with(|f| f.set((0, 0)));
        }
    }
}

/// An automatic entry of which only the signal and the plan were written (the line that says it is sent could not be): nothing was
/// handed over, and the answer to the call says so. Unlike an order pressed by hand (whose "not sent" answer reaches a person who may
/// press again), this call is answered to the program that asked, and the entry of a valid signal is the same one whatever looks: the
/// key of the signal is the same, so the look that comes after a restart within two minutes sends it once, a call of the same signal
/// again sends nothing more, and after two minutes it is not sent at all.
#[test]
fn an_entry_with_only_its_signal_and_plan_written_is_sent_once_by_a_look_after_a_restart_and_not_after_two_minutes()
 {
    let _one = super::super::auto::one_worker();
    for (after_ms, sent) in [
        (5_000, 1),
        (PLAN_MOST_MS - 1_000, 1),
        (PLAN_MOST_MS + 1_000, 0),
    ] {
        let m = Marked::new();
        m.bind(Some(&mark()));
        m.record.set(Some((true, T0)));
        let signal = signal(true, T0);
        let call = || {
            called(
                m.desk.dir.path(),
                &m.desk.account,
                &m.desk.fake,
                &mark(),
                &signal,
                &|_, _| m.record.get(),
                &|line| m.log.borrow_mut().push(line),
            )
        };
        // The signal and the plan go through; the line that says the entry is sent does not.
        crate::fx_orders::FAIL_WRITES.with(|f| f.set((2, 99)));
        assert!(call().is_err(), "after {after_ms}");
        crate::fx_orders::FAIL_WRITES.with(|f| f.set((0, 0)));
        assert_eq!(
            new_orders(&m),
            0,
            "nothing was handed over: after {after_ms}"
        );
        assert_eq!(m.lines("signal").len(), 1);
        assert_eq!(m.lines("plan").len(), 1);
        // The Service is started again and looks.
        super::super::auto::restarted();
        m.desk.later(after_ms);
        let _ = tick(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        );
        assert_eq!(new_orders(&m), sent, "after {after_ms}");
        // The same signal again (the worker and the caller look): never a second one.
        let _ = call();
        assert_eq!(new_orders(&m), sent, "called again after {after_ms}");
    }
}

fn mark() -> Auto {
    Auto {
        account: "a9".to_owned(),
        size: "100".to_owned(),
        cross_pips: "0.3".to_owned(),
        spread_pips_most: None,
        rate_age_ms_most: None,
        enter_within_s: None,
        guard_stop_pips: None,
        origin: None,
        marked_at: T0,
    }
}

fn signal(entry: bool, decided: i64) -> Signal {
    Signal {
        pair: "USD_JPY".to_owned(),
        strategy: ("s47".to_owned(), 4),
        entry,
        side: "long".to_owned(),
        decided,
        bar_ms: BAR,
        stop: entry.then_some(0.002),
        take: entry.then_some(0.004),
        waiting: entry,
        qty: None,
        reason: None,
    }
}

/// A desk whose signals are ordered for: the record of the Strategy's calls (its last call)
/// and the lines of the currency log.
struct Marked {
    desk: Desk,
    record: Cell<Option<(bool, i64)>>,
    log: RefCell<Vec<Value>>,
}

impl Marked {
    /// A Service that has just started: nothing of the ledgers is compared with the broker yet.
    fn unreviewed() -> Marked {
        Marked {
            desk: Desk::unreviewed(),
            record: Cell::new(None),
            log: RefCell::default(),
        }
    }

    fn new() -> Marked {
        Marked {
            desk: Desk::new(),
            record: Cell::new(None),
            log: RefCell::default(),
        }
    }

    /// The binding of the Strategy as the bindings' file has it, with the mark or without.
    fn bind(&self, auto: Option<&Auto>) {
        let binding = crate::fx_watch::Binding {
            strategy: crate::fx_watch::Named {
                id: "s47".to_owned(),
                version: 4,
            },
            signal: true,
            since: Some(T0),
            changed: T0,
            auto: auto.cloned(),
        };
        let pairs = [("USD_JPY".to_owned(), vec![binding])].into();
        crate::fx_watch::set_watch(self.desk.dir.path(), &crate::fx_watch::Watch { pairs });
    }

    /// A call is written down (it is then the last of the record) and handed over.
    fn call(&self, auto: &Auto, signal: &Signal) {
        self.bind(Some(auto));
        self.record.set(Some((signal.entry, signal.decided)));
        called(
            self.desk.dir.path(),
            &self.desk.account,
            &self.desk.fake,
            auto,
            signal,
            &|_, _| self.record.get(),
            &|line| self.log.borrow_mut().push(line),
        )
        .unwrap_or_else(|_| panic!("the call failed"));
    }

    /// A lot added or a part closed is written down: the record's last call is still the
    /// trade's entry (or the close that ended the last), and the call is handed over.
    fn lot(&self, auto: &Auto, signal: &Signal) {
        self.bind(Some(auto));
        called(
            self.desk.dir.path(),
            &self.desk.account,
            &self.desk.fake,
            auto,
            signal,
            &|_, _| self.record.get(),
            &|line| self.log.borrow_mut().push(line),
        )
        .unwrap_or_else(|_| panic!("the call failed"));
    }

    fn look(&self) -> bool {
        tick(
            self.desk.dir.path(),
            &self.desk.account,
            &self.desk.fake,
            &|_, _| self.record.get(),
            &|line| self.log.borrow_mut().push(line),
        )
        .unwrap_or_else(|_| panic!("the look failed"))
    }

    /// A look that could not be made (the ledger cannot be read).
    fn look_fails(&self) -> bool {
        tick(
            self.desk.dir.path(),
            &self.desk.account,
            &self.desk.fake,
            &|_, _| self.record.get(),
            &|line| self.log.borrow_mut().push(line),
        )
        .is_err()
    }

    fn lines(&self, kind: &str) -> Vec<Value> {
        ledger(self.desk.dir.path(), "a9")
            .lines()
            .ok()
            .unwrap()
            .iter()
            .filter(|l| l["kind"] == kind)
            .cloned()
            .collect()
    }

    fn events(&self, event: &str) -> usize {
        self.log
            .borrow()
            .iter()
            .filter(|l| l["event"] == event)
            .count()
    }

    fn methods(&self, method: &str) -> usize {
        self.desk
            .fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }
}

/// What is made from the rules is fitted to the grid of a tenth of a pip toward the entry price, never to the
/// nearer, and every number of it is in the ledger: the rules' (the signal's line) and the one sent (the plan's step).
#[test]
fn the_levels_of_the_rules_are_fitted_toward_the_entry_price_and_traced_from_the_signal() {
    let _one = super::super::auto::one_worker();
    // A sell: the limit 0.3 pips under the bid (149.9996, finer than the grid), the stop above and the take below.
    let m = Marked::new();
    let now = m.desk.fake.now.get();
    m.desk.fake.rate("USD_JPY", "149.9996", "150.0016", now);
    let short = Signal {
        side: "short".to_owned(),
        ..signal(true, T0)
    };
    m.call(&mark(), &short);
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "LIMIT", "price": "149.997"})
    );
    // 150.296994 and 149.397012 would be 150.297 and 149.397 by the nearer; both are fitted toward 149.997.
    assert_eq!(placed[0]["protect"]["stop_price"], "150.296");
    assert_eq!(placed[0]["protect"]["limit_price"], "149.398");
    // The ledger: the plan's auto names the signal, whose line has the rules' own numbers; the plan's step the
    // numbers sent.
    let plan = m.lines("plan")[0].clone();
    let signal_line = m
        .lines("signal")
        .into_iter()
        .find(|l| l["id"] == plan["auto"]["signal"])
        .expect("the signal of the plan");
    assert_eq!(
        (
            &signal_line["stop"],
            &signal_line["take"],
            &signal_line["cross_pips"]
        ),
        (&json!(0.002), &json!(0.004), &json!("0.3"))
    );
    assert!(signal_line["guard_stop_pips"].is_null());
    assert_eq!(plan["steps"][0]["price"], "149.997");
    assert_eq!(plan["steps"][0]["stop_price"], "150.296");
    assert_eq!(plan["steps"][0]["take_price"], "149.398");
    // A buy: the limit is fitted down (the most it pays), the levels toward it.
    let m = Marked::new();
    let now = m.desk.fake.now.get();
    m.desk.fake.rate("USD_JPY", "149.9996", "150.0046", now);
    m.call(&mark(), &signal(true, T0));
    let placed = m.desk.fake.placed();
    // 150.0046 + 0.003 = 150.0076: not 150.008 (the nearer), the limit never pays more than the distance asked.
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "LIMIT", "price": "150.007"})
    );
    assert_eq!(placed[0]["protect"]["stop_price"], "149.707");
}

#[test]
fn a_mark_kept_with_a_distance_off_the_grid_sends_nothing() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let off = Auto {
        cross_pips: "0.25".to_owned(),
        ..mark()
    };
    m.call(&off, &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "PRICE_STEP");
    let m = Marked::new();
    let off = Auto {
        guard_stop_pips: Some("12.25".to_owned()),
        ..mark()
    };
    m.call(&off, &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "PRICE_STEP");
}

#[test]
fn an_entry_is_one_limit_across_the_rate_with_the_stop_and_the_take_of_its_rules() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 1, "{placed:?}");
    // A buy 0.3 pips above the ASK (150.004); the levels by the rules' distances from it.
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "LIMIT", "price": "150.007"})
    );
    assert_eq!(placed[0]["protect"]["kind"], "OCO");
    assert_eq!(placed[0]["protect"]["stop_price"], "149.707");
    assert_eq!(placed[0]["protect"]["limit_price"], "150.607");
    assert_eq!(
        (placed[0]["side"].clone(), placed[0]["quantity"].clone()),
        (json!("BUY"), json!("100"))
    );
    // Its own order: the `client_id` begins `a`, and the ledger of the orders pressed for by
    // hand is not written.
    assert!(placed[0]["client_id"].as_str().unwrap().starts_with('a'));
    assert!(m.desk.ledger().is_empty());
    // The signal is in the ledger before its plan, with what the Service held when it sent.
    let plan = &m.lines("plan")[0];
    assert_eq!(m.lines("signal").len(), 1);
    assert_eq!(plan["auto"]["role"], "entry");
    assert_eq!(plan["auto"]["strategy"], json!({"id": "s47", "version": 4}));
    assert_eq!(plan["at_send"]["spread_pips"], "0.4");
    assert_eq!(plan["at_send"]["rate_age_ms"], 0);
    // The same call again (the worker and a restart both look): nothing more is sent.
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert_eq!(m.lines("signal").len(), 1);
    // No price in the currency log.
    let log = json!(*m.log.borrow()).to_string();
    assert!(!log.contains("150.") && !log.contains("149."), "{log}");
    assert_eq!(m.events("fx_auto_plan"), 1);
}

#[test]
fn an_exit_takes_the_resting_stop_off_and_closes_only_the_position_of_its_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    // A position opened by hand, of the same pair and side: not QRP's signals' to touch.
    m.desk
        .fake
        .holds("hand", "USD_JPY", "BUY", "100", "149.900");
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.positions.borrow().len(), 2);
    assert!(m.look(), "a position is held");
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    // The stop that rested with the entry is taken off, then the position is closed.
    assert_eq!(m.methods("orders.cancel"), 1);
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert_eq!(placed[1]["order_type"]["kind"], "MARKET");
    assert_eq!(placed[1]["position_effect"], "CLOSE");
    assert_eq!(placed[1]["close"]["positions"][0]["id"], "p0");
    let left = m.desk.fake.positions.borrow().clone();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["position_id"], "hand");
    // Nothing is open any more, and a look sends nothing.
    assert!(!m.look());
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert_eq!(m.events("fx_auto_exit_failed"), 0);
    // The two fills are in the currency log with the rates they are measured against: the
    // one held when the order was sent and, for the entry, the one held when the signal was
    // written down (their times, and the pips; no price).
    let log = m.log.borrow().clone();
    let fills: Vec<&Value> = log.iter().filter(|l| l["event"] == "fx_order").collect();
    assert_eq!(fills.len(), 2, "{log:?}");
    let (entry, exit) = (fills[0], fills[1]);
    assert_eq!(
        (&entry["origin"], &entry["strategy"], &entry["role"]),
        (&json!("auto"), &json!("s47"), &json!("entry"))
    );
    assert_eq!(entry["bar_decided"], T0);
    assert_eq!(entry["at_send"]["tick_received"], T0);
    assert_eq!(entry["at_send"]["tick_source_t"], T0 - 20);
    assert_eq!(entry["at_decided"]["tick_source_t"], T0 - 20);
    assert!(
        entry["at_decided"]["tick_to_fill_seen_ms"].is_i64(),
        "{entry}"
    );
    assert!(
        entry["slip_pips"].is_string() && entry["slip_decided_pips"].is_string(),
        "{entry}"
    );
    assert_eq!(m.lines("signal")[0]["quote_decided"]["source_t"], T0 - 20);
    assert_eq!(
        m.lines("plan")[0]["quote_decided"],
        m.lines("signal")[0]["quote_decided"]
    );
    // A close has its slip too (against the rate when it was sent), and no rate of a decision.
    assert_eq!(
        (&exit["position_effect"], &exit["role"]),
        (&json!("CLOSE"), &json!("exit"))
    );
    assert!(exit["slip_pips"].is_string(), "{exit}");
    assert_eq!(exit["at_decided"], Value::Null);
    assert_eq!(exit["slip_decided_pips"], Value::Null);
    let written = json!(log).to_string();
    assert!(
        !written.contains("150.") && !written.contains("149."),
        "{written}"
    );
}

#[test]
fn an_entry_waits_while_the_spread_is_wide_and_is_written_off_when_its_time_ends() {
    let _one = super::super::auto::one_worker();
    let narrow = Auto {
        spread_pips_most: Some("0.3".to_owned()),
        ..mark()
    };
    // 0.4 pips now: not sent, and not written off yet.
    let m = Marked::new();
    m.call(&narrow, &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    assert!(m.lines("skip").is_empty());
    assert!(m.look(), "the signal still waits");
    // The spread comes back within the bar: sent then, late by what it waited.
    m.desk.later(60_000);
    m.desk
        .fake
        .rate("USD_JPY", "150.000", "150.002", T0 + 60_000);
    m.look();
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert_eq!(m.lines("plan")[0]["at_send"]["late_ms"], 60_000);
    // It never comes back: written off once the bar after it has ended, with what it
    // waited for.
    let m = Marked::new();
    m.call(&narrow, &signal(true, T0));
    m.desk.later(BAR + 1);
    assert!(!m.look());
    assert!(m.desk.fake.placed().is_empty());
    let skips = m.lines("skip");
    assert_eq!(skips.len(), 1);
    assert_eq!(skips[0]["reason"], "SPREAD_WIDE");
    assert_eq!(skips[0]["at_send"]["spread_pips"], "0.4");
}

#[test]
fn an_entry_that_waited_is_not_sent_once_its_mark_is_off_or_on_another_account() {
    let _one = super::super::auto::one_worker();
    let narrow = Auto {
        spread_pips_most: Some("0.3".to_owned()),
        ..mark()
    };
    for now in [
        None,
        Some(Auto {
            account: "a8".to_owned(),
            ..narrow.clone()
        }),
    ] {
        let m = Marked::new();
        m.call(&narrow, &signal(true, T0));
        assert!(m.lines("skip").is_empty(), "it waits");
        m.bind(now.as_ref());
        // The spread comes back within the bar, after the mark went.
        m.desk.later(60_000);
        m.desk
            .fake
            .rate("USD_JPY", "150.000", "150.002", T0 + 60_000);
        assert!(!m.look());
        assert!(m.desk.fake.placed().is_empty());
        assert_eq!(m.lines("skip")[0]["reason"], "UNMARKED");
    }
}

#[test]
fn an_entry_whose_stop_the_rate_has_reached_or_whose_take_is_its_limit_is_not_sent() {
    let _one = super::super::auto::one_worker();
    // The limit is 150.007 (ASK 150.004 + 0.3 pips) and the BID 150.000: a stop nearer the
    // limit than the spread and the crossing is at or above the BID.
    for (stop, take, reason) in [
        (Some(0.00004), Some(0.004), "STOP_TOO_CLOSE"),
        (Some(0.002), Some(0.000001), "TAKE_TOO_CLOSE"),
    ] {
        let m = Marked::new();
        let close = Signal {
            stop,
            take,
            ..signal(true, T0)
        };
        m.call(&mark(), &close);
        assert!(m.desk.fake.placed().is_empty());
        assert_eq!(m.lines("skip")[0]["reason"], reason);
        assert!(
            !super::super::auto::holds(m.desk.dir.path(), "USD_JPY", "s47")
                .ok()
                .unwrap()
        );
    }
    // One just beyond the BID is sent, and the binding then holds something.
    let m = Marked::new();
    let beyond = Signal {
        stop: Some(0.00006),
        ..signal(true, T0)
    };
    m.call(&mark(), &beyond);
    assert_eq!(m.desk.fake.placed()[0]["protect"]["stop_price"], "149.998");
    assert!(
        super::super::auto::holds(m.desk.dir.path(), "USD_JPY", "s47")
            .ok()
            .unwrap()
    );
    assert!(
        !super::super::auto::holds(m.desk.dir.path(), "EUR_USD", "s47")
            .ok()
            .unwrap()
    );
    // Closed by its exit: nothing is held any more.
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    assert!(
        !super::super::auto::holds(m.desk.dir.path(), "USD_JPY", "s47")
            .ok()
            .unwrap()
    );
}

#[test]
fn the_stop_of_the_mark_is_left_only_with_entries_whose_rules_give_none() {
    let _one = super::super::auto::one_worker();
    let guarded = Auto {
        guard_stop_pips: Some("20".to_owned()),
        ..mark()
    };
    // Rules with no stop and no take-profit: the limit goes with the mark's stop, 20 pips
    // below it (150.007), and the ledger says whose stop it is.
    let m = Marked::new();
    let bare = Signal {
        stop: None,
        take: None,
        ..signal(true, T0)
    };
    m.call(&guarded, &bare);
    let placed = m.desk.fake.placed();
    assert_eq!(
        placed[0]["protect"],
        json!({"kind": "STOP", "stop_price": "149.807"})
    );
    assert_eq!(m.lines("plan")[0]["steps"][0]["stop_from"], "GUARD");
    // Rules with a stop keep theirs.
    let m = Marked::new();
    m.call(&guarded, &signal(true, T0));
    assert_eq!(m.desk.fake.placed()[0]["protect"]["stop_price"], "149.707");
    assert!(m.lines("plan")[0]["steps"][0]["stop_from"].is_null());
    // No stop anywhere: the limit alone, as the rules say.
    let m = Marked::new();
    m.call(&mark(), &bare);
    assert!(m.desk.fake.placed()[0]["protect"].is_null());
    // One nearer than the spread and the crossing is not sent.
    let m = Marked::new();
    let near = Auto {
        guard_stop_pips: Some("0.5".to_owned()),
        ..mark()
    };
    m.call(&near, &bare);
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "STOP_TOO_CLOSE");
}

#[test]
fn a_position_opened_for_a_signal_is_shown_as_such_and_closed_by_hand_whole_only() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert!(m.look());
    // The screen's list says whose it is, with the stop its entry left.
    let held = m.desk.held();
    let row = &held["positions"][0];
    assert_eq!(row["origin"], "auto");
    assert_eq!(row["strategy"], json!({"id": "s47", "version": 4}));
    assert_eq!(row["protect"]["stop_price"], "149.707");
    let orders = m.desk.orders();
    assert_eq!(orders["outside"][0]["origin"], "auto");
    assert_eq!(orders["outside"][0]["strategy"]["id"], "s47");
    // A half, or a guard put by hand, is refused: the signals' ledger would not know of it.
    let close =
        |size: &str| json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": size});
    for asked in [
        close("50"),
        json!({"pair": "USD_JPY", "action": "protect", "position": "p0", "stop_pips": "30"}),
    ] {
        let (status, refused) = m.desk.arm(asked);
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("FX_AUTO_POSITION"))
        );
    }
    // Whole: the stop of the entry is taken off, then the position is closed.
    m.desk.later(1_000);
    let (status, plan) = m.desk.arm(close("100"));
    assert_eq!(status, 200, "{plan}");
    let kinds: Vec<&str> = plan["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["CANCEL", "MARKET"]);
    let (_, pressed) = m.desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert!(m.desk.fake.positions.borrow().is_empty());
    // The record moves on: the signals find the position gone and send nothing.
    let sent = m.desk.fake.placed().len();
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    assert_eq!(m.desk.fake.placed().len(), sent);
    assert_eq!(m.lines("gone").len(), 1);
    assert!(!m.look());
}

#[test]
fn an_account_that_does_not_hedge_sends_no_entry_against_one_of_another_strategy() {
    let _one = super::super::auto::one_worker();
    // Decided at the same bar (the record of this desk is one for both Strategies).
    let other = |side: &str| Signal {
        strategy: ("s46".to_owned(), 6),
        side: side.to_owned(),
        ..signal(true, T0)
    };
    // The other way of what s47 holds: not sent, and written off with the reason.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.call(&mark(), &other("short"));
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert_eq!(m.lines("skip")[0]["reason"], "HEDGE");
    // The same way is a second position of its own.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.call(&mark(), &other("long"));
    assert_eq!(m.desk.fake.placed().len(), 2);
    // An account that hedges sends both ways.
    let mut m = Marked::new();
    m.desk.account.hedging = true;
    m.call(&mark(), &signal(true, T0));
    m.call(&mark(), &other("short"));
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert!(m.lines("skip").is_empty());
}

#[test]
fn an_entry_while_a_position_is_held_or_seen_after_its_bar_is_written_off() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    // The record says a new entry while the first is held (it should not, one position a
    // Strategy): the position goes with the record that moved on, and no second is opened.
    m.desk.later(BAR);
    let late = Signal {
        waiting: false,
        stop: None,
        take: None,
        ..signal(true, T0 + BAR)
    };
    m.call(&mark(), &late);
    let skips = m.lines("skip");
    assert_eq!(skips.len(), 1, "{skips:?}");
    assert_eq!(skips[0]["reason"], "SEEN_LATE");
    let opened = m
        .desk
        .fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "OPEN")
        .count();
    assert_eq!(opened, 1);
}

#[test]
fn a_limit_that_rests_is_taken_off_when_its_time_ends_and_kept_when_it_was_filled() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "PENDING");
    // Within its time it rests.
    m.desk.later(6_000);
    assert!(m.look());
    assert_eq!(m.methods("orders.cancel"), 0);
    // The bar after it has ended: taken off, and nothing is open.
    m.desk.later(BAR);
    m.look();
    assert_eq!(m.methods("orders.cancel"), 1);
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "CANCELLED");
    assert!(!m.look());
    assert_eq!(m.methods("orders.cancel"), 1);

    // Filled at the broker while it rested: held with its stop, not taken off.
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(6_000);
    m.look();
    {
        let mut orders = m.desk.fake.orders.borrow_mut();
        orders[0]["state"] = json!("FILLED");
        orders[0]["filled_quantity"] = json!("100");
        orders[0]["x-legs"] = json!([{"role": "entry", "status": "EXECUTED"},
            {"role": "take_profit", "status": "ORDERED"},
            {"role": "stop_loss", "status": "ORDERED"}]);
        orders[0]["x-fills"] = json!([{"fill_id": "f9", "position_id": "p9",
            "client_id": orders[0]["client_id"], "price": "150.007", "quantity": "100"}]);
    }
    m.desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.007");
    m.desk.later(BAR);
    assert!(m.look(), "held");
    assert_eq!(m.methods("orders.cancel"), 0);
    // And its exit closes that position.
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
}

#[test]
fn what_was_open_when_the_service_stopped_is_taken_up_from_the_ledger_and_the_broker() {
    let _one = super::super::auto::one_worker();
    // The answer of the entry was lost (the Service stopped, say): nothing is kept in memory,
    // so the next look is the look after a start. It asks for the order and never sends again.
    let m = Marked::new();
    m.desk.fake.lose_answer.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.lines("plan")[0]["steps"][0]["state"], "PLANNED");
    m.desk.later(1_000);
    assert!(m.look());
    assert_eq!(m.desk.fake.placed().len(), 1, "never sent again");
    // Held: its exit, decided while nobody looked, closes it at the next look.
    m.desk.later(BAR);
    m.record.set(Some((false, T0 + BAR)));
    m.look();
    assert!(
        m.desk.fake.positions.borrow().is_empty(),
        "{:#?} {:#?}",
        ledger(m.desk.dir.path(), "a9").lines().ok().unwrap(),
        m.log.borrow()
    );
    assert!(!m.look());

    // An order whose record shows only long after: written off as not delivered, and taken
    // up as it stands when the record is there.
    let m = Marked::new();
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    m.desk.fake.orders.borrow_mut()[0]["x-hidden"] = Value::Null;
    m.desk.later(31_000);
    m.look();
    // The position the order opened after all is the binding's again: its exit closes it.
    m.record.set(Some((false, T0 + BAR)));
    m.desk.later(1_000);
    m.look();
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert_eq!(m.desk.fake.placed().len(), 2);
}

#[test]
fn a_position_the_broker_closed_is_not_closed_again() {
    let _one = super::super::auto::one_worker();
    // The stop left with the order was filled at the broker.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    {
        let mut orders = m.desk.fake.orders.borrow_mut();
        for leg in orders[0]["x-legs"].as_array_mut().unwrap() {
            if leg["role"] == "stop_loss" {
                leg["status"] = json!("EXECUTED");
            }
        }
    }
    m.desk.fake.positions.borrow_mut().clear();
    m.desk.later(31_000);
    assert!(!m.look(), "nothing is held any more");
    m.call(&mark(), &signal(false, T0 + BAR));
    assert_eq!(m.desk.fake.placed().len(), 1);

    // Closed at the broker by hand (no leg says so): found gone when the record moves on.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.positions.borrow_mut().clear();
    m.call(&mark(), &signal(false, T0 + BAR));
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert_eq!(m.lines("gone").len(), 1);
    assert_eq!(m.events("fx_auto_gone"), 1);
    assert!(!m.look());
}

#[test]
fn an_exit_that_does_not_close_is_said_and_tried_again_after_a_while() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.refuse_markets.set(1);
    m.desk.later(BAR);
    m.call(&mark(), &signal(false, T0 + BAR));
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    assert_eq!(m.events("fx_auto_exit_failed"), 1);
    // Not at once (the broker is not asked every second).
    m.desk.later(1_000);
    assert!(m.look());
    // The entry, the exit that was refused, and the stop that was taken off for it, put again (once).
    let plans = m.lines("plan");
    assert_eq!(plans.len(), 3, "{plans:?}");
    assert_eq!(plans[2]["action"], "protect", "{plans:?}");
    assert_eq!(plans[2]["at_send"]["why"], "CLOSE_REFUSED", "{plans:?}");
    assert_eq!(
        plans[2]["at_send"]["plan"], plans[1]["plan_id"],
        "{plans:?}"
    );
    assert_eq!(plans[2]["auto"]["role"], "protect", "{plans:?}");
    m.desk.later(10_000);
    m.look();
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert_eq!(m.events("fx_auto_exit_failed"), 1);
    assert!(!m.look());
    // The exit sent again took that stop off before it closed; nothing was put again for it (it was not refused).
    let protects = m
        .lines("plan")
        .into_iter()
        .filter(|p| p["action"] == "protect")
        .count();
    assert_eq!(protects, 1);
}

/// The stop taken off for an exit that the broker refused is put again once, whatever restarts: the ledger says it was done.
#[test]
fn the_stop_taken_off_for_a_refused_exit_is_put_again_once_across_a_restart() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.refuse_markets.set(1);
    m.desk.later(BAR);
    m.call(&mark(), &signal(false, T0 + BAR));
    let puts = |m: &Marked| {
        m.lines("plan")
            .into_iter()
            .filter(|p| p["at_send"]["why"] == "CLOSE_REFUSED")
            .count()
    };
    assert_eq!(puts(&m), 1);
    let sent = m.desk.fake.placed().len();
    for _ in 0..3 {
        m.restart();
        m.desk.later(1_000);
        m.look();
        assert_eq!(puts(&m), 1, "put again once for the close that was refused");
    }
    assert_eq!(
        m.desk.fake.placed().len(),
        sent,
        "nothing more is sent before the exit is tried again"
    );
    // The exit is tried again after a while and goes through; it takes the stop off, and nothing is put for it.
    m.desk.later(30_000);
    m.look();
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert_eq!(puts(&m), 1);
}

/// A stop the rate has passed is not put again for a refused exit (it would be taken at once): the exit plan is stopped with the
/// words, and the exit is tried again after a while as before.
#[test]
fn a_stop_the_rate_has_passed_is_not_put_again_for_a_refused_exit() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.refuse_markets.set(1);
    m.desk.later(BAR);
    m.desk
        .fake
        .rate("USD_JPY", "100.000", "100.004", m.desk.fake.now.get());
    m.call(&mark(), &signal(false, T0 + BAR));
    assert!(
        m.lines("plan")
            .iter()
            .all(|p| p["at_send"]["why"] != "CLOSE_REFUSED"),
        "nothing was put"
    );
    assert!(
        m.stops()
            .iter()
            .any(|s| s["code"] == "CLOSE_REFUSED_STOP_PAST"),
        "{:?}",
        m.stops()
    );
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    m.desk.later(30_000);
    m.look();
    assert!(
        m.desk.fake.positions.borrow().is_empty(),
        "the exit goes the next time"
    );
}

#[test]
fn rules_with_no_stop_send_the_limit_alone() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let bare = Signal {
        stop: None,
        take: None,
        side: "short".to_owned(),
        ..signal(true, T0)
    };
    m.call(&mark(), &bare);
    let placed = m.desk.fake.placed();
    // A sell 0.3 pips below the BID (150.000), and nothing with it.
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "LIMIT", "price": "149.997"})
    );
    assert!(placed[0]["protect"].is_null());
    assert_eq!(placed[0]["side"], "SELL");
}

#[test]
fn what_became_of_the_signals_is_counted_by_delay_hour_and_pair_beside_the_assumed_trade() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let root = m.desk.dir.path();
    // The record of calls the trial's rules leave: two trades that ended, one still held.
    let call = |entry: bool, decided: i64, price: f64| crate::fx_watch::Recorded {
        strategy: crate::fx_watch::Named {
            id: "s47".to_owned(),
            version: 4,
        },
        entry,
        side: "long".to_owned(),
        decided,
        filled: Some(decided),
        price: Some(price),
        reason: None,
        qty: None,
        recorded: decided,
    };
    crate::fx_watch::set_calls(
        root,
        "USD_JPY",
        "s47",
        vec![
            call(true, T0, 150.0),
            call(false, T0 + 2 * BAR, 150.1),
            call(true, T0 + 3 * BAR, 150.2),
            call(false, T0 + 4 * BAR, 150.15),
            call(true, T0 + 5 * BAR, 150.0),
        ],
    );
    // Filled at once, and closed by its exit two bars later.
    m.call(&mark(), &signal(true, T0));
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    // Not sent: the spread stayed wide until its time ended.
    m.desk.later(BAR);
    let narrow = Auto {
        spread_pips_most: Some("0.3".to_owned()),
        ..mark()
    };
    m.call(&narrow, &signal(true, T0 + 3 * BAR));
    m.desk.later(BAR + 1);
    m.look();
    // Sent at once, never filled: taken off when its time ended.
    m.desk.later(BAR - 1);
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0 + 5 * BAR));
    m.desk.later(BAR + 1);
    m.look();
    m.look();
    let read = |from: Option<&str>, pair: Option<&str>| {
        let answer = super::super::auto::outcomes(
            root,
            &m.desk.account,
            (from, None),
            pair,
            m.desk.fake.now.get(),
        );
        let response = answer.unwrap_or_else(|r| r);
        serde_json::from_slice::<Value>(&response.body).unwrap()
    };
    let all = read(None, None);
    assert_eq!(all["signals"], 3, "{all}");
    let row = |outcome: &str, reason: Value, assumed: Value, actual: Value| {
        json!({"outcome": outcome, "reason": reason, "count": 1,
            "assumed": assumed, "actual": actual})
    };
    let none = json!({"count": 0, "sum_pips": 0.0, "mean_pips": null});
    let pips = |pips: f64| json!({"count": 1, "sum_pips": pips, "mean_pips": pips});
    let filled = row("FILLED", Value::Null, pips(10.0), pips(-0.4));
    let skipped = row("SKIPPED", json!("SPREAD_WIDE"), pips(-5.0), none.clone());
    let unfilled = row("UNFILLED", json!("TIME_ENDED"), none.clone(), none.clone());
    assert_eq!(all["outcomes"], json!([filled, skipped, unfilled]), "{all}");
    // By how long after the rate of the signal the entry was sent or written off.
    assert_eq!(
        all["by_delay"][0],
        json!({"up_to_ms": 500, "outcomes": [filled, unfilled]})
    );
    assert_eq!(
        all["by_delay"][4],
        json!({"up_to_ms": null, "outcomes": [skipped]})
    );
    // The hour in Japan of the end of the bar that decided it.
    let hours: Vec<&Value> = all["by_hour"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| &h["hour"])
        .collect();
    assert_eq!(hours, [&json!(20), &json!(21)]);
    assert_eq!(all["by_hour"][1]["outcomes"], json!([unfilled]));
    assert_eq!(all["by_pair"][0]["pair"], "USD_JPY");
    assert_eq!(all["by_pair"][0]["outcomes"], all["outcomes"]);
    // A period, a pair; no price in the answer.
    let later = read(Some(&(T0 + BAR).to_string()), None);
    assert_eq!(later["signals"], 2);
    assert_eq!(read(None, Some("EUR_JPY"))["signals"], 0);
    assert_eq!(read(Some("x"), None)["error"]["code"], "INVALID_RANGE");
    assert_eq!(
        read(None, Some("XXX_JPY"))["error"]["code"],
        "FX_PAIR_NOT_FOUND"
    );
    let written = all.to_string();
    assert!(
        !written.contains("150.") && !written.contains("149."),
        "{written}"
    );
}

/// The table of the account's positions: one sent for a signal and closed by its rules, one
/// pressed for and closed by hand, one opened elsewhere, each said whose it is.
#[test]
fn the_book_has_every_position_once_with_who_opened_it_and_what_closed_it() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let book = |pair: Option<&str>, range: (Option<&str>, Option<&str>)| {
        let answer = super::super::book::read(
            m.desk.dir.path(),
            &m.desk.account,
            range,
            pair,
            m.desk.fake.now.get(),
        );
        body(answer)
    };
    assert_eq!(book(None, (None, None)).1["positions"], json!([]));
    // For a signal: entered, then closed when the record moved on.
    m.call(&mark(), &signal(true, T0));
    assert!(m.look());
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    // By hand: opened with a stop, then closed whole.
    m.desk.later(1_000);
    let (_, plan) = m.desk.arm(buy(Some("20")));
    m.desk.press(&plan);
    m.desk.later(1_000);
    // Elsewhere: a fill the list of orders notes.
    m.desk.fake.fills.borrow_mut().push(json!({
        "fill_id": "x1", "client_id": null, "side": "SELL", "quantity": "100", "price": "150.001",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "at": "2026-11-27T00:00:01Z",
        "position_id": "p7", "position_effect": "OPEN",
    }));
    m.desk.orders();
    // (The broker in memory stamps its fills with one fixed time, later than the desk's
    // clock: the range is given to its end.)
    let all = (Some("0"), Some("9000000000000"));
    let (status, read) = book(None, all);
    assert_eq!(status, 200, "{read}");
    let rows = read["positions"].as_array().unwrap();
    let of = |origin: &str| {
        rows.iter()
            .find(|r| r["origin"] == origin)
            .unwrap_or_else(|| panic!("{origin}: {read}"))
    };
    assert_eq!(rows.len(), 3, "{read}");
    let auto = of("auto");
    assert_eq!(auto["strategy"], json!({"id": "s47", "version": 4}));
    assert_eq!(
        (
            &auto["keeper"],
            &auto["side"],
            &auto["size"],
            &auto["closed_by"]
        ),
        (
            &json!("strategy"),
            &json!("BUY"),
            &json!("100"),
            &json!("RULE")
        )
    );
    assert!(
        auto["closed_at"].is_i64() && auto["pips"].is_string(),
        "{auto}"
    );
    let hand = of("manual");
    assert_eq!(
        (&hand["keeper"], &hand["strategy"], &hand["closed_at"]),
        (&json!("person"), &Value::Null, &Value::Null)
    );
    assert_eq!(hand["closes"], json!([]));
    let outside = of("outside");
    assert_eq!(
        (&outside["keeper"], &outside["side"], &outside["closed_by"]),
        (&Value::Null, &json!("SELL"), &Value::Null)
    );
    // The binding as it stands: marked for this account.
    assert_eq!(read["bindings"][0]["mode"], "auto");
    assert_eq!(read["bindings"][0]["since"], T0);
    // The hand's position closed by a press.
    let position = hand["position"].as_str().unwrap().to_owned();
    let (_, plan) = m
        .desk
        .arm(json!({"pair": "USD_JPY", "action": "close", "position": position, "size": "100"}));
    let (_, pressed) = m.desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let (_, read) = book(Some("USD_JPY"), all);
    let closed = read["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["origin"] == "manual")
        .unwrap();
    assert_eq!(closed["closed_by"], "PERSON", "{closed}");
    assert_eq!(closed["closed_size"], "100");
    // Another pair has none; a range that ends before any of them neither; a bad one is said.
    assert_eq!(
        book(Some("EUR_JPY"), (Some("0"), None)).1["positions"],
        json!([])
    );
    assert_eq!(
        book(None, (Some("0"), Some("1000"))).1["positions"],
        json!([])
    );
    assert_eq!(book(None, (Some("5"), Some("1"))).0, 400);
}

#[test]
fn a_cancel_the_broker_has_not_finished_is_waited_for_and_the_close_follows() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.slow_cancels.set(1);
    m.desk.later(BAR);
    m.call(&mark(), &signal(false, T0 + BAR));
    // The legs read as being cancelled: the plan waits, and nothing is said to have failed.
    assert_eq!(m.methods("orders.cancel"), 1);
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert_eq!(m.events("fx_auto_exit_failed"), 0);
    m.desk.fake.finish_cancels();
    m.desk.later(1_000);
    m.look();
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert_eq!(m.methods("orders.cancel"), 1);
    assert_eq!(m.events("fx_auto_exit_failed"), 0);

    // One that never finishes stops the plan once the time an answer is looked for is over.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.slow_cancels.set(1);
    m.desk.later(BAR);
    m.call(&mark(), &signal(false, T0 + BAR));
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_auto_exit_failed"), 1);
}

#[test]
fn a_take_with_no_stop_is_not_sent_to_a_provider_that_takes_none() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let take_only = Signal {
        stop: None,
        ..signal(true, T0)
    };
    m.call(&mark(), &take_only);
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "TAKE_WITHOUT_STOP");
}

#[test]
fn a_filled_entry_whose_record_came_without_its_fill_is_closed_once_the_fill_is_found() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let bare = Signal {
        stop: None,
        take: None,
        ..signal(true, T0)
    };
    m.call(&mark(), &bare);
    let id = m.desk.fake.placed()[0]["client_id"].clone();
    // Filled at the broker, and the record says so without the fill.
    m.desk.fake.orders.borrow_mut()[0]["state"] = json!("FILLED");
    m.desk.fake.holds("p0", "USD_JPY", "BUY", "100", "150.007");
    m.desk.later(BAR);
    m.call(&mark(), &signal(false, T0 + BAR));
    m.desk.later(1_000);
    assert!(m.look());
    assert_eq!(m.desk.fake.placed().len(), 1, "nothing can be closed yet");
    assert_eq!(m.events("fx_auto_exit_failed"), 1);
    m.desk.later(1_000);
    assert!(m.look());
    assert_eq!(m.events("fx_auto_exit_failed"), 1, "said once");
    // The fill shows at the provider: the position is read at the next reading, and closed.
    m.desk.fake.fills.borrow_mut().push(json!({
        "fill_id": "f0", "client_id": id, "side": "BUY",
        "instrument": {"market": "FX", "symbol": "USD_JPY"},
        "quantity": "100", "price": "150.007", "fee": "0",
        "at": "2026-11-27T00:00:01.25Z", "position_id": "p0",
        "position_effect": "OPEN", "realized_pnl": null,
    }));
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert!(m.desk.fake.positions.borrow().is_empty());
}

/// While the market is closed for the weekend nothing is sent: an exit leaves the stop with
/// the broker (taking it off for a close that cannot be filled would leave the position
/// without it), and an entry waits. The first look after the open closes the position.
#[test]
fn nothing_is_sent_while_the_market_is_closed_for_the_weekend() {
    let _one = super::super::auto::one_worker();
    use crate::fx_live::{closed_for_the_weekend, weekend_opens_at};
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert!(m.look(), "a position is held");
    // The week's last bar ends at the close: its judgement is written down just after.
    let closed = (1..)
        .map(|bars| bars * BAR)
        .find(|after| closed_for_the_weekend(T0 + after))
        .unwrap();
    m.desk.later(closed);
    m.call(&mark(), &signal(false, T0 + closed));
    assert_eq!(m.methods("orders.cancel"), 0);
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert!(m.look(), "the position is still held, with its stop");
    assert_eq!(m.methods("orders.cancel"), 0);
    assert_eq!(m.events("fx_auto_exit_failed"), 0);
    // The market opens: the stop is taken off and the position closed.
    let opens = weekend_opens_at(T0 + closed).unwrap() - T0;
    m.desk.later(opens - closed + 1_000);
    m.look();
    assert_eq!(m.methods("orders.cancel"), 1);
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert_eq!(placed[1]["position_effect"], "CLOSE");
    // An entry called in the closed hours waits, and is written off when its time ends there.
    let m = Marked::new();
    m.desk.later(closed);
    m.desk
        .fake
        .rate("USD_JPY", "150.000", "150.004", T0 + closed);
    m.call(&mark(), &signal(true, T0 + closed));
    assert!(m.desk.fake.placed().is_empty());
    assert!(m.lines("skip").is_empty());
    m.desk.later(BAR + 1);
    m.look();
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "MARKET_CLOSED");
}

/// The worker looks at the Service's own data root and at the made-up pair's place, and
/// sleeps only when neither has anything open: one with nothing open does not put the look
/// at the other to sleep.
#[test]
fn the_worker_sleeps_only_when_no_data_root_has_anything_open() {
    let _one = super::super::auto::one_worker();
    use qrp_strategy::live::{AccountStore, BoundDraft};
    let dir = tempfile::tempdir().unwrap();
    let (open, idle) = (dir.path().join("open"), dir.path().join("idle"));
    // An account whose ledger is there and whose provider is not reached: looked at again.
    let draft = BoundDraft {
        name: "an account".into(),
        provider: "nowhere".into(),
        account: "1".into(),
        currency: "JPY".into(),
        label: None,
        env: Some("PAPER".into()),
        stage: 2,
        budget: None,
        hedging: false,
        ai_trading: false,
        consent_at: "2026-12-19T00:00:00Z".into(),
    };
    let account = AccountStore::new(&open)
        .save(None, &draft, "2026-12-19T00:00:00Z")
        .unwrap();
    let line = json!({"kind": "plan", "id": "p1", "at": T0, "pair": "USD_JPY",
        "auto": {"role": "entry", "strategy": {"id": "s1", "version": 1}, "decided": T0,
            "until": T0 + 60_000},
        "steps": [{"kind": "MARKET", "side": "BUY", "size": "1"}]});
    assert!(ledger(&open, account.account_id()).append(T0, line).is_ok());
    std::fs::create_dir_all(&idle).unwrap();
    let hub = |root: &Path| crate::provider_hub::Hub::open(root, &root.join("plugins"), "test");
    let (open_hub, idle_hub) = (hub(&open), hub(&idle));
    let live = crate::fx_live::FxLive::new(&open);
    let quiet = |_: &str, _: &str| {};
    let (open, idle): (Looked<'_>, Looked<'_>) =
        ((&open, &open_hub, &quiet), (&idle, &idle_hub, &quiet));
    for desks in [vec![open, idle], vec![idle, open]] {
        nudge();
        look(&desks, &live);
        assert!(awake());
    }
    look(&[idle], &live);
    assert!(!awake());
}

/// A lot added.
fn added(decided: i64, qty: f64) -> Signal {
    Signal {
        qty: Some(qty),
        ..signal(true, decided)
    }
}

/// A part closed.
fn parted(decided: i64, qty: f64, reason: &str) -> Signal {
    Signal {
        qty: Some(qty),
        reason: Some(reason.to_owned()),
        ..signal(false, decided)
    }
}

#[test]
fn a_lot_added_is_a_second_entry_of_the_trade_and_a_part_closed_takes_the_oldest_lot_first() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert!(m.look());
    // A lot of the same size, with its own stop and take-profit (the rules' distances).
    m.desk.later(BAR);
    m.lot(&mark(), &added(T0 + BAR, 1.0));
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert_eq!(placed[1]["protect"]["kind"], "OCO");
    assert_eq!(placed[1]["quantity"], "100");
    assert_eq!(m.desk.fake.positions.borrow().len(), 2);
    let signals = m.lines("signal");
    assert_eq!(
        (signals[1]["call"].clone(), signals[1]["qty"].clone()),
        (json!("add"), json!(1.0))
    );
    let plans = m.lines("plan");
    assert_eq!(plans[1]["auto"]["role"], "entry");
    assert_eq!(plans[1]["auto"]["series"], plans[0]["auto"]["series"]);
    assert_eq!(plans[1]["auto"]["series"], T0);
    // The same call again (a restart): nothing more is sent.
    m.lot(&mark(), &added(T0 + BAR, 1.0));
    assert_eq!(m.desk.fake.placed().len(), 2);
    // Half the first entry closed: the oldest lot's stop and take-profit are taken off, 50 of
    // it closed at the market, and the same stop and take put again on the 50 left.
    m.desk.later(BAR);
    let cancels = m.methods("orders.cancel");
    m.lot(&mark(), &parted(T0 + 2 * BAR, 0.5, "SCALE_OUT"));
    assert_eq!(m.methods("orders.cancel"), cancels + 1);
    let placed = m.desk.fake.placed();
    assert_eq!(placed.len(), 4, "{placed:?}");
    assert_eq!(placed[2]["order_type"]["kind"], "MARKET");
    assert_eq!(placed[2]["quantity"], "50");
    assert_eq!(placed[2]["close"]["positions"][0]["id"], "p0");
    assert_eq!(placed[3]["position_effect"], "CLOSE");
    assert_eq!(placed[3]["quantity"], "50");
    let held: Vec<(String, String)> = m
        .desk
        .fake
        .positions
        .borrow()
        .iter()
        .map(|p| {
            (
                p["position_id"].as_str().unwrap().to_owned(),
                p["quantity"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        held,
        [
            ("p0".to_owned(), "50".to_owned()),
            ("p1".to_owned(), "100".to_owned())
        ]
    );
    assert_eq!(m.lines("plan")[2]["auto"]["role"], "part");
    // A part that the stop left with the broker made is not closed again.
    m.lot(&mark(), &parted(T0 + 2 * BAR + 1, 1.0, "STOP"));
    assert_eq!(m.desk.fake.placed().len(), 4);
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "BROKER_LEVEL");
    // The close that ends the trade: every lot's stop is taken off and every position closed.
    m.desk.later(BAR);
    m.record.set(Some((false, T0 + 3 * BAR)));
    m.call(&mark(), &signal(false, T0 + 3 * BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert!(!m.look());
    assert_eq!(m.events("fx_auto_exit_failed"), 0);
    assert!(
        !super::super::auto::holds(m.desk.dir.path(), "USD_JPY", "s47")
            .ok()
            .unwrap()
    );
}

#[test]
fn a_lot_is_not_added_to_a_trade_that_is_not_held_and_a_size_off_the_unit_is_not_sent() {
    let _one = super::super::auto::one_worker();
    // Nothing held: nothing to add to, and nothing to close.
    let m = Marked::new();
    m.lot(&mark(), &added(T0, 1.0));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "SERIES_NOT_HELD");
    m.lot(&mark(), &parted(T0 + BAR, 0.5, "SCALE_OUT"));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[1]["reason"], "NO_LOT");
    // A part or a lot whose size is not whole units of the venue is not sent (the unit is 1
    // here: a size of 1 and half of it).
    let small = Auto {
        size: "1".to_owned(),
        ..mark()
    };
    let m = Marked::new();
    m.call(&small, &signal(true, T0));
    m.desk.later(BAR);
    m.lot(&small, &added(T0 + BAR, 0.5));
    m.lot(&small, &parted(T0 + BAR + 1, 0.5, "SCALE_OUT"));
    assert_eq!(m.desk.fake.placed().len(), 1);
    let reasons: Vec<Value> = m
        .lines("skip")
        .iter()
        .map(|l| l["reason"].clone())
        .collect();
    assert_eq!(reasons, [json!("UNIT"), json!("UNIT")]);
}

/// What the made-up venue's restart leaves in the ledger of its account (旧番号 1499): the venue
/// keeps its orders and positions in the memory of its process, so what the ledger holds open
/// is not there. These two are the cases of that Issue, with the broker emptied the way a
/// restart does it.
#[test]
fn a_made_up_venue_that_started_again_does_not_leave_a_ghost_that_blocks_the_entries() {
    let _one = super::super::auto::one_worker();
    let forgotten = |m: &Marked| {
        m.desk.fake.positions.borrow_mut().clear();
        m.desk.fake.orders.borrow_mut().clear();
    };
    let write = |m: &Marked| {
        super::super::auto::forget_what_the_made_up_venue_lost(
            m.desk.dir.path(),
            "a9",
            m.desk.fake.now.get(),
        )
    };
    let holds = |m: &Marked| {
        super::super::auto::holds(m.desk.dir.path(), "USD_JPY", "s47")
            .ok()
            .unwrap()
    };

    // A resting limit. Before: no look finds it gone, its cancel is never sent and the next
    // entries are left (HELD) for good. After: it is gone, nothing is sent for it, and the
    // next entry is sent.
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "PENDING");
    forgotten(&m);
    m.desk.later(BAR);
    m.look();
    m.desk.later(BAR);
    m.look();
    assert_eq!(
        m.methods("orders.cancel"),
        0,
        "a cancel of an order it cannot read"
    );
    assert!(holds(&m), "the ghost stands");
    assert_eq!(write(&m), 1);
    assert_eq!(m.lines("gone").len(), 1);
    assert!(!holds(&m), "nothing stands any more");
    assert_eq!(write(&m), 0, "once");
    let sent = m.desk.fake.placed().len();
    m.desk.later(BAR);
    assert!(!m.look(), "nothing is open");
    assert_eq!(m.methods("orders.cancel"), 0, "nothing is cancelled for it");
    m.call(&mark(), &signal(true, T0 + 3 * BAR));
    assert_eq!(
        m.desk.fake.placed().len(),
        sent + 1,
        "the next entry comes back"
    );

    // A position that was held with its stop: it is not closed (it is not there), and the next
    // entry is sent at once, not after the exit of the one that is gone.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    forgotten(&m);
    assert!(holds(&m));
    assert_eq!(write(&m), 1);
    assert!(!holds(&m));
    m.desk.later(BAR);
    m.call(&mark(), &signal(true, T0 + BAR));
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert_eq!(
        m.desk.fake.positions.borrow().len(),
        1,
        "one position, not two"
    );
    // The exit of the first, if its record moves on, sends nothing for the one that is gone.
    assert_eq!(m.methods("orders.cancel"), 0);
}

/// The lines are written for the made-up place's account alone: the ledger of any other
/// account, whose broker does not show a record, is not a record the broker lost.
#[test]
fn nothing_is_written_for_an_account_that_is_not_the_made_up_venues() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    let tree = |root: &std::path::Path| {
        let mut files = Vec::new();
        let mut stack = vec![root.join("fx")];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    files.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        files.sort();
        files
    };
    // The data root has the account a9 (the entry rests there). The made-up place is another
    // directory with an account of its own.
    let root = m.desk.dir.path();
    let place = root.join("synth-fx");
    std::fs::create_dir_all(place.join("fx/auto")).unwrap();
    crate::home::copy_dir(&root.join("fx/auto/a9"), &place.join("fx/auto/x1")).unwrap();
    let before = tree(root);
    let place_before = tree(&place);
    assert_eq!(
        super::super::auto::forget_what_the_made_up_venue_lost(&place, "x1", m.desk.fake.now.get()),
        1
    );
    let after = tree(root);
    let changed: Vec<_> = after
        .iter()
        .filter(|file| !file.0.starts_with(&place))
        .collect();
    let untouched: Vec<_> = before
        .iter()
        .filter(|file| !file.0.starts_with(&place))
        .collect();
    assert_eq!(
        changed, untouched,
        "the data root's accounts are as they were"
    );
    assert_ne!(tree(&place), place_before, "the place's own is written");
    // And the entry of a9 is still taken off as before when its time ends.
    m.desk.later(6_000);
    m.look();
    m.desk.later(BAR);
    m.look();
    assert_eq!(m.methods("orders.cancel"), 1);
}

/// The place of the made-up pair, opened again (the Service started again), writes the line for
/// what its account's ledger holds open; the account is the place's own (its id is not a real
/// account's).
#[test]
fn opening_the_made_up_place_writes_the_gone_lines_of_its_own_account() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    let root = m.desk.dir.path();
    crate::fx_synthetic::turn_on(root).unwrap();
    let place = crate::fx_synthetic::dir(root);
    let own = crate::fx_synthetic::account(&place).unwrap().account_id;
    std::fs::create_dir_all(place.join("fx/auto")).unwrap();
    crate::home::copy_dir(&root.join("fx/auto/a9"), &place.join("fx/auto").join(&own)).unwrap();
    let gone = |id: &str| {
        ledger(&place, id)
            .lines()
            .ok()
            .unwrap()
            .iter()
            .filter(|l| l["kind"] == "gone")
            .count()
    };
    assert_eq!(gone(&own), 0);
    let live = crate::fx_live::FxLive::new(root);
    let _synth = crate::fx_synthetic::open(root, "test", &live).unwrap();
    assert_eq!(gone(&own), 1, "the resting entry of the place's account");
    assert_eq!(
        m.lines("gone").len(),
        0,
        "a9 of the data root is not written"
    );
}

impl Marked {
    /// A call that came late is handed over while the record's last call is another (one decided
    /// after it): the record stays as it is.
    fn late_call(&self, auto: &Auto, signal: &Signal) {
        self.bind(Some(auto));
        called(
            self.desk.dir.path(),
            &self.desk.account,
            &self.desk.fake,
            auto,
            signal,
            &|_, _| self.record.get(),
            &|line| self.log.borrow_mut().push(line),
        )
        .unwrap_or_else(|_| panic!("the call failed"));
    }
}

/// Calls decided before the entry of the position held (the bars were judged again and the
/// calls of the past written down, or handed over late) do not close it: the position is the
/// entry's, and an exit of the past is not its exit. The exit of the position that is decided
/// after its entry closes it, late or not, once.
#[test]
fn a_call_of_the_past_does_not_close_the_position_of_a_later_entry_and_a_late_exit_closes_it_once()
{
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    // The entry of the position held is decided at T0 + 10 bars.
    let entered = T0 + 10 * BAR;
    m.call(&mark(), &signal(true, entered));
    assert!(m.look(), "a position is held");
    let sent = m.desk.fake.placed().len();
    assert_eq!(sent, 1);
    // Sixteen exits and entries of the past (decided before the entry) are handed over, the
    // record's last is the entry.
    m.desk.later(12 * BAR);
    for k in 0..8 {
        let before = T0 + k * BAR;
        m.late_call(&mark(), &signal(false, before));
        let seen_late = Signal {
            waiting: false,
            stop: None,
            take: None,
            ..signal(true, before)
        };
        m.late_call(&mark(), &seen_late);
    }
    assert_eq!(
        m.desk.fake.placed().len(),
        sent,
        "{:?}",
        m.desk.fake.placed()
    );
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    // An exit decided after the entry, handed late (the record's last is that exit): closes
    // the position, and only once.
    let exit = entered + 3 * BAR;
    m.record.set(Some((false, exit)));
    m.late_call(&mark(), &signal(false, exit));
    m.late_call(&mark(), &signal(false, exit));
    let closes = m
        .desk
        .fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "CLOSE")
        .count();
    assert_eq!(closes, 1);
    assert!(m.desk.fake.positions.borrow().is_empty());
}

/// A bar that turns a position over decides an exit and an entry at the same time (the record
/// puts the exit first): the entry is handed over and its position held, and then the exit of
/// the same time is handed over late: it does not close the position of the entry that follows
/// it in the record (旧番号 1911).
#[test]
fn an_exit_of_the_time_of_an_entry_that_follows_it_does_not_close_that_entrys_position() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    let turned = T0 + 5 * BAR;
    // The entry comes first (the position it leaves is closed already), the record's last is it.
    m.call(&mark(), &signal(true, turned));
    assert!(m.look(), "a position is held");
    let sent = m.desk.fake.placed().len();
    m.desk.later(BAR);
    // The exit of the same bar, handed over after it.
    m.late_call(&mark(), &signal(false, turned));
    assert_eq!(m.desk.fake.placed().len(), sent);
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    // The exit that ends that position, decided after the bar, closes it.
    m.record.set(Some((false, turned + 2 * BAR)));
    m.late_call(&mark(), &signal(false, turned + 2 * BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
}

// ---------------------------------------------------------------------------------------
// An entry sent whose result is not known: no new entry until it is (an order the broker took
// may be filled; a second one for the next call would double the position).

use super::super::auto::NO_RECORD_FOR_MS;

fn entries_sent(m: &Marked) -> usize {
    m.desk
        .fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "OPEN")
        .count()
}

#[test]
fn no_new_entry_is_sent_while_an_entry_sent_has_no_known_result() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    // The result is not known in the time one is looked for: the plan stops (as it did).
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    // The next call comes while it is not known: it waits, and nothing is sent.
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, T0 + 60_000));
    assert_eq!(entries_sent(&m), 1, "no second entry");
    assert!(m.lines("skip").is_empty(), "it waits");
    m.desk.later(1_000);
    m.look();
    assert_eq!(entries_sent(&m), 1);
    // The broker's record shows after all (the first was taken and is held): the call that
    // waited is not sent, for the position is held.
    m.desk.fake.orders.borrow_mut()[0]["x-hidden"] = Value::Null;
    m.desk.later(31_000);
    m.look();
    assert_eq!(entries_sent(&m), 1, "never doubled");
    assert_eq!(m.lines("skip")[0]["reason"], "HELD");
}

#[test]
fn a_call_that_waited_for_an_unknown_entry_ends_as_not_sent_when_its_time_does() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.list_fails.set(true);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, T0 + 60_000));
    // Its time ends (one bar after it was decided): written off, with the reason it waited.
    m.desk.later(BAR + 1_000);
    m.look();
    assert_eq!(entries_sent(&m), 1);
    let skips = m.lines("skip");
    assert_eq!(skips.len(), 1, "{skips:#?}");
    assert_eq!(skips[0]["reason"], "ORDER_UNSETTLED");
}

#[test]
fn an_entry_the_broker_shows_no_record_of_is_let_go_after_a_while_and_a_new_one_goes() {
    let _one = super::super::auto::one_worker();
    // The order never reached the broker (the Service stopped between the line written and the call).
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, T0 + 60_000));
    assert_eq!(entries_sent(&m), 1, "waits: the broker may not show it yet");
    m.desk.later(NO_RECORD_FOR_MS - 61_000);
    m.look();
    assert_eq!(entries_sent(&m), 1, "not yet");
    m.desk.later(31_000);
    m.look();
    assert_eq!(
        m.lines("gone").len(),
        1,
        "let go: the broker answered, and has none"
    );
    assert_eq!(m.events("fx_auto_gone"), 1);
    // Looked at again and again: let go once.
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(m.lines("gone").len(), 1);
    assert_eq!(entries_sent(&m), 2, "the call that waited goes now");
    assert!(m.lines("skip").is_empty());
}

#[test]
fn an_entry_whose_look_up_cannot_be_answered_is_not_let_go_by_time_alone() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.list_fails.set(true);
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    // Two days of look-ups that cannot be answered: still not known, nothing new is sent, and
    // the look-up is still made.
    let now = |m: &Marked| m.desk.fake.now.get();
    for hour in 1..=48 {
        m.desk.later(3_600_000);
        m.call(&mark(), &signal(true, now(&m)));
        assert!(m.look(), "hour {hour}: still looked at");
        assert_eq!(entries_sent(&m), 1, "hour {hour}");
    }
    assert!(m.lines("gone").is_empty(), "time alone lets nothing go");
    assert!(m.methods("orders.list") > 48);
    // The broker can be asked, and answers that it has no record of it: let go, once.
    m.desk.fake.list_fails.set(false);
    m.desk.later(31_000);
    m.look();
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.lines("gone").len(), 1);
    assert_eq!(m.events("fx_auto_gone"), 1);
    m.call(&mark(), &signal(true, now(&m)));
    assert_eq!(entries_sent(&m), 2);
}

#[test]
fn taking_the_mark_off_at_the_screen_lets_go_of_an_unknown_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.list_fails.set(true);
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    assert!(m.lines("gone").is_empty());
    // The person presses the mark off (after looking at the broker).
    let root = m.desk.dir.path();
    let off = json!({"human_confirmed": true, "auto": null});
    crate::fx_watch::mark(root, ("USD_JPY", "s47"), &off, m.desk.fake.now.get())
        .unwrap_or_else(|_| panic!("mark off"));
    assert_eq!(m.lines("gone").len(), 1);
    // Marked again: the binding starts from there.
    m.desk.later(1_000);
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 2);
}

#[test]
fn what_is_not_an_entry_is_not_held_back_by_an_unknown_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    // An exit (nothing is held that it could close) and a look are quiet: nothing fails.
    m.desk.later(1_000);
    m.call(&mark(), &signal(false, T0 + 17_000));
    m.look();
    assert_eq!(m.events("fx_auto_exit_failed"), 0);
    assert_eq!(m.lines("plan").len(), 1, "no plan but the entry's");
    // Another Strategy's entry of another pair is another binding: it is sent.
    assert_eq!(entries_sent(&m), 1);
}

#[test]
fn an_entry_taken_with_its_answer_lost_holds_back_the_next_entry_through_a_restart() {
    let _one = super::super::auto::one_worker();
    // The broker took the order and its answer was lost; its record is not shown at first.
    let m = Marked::new();
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    // 15 seconds with no result: the plan stops.
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    // The next call of the same binding: it waits.
    m.desk.later(4_000);
    m.call(&mark(), &signal(true, T0 + 20_000));
    assert_eq!(entries_sent(&m), 1);
    // The Service is started again: nothing is kept in memory, the ledger is all there is.
    super::super::auto::restarted();
    m.desk.later(5_000);
    m.look();
    assert_eq!(entries_sent(&m), 1, "after the restart, not known yet");
    // The provider cannot be asked after the restart: still not known.
    m.desk.fake.list_fails.set(true);
    super::super::auto::restarted();
    m.desk.later(31_000);
    m.look();
    assert_eq!(entries_sent(&m), 1);
    // It can be asked, and the record shows: the first order is taken up, the call that waited
    // is not sent (the binding has its entry).
    m.desk.fake.list_fails.set(false);
    m.desk.fake.orders.borrow_mut()[0]["x-hidden"] = Value::Null;
    m.desk.later(31_000);
    m.look();
    assert_eq!(entries_sent(&m), 1, "never doubled");
    assert_eq!(m.lines("skip")[0]["reason"], "HELD");
}

// ---------------------------------------------------------------------------------------
// The close of a position whose result is not known (the broker took it, the answer was lost,
// the plan stopped for it) and the plan of the exit that follows after a while.

fn closes_sent(m: &Marked) -> usize {
    m.desk
        .fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] == "MARKET")
        .count()
}

#[test]
fn an_exit_taken_with_its_answer_lost_is_not_closed_again_when_the_position_is_read_gone() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    m.desk.later(BAR);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    // The broker took the close (the position is gone there); its answer and record are lost.
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert_eq!(closes_sent(&m), 1);
    m.desk.later(16_000);
    m.look();
    assert_eq!(
        m.events("fx_plan_stopped"),
        1,
        "stopped for want of an answer"
    );
    // Long enough for the next plan of the exit: the position is read, and it is not there.
    m.desk.later(11_000);
    m.look();
    m.desk.later(31_000);
    m.look();
    assert_eq!(closes_sent(&m), 1, "no second close");
    assert_eq!(m.lines("gone").len(), 1, "found gone, written once");
    assert_eq!(entries_sent(&m), 1);
}

#[test]
fn a_second_close_read_from_a_late_position_is_refused_and_opens_nothing() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    let held = m.desk.fake.positions.borrow().clone();
    assert_eq!(held.len(), 1);
    m.desk.later(BAR);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
    // The reading of the positions is late: it still shows the position that was closed.
    *m.desk.fake.stale_positions.borrow_mut() = Some(held);
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    m.desk.later(11_000);
    m.look();
    assert_eq!(
        closes_sent(&m),
        1,
        "nothing is sent while the first is not known"
    );
    // The broker has no record of it, and the position still reads as it did: however long that is, no second
    // close is sent (a record may show late, or never: a list may leave out what is filled).
    for _ in 0..5 {
        m.desk.later(NO_RECORD_FOR_MS);
        m.look();
    }
    assert_eq!(closes_sent(&m), 1, "no second close");
    assert!(
        m.desk.fake.positions.borrow().is_empty(),
        "no opposite position"
    );
    assert_eq!(entries_sent(&m), 1, "no order opens anything");
    let fills = m.desk.fake.fills.borrow().len();
    assert_eq!(fills, 2, "the entry's and the first close's, no more");
    // The reading catches up: the position is found gone, and nothing more is sent.
    *m.desk.fake.stale_positions.borrow_mut() = None;
    m.desk.later(3_600_000);
    m.look();
    assert_eq!(closes_sent(&m), 1);
    assert_eq!(m.lines("gone").len(), 1);
}

// ---------------------------------------------------------------------------------------
// A provider whose list of orders leaves out the orders that are filled: "no record" is then
// not the same as "not taken". The positions are read too before an entry is let go of.

/// An entry whose limit was filled at once, its answer lost, and the broker's list showing no
/// record of it (the order is filled; the position stands).
fn filled_and_unlisted() -> Marked {
    let m = Marked::new();
    m.desk.fake.list_hides_filled.set(true);
    m.desk.fake.lose_answer.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(
        m.desk.fake.positions.borrow().len(),
        1,
        "the entry was filled"
    );
    m.desk.later(16_000);
    m.look();
    assert_eq!(m.events("fx_plan_stopped"), 1);
    m
}

#[test]
fn an_entry_filled_but_not_listed_is_not_let_go_while_its_position_stands() {
    let _one = super::super::auto::one_worker();
    let m = filled_and_unlisted();
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, T0 + 60_000));
    assert_eq!(entries_sent(&m), 1);
    // "No record" for as long as one likes: the position that stands since the send, which no
    // plan of the ledger has, keeps the binding from a second entry.
    for _ in 0..40 {
        m.desk.later(NO_RECORD_FOR_MS / 10);
        m.look();
    }
    assert!(m.lines("gone").is_empty());
    assert_eq!(entries_sent(&m), 1, "no second entry");
    assert_eq!(m.events("fx_auto_unsettled_position"), 1, "said once");
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 1);
}

/// The positions are read before the list of orders is asked: an order filled between the two shows in neither the
/// list nor that first reading. Before the entry is let go of, they are read once more.
fn late_fill(fail_the_second: bool) -> Marked {
    let m = filled_and_unlisted();
    // The first reading shows nothing (it was before the fill); the next one does, or does not answer.
    *m.desk.fake.stale_positions.borrow_mut() = Some(Vec::new());
    m.desk.fake.stale_for.set(Some(1));
    m.desk.fake.fail_after_stale.set(fail_the_second);
    m.desk.later(NO_RECORD_FOR_MS);
    m.look();
    m
}

#[test]
fn a_position_that_shows_only_in_the_reading_before_the_let_go_keeps_the_entry() {
    let _one = super::super::auto::one_worker();
    let m = late_fill(false);
    assert!(m.lines("gone").is_empty(), "not let go of");
    assert_eq!(m.events("fx_auto_unsettled_position"), 1);
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 1, "no second entry");
}

#[test]
fn a_reading_before_the_let_go_that_is_not_answered_keeps_the_entry() {
    let _one = super::super::auto::one_worker();
    let m = late_fill(true);
    assert!(m.lines("gone").is_empty(), "not let go of");
    assert_eq!(
        m.events("fx_auto_unsettled_position"),
        0,
        "nothing is said of a position"
    );
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 1, "no second entry");
}

#[test]
fn a_position_opened_five_minutes_before_the_send_by_the_brokers_clock_still_keeps_the_entry() {
    let _one = super::super::auto::one_worker();
    let m = filled_and_unlisted();
    // The machine's clock is ahead of the broker's by five minutes: the broker opened the position at what is, by the
    // machine, five minutes before the entry was sent.
    m.desk.fake.positions.borrow_mut()[0]["opened_at"] =
        json!(crate::clock::utc_timestamp((T0 - 300_000) / 1000));
    for _ in 0..40 {
        m.desk.later(NO_RECORD_FOR_MS / 10);
        m.look();
    }
    assert!(m.lines("gone").is_empty(), "not let go of");
    assert_eq!(entries_sent(&m), 1);
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 1, "no second entry");
    assert_eq!(m.events("fx_auto_unsettled_position"), 1, "said once");
}

/// The entries the screen's reading says stand (`GET /api/fx/auto`).
fn standing(m: &Marked) -> Vec<Value> {
    let answer = super::super::auto::read(
        m.desk.dir.path(),
        &m.desk.account,
        None,
        m.desk.fake.now.get(),
    );
    let response = answer.unwrap_or_else(|r| r);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    body["standing"].as_array().cloned().unwrap_or_default()
}

#[test]
fn the_screen_reads_whether_a_position_stands_that_may_be_the_entrys() {
    let _one = super::super::auto::one_worker();
    // A position that may be the fill of the entry: said at the first look that asks, not only ten minutes on.
    let m = filled_and_unlisted();
    assert!(
        standing(&m)[0]["held_unlisted"].is_null(),
        "not looked at yet"
    );
    m.desk.later(31_000);
    m.look();
    let now = m.desk.fake.now.get();
    let row = &standing(&m)[0];
    assert_eq!(row["stands"], "UNSETTLED");
    assert_eq!(row["held_unlisted"], true, "{row}");
    assert_eq!(row["checked_at"], now);
    assert!(m.lines("gone").is_empty());
    assert_eq!(
        m.events("fx_auto_unsettled_position"),
        0,
        "not yet ten minutes"
    );
    // A start again: nothing is known of it until the first look, which makes the same reading.
    super::super::auto::restarted();
    assert!(standing(&m)[0]["held_unlisted"].is_null());
    m.desk.later(31_000);
    m.look();
    assert_eq!(standing(&m)[0]["held_unlisted"], true);
}

#[test]
fn the_screen_reads_that_no_position_stands_while_an_entry_waits_to_be_let_go() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(31_000);
    m.look();
    let row = standing(&m)[0].clone();
    assert_eq!(row["stands"], "UNSETTLED");
    assert_eq!(row["held_unlisted"], false, "{row}");
    // Let go (ten minutes on): it stands no more.
    m.desk.later(NO_RECORD_FOR_MS);
    m.look();
    assert!(standing(&m).is_empty());
}

#[test]
fn the_screen_reads_nothing_of_positions_that_cannot_be_read_and_nothing_is_said_of_one() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.fake.positions_fail.set(true);
    for _ in 0..30 {
        m.desk.later(NO_RECORD_FOR_MS / 10);
        m.look();
    }
    let row = standing(&m)[0].clone();
    assert!(
        row["held_unlisted"].is_null() && row["checked_at"].is_null(),
        "{row}"
    );
    assert!(m.lines("gone").is_empty(), "not let go of");
    assert_eq!(
        m.events("fx_auto_unsettled_position"),
        0,
        "no position is said to have been found"
    );
}

#[test]
fn the_positions_are_read_once_a_look_and_said_unread_when_they_cannot_be() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    // Each look at the entry reads the positions once.
    let before = m.methods("account.positions");
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.methods("account.positions") - before, 1);
    let row = standing(&m)[0].clone();
    assert_eq!(row["positions_unread"], false);
    assert!(row["unread_since"].is_null());
    assert_eq!(row["held_unlisted"], false);
    // They cannot be read: said apart from "not looked at yet".
    m.desk.fake.positions_fail.set(true);
    m.desk.later(31_000);
    m.look();
    let unread_at = m.desk.fake.now.get();
    let row = standing(&m)[0].clone();
    assert_eq!(row["positions_unread"], true, "{row}");
    assert_eq!(row["unread_since"], unread_at);
    assert!(row["held_unlisted"].is_null() && row["checked_at"].is_null());
    m.desk.later(31_000);
    m.look();
    assert_eq!(
        standing(&m)[0]["unread_since"],
        unread_at,
        "since the first look"
    );
    // Read again: the reading comes back.
    m.desk.fake.positions_fail.set(false);
    m.desk.later(31_000);
    m.look();
    let row = standing(&m)[0].clone();
    assert_eq!(row["positions_unread"], false);
    assert!(row["unread_since"].is_null());
    assert_eq!(row["held_unlisted"], false);
}

#[test]
fn the_person_is_told_once_when_the_positions_are_not_read_for_ten_minutes() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.desk.fake.positions_fail.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    // Not read from the send on: told when ten minutes have passed since it, not before, and once.
    for _ in 0..8 {
        m.desk.later(60_000);
        m.look();
    }
    assert_eq!(
        m.events("fx_auto_unsettled_unread"),
        0,
        "not yet ten minutes"
    );
    for _ in 0..8 {
        m.desk.later(60_000);
        m.look();
    }
    assert_eq!(m.events("fx_auto_unsettled_unread"), 1, "told, and once");
    assert!(m.lines("gone").is_empty());
    assert_eq!(m.events("fx_auto_unsettled_position"), 0);
    // A start again forgets that it was told (nothing of it is written down): told again at the first look.
    super::super::auto::restarted();
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.events("fx_auto_unsettled_unread"), 2);
    // Read at last: from the reading, nothing of the unread is said again, and the entry is let go of (none stands).
    m.desk.fake.positions_fail.set(false);
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.events("fx_auto_unsettled_unread"), 2);
    assert_eq!(m.lines("gone").len(), 1);
}

#[test]
fn the_time_unread_is_counted_from_the_last_reading() {
    let _one = super::super::auto::one_worker();
    // A position stands that may be the entry's: read at every look.
    let m = filled_and_unlisted();
    for _ in 0..16 {
        m.desk.later(30_000);
        m.look();
    }
    assert_eq!(m.events("fx_auto_unsettled_unread"), 0);
    // Unread from now on (eight minutes after the send): told ten minutes after the last reading, not ten after
    // the send.
    m.desk.fake.positions_fail.set(true);
    for _ in 0..16 {
        m.desk.later(30_000);
        m.look();
    }
    assert_eq!(
        m.events("fx_auto_unsettled_unread"),
        0,
        "eight minutes unread"
    );
    for _ in 0..8 {
        m.desk.later(30_000);
        m.look();
    }
    assert_eq!(m.events("fx_auto_unsettled_unread"), 1, "told, and once");
}

#[test]
fn a_position_opened_an_hour_before_the_send_does_not_keep_the_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.desk.fake.holds("old", "USD_JPY", "BUY", "100", "150.000");
    m.desk.fake.positions.borrow_mut()[0]["opened_at"] =
        json!(crate::clock::utc_timestamp((T0 - 3_600_000) / 1000));
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(NO_RECORD_FOR_MS);
    m.look();
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.lines("gone").len(), 1);
}

/// What the person is told of the lines of the currency log: a stopped plan and a failed exit, and a position that
/// may be an entry's fill that no plan has. Nothing of the account, the pair, the size or a position goes into it.
#[test]
fn the_person_is_told_of_a_position_that_may_be_an_entrys_without_a_plan() {
    let said = told_of(&json!({"event": "fx_auto_unsettled_position", "pair": "USD_JPY"}));
    let (subject, text) = said.expect("told");
    assert_eq!(
        (subject, text),
        (UNSETTLED_AUTO_SUBJECT, UNSETTLED_AUTO_TEXT)
    );
    assert_ne!(UNSETTLED_AUTO_SUBJECT, STOPPED_AUTO_SUBJECT);
    assert_eq!(
        told_of(&json!({"event": "fx_auto_unsettled_unread"})),
        Some((UNREAD_AUTO_SUBJECT, UNREAD_AUTO_TEXT))
    );
    for event in ["fx_plan_stopped", "fx_auto_exit_failed"] {
        assert_eq!(
            told_of(&json!({"event": event})),
            Some((STOPPED_AUTO_SUBJECT, STOPPED_AUTO_TEXT))
        );
    }
    for event in ["fx_auto_gone", "fx_auto_skip", "fx_auto_plan"] {
        assert_eq!(told_of(&json!({"event": event})), None, "{event}");
    }
    for text in [
        UNSETTLED_AUTO_SUBJECT,
        UNSETTLED_AUTO_TEXT,
        UNREAD_AUTO_SUBJECT,
        UNREAD_AUTO_TEXT,
    ] {
        assert!(
            !text.chars().any(|c| c.is_ascii_digit())
                && !text.contains("USD")
                && !text.contains("JPY"),
            "{text}"
        );
    }
}

#[test]
fn a_position_older_than_the_entry_does_not_keep_it() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    // A position of the same pair and side, opened long before (by hand, say).
    m.desk.fake.holds("old", "USD_JPY", "BUY", "100", "150.000");
    m.desk.fake.positions.borrow_mut()[0]["opened_at"] = json!("2026-01-01T00:00:00Z");
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(NO_RECORD_FOR_MS);
    m.look();
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.lines("gone").len(), 1);
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 2);
}

#[test]
fn an_entry_is_not_let_go_while_the_positions_cannot_be_read() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.fake.positions_fail.set(true);
    for _ in 0..30 {
        m.desk.later(NO_RECORD_FOR_MS / 10);
        m.look();
    }
    assert!(m.lines("gone").is_empty());
    m.desk.fake.positions_fail.set(false);
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.lines("gone").len(), 1, "read, and nothing stands: let go");
}

// ---------------------------------------------------------------------------------------
// A close that was sent and whose result is not known: no other close is sent until it is.

/// An entry held, then its exit sent, the exit's answer lost, and the exit's plan stopped for want of an answer.
/// `reaches`: the exit was taken and filled at the broker (its record cannot be read for now); else it never
/// reached the broker.
fn exit_with_no_answer(reaches: bool) -> Marked {
    exit_with_no_answer_then(reaches, true, &|_| {})
}

/// [`exit_with_no_answer`], with something done to the broker just before the first look at the plan that stopped.
fn exit_with_no_answer_then(
    reaches: bool,
    strict: bool,
    before_the_look: &dyn Fn(&Marked),
) -> Marked {
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    m.desk.later(BAR);
    let held = m.desk.fake.positions.borrow().clone();
    if reaches {
        m.desk.fake.lose_answer.set(true);
    } else {
        m.desk.fake.drop_order.set(true);
    }
    m.call(&mark(), &signal(false, T0 + BAR));
    if reaches {
        m.desk.fake.list_fails.set(true);
        // The close was taken and filled at the broker; the reading of the positions is late: it still shows the
        // position.
        *m.desk.fake.stale_positions.borrow_mut() = Some(held);
    }
    before_the_look(&m);
    m.desk.later(16_000);
    m.look();
    assert!(!strict || m.events("fx_plan_stopped") == 1);
    assert_eq!(closes_sent(&m), 1);
    m
}

/// A close that is not known, while the position holds another quantity than the close was for (half of it is gone, and the rest of the
/// close may still fill): no stop for what is read is put (it would stay on a position that is gone), and the screen says none rests.
#[test]
fn no_stop_is_put_again_on_a_quantity_the_close_was_not_for() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.later(BAR);
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    m.desk.fake.positions.borrow_mut()[0]["quantity"] = json!("50");
    let stops = |m: &Marked| {
        m.desk
            .fake
            .placed()
            .iter()
            .filter(|o| o["order_type"]["kind"] == "STOP")
            .count()
    };
    let before = stops(&m);
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stops(&m), before, "no stop for 50 is put");
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "CLOSE_UNKNOWN", "{row}");
    assert_eq!(row["stop"], "MISSING", "{row}");
    assert!(m.events("fx_auto_stop_not_put_size_differs") >= 1);
}

/// The first look after the close is not known says so, and the stop that was taken off for it is put again.
#[test]
fn a_close_with_no_record_is_waited_for_however_long_and_the_person_is_told_at_the_first_look() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    assert_eq!(
        m.events("fx_auto_exit_unsettled"),
        1,
        "told at the first look"
    );
    // Days of looks: no second close, whatever the broker's list says (none, none that can be read), and said once.
    for round in 0..200 {
        if round == 100 {
            m.desk.fake.list_fails.set(true);
        }
        m.desk.later(NO_RECORD_FOR_MS);
        m.look();
    }
    assert_eq!(closes_sent(&m), 1, "no second close while it is not known");
    assert_eq!(m.events("fx_auto_exit_unsettled"), 1, "said once");
    assert!(
        !m.lines("step")
            .iter()
            .any(|l| l["set"]["reason"] == "NO_RECORD"),
        "never written off as not taken"
    );
    // Told, and the words carry no pair, account or number.
    let (subject, text) = told_of(&json!({"event": "fx_auto_exit_unsettled"})).unwrap();
    assert!(subject.contains("決済") && !text.chars().any(|c| c.is_ascii_digit()));
    // A start again forgets that it told (nothing of it is written down): told again at the first look.
    super::super::auto::restarted();
    m.desk.later(31_000);
    m.look();
    assert_eq!(m.events("fx_auto_exit_unsettled"), 2);
}

fn stop_orders(m: &Marked) -> Vec<Value> {
    m.desk
        .fake
        .placed()
        .into_iter()
        .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] == "STOP")
        .collect()
}

/// The stop that was taken off for the close is put again at the value it had, on the same position, for the size
/// the position has: once for the close that is not known, however many looks there are.
#[test]
fn the_stop_taken_off_for_a_close_not_known_is_put_again_once_at_the_same_value() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    let held = m.desk.fake.positions.borrow()[0].clone();
    // The first look (the one of the helper) put it: the one position, the entry's own value, the size held.
    let stops = stop_orders(&m);
    assert_eq!(stops.len(), 1, "{stops:#?}");
    assert_eq!(stops[0]["order_type"]["stop_price"], "149.707");
    assert_eq!(stops[0]["close"]["positions"][0]["id"], held["position_id"]);
    assert_eq!(stops[0]["quantity"], held["quantity"]);
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "RESTING");
    assert_eq!(standing(&m)[0]["exit_unsettled"]["kind"], "CLOSE_UNKNOWN");
    for _ in 0..20 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(
        stop_orders(&m).len(),
        1,
        "once for the close, not at every look"
    );
    assert_eq!(closes_sent(&m), 1);
}

#[test]
fn a_stop_put_again_whose_answer_is_lost_is_not_put_again_and_is_said_to_be_unverified() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.later(BAR);
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    // The next order (the stop put again) is taken and its answer is lost.
    m.desk.fake.lose_answer.set(true);
    m.desk.later(16_000);
    m.look();
    for _ in 0..10 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 1, "never sent a second time");
    let row = standing(&m)[0].clone();
    assert!(
        ["RESTING", "UNVERIFIED"].contains(&row["exit_unsettled"]["stop"].as_str().unwrap()),
        "{row}"
    );
}

/// The broker refuses the stop put again (as it does while the close that is not known still rests, which holds the
/// size): it is not put again at every look.
#[test]
fn a_stop_put_again_that_the_broker_refuses_is_not_put_again_at_every_look() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.later(BAR);
    m.desk.fake.drop_order.set(true);
    m.desk.fake.refuse_guards.set(50);
    *m.desk.fake.refuse_class.borrow_mut() = Some("VALUE".to_owned());
    m.call(&mark(), &signal(false, T0 + BAR));
    for _ in 0..20 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 1, "one try for the close not known");
    assert_eq!(closes_sent(&m), 1);
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "MISSING");
}

#[test]
fn no_stop_is_put_where_the_rules_gave_none_or_the_rate_is_past_it() {
    let _one = super::super::auto::one_worker();
    // The rules gave no stop.
    let m = Marked::new();
    let mut no_stop = signal(true, T0);
    no_stop.stop = None;
    no_stop.take = None;
    m.call(&mark(), &no_stop);
    // The bare limit fills (the fake fills only the ones that go with a stop).
    m.desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.007");
    {
        let mut orders = m.desk.fake.orders.borrow_mut();
        orders[0]["state"] = json!("FILLED");
        orders[0]["filled_quantity"] = json!("100");
        orders[0]["avg_price"] = json!("150.007");
    }
    m.desk.fake.fills.borrow_mut().push(json!({
        "fill_id": "f9", "client_id": m.desk.fake.orders.borrow()[0]["client_id"], "side": "BUY",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "quantity": "100", "price": "150.007",
        "fee": "0", "at": "2026-11-27T00:00:01.25Z", "position_id": "p9",
        "position_effect": "OPEN", "realized_pnl": null,
    }));
    m.desk.later(1_000);
    m.look();
    m.desk.later(BAR);
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    m.desk.later(16_000);
    m.look();
    assert!(stop_orders(&m).is_empty());
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "NONE");
    // The rate is already below the stop's value (the long's stop is at 149.707): not put, and said.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.later(BAR);
    m.desk
        .fake
        .rate("USD_JPY", "149.600", "149.604", m.desk.fake.now.get());
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(false, T0 + BAR));
    m.desk.later(16_000);
    m.look();
    assert!(stop_orders(&m).is_empty(), "{:#?}", stop_orders(&m));
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "NOT_PLACEABLE");
    assert_eq!(m.events("fx_auto_exit_unsettled"), 1, "still said");
}

/// While the close is not known the person may close the position by hand: nothing here stands in the way, and
/// when the position is gone the entry is over (nothing more is put or sent).
#[test]
fn a_position_closed_by_hand_while_a_close_is_not_known_ends_the_wait() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    m.desk.fake.positions.borrow_mut().clear();
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(closes_sent(&m), 1);
    // Nothing stands any more but the stop put meanwhile, which may rest with no position: shown, told, not cancelled.
    let rows = standing(&m);
    assert!(
        rows.iter()
            .all(|r| r["stands"] == "OVER" && r["exit_unsettled"]["kind"] == "STOP_LEFT"),
        "{rows:?}"
    );
    assert_eq!(m.events("fx_auto_stop_left"), 1);
    assert_eq!(m.lines("gone").len(), 1);
    let stops = stop_orders(&m).len();
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), stops, "nothing more is put");
}

#[test]
fn a_close_found_filled_is_not_sent_again_though_the_position_still_reads() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(true);
    assert!(
        m.desk.fake.positions.borrow().is_empty(),
        "the close was filled"
    );
    m.desk.fake.list_fails.set(false);
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(closes_sent(&m), 1, "found filled: no second close");
    let found = m
        .lines("step")
        .iter()
        .any(|l| l["set"]["state"] == "FILLED");
    assert!(found, "what was found is written");
}

#[test]
fn a_close_the_broker_refused_is_sent_again_at_once() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    let id = m
        .desk
        .fake
        .placed()
        .iter()
        .rfind(|o| o["order_type"]["kind"] == "MARKET" && o["position_effect"] == "CLOSE")
        .unwrap()["client_id"]
        .clone();
    m.desk.fake.orders.borrow_mut().push(json!({
        "client_id": id, "state": "REJECTED", "filled_quantity": "0", "reason": "BROKER_REJECTED",
    }));
    m.desk.later(31_000);
    m.look();
    assert_eq!(closes_sent(&m), 2, "refused: it did not close");
    assert!(m.desk.fake.positions.borrow().is_empty());
    // The stop that was put again is taken off before the close, as the first time.
    let stop = stop_orders(&m);
    assert_eq!(stop.len(), 1, "the stop put again");
    let cancelled = m.desk.fake.calls.borrow().iter().any(|(method, params)| {
        method == "orders.cancel" && params["client_id"] == stop[0]["client_id"]
    });
    assert!(
        cancelled,
        "the stop put again was taken off for the next close"
    );
}

// ---------------------------------------------------------------------------------------
// A part closed: what is sent is what the rules asked for, never "up to what is held"; and a part whose result is
// not known does not leave the lot without its stop.

fn part_orders(m: &Marked) -> Vec<Value> {
    m.desk
        .fake
        .placed()
        .into_iter()
        .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] == "MARKET")
        .collect()
}

/// A trade held with its stop and take-profit, one lot of 100.
fn one_lot() -> Marked {
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    m.desk.later(BAR);
    m
}

#[test]
fn a_part_of_more_than_the_lots_hold_sends_nothing_and_leaves_the_stop_where_it_is() {
    let _one = super::super::auto::one_worker();
    let m = one_lot();
    let cancels = m.methods("orders.cancel");
    let sent = m.desk.fake.placed().len();
    // 150 asked, 100 held.
    m.lot(&mark(), &parted(T0 + BAR, 1.5, "SCALE_OUT"));
    assert_eq!(m.desk.fake.placed().len(), sent, "nothing is sent");
    assert_eq!(
        m.methods("orders.cancel"),
        cancels,
        "the stop is not taken off"
    );
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "OVER_SIZE");
    assert_eq!(m.events("fx_auto_part_over"), 1, "said at once");
    let (subject, text) = told_of(&json!({"event": "fx_auto_part_over"})).unwrap();
    assert!(subject.contains("一部決済") && !text.chars().any(|c| c.is_ascii_digit()));
    assert_eq!(m.desk.fake.positions.borrow()[0]["quantity"], "100");
    // The screen: what was asked, what the ledger says is held; and it is the same after a start again.
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "OVER_SIZE", "{row}");
    assert_eq!(row["wanted"], "150");
    assert_eq!(row["held"], "100");
    assert_eq!(row["since"], T0 + BAR);
    assert!(row["stop"].is_null());
    super::super::auto::restarted();
    assert_eq!(standing(&m)[0]["exit_unsettled"]["kind"], "OVER_SIZE");
    // A part that is not more than held is sent after it, and the field is gone.
    m.desk.later(BAR);
    m.lot(&mark(), &parted(T0 + 2 * BAR, 0.5, "SCALE_OUT"));
    assert_eq!(part_orders(&m).len(), 1);
    assert_eq!(part_orders(&m)[0]["quantity"], "50");
    assert!(standing(&m)[0]["exit_unsettled"].is_null());
}

#[test]
fn the_over_size_stays_until_the_trade_is_over() {
    let _one = super::super::auto::one_worker();
    let m = one_lot();
    m.lot(&mark(), &parted(T0 + BAR, 2.0, "SCALE_OUT"));
    for _ in 0..5 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(standing(&m)[0]["exit_unsettled"]["kind"], "OVER_SIZE");
    // The exit that ends the trade decided after it closes the position: no entry stands, so nothing is shown.
    m.desk.later(BAR);
    m.record.set(Some((false, T0 + 3 * BAR)));
    m.call(&mark(), &signal(false, T0 + 3 * BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
    assert!(standing(&m).is_empty());
}

#[test]
fn a_part_asked_for_is_sent_for_exactly_that_size_and_another_position_is_left_alone() {
    let _one = super::super::auto::one_worker();
    let big = Auto {
        size: "200".to_owned(),
        ..mark()
    };
    let m = Marked::new();
    m.call(&big, &signal(true, T0));
    // A position of the same pair that the signals did not make.
    m.desk
        .fake
        .holds("other", "USD_JPY", "BUY", "500", "150.000");
    m.desk.later(BAR);
    m.lot(&big, &parted(T0 + BAR, 0.5, "SCALE_OUT"));
    let closes = part_orders(&m);
    assert_eq!(closes.len(), 1);
    assert_eq!(closes[0]["quantity"], "100", "200 held, 0.5 of 200");
    assert_eq!(closes[0]["close"]["positions"][0]["id"], "p0");
    let quantities: Vec<String> = m
        .desk
        .fake
        .positions
        .borrow()
        .iter()
        .map(|p| format!("{}:{}", p["position_id"], p["quantity"]))
        .collect();
    assert!(
        quantities.contains(&"\"other\":\"500\"".to_owned()),
        "{quantities:?}"
    );
    // More than the rules' lot holds is refused though the other position could cover it.
    m.desk.later(BAR);
    m.lot(&big, &parted(T0 + 2 * BAR, 1.0, "SCALE_OUT"));
    assert_eq!(part_orders(&m).len(), 1, "nothing more");
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "OVER_SIZE");
}

#[test]
fn a_part_is_not_sent_while_a_close_or_an_entry_of_the_binding_has_no_known_result() {
    let _one = super::super::auto::one_worker();
    // A part whose result is not known.
    let m = one_lot();
    m.desk.fake.drop_order.set(true);
    m.lot(&mark(), &parted(T0 + BAR, 0.5, "SCALE_OUT"));
    assert_eq!(part_orders(&m).len(), 1);
    m.desk.later(BAR);
    m.lot(&mark(), &parted(T0 + 2 * BAR, 0.25, "SCALE_OUT"));
    assert_eq!(
        part_orders(&m).len(),
        1,
        "no second part while the first is not known"
    );
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "CLOSE_UNSETTLED");
    // An exit whose result is not known.
    let m = exit_with_no_answer(false);
    let sent = m.desk.fake.placed().len();
    m.lot(&mark(), &parted(m.desk.fake.now.get(), 0.5, "SCALE_OUT"));
    assert_eq!(m.desk.fake.placed().len(), sent);
    // An entry whose result is not known.
    let m = Marked::new();
    m.desk.fake.drop_order.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(BAR);
    m.lot(&mark(), &parted(T0 + BAR, 0.5, "SCALE_OUT"));
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "ORDER_UNSETTLED");
    assert!(part_orders(&m).is_empty());
}

/// The stops put for a part of a lot whose result is not known, by what the list of positions says: the quantity the rules meant to
/// leave, or the quantity before the part (and then the person is told that the rest may have none), and none for any other.
/// (`part`: the fraction of the lot closed; the lot is 100.)
fn a_part_not_known(part: f64, listed: Option<&str>, reached: bool) -> Marked {
    let m = one_lot();
    if reached {
        m.desk.fake.hide_record.set(true);
    } else {
        m.desk.fake.drop_order.set(true);
    }
    m.lot(&mark(), &parted(T0 + BAR, part, "SCALE_OUT"));
    assert_eq!(part_orders(&m).len(), 1);
    if let Some(listed) = listed {
        m.desk.fake.positions.borrow_mut()[0]["quantity"] = json!(listed);
    }
    m
}

fn stops_after(m: &Marked, before: usize) -> Vec<Value> {
    m.desk.fake.placed()[before..]
        .iter()
        .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] != "MARKET")
        .cloned()
        .collect()
}

fn looks(m: &Marked) {
    m.desk.later(16_000);
    m.look();
    for _ in 0..10 {
        m.desk.later(31_000);
        m.look();
    }
}

/// The part's answer is lost and the list shows the lot as it was before the part (the part did not reach the broker, or the list
/// is behind): a stop is put once for what the plan meant to leave, the part is never sent again, and the person is told that the
/// rest may have none.
#[test]
fn a_part_with_no_answer_and_the_lot_as_it_was_has_the_stop_put_for_what_was_meant_to_be_left_once()
{
    let _one = super::super::auto::one_worker();
    let m = a_part_not_known(0.5, None, false);
    assert_eq!(
        m.desk.fake.positions.borrow()[0]["quantity"],
        "100",
        "the part did not reach the broker"
    );
    let before = m.desk.fake.placed().len();
    looks(&m);
    let after = stops_after(&m, before);
    assert_eq!(after.len(), 1, "{after:#?}");
    assert_eq!(after[0]["order_type"]["kind"], "OCO", "stop and take");
    assert_eq!(after[0]["quantity"], "50", "what the plan meant to leave");
    assert_eq!(after[0]["order_type"]["stop_price"], "149.707");
    assert_eq!(after[0]["close"]["positions"][0]["id"], "p0");
    assert_eq!(part_orders(&m).len(), 1, "the part is not sent again");
    assert_eq!(m.events("fx_auto_part_unsettled"), 1, "told once");
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "PART_UNKNOWN", "{row}");
    assert_eq!(row["stop"], "RESTING");
    assert_eq!(row["stop_short"], true, "the rest of the lot may have none");
    assert_eq!(row["stop_size"], "50");
    // A start again forgets what was kept in memory: the field is read off the two sizes of the row, and what is told is the same.
    super::super::auto::restarted();
    m.desk.later(31_000);
    m.look();
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop_short"], true, "{row}");
    let told: Vec<Value> = m
        .log
        .borrow()
        .iter()
        .filter(|l| l["event"] == "fx_auto_part_unsettled")
        .cloned()
        .collect();
    assert_eq!(told.len(), 2, "told once, and once after a start again");
    assert!(
        told.iter().all(|l| l["stop"] == "RESTING_SHORT"),
        "{told:?}"
    );
    // The list comes to show what is left: the stop is then for the whole of it.
    m.desk.fake.positions.borrow_mut()[0]["quantity"] = json!("50");
    m.desk.later(31_000);
    m.look();
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop_short"], false, "{row}");
}

/// A part of 30 out of 100 whose result is not known: 70 is what is meant to be left. List at 70: a stop of 70. List at 100: a
/// stop of 70, and the 30 are said to have none. List at any other quantity: no stop.
#[test]
fn a_part_of_thirty_out_of_a_hundred_is_given_a_stop_of_seventy_or_none() {
    let _one = super::super::auto::one_worker();
    for (listed, reached, stops, short) in [
        (None, true, Some("70"), false),
        (None, false, Some("70"), true),
        (Some("60"), false, None, false),
        (Some("80"), true, None, false),
        (Some("30"), false, None, false),
    ] {
        let m = a_part_not_known(0.3, listed, reached);
        let before = m.desk.fake.placed().len();
        looks(&m);
        let put = stops_after(&m, before);
        let what = format!("listed {listed:?} reached {reached}: {put:#?}");
        assert_eq!(put.len(), usize::from(stops.is_some()), "{what}");
        let row = standing(&m)[0]["exit_unsettled"].clone();
        assert_eq!(row["kind"], "PART_UNKNOWN", "{what}: {row}");
        if let Some(size) = stops {
            assert_eq!(put[0]["quantity"], size, "{what}");
            assert_eq!(row["stop"], "RESTING", "{what}");
            assert_eq!(row["stop_short"], short, "{what}");
        } else {
            assert_eq!(row["stop"], "MISSING", "{what}: {row}");
            assert_eq!(row["stop_not_put"], "SIZE_DIFFERS", "{what}");
        }
        assert_eq!(
            part_orders(&m).len(),
            1,
            "{what}: the part is not sent again"
        );
        assert_eq!(m.events("fx_auto_part_unsettled"), 1, "{what}: told once");
        assert_eq!(
            m.desk.fake.placed().len() - before,
            put.len(),
            "{what}: no new order"
        );
    }
}

/// The part reached the broker and its answer is lost, the list shows what is left: a stop for that, once. The part found filled
/// later changes nothing more.
#[test]
fn a_part_reached_and_not_known_has_the_stop_put_for_what_is_left_and_nothing_more_when_it_is_known()
 {
    let _one = super::super::auto::one_worker();
    let m = a_part_not_known(0.5, None, true);
    assert_eq!(m.desk.fake.positions.borrow()[0]["quantity"], "50");
    let before = m.desk.fake.placed().len();
    looks(&m);
    let put = stops_after(&m, before);
    assert_eq!(put.len(), 1, "{put:#?}");
    assert_eq!(
        put[0]["quantity"], "50",
        "never more than the position holds"
    );
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop_short"], false, "{row}");
    // The record comes to be read as filled: nothing more is put.
    m.desk.fake.orders.borrow_mut().iter_mut().for_each(|o| {
        o.as_object_mut().unwrap().remove("x-hidden");
    });
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stops_after(&m, before).len(), 1);
    assert!(standing(&m)[0]["exit_unsettled"].is_null(), "known now");
    assert_eq!(part_orders(&m).len(), 1);
}

/// The quantity the rules meant to leave is not read: none is made up from the list, and nothing is put.
#[test]
fn the_size_of_the_stop_for_a_part_is_never_made_up_from_the_list() {
    let d = |n: i64| Some(Decimal::from(n));
    let part_stop_size = super::super::auto::part_stop_size;
    assert_eq!(
        part_stop_size(None, d(30), Decimal::from(70), false),
        Err("SIZE_UNKNOWN")
    );
    assert_eq!(
        part_stop_size(None, d(30), Decimal::from(70), true),
        Err("SIZE_UNKNOWN")
    );
    assert_eq!(
        part_stop_size(d(70), d(30), Decimal::from(70), false),
        Ok((Decimal::from(70), false))
    );
    assert_eq!(
        part_stop_size(d(70), d(30), Decimal::from(100), false),
        Ok((Decimal::from(70), true))
    );
    assert_eq!(
        part_stop_size(d(70), d(30), Decimal::from(100), true),
        Ok((Decimal::from(100), false))
    );
    assert_eq!(
        part_stop_size(d(70), None, Decimal::from(100), false),
        Err("SIZE_DIFFERS")
    );
    assert_eq!(
        part_stop_size(d(70), d(30), Decimal::from(60), false),
        Err("SIZE_DIFFERS")
    );
    assert_eq!(
        part_stop_size(d(70), d(30), Decimal::from(30), true),
        Err("SIZE_DIFFERS")
    );
}

#[test]
fn a_stop_not_verified_is_one_put_for_this_close_not_an_older_plans() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    // An older protect plan of the entry whose answer was never known must not colour this close's field.
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_ne!(row["stop"], "UNVERIFIED", "{row}");
}

/// The stop put for a part not known is refused by the broker: it is tried once for that part, not at every look.
#[test]
fn a_stop_put_again_for_a_part_that_the_broker_refuses_is_not_put_again_at_every_look() {
    let _one = super::super::auto::one_worker();
    let m = a_part_not_known(0.5, None, false);
    let before = m.desk.fake.placed().len();
    m.desk.fake.refuse_guards.set(50);
    *m.desk.fake.refuse_class.borrow_mut() = Some("VALUE".to_owned());
    m.desk.later(16_000);
    m.look();
    for _ in 0..20 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(
        stops_after(&m, before).len(),
        1,
        "one try for the part not known"
    );
    assert_eq!(part_orders(&m).len(), 1);
}

// ---------------------------------------------------------------------------------------
// An answer that does not say "not taken" is not read as "not taken": the entry is looked up, and nothing new is
// sent for the binding until the look-up settles it.

/// An entry whose `orders.place` is answered as `wire`; `taken` is whether the broker took the order all the same.
fn entry_answered(taken: bool, wire: Result<Value, qrp_provider::session::CallError>) -> Marked {
    let m = Marked::new();
    *m.desk.fake.answer_as.borrow_mut() = Some((taken, wire));
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    m
}

/// The binding is called once more, and looked at again and again with the Service started again between, for as long
/// as the window of "no record" has not passed: no entry is sent.
fn nothing_new_goes(m: &Marked, rounds: i64, what: &str) {
    m.desk.later(4_000);
    m.call(&mark(), &signal(true, T0 + 20_000));
    assert_eq!(entries_sent(m), 1, "{what}: the call that comes");
    for round in 0..rounds {
        super::super::auto::restarted();
        m.desk.later(31_000);
        m.look();
        assert_eq!(entries_sent(m), 1, "{what}: round {round}");
    }
}

#[test]
fn an_entry_answered_with_what_does_not_say_it_was_not_taken_is_looked_up_and_not_sent_again() {
    let _one = super::super::auto::one_worker();
    let answers = || -> Vec<(&'static str, Result<Value, qrp_provider::session::CallError>)> {
        vec![
            ("INTERNAL", wire_error("INTERNAL", false)),
            ("INTERNAL retryable", wire_error("INTERNAL", true)),
            ("a code no one knows", wire_error("SOMETHING_NEW", false)),
            ("a retryable code no one knows", wire_error("SOMETHING_NEW", true)),
            ("the connection ended", Err(qrp_provider::session::CallError::Closed("eof".to_owned()))),
            ("a line cut off (an answer with no fields)", Ok(json!({}))),
            ("an answer that is not a record", Ok(json!({"ok": true}))),
            ("an answer with no name of the order", Ok(json!({"state": "FILLED", "filled_quantity": "100"}))),
        ]
    };
    for taken in [true, false] {
        for (what, wire) in answers() {
            let m = entry_answered(taken, wire);
            // Not "refused": the plan is not written off as not sent.
            assert_eq!(m.lines("skip").len(), 0, "{what} taken={taken}");
            nothing_new_goes(&m, 10, &format!("{what} taken={taken}"));
            if taken {
                // The broker's record shows it: the entry is the binding's, and the call that came is not sent.
                assert_eq!(entries_sent(&m), 1, "{what}");
                assert_eq!(m.lines("skip")[0]["reason"], "HELD", "{what}");
            } else {
                // The broker has none, and says so, for as long as the window needs: only then it is let go.
                m.desk.later(NO_RECORD_FOR_MS);
                for _ in 0..3 {
                    m.desk.later(31_000);
                    m.look();
                }
                assert_eq!(m.lines("gone").len(), 1, "{what}");
                m.call(&mark(), &signal(true, m.desk.fake.now.get()));
                assert_eq!(entries_sent(&m), 2, "{what}: let go, a new call goes");
            }
        }
    }
}

#[test]
fn an_entry_the_provider_plainly_refused_is_not_waited_for() {
    let _one = super::super::auto::one_worker();
    let m = entry_answered(false, wire_error("BROKER_REJECTED", false));
    assert!(m.lines("gone").is_empty());
    m.desk.later(31_000);
    m.look();
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(
        entries_sent(&m),
        2,
        "a refusal says nothing is open: the next call goes"
    );
}

/// The broker's record of the entry says it is cancelled, and says nothing of how much was filled: that is not "0
/// filled", so the entry is not written off, and no new one goes, until the number comes.
#[test]
fn a_cancelled_entry_with_no_filled_quantity_is_not_read_as_nothing_filled() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.lose_answer.set(true);
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    {
        let mut orders = m.desk.fake.orders.borrow_mut();
        orders[0]["state"] = json!("CANCELLED");
        orders[0].as_object_mut().unwrap().remove("filled_quantity");
    }
    for _ in 0..6 {
        m.desk.later(31_000);
        m.look();
        m.call(&mark(), &signal(true, m.desk.fake.now.get()));
        assert_eq!(entries_sent(&m), 1, "the quantity filled is not known");
    }
    // The number comes (nothing filled): the entry is over, and the binding is free.
    m.desk.fake.orders.borrow_mut()[0]["filled_quantity"] = json!("0");
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(entries_sent(&m), 2, "the call that waited goes now");
}

// ---------------------------------------------------------------------------------------
// What the screen shows beside the stop that was put again, and what is told of a part not known.

#[test]
fn the_field_of_a_close_not_known_says_the_size_of_the_stop_and_of_the_position_last_read() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "CLOSE_UNKNOWN", "{row}");
    assert_eq!(row["stop"], "RESTING", "{row}");
    assert_eq!(row["stop_size"], "100", "{row}");
    assert_eq!(row["position_size"], "100", "{row}");
    assert_eq!(
        row["position_checked_at"],
        json!(m.desk.fake.now.get()),
        "the time of the last look"
    );
    // A start again forgets what was read (memory only); the next look reads it again.
    super::super::auto::restarted();
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert!(
        row["position_size"].is_null() && row["position_checked_at"].is_null(),
        "{row}"
    );
    assert_eq!(row["stop_size"], "100", "the stop's size is in the ledger");
    m.desk.later(31_000);
    m.look();
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["position_size"], "100", "{row}");
}

#[test]
fn the_field_of_a_part_not_known_says_the_size_of_the_stop_and_the_person_is_told_of_the_part() {
    let _one = super::super::auto::one_worker();
    let m = one_lot();
    m.desk.fake.drop_order.set(true);
    m.lot(&mark(), &parted(T0 + BAR, 0.5, "SCALE_OUT"));
    m.desk.later(16_000);
    m.look();
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "PART_UNKNOWN", "{row}");
    assert_eq!(row["stop_size"], "50", "what the plan meant to leave");
    assert_eq!(
        row["position_size"], "100",
        "the part did not reach the broker"
    );
    assert_eq!(row["stop"], "RESTING");
    assert!(row["position_checked_at"].is_i64(), "{row}");
    // Told as a part (not as a close), once.
    assert_eq!(m.events("fx_auto_part_unsettled"), 1);
    assert_eq!(m.events("fx_auto_exit_unsettled"), 0);
    let (subject, text) =
        told_of(&json!({"event": "fx_auto_part_unsettled", "stop": "RESTING_SHORT"})).unwrap();
    assert!(subject.contains("一部決済"), "{subject}");
    assert!(text.contains("結果を確かめられていません"), "{text}");
    assert!(
        text.contains("損切りが付いていないかもしれません"),
        "{text}"
    );
    assert!(
        !text.chars().any(|c| c.is_ascii_digit()),
        "no number goes out"
    );
}

/// A row written when a missing number was written as 0: the entry is partly filled and no number above zero says
/// how much. The size held is not made up from the size ordered: the binding waits, and nothing new is sent.
#[test]
fn a_partly_filled_entry_with_no_number_above_zero_is_not_read_as_the_size_ordered() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.desk.fake.lose_answer.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    {
        let mut orders = m.desk.fake.orders.borrow_mut();
        orders[0]["state"] = json!("PARTIALLY_FILLED");
        orders[0]["filled_quantity"] = json!("0");
    }
    for _ in 0..4 {
        m.desk.later(31_000);
        m.look();
        m.call(&mark(), &signal(true, m.desk.fake.now.get()));
        assert_eq!(entries_sent(&m), 1, "the size held is not known");
    }
    assert!(
        m.lines("skip").iter().all(|s| s["reason"] != "HELD"),
        "not read as held"
    );
    // The number comes: what it says is what is held.
    m.desk.fake.orders.borrow_mut()[0]["filled_quantity"] = json!("40");
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    m.call(&mark(), &signal(true, m.desk.fake.now.get()));
    assert_eq!(entries_sent(&m), 1);
    assert!(m.lines("skip").iter().any(|s| s["reason"] == "HELD"));
}

// ---------------------------------------------------------------------------------------
// The stop taken off for an exit had been partly filled; what a lot filled is, when the number is not there.

/// The stop that was put again was reached in part before the next exit took it off: that exit is not sent at the
/// size it was made for; a later look reads what is left of the position and makes the exit again.
#[test]
fn an_exit_whose_cancelled_stop_had_been_partly_filled_is_not_sent_at_the_size_made_for() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(false);
    let first = m
        .desk
        .fake
        .placed()
        .iter()
        .rfind(|o| o["order_type"]["kind"] == "MARKET" && o["position_effect"] == "CLOSE")
        .unwrap()["client_id"]
        .clone();
    // The close was refused by the broker (so a new exit is made at the next look).
    m.desk.fake.orders.borrow_mut().push(json!({
        "client_id": first, "state": "REJECTED", "filled_quantity": "0", "reason": "BROKER_REJECTED",
    }));
    let stop = stop_orders(&m);
    assert_eq!(stop.len(), 1, "the stop put again");
    for order in m.desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == stop[0]["client_id"] {
            order["filled_quantity"] = json!("30");
        }
    }
    m.desk.later(31_000);
    m.look();
    let codes = |m: &Marked| -> Vec<String> {
        m.lines("note")
            .iter()
            .filter_map(|l| l["stopped"]["code"].as_str().map(str::to_owned))
            .collect()
    };
    assert!(
        codes(&m).iter().any(|c| c == "CANCEL_PART_FILLED"),
        "{:?}",
        codes(&m)
    );
    assert_eq!(closes_sent(&m), 1, "no close at the size made for");
    let said: Vec<String> = m
        .lines("note")
        .iter()
        .filter_map(|l| l["stopped"]["message"].as_str().map(str::to_owned))
        .collect();
    assert!(
        said.iter()
            .any(|t| t.contains("読み直して、あとで出し直します")),
        "{said:?}"
    );
    assert!(
        said.iter().all(|t| !t.contains("もう一度押してください")),
        "{said:?}"
    );
    // Later looks read the position again and make the exit again.
    for _ in 0..6 {
        m.desk.later(31_000);
        m.look();
    }
    assert!(closes_sent(&m) >= 2, "the exit is made again");
}

#[test]
fn what_a_filled_order_filled_is_the_size_ordered_before_the_fills_kept() {
    let step = |filled: Value, fills: Value| json!({"state": "FILLED", "size": "100", "filled": filled, "fills": fills});
    let lot = super::super::auto::lot_filled;
    // A number above zero, as written.
    assert_eq!(
        lot(&step(json!("100"), json!([]))),
        Some(Decimal::from(100))
    );
    // No number (or 0): the size ordered, though the fills kept are only some of them.
    let some = json!([{"quantity": "40"}]);
    assert_eq!(
        lot(&step(json!("0"), some.clone())),
        Some(Decimal::from(100))
    );
    assert_eq!(
        lot(&step(Value::Null, some.clone())),
        Some(Decimal::from(100))
    );
    // No size either: the fills.
    let mut no_size = step(json!("0"), some);
    no_size["size"] = Value::Null;
    assert_eq!(lot(&no_size), Some(Decimal::from(40)));
    // A partial fill with no number above zero: not known.
    let mut part = step(json!("0"), json!([]));
    part["state"] = json!("PARTIALLY_FILLED");
    assert_eq!(lot(&part), None);
}

/// 2026-12-31: while the ledger cannot be read no entry is sent for a signal and nothing is judged from it; the entry
/// whose result was not known is still the one that stops the next when it can be read again.
#[test]
fn nothing_is_sent_for_a_signal_while_the_ledger_cannot_be_read() {
    use super::super::tests::unread::{readable, unreadable};
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    // The entry was taken, its record is not shown and the list cannot be read: its result stays unknown.
    m.desk.fake.list_fails.set(true);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    m.desk.later(16_000);
    m.look();
    let look = |m: &Marked| {
        tick(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        )
    };
    let called_again = |m: &Marked, decided: i64| {
        m.bind(Some(&mark()));
        called(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &mark(),
            &signal(true, decided),
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        )
    };
    let ledger = ledger(m.desk.dir.path(), "a9");
    let aside = unreadable(&ledger);
    m.desk.later(44_000);
    let refused = called_again(&m, T0 + 60_000);
    assert!(
        matches!(&refused, Err(r) if r.status == 503),
        "the call is not decided"
    );
    assert!(look(&m).is_err(), "a look judges nothing from it");
    // The process is started again meanwhile.
    super::super::auto::restarted();
    super::super::forgotten(&ledger.dir);
    assert!(look(&m).is_err());
    assert_eq!(entries_sent(&m), 1, "no second entry");
    // Readable again: the entry whose result is not known holds the next one back.
    readable(&aside);
    m.desk.later(1_000);
    assert!(called_again(&m, m.desk.fake.now.get()).is_ok());
    assert_eq!(entries_sent(&m), 1, "never doubled");
    // Its time ends: written off as not sent, for the entry whose result is not known.
    m.desk.later(BAR + 1_000);
    m.look();
    assert_eq!(entries_sent(&m), 1);
    assert_eq!(m.lines("skip").last().unwrap()["reason"], "ORDER_UNSETTLED");
}

/// The ledger can be read again: until a look has asked after the entry whose result is not known, no entry of its binding
/// is sent, however many calls come first (the first moment it is readable is no moment to send on a guess).
#[test]
fn no_entry_is_sent_right_after_the_ledger_can_be_read_again_until_the_look_has_settled_the_unknown_one()
 {
    use super::super::tests::unread::{readable, unreadable};
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.list_fails.set(true);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    m.desk.later(16_000);
    m.look();
    let ledger = ledger(m.desk.dir.path(), "a9");
    let aside = unreadable(&ledger);
    m.desk.later(1_000);
    super::super::auto::restarted();
    super::super::forgotten(&ledger.dir);
    readable(&aside);
    // Readable, and no look has been made since: three calls, none is sent.
    for n in 1..=3 {
        m.desk.later(1_000);
        m.bind(Some(&mark()));
        let decided = m.desk.fake.now.get();
        let _ = called(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &mark(),
            &signal(true, decided),
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        );
        assert_eq!(entries_sent(&m), 1, "call {n}: not doubled");
    }
    // A look that still cannot ask the broker settles nothing: still none.
    m.desk.later(1_000);
    m.look();
    assert_eq!(entries_sent(&m), 1);
    // The broker can be asked and shows the order: its result is known, and what was asked for is not sent a second time.
    m.desk.fake.list_fails.set(false);
    m.desk.fake.hide_record.set(false);
    m.desk.later(1_000);
    m.look();
    assert_eq!(entries_sent(&m), 1, "the one entry, once");
}

/// A look of the worker that reads the ledger and then fails for another reason (the positions cannot be read, with a close
/// whose result is not known) has read it: the looks at it, as the worker says them, end the time it could not be read after
/// the time that takes, and not never (a look that found nothing out does not end it).
#[test]
fn a_look_that_fails_for_another_reason_after_the_auto_ledger_was_read_is_a_look_that_read_it() {
    use super::super::tests::unread::{readable, unreadable};
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer(true);
    let said = RefCell::new(Vec::<Value>::new());
    let log = |line: Value| said.borrow_mut().push(line);
    let states = || -> Vec<String> {
        said.borrow()
            .iter()
            .filter(|l| l["event"] == "fx_ledger_unreadable")
            .map(|l| l["state"].as_str().unwrap().to_owned())
            .collect()
    };
    let record = |_: &str, _: &str| m.record.get();
    let ledger = ledger(m.desk.dir.path(), "a9");
    let aside = unreadable(&ledger);
    m.desk.later(1_000);
    let look = |m: &Marked| {
        m.desk.later(30_000);
        super::super::auto::tick_and_say(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &record,
            &log,
            m.desk.fake.now.get(),
        )
    };
    assert!(look(&m));
    assert_eq!(states(), ["begin"]);
    readable(&aside);
    // The positions cannot be read: the look fails (after it read the ledger), at every look.
    m.desk.fake.positions_fail.set(true);
    assert!(
        tick(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &record,
            &log
        )
        .is_err(),
        "the look fails after the ledger was read"
    );
    for _ in 0..12 {
        assert!(look(&m));
    }
    assert_eq!(states(), ["begin", "end"], "it was read at every look");
}

/// The marks cannot be read: an entry that waited is not written off as UNMARKED for good (a file not read is not a mark taken off).
#[test]
fn an_entry_that_waited_is_not_written_off_as_unmarked_while_the_marks_cannot_be_read() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.list_fails.set(true);
    m.desk.fake.hide_record.set(true);
    m.call(&mark(), &signal(true, T0));
    m.desk.later(16_000);
    m.look();
    m.desk.later(44_000);
    m.call(&mark(), &signal(true, T0 + 60_000));
    assert!(m.lines("skip").is_empty(), "it waits");
    // The marks file is put aside and a directory stands in its place.
    let file = m.desk.dir.path().join("fx").join("watch.json");
    let aside = file.with_extension("aside");
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    m.desk.later(1_000);
    let look = tick(
        m.desk.dir.path(),
        &m.desk.account,
        &m.desk.fake,
        &|_, _| m.record.get(),
        &|line| m.log.borrow_mut().push(line),
    );
    assert!(look.is_err());
    assert!(
        m.lines("skip").iter().all(|s| s["reason"] != "UNMARKED"),
        "{:#?}",
        m.lines("skip")
    );
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    m.desk.later(1_000);
    m.look();
    assert!(m.lines("skip").iter().all(|s| s["reason"] != "UNMARKED"));
    assert_eq!(entries_sent(&m), 1);
}

/// The ledger cannot be read while an exit waits to be sent: the position is not closed twice nor left (the exit is looked at
/// again at every look), and what rests at the broker for it (the stop put with the entry) stays. Read three times: for one
/// look (seconds), for the looks of one bar, and for those of several bars.
#[test]
fn an_exit_that_waited_for_the_ledger_is_sent_once_when_it_can_be_read_again() {
    use super::super::tests::unread::{readable, unreadable};
    let _one = super::super::auto::one_worker();
    for (name, looks) in [("seconds", 1), ("one bar", 15), ("several bars", 60)] {
        let m = one_lot();
        // What rests at the broker for the position (the entry carried its stop and take-profit): taken before the window.
        let at_broker = m.desk.fake.orders.borrow().clone();
        assert!(
            at_broker
                .iter()
                .any(|o| !o["protect"].is_null() || o["order_type"]["kind"] == "STOP"),
            "{at_broker:#?}"
        );
        assert_eq!(m.desk.fake.positions.borrow().len(), 1);
        // The exit is decided; nobody could read the ledger.
        m.record.set(Some((false, T0 + BAR)));
        let ledger = ledger(m.desk.dir.path(), "a9");
        let aside = unreadable(&ledger);
        for _ in 0..looks {
            m.desk.later(if looks == 1 { 5_000 } else { 60_000 });
            let look = tick(
                m.desk.dir.path(),
                &m.desk.account,
                &m.desk.fake,
                &|_, _| m.record.get(),
                &|line| m.log.borrow_mut().push(line),
            );
            assert!(look.is_err(), "{name}");
            assert_eq!(
                closes_sent(&m),
                0,
                "{name}: nothing is sent from an unread ledger"
            );
        }
        assert_eq!(
            m.desk.fake.positions.borrow().len(),
            1,
            "{name}: still held"
        );
        assert_eq!(
            *m.desk.fake.orders.borrow(),
            at_broker,
            "{name}: what rests at the broker is not touched"
        );
        // Readable again: the first look closes it, once.
        readable(&aside);
        m.desk.later(1_000);
        m.look();
        assert_eq!(closes_sent(&m), 1, "{name}");
        assert!(m.desk.fake.positions.borrow().is_empty(), "{name}");
        // Looks after it, and after the Service started again, send nothing more.
        for _ in 0..3 {
            m.desk.later(60_000);
            m.look();
        }
        super::super::auto::restarted();
        super::super::forgotten(&ledger.dir);
        m.desk.later(60_000);
        m.look();
        assert_eq!(closes_sent(&m), 1, "{name}: never closed twice");
    }
}

/// The manual worker with no plan open (it sleeps) still finds that the ledger of an account that has only a manual one cannot be
/// read: the state says so, and the worker is woken to look again.
#[test]
fn the_manual_worker_at_rest_finds_a_manual_ledger_that_cannot_be_read() {
    use super::super::tests::unread::{readable, unreadable};
    use qrp_strategy::live::{AccountStore, BoundDraft};
    let _one = super::super::auto::one_worker();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("open");
    let draft = BoundDraft {
        name: "an account".into(),
        provider: "nowhere".into(),
        account: "1".into(),
        currency: "JPY".into(),
        label: None,
        env: Some("PAPER".into()),
        stage: 2,
        budget: None,
        hedging: false,
        ai_trading: false,
        consent_at: "2026-12-19T00:00:00Z".into(),
    };
    let account = AccountStore::new(&root)
        .save(None, &draft, "2026-12-19T00:00:00Z")
        .unwrap();
    let manual = crate::fx_orders::Ledger::new(&root, account.account_id());
    assert!(manual.append(T0, json!({"kind": "note", "n": 1})).is_ok());
    let hub = crate::provider_hub::Hub::open(&root, &root.join("plugins"), "test");
    let live = crate::fx_live::FxLive::new(&root);
    let quiet = |_: &str, _: &str| {};
    let desk: Looked<'_> = (&root, &hub, &quiet);
    crate::fx_orders::sleep_for_test();
    let aside = unreadable(&manual);
    crate::fx_orders::look(&[desk], &live);
    assert!(
        crate::fx_orders::awake_for_test(),
        "found unreadable: the looks go on"
    );
    let answer = crate::fx_orders::ledger_states_for_test(&root, account.account_id());
    assert_eq!(answer["ledgers"]["manual"]["state"], "UNREADABLE");
    readable(&aside);
    crate::fx_orders::reset_look_for_test();
}

/// The worker's look at a ledger that cannot be read says so in the currency log, once when it begins, and keeps looking (a
/// look that failed is made again, and so is one while the time it was not read is open).
#[test]
fn the_worker_says_in_the_log_when_a_ledger_cannot_be_read_and_when_it_can_again() {
    use super::super::tests::unread::{readable, unreadable};
    use qrp_strategy::live::{AccountStore, BoundDraft};
    let _one = super::super::auto::one_worker();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("open");
    let draft = BoundDraft {
        name: "an account".into(),
        provider: "nowhere".into(),
        account: "1".into(),
        currency: "JPY".into(),
        label: None,
        env: Some("PAPER".into()),
        stage: 2,
        budget: None,
        hedging: false,
        ai_trading: false,
        consent_at: "2026-12-19T00:00:00Z".into(),
    };
    let account = AccountStore::new(&root)
        .save(None, &draft, "2026-12-19T00:00:00Z")
        .unwrap();
    let line = json!({"kind": "plan", "id": "p1", "at": T0, "pair": "USD_JPY",
        "auto": {"role": "entry", "strategy": {"id": "s1", "version": 1}, "decided": T0,
            "until": T0 + 60_000},
        "steps": [{"kind": "MARKET", "side": "BUY", "size": "1"}]});
    let ledger = ledger(&root, account.account_id());
    assert!(ledger.append(T0, line).is_ok());
    let hub = crate::provider_hub::Hub::open(&root, &root.join("plugins"), "test");
    let live = crate::fx_live::FxLive::new(&root);
    let told = std::cell::RefCell::new(Vec::<String>::new());
    let tell = |subject: &str, _: &str| told.borrow_mut().push(subject.to_owned());
    let desk: Looked<'_> = (&root, &hub, &tell);
    let events = || -> Vec<String> {
        let mut lines = Vec::new();
        for file in std::fs::read_dir(root.join("fx").join("log"))
            .into_iter()
            .flatten()
        {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for line in text.lines() {
                let line: Value = serde_json::from_str(line).unwrap();
                if line["event"] == "fx_ledger_unreadable" {
                    lines.push(line["state"].as_str().unwrap().to_owned());
                }
            }
        }
        lines
    };
    let aside = unreadable(&ledger);
    for _ in 0..3 {
        nudge();
        look(&[desk], &live);
        assert!(awake(), "a look that failed is made again");
    }
    assert_eq!(events(), ["begin"], "once, not at every look");
    readable(&aside);
    nudge();
    look(&[desk], &live);
    nudge();
    look(&[desk], &live);
    // Read again, but not for long enough yet for the time it was not read to be over: no end line, and the looks go on (the
    // end is said by a look, and the worker does not sleep before it; the end itself is in the test of the looks).
    assert_eq!(events(), ["begin"]);
    assert!(awake(), "the looks go on while that time is open");
    assert!(told.borrow().is_empty(), "not told for a short time");
}

/// What a month that is gone does to the signals of a marked binding, with no result unknown anywhere: the month with the entry
/// of the position held is taken away. The exit and the next entry are not sent (the exit would not find its position, and the
/// entry would be a second one), nothing the broker holds (the position, its stop and take-profit) is taken off, and the worker
/// says the ledger is missing, once, and tells the person after a while.
#[test]
fn a_month_with_the_entry_of_a_held_position_gone_stops_the_exit_and_the_next_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert!(m.look(), "a position is held");
    assert_eq!(m.desk.fake.positions.borrow().len(), 1);
    let sent = m.desk.fake.placed().len();
    // The folder is moved (the month files with it).
    let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
    let aside = dir.with_extension("aside");
    std::fs::rename(&dir, &aside).unwrap();
    let missing = |answer: Result<(), Response>| {
        let (status, body) = body(Err(answer.expect_err("not sent")));
        (status, body["error"]["code"].clone())
    };
    let try_call = |signal: &Signal| {
        m.bind(Some(&mark()));
        m.record.set(Some((signal.entry, signal.decided)));
        called(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &mark(),
            signal,
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        )
    };
    m.desk.later(2 * BAR);
    assert_eq!(
        missing(try_call(&signal(false, T0 + 2 * BAR))),
        (503, json!("FX_LEDGER_MISSING"))
    );
    m.desk.later(BAR);
    assert_eq!(
        missing(try_call(&signal(true, T0 + 3 * BAR))),
        (503, json!("FX_LEDGER_MISSING"))
    );
    // Started again meanwhile: the same.
    forgotten(&dir);
    assert_eq!(
        missing(try_call(&signal(true, T0 + 3 * BAR))),
        (503, json!("FX_LEDGER_MISSING"))
    );
    assert_eq!(m.desk.fake.placed().len(), sent, "no order");
    assert_eq!(m.methods("orders.cancel"), 0, "nothing taken off");
    assert_eq!(
        m.desk.fake.positions.borrow().len(),
        1,
        "the position stays"
    );
    // The worker's looks say so in the log once, and tell the person after a while.
    let said = RefCell::new(Vec::<Value>::new());
    let record = |_: &str, _: &str| m.record.get();
    let key_now = m.desk.fake.now.get();
    for n in 0..3 {
        assert!(super::super::auto::tick_and_say(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &record,
            &|line| said.borrow_mut().push(line),
            key_now + n * 30_000,
        ));
    }
    let begun = said
        .borrow()
        .iter()
        .filter(|l| l["event"] == "fx_ledger_unreadable" && l["why"] == "missing")
        .count();
    assert_eq!(begun, 1, "{said:?}");
    assert!(super::super::auto::tick_and_say(
        m.desk.dir.path(),
        &m.desk.account,
        &m.desk.fake,
        &record,
        &|line| said.borrow_mut().push(line),
        key_now + LEDGER_UNREAD_TELLS_MS,
    ));
    let long: Vec<Value> = said
        .borrow()
        .iter()
        .filter(|l| l["event"] == "fx_ledger_missing_long")
        .cloned()
        .collect();
    assert_eq!(long.len(), 1);
    assert_eq!(
        told_of(&long[0]).map(|(subject, _)| subject),
        Some(super::super::auto::LEDGER_MISSING_SUBJECT)
    );
    assert_eq!(m.desk.fake.placed().len(), sent);
    // Put back: the exit closes the position it opened (and takes the resting stop off), as it would have.
    std::fs::rename(&aside, &dir).unwrap();
    forgotten(&dir);
    assert!(try_call(&signal(false, T0 + 2 * BAR)).is_ok());
    assert_eq!(m.methods("orders.cancel"), 1);
    assert!(m.desk.fake.positions.borrow().is_empty());
}

/// While the auto ledger is gone (or cannot be read) the person can still take a mark off, and only that: no line is written, the
/// ledger is not made again by it, the binding is stopped in the file of the watching, and it is said in the log. Put or changed
/// is refused as before. After the person's restart the binding is still off.
#[test]
fn a_mark_can_be_taken_off_while_the_ledger_is_gone_or_unreadable_and_stays_off_after_the_restart()
{
    let _one = super::super::auto::one_worker();
    for gone in [true, false] {
        let m = Marked::new();
        m.call(&mark(), &signal(true, T0));
        assert!(m.look(), "a position is held");
        let root = m.desk.dir.path();
        let dir = ledger(root, "a9").dir.clone();
        let aside = dir.with_extension("aside");
        let before = m.lines("signal").len();
        let kept = if gone {
            std::fs::rename(&dir, &aside).unwrap();
            forgotten(&dir);
            None
        } else {
            Some(super::unread::unreadable(&ledger(root, "a9")))
        };
        if !gone {
            forgotten(&dir);
        }
        let now = m.desk.fake.now.get();
        // Put or changed: refused (the line of the mark cannot be written; the screen's route reads the account first, which this
        // desk has not).
        let adopt = || {
            super::super::auto::adopted(
                root,
                "a9",
                ("USD_JPY", &json!({"id": "s47"})),
                Some(&mark()),
                now,
            )
        };
        let (status, refused) = body(Err(adopt().expect_err("refused")));
        assert_eq!(status, 503, "{refused}");
        // Off: let through.
        let off = json!({"human_confirmed": true, "auto": null});
        crate::fx_watch::mark(root, ("USD_JPY", "s47"), &off, now)
            .unwrap_or_else(|_| panic!("taking a mark off is let through"));
        let watch = crate::fx_watch::read_watch(root).ok().unwrap();
        assert!(watch.pairs["USD_JPY"][0].auto.is_none(), "stopped");
        let said = std::fs::read_dir(root.join("fx").join("log"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(
            said.matches("fx_auto_mark_off_without_ledger").count(),
            1,
            "{said}"
        );
        assert!(
            said.contains(if gone {
                "\"missing\""
            } else {
                "\"unreadable\""
            }),
            "{said}"
        );
        // Nothing was written to the ledger, and the ledger was not made again.
        match kept {
            None => assert!(!dir.exists(), "not made again"),
            Some(ref aside) => {
                super::unread::readable(aside);
                forgotten(&dir);
            }
        }
        if gone {
            // Still missing: not made again, and the mark still cannot be put.
            assert!(adopt().is_err());
            // The person's restart (the broker holds the position: said so).
            let log = |_: Value| {};
            let ask = |accept: bool| {
                body(crate::fx_orders::ledger_restart(
                    root,
                    &m.desk.account,
                    &m.desk.fake,
                    &json!({"kind": "auto", "human_confirmed": true, "accept_open": if accept { crate::fx_orders::seen_now(&m.desk.fake, &m.desk.account) } else { Value::Null }}),
                    m.desk.fake.now.get(),
                    &log,
                ))
            };
            assert_eq!(ask(false).1["error"]["code"], "FX_LEDGER_BROKER_HOLDS");
            m.desk.later(31_000);
            assert_eq!(ask(true).0, 200);
            std::fs::rename(&aside, &dir).ok();
        }
        // After it: still off, and what the taking off let go of is not let go of by it.
        let watch = crate::fx_watch::read_watch(root).ok().unwrap();
        assert!(watch.pairs["USD_JPY"][0].auto.is_none(), "still off");
        if !gone {
            assert_eq!(m.lines("signal").len(), before);
            assert!(m.lines("gone").is_empty(), "nothing was let go of");
        }
    }
}

/// An entry whose mark cannot be rewritten is not sent, and is not an entry of which nothing is known: the next call of the
/// binding is not held back for it.
#[test]
fn an_entry_not_sent_for_its_mark_does_not_hold_back_the_next_one() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    // The exit closes it (no mark in the way yet).
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    assert!(m.desk.fake.positions.borrow().is_empty());
    let tmp = m
        .desk
        .dir
        .path()
        .join("ledger-made/auto-a9.json")
        .with_extension("json.tmp");
    std::fs::create_dir(&tmp).unwrap();
    m.desk.later(BAR);
    m.call(&mark(), &signal(true, T0 + 3 * BAR));
    assert_eq!(entries_sent(&m), 1, "not sent");
    let plans = m.lines("plan");
    let last = plans.last().expect("the plan of the entry");
    assert_eq!(
        last["steps"][0]["state"],
        json!("PLANNED"),
        "the line before the SENT one"
    );
    std::fs::remove_dir(&tmp).unwrap();
    m.desk.later(BAR);
    m.call(&mark(), &signal(true, T0 + 4 * BAR));
    assert_eq!(
        entries_sent(&m),
        2,
        "not held back as one with no known result"
    );
}

/// The exit of a position with a stop takes the stop off first and then closes. The mark that cannot be rewritten stops it before
/// the cancel, so that no stop is taken off without the close; and once the cancel went out, a failure goes on to the close.
#[test]
fn an_exit_whose_mark_cannot_be_rewritten_is_not_started_and_is_not_cut_in_two() {
    let _one = super::super::auto::one_worker();
    for after_the_cancel in [false, true] {
        let m = Marked::new();
        m.call(&mark(), &signal(true, T0));
        assert!(m.look(), "a position is held");
        let sent = m.desk.fake.placed().len();
        let tmp = std::path::Path::new(m.desk.dir.path())
            .join("ledger-made/auto-a9.json")
            .with_extension("json.tmp");
        if after_the_cancel {
            *m.desk.fake.block_after_cancel.borrow_mut() = Some(tmp.clone());
        } else {
            std::fs::create_dir(&tmp).unwrap();
        }
        m.desk.later(2 * BAR);
        m.bind(Some(&mark()));
        m.record.set(Some((false, T0 + 2 * BAR)));
        let _ = called(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &mark(),
            &signal(false, T0 + 2 * BAR),
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        );
        if after_the_cancel {
            assert_eq!(m.methods("orders.cancel"), 1);
            assert_eq!(m.desk.fake.placed().len(), sent + 1, "the close followed");
            assert!(m.desk.fake.positions.borrow().is_empty());
            assert!(
                m.log
                    .borrow()
                    .iter()
                    .any(|l| l["event"] == "fx_ledger_mark_not_written")
            );
        } else {
            assert_eq!(m.methods("orders.cancel"), 0, "no stop was taken off");
            assert_eq!(m.desk.fake.placed().len(), sent, "no close");
            assert_eq!(m.desk.fake.positions.borrow().len(), 1);
        }
    }
}

/// A limit that rests when its month is gone: it is not taken off while the ledger is missing (nothing is sent, nothing is
/// cancelled), and it is taken off when its time is over once the month is back. When the ledger is made again by the person
/// instead, the limit is one of the orders the broker holds (the restart tells it and has it said again), and is not the
/// Service's to take off any more.
#[test]
fn a_limit_that_rests_when_its_month_is_gone_is_not_taken_off_until_it_is_back() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.desk.fake.rest_entries.set(1);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "PENDING");
    let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
    let aside = dir.with_extension("aside");
    std::fs::rename(&dir, &aside).unwrap();
    forgotten(&dir);
    // Its time is over; the ledger is missing: no cancel.
    m.desk.later(BAR + 6_000);
    let looked = tick(
        m.desk.dir.path(),
        &m.desk.account,
        &m.desk.fake,
        &|_, _| m.record.get(),
        &|_| {},
    );
    assert_eq!(looked.err().map(|r| r.status), Some(503));
    assert_eq!(m.methods("orders.cancel"), 0);
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "PENDING");
    // The person makes it again without it coming back: the broker's open order is told, and counts as one that is held.
    let restart = |accept: bool, kind: &str| {
        let log = |_: Value| {};
        body(ledger_restart(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &json!({"kind": kind, "human_confirmed": true, "accept_open": if accept { crate::fx_orders::seen_now(&m.desk.fake, &m.desk.account) } else { Value::Null }}),
            m.desk.fake.now.get(),
            &log,
        ))
    };
    let (status, answer) = restart(false, "auto");
    assert_eq!(
        (status, &answer["error"]["code"], &answer["orders"]),
        (409, &json!("FX_LEDGER_BROKER_HOLDS"), &json!(1)),
        "{answer}"
    );
    assert_eq!(answer["pairs"], json!(["USD_JPY"]));
    // Back instead: taken off at the next look (its time is over).
    std::fs::rename(&aside, &dir).unwrap();
    forgotten(&dir);
    m.look();
    assert_eq!(m.methods("orders.cancel"), 1);
    assert_eq!(m.desk.fake.orders.borrow()[0]["state"], "CANCELLED");
}

/// The lines after the one that says the entry was sent are gone (the answer, the fill): the month is not missing, and the
/// entry reads as an order of which nothing is known: no second entry is sent for the next signal, and nothing is taken off.
/// The same for a close: the exit that was sent and whose lines after it are gone is not sent again.
#[test]
fn lines_after_the_sent_line_gone_stop_the_next_entry_and_the_exit_is_not_sent_again() {
    let _one = super::super::auto::one_worker();
    let least_of = |m: &Marked| -> (u64, std::path::PathBuf) {
        let text =
            std::fs::read_to_string(m.desk.dir.path().join("ledger-made/auto-a9.json")).unwrap();
        let mark: Value = serde_json::from_str(&text).unwrap();
        let (month, least) = mark["months"]
            .as_object()
            .unwrap()
            .iter()
            .next_back()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .unwrap();
        (
            least,
            ledger(m.desk.dir.path(), "a9")
                .dir
                .join(format!("{month}.ndjson")),
        )
    };
    let cut_to_floor = |m: &Marked| {
        let (least, file) = least_of(m);
        let bytes = std::fs::read(&file).unwrap();
        assert!(bytes.len() as u64 > least, "lines follow the sent line");
        std::fs::write(&file, &bytes[..least as usize]).unwrap();
        forgotten(&ledger(m.desk.dir.path(), "a9").dir);
    };
    // The entry.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    cut_to_floor(&m);
    m.desk.later(2 * BAR);
    m.record.set(Some((true, T0 + 2 * BAR)));
    m.call(&mark(), &signal(true, T0 + 2 * BAR));
    assert_eq!(m.desk.fake.placed().len(), 1, "no second entry");
    assert_eq!(m.methods("orders.cancel"), 0);
    // The exit: its lines after the sent line are gone; it is not sent again.
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert!(m.look());
    m.desk.later(2 * BAR);
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    let sent = m.desk.fake.placed().len();
    assert_eq!(sent, 2);
    cut_to_floor(&m);
    m.desk.later(BAR);
    m.look();
    m.record.set(Some((false, T0 + 2 * BAR)));
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    assert!(
        m.desk.fake.placed().len() == sent,
        "the close is not sent a second time over a position that is not known to be closed"
    );
}

/// The auto ledger is gone and made again by the person while the position its entry opened rests at the broker with its
/// stop and take-profit (the legs of the filled limit). The ledger knows nothing of it now: no look and no exit of the marks
/// puts a stop on it, takes one off or closes it, and a stop put by hand is refused for the legs that rest (the confirmation of the
/// restart counted none of them among the orders and said 0; it says them apart now).
#[test]
fn after_the_auto_ledger_was_made_again_no_stop_is_put_on_the_position_it_does_not_know() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(entries_sent(&m), 1);
    let position = m.desk.fake.positions.borrow()[0]["position_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let root = m.desk.dir.path();
    let dir = ledger(root, "a9").dir.clone();
    std::fs::remove_dir_all(&dir).unwrap();
    forgotten(&dir);
    let was = m.desk.fake.now.get();
    let log = |_: Value| {};
    let ask = |accept: bool| {
        body(crate::fx_orders::ledger_restart(
            root,
            &m.desk.account,
            &m.desk.fake,
            &json!({"kind": "auto", "human_confirmed": true, "accept_open": if accept { crate::fx_orders::seen_now(&m.desk.fake, &m.desk.account) } else { Value::Null }}),
            m.desk.fake.now.get(),
            &log,
        ))
    };
    let (status, shown) = ask(false);
    assert_eq!(status, 409, "{shown}");
    assert_eq!(shown["positions"], json!(1));
    assert_eq!(shown["orders"], json!(0), "the legs are not open orders");
    assert_eq!(shown["guards"], json!(1), "and are counted apart");
    m.desk.later(31_000);
    assert_eq!(ask(true).0, 200);
    // The clock is put back (see `restart_and_back` in the tests of the ledger's mark: no test arms after half a minute has passed).
    m.desk.fake.now.set(was);
    // By hand: a stop beside the legs that rest is refused.
    let (status, answer) = m.desk.arm(json!({"pair": "USD_JPY", "action": "protect",
        "position": position, "stop_price": "149.4"}));
    assert_eq!(
        (status, &answer["error"]["code"]),
        (409, &json!("FX_GUARD_AT_BROKER")),
        "{answer}"
    );
    // By the marks: looks and an exit signal do nothing to a position the ledger does not know.
    let (sent, cancels) = (m.desk.fake.placed().len(), m.methods("orders.cancel"));
    m.desk.later(2 * BAR);
    m.look();
    m.call(&mark(), &signal(false, T0 + 2 * BAR));
    m.look();
    assert_eq!(m.desk.fake.placed().len(), sent, "nothing sent");
    assert_eq!(m.methods("orders.cancel"), cancels, "nothing taken off");
    assert_eq!(
        m.desk.fake.positions.borrow().len(),
        1,
        "the position stays"
    );
}

// ---- A ledger behind the broker (R67) ----

fn other(id: &str) -> Signal {
    Signal {
        strategy: (id.to_owned(), 1),
        ..signal(true, T0)
    }
}

impl Marked {
    /// The codes the plans of the auto ledger were stopped with.
    fn stops(&self) -> Vec<Value> {
        self.lines("note")
            .into_iter()
            .map(|l| l["stopped"].clone())
            .filter(|s| !s.is_null())
            .collect()
    }

    /// As a Service that started again has it: what it kept in memory of the account is gone (the ledgers stay as they are).
    fn restart(&self) {
        let account = self.desk.account.account_id.clone();
        crate::fx_orders::forgotten(&self.desk.dir.path().join("fx/auto").join(&account));
        crate::fx_orders::forgotten(&self.desk.dir.path().join("fx/manual").join(&account));
        crate::fx_orders::behind::forget_account(&self.desk.dir.path().join("fx").join(&account));
    }

    /// The ledgers and their marks are gone, with the folders.
    fn lose_the_ledgers(&self) {
        let root = self.desk.dir.path();
        let _ = std::fs::remove_dir_all(root.join("fx/auto"));
        let _ = std::fs::remove_dir_all(root.join("fx/manual"));
        let _ = std::fs::remove_dir_all(root.join("ledger-made"));
        self.restart();
    }
}

/// A position no step of the ledgers explains, held at the broker when the first order of a start is to go: nothing is sent, the
/// plan is stopped and says what it found.
#[test]
fn an_entry_is_not_sent_while_the_broker_holds_what_no_ledger_explains() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    m.desk.fake.holds("p7", "EUR_USD", "BUY", "100", "1.1");
    m.call(&mark(), &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    let stops = m.stops();
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert_eq!(stops[0]["code"], "LEDGER_BEHIND");
    assert_eq!(stops[0]["words_code"], "LEDGER_BEHIND");
    assert_eq!(
        stops[0]["words_values"],
        json!({"positions": 1, "orders": 0, "executions": 0})
    );
    assert!(
        stops[0]["message"].as_str().unwrap().contains("「q」「a」"),
        "it says what to compare"
    );
    let reasons: Vec<Value> = m
        .lines("step")
        .iter()
        .map(|l| l["set"]["reason"].clone())
        .collect();
    assert!(
        reasons.contains(&json!("NOT_SENT_LEDGER_BEHIND")),
        "{reasons:?}"
    );
    // The next entry, with the same broker, is left out with the reason (no second plan, nobody told again).
    m.call(&mark(), &other("s48"));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.stops().len(), 1);
    assert_eq!(m.lines("skip")[0]["reason"], "LEDGER_BEHIND");
}

/// A hand-made open order the ledgers do not have is unexplained too; an order that closes is not looked at (it rests beside the
/// position it closes).
#[test]
fn an_open_order_of_no_ledger_stops_and_a_closing_one_does_not() {
    let _one = super::super::auto::one_worker();
    let rest = |id: &str, effect: &str| {
        json!({"client_id": id, "broker_order_id": "b1", "state": "PENDING", "position_effect": effect,
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100"})
    };
    let m = Marked::unreviewed();
    m.desk
        .fake
        .orders
        .borrow_mut()
        .push(rest("hand-1", "CLOSE"));
    m.call(&mark(), &signal(true, T0));
    assert_eq!(
        m.desk.fake.placed().len(),
        1,
        "a closing order is not an unexplained one"
    );
    let m = Marked::unreviewed();
    m.desk.fake.orders.borrow_mut().push(rest("hand-1", "OPEN"));
    m.call(&mark(), &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.stops()[0]["words_values"]["orders"], 1);
    // An order that QuantsDig made, whose plan the ledgers have, is explained.
    let m = Marked::unreviewed();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
}

/// Nothing held and nothing of QuantsDig's in the day's fills: the entry goes, and the next is not compared again (the fills are
/// not asked a second time).
#[test]
fn nothing_held_lets_the_first_entry_through_and_the_next_is_not_compared_again() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    // A fill made by hand is not of QuantsDig's form.
    m.desk
        .fake
        .fills
        .borrow_mut()
        .push(json!({"fill_id": "f1", "client_id": "manual-1",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1",
        "price": "150", "at": crate::clock::utc_timestamp(T0 / 1000 - 3600)}));
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    assert!(m.stops().is_empty());
    let (positions, fills) = (m.methods("account.positions"), m.methods("fills.list"));
    assert_eq!(fills, 1);
    m.call(&mark(), &other("s48"));
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert_eq!(m.methods("fills.list"), fills, "read once for a start");
    // (Positions are read for the first entry's own needs too; the second adds none for the comparison.)
    assert!(m.methods("account.positions") >= positions);
}

/// A ledger of an earlier version: its entry has the position the broker holds. That position is explained, and the next entry of
/// a Service that started again is sent.
#[test]
fn the_position_of_an_entry_the_ledger_has_is_explained_after_a_start() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    let held = m.desk.fake.positions.borrow().len();
    assert_eq!(held, 1, "the entry's position stands at the broker");
    m.restart();
    m.call(&mark(), &other("s48"));
    assert_eq!(m.desk.fake.placed().len(), 2, "{:?}", m.stops());
    assert!(m.stops().is_empty());
}

/// The ledgers and their marks are gone with the folders, the Service started again, and the broker still holds the position of an
/// entry QuantsDig sent: the next entry is not sent (it would be the same trade once more).
#[test]
fn ledgers_gone_with_a_position_of_quantsdig_held_stop_the_next_entry() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    m.lose_the_ledgers();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1, "nothing more is sent");
    let stops = m.stops();
    assert_eq!(stops[0]["code"], "LEDGER_BEHIND");
    assert_eq!(stops[0]["words_values"]["positions"], 1);
}

/// The same with nothing left at the broker and no fill of QuantsDig's form in the day: the entry goes, and the ledgers are made
/// again from it.
#[test]
fn ledgers_gone_with_nothing_held_and_no_fill_in_the_day_let_the_entry_go() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    m.desk.fake.positions.borrow_mut().clear();
    m.desk.fake.orders.borrow_mut().clear();
    m.desk.fake.fills.borrow_mut().clear();
    m.lose_the_ledgers();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 2);
    assert!(m.stops().is_empty());
}

/// The fills of the last day show an order QuantsDig made, though the broker holds nothing of it any more (settled): the ledgers
/// are behind, and the entry is not sent.
#[test]
fn a_fill_of_quantsdigs_form_no_plan_has_stops_the_entry_though_nothing_is_held() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    m.desk
        .fake
        .fills
        .borrow_mut()
        .push(json!({"fill_id": "f9", "client_id": "a1x2s1t0",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100",
        "price": "150", "at": crate::clock::utc_timestamp(T0 / 1000 - 7200)}));
    m.call(&mark(), &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    let stops = m.stops();
    assert_eq!(stops[0]["code"], "LEDGER_BEHIND");
    assert_eq!(
        stops[0]["words_values"],
        json!({"positions": 0, "orders": 0, "executions": 1})
    );
}

/// Not reading the broker (or the fills) is not a pass: nothing is sent and the next order reads again.
#[test]
fn an_unreadable_broker_stops_the_entry_and_the_next_one_reads_again() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    m.desk.fake.positions_fail.set(true);
    m.call(&mark(), &signal(true, T0));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.stops()[0]["code"], "LEDGER_CHECK_UNREAD");
    assert_eq!(m.events("fx_ledger_check_unread"), 1);
    let reasons: Vec<Value> = m
        .lines("step")
        .iter()
        .map(|l| l["set"]["reason"].clone())
        .collect();
    assert!(
        reasons.contains(&json!("NOT_SENT_LEDGER_CHECK_UNREAD")),
        "{reasons:?}"
    );
    // Within the wait it is not read again and no second plan is made; after it, the fills unread are the same.
    m.call(&mark(), &other("s47b"));
    assert_eq!(m.stops().len(), 1);
    assert_eq!(m.lines("skip")[0]["reason"], "LEDGER_CHECK_UNREAD");
    m.desk.later(60_000);
    m.desk.fake.positions_fail.set(false);
    m.desk.fake.fills_fail.set(true);
    m.call(&mark(), &other("s48"));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.stops()[1]["code"], "LEDGER_CHECK_UNREAD");
    // Readable: it goes (the fills are tried again after the wait).
    m.desk.fake.fills_fail.set(false);
    m.desk.later(60_000);
    m.call(&mark(), &other("s49"));
    assert_eq!(m.desk.fake.placed().len(), 1, "{:?}", m.stops());
}

/// Two accounts of a Service are compared apart.
#[test]
fn what_one_account_has_checked_is_not_checked_for_another() {
    let dir = tempfile::tempdir().unwrap();
    crate::fx_orders::behind::reviewed(&Ledger::new(dir.path(), "x1"));
    let a = Ledger::new(dir.path(), "x1");
    let b = Ledger::new(dir.path(), "x2");
    assert!(crate::fx_orders::behind::is_reviewed(&a));
    assert!(!crate::fx_orders::behind::is_reviewed(&b));
    // The auto ledger of the same account is the same account.
    assert!(crate::fx_orders::behind::is_reviewed(&ledger(
        dir.path(),
        "x1"
    )));
}

/// A signal decided before the Service started is taken only when the fills of the last day can say whether its order was sent:
/// not when they are not all there (a pair at its most), nor when it was decided longer ago than they go.
#[test]
fn a_signal_decided_before_the_start_is_not_taken_when_the_fills_may_not_show_it() {
    let _one = super::super::auto::one_worker();
    let hour = 3_600_000;
    let long = Auto {
        enter_within_s: Some(10 * 24 * 3600),
        ..mark()
    };
    // Decided after the start: taken as any.
    crate::fx_orders::behind::set_started(T0 - 1000);
    let m = Marked::new();
    m.call(&long, &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    // Decided before the start, within the window, the fills all read: taken.
    crate::fx_orders::behind::set_started(T0 + 1000);
    let m = Marked::new();
    m.call(&long, &signal(true, T0 - 2 * hour));
    assert_eq!(m.desk.fake.placed().len(), 1);
    // Decided before the start, longer ago than the window: not taken.
    let m = Marked::new();
    m.call(&long, &signal(true, T0 - 24 * hour));
    assert!(m.desk.fake.placed().is_empty());
    let skipped: Vec<Value> = m
        .lines("skip")
        .iter()
        .map(|l| l["reason"].clone())
        .collect();
    assert_eq!(skipped, [json!("BEFORE_START_LONG_AGO")]);
    // Within the window, but a pair's fills are at the most the provider lists: not taken.
    let m = Marked::new();
    let fill = |i: usize| {
        json!({"fill_id": format!("f{i}"), "client_id": "manual-1",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1",
        "price": "150", "at": crate::clock::utc_timestamp(T0 / 1000 - 600)})
    };
    m.desk.fake.fills.borrow_mut().extend((0..100).map(fill));
    m.call(&long, &signal(true, T0 - 2 * hour));
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.lines("skip")[0]["reason"], "BEFORE_START_FILLS_PARTIAL");
    // The provider says so itself.
    let m = Marked::new();
    *m.desk.fake.fills_more.borrow_mut() = json!({"x-possibly_truncated": true});
    m.call(&long, &signal(true, T0 - 2 * hour));
    assert_eq!(m.lines("skip")[0]["reason"], "BEFORE_START_FILLS_PARTIAL");
    // Fills not read: it waits (nothing written), and is taken when they are.
    let m = Marked::new();
    m.desk.fake.fills_fail.set(true);
    m.call(&long, &signal(true, T0 - 2 * hour));
    assert!(m.desk.fake.placed().is_empty());
    assert!(m.lines("skip").is_empty());
    m.desk.fake.fills_fail.set(false);
    m.desk.later(60_000);
    m.look();
    assert_eq!(m.desk.fake.placed().len(), 1);
    crate::fx_orders::behind::set_started(0);
}

/// A call handed over for an account whose ledger folder and mark are both gone is looked at (not dropped as an account that is
/// not there): its first order is compared with the broker.
#[test]
fn a_call_for_an_account_with_no_ledger_at_all_is_not_dropped() {
    let _one = super::super::auto::one_worker();
    use qrp_strategy::live::{AccountStore, BoundDraft};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("open");
    let draft = BoundDraft {
        name: "an account".into(),
        provider: "nowhere".into(),
        account: "1".into(),
        currency: "JPY".into(),
        label: None,
        env: Some("PAPER".into()),
        stage: 2,
        budget: None,
        hedging: false,
        ai_trading: false,
        consent_at: "2026-12-19T00:00:00Z".into(),
    };
    let account = AccountStore::new(&root)
        .save(None, &draft, "2026-12-19T00:00:00Z")
        .unwrap();
    let hub = crate::provider_hub::Hub::open(&root, &root.join("plugins"), "test");
    let live = crate::fx_live::FxLive::new(&root);
    let tell = |_: &str, _: &str| {};
    let desk: Looked<'_> = (&root, &hub, &tell);
    let auto = Auto {
        account: account.account_id().to_owned(),
        ..mark()
    };
    assert!(!ledger(&root, account.account_id()).dir.exists());
    super::super::auto::signalled(&root, &auto, signal(true, T0));
    look(&[desk], &live);
    let orphaned = std::fs::read_dir(root.join("fx").join("log"))
        .into_iter()
        .flatten()
        .any(|file| {
            std::fs::read_to_string(file.unwrap().path())
                .unwrap()
                .contains("ACCOUNT_NOT_FOUND")
        });
    assert!(!orphaned, "the call was looked at");
}

/// The data place was put back to an older copy (its ledgers and marks as they were): an entry sent after the copy is not in the
/// ledger, and the broker holds its position. The Service started again: the next entry is not sent.
#[test]
fn a_data_place_put_back_to_an_older_copy_stops_the_next_entry() {
    let _one = super::super::auto::one_worker();
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    let m = Marked::new();
    let root = m.desk.dir.path().to_path_buf();
    m.call(&mark(), &signal(true, T0));
    // The copy: one entry is in it.
    let kept = tempfile::tempdir().unwrap();
    copy(&root.join("fx"), &kept.path().join("fx"));
    copy(&root.join("ledger-made"), &kept.path().join("ledger-made"));
    m.call(&mark(), &other("s48"));
    assert_eq!(m.desk.fake.placed().len(), 2);
    // Put back: what was written after the copy is gone from the place, and the mark is the copy's.
    std::fs::remove_dir_all(root.join("fx")).unwrap();
    std::fs::remove_dir_all(root.join("ledger-made")).unwrap();
    copy(&kept.path().join("fx"), &root.join("fx"));
    copy(&kept.path().join("ledger-made"), &root.join("ledger-made"));
    m.restart();
    m.call(&mark(), &other("s49"));
    assert_eq!(m.desk.fake.placed().len(), 2, "nothing more is sent");
    let stops = m.stops();
    assert_eq!(stops.len(), 1, "{stops:?}");
    assert_eq!(stops[0]["code"], "LEDGER_BEHIND");
    assert_eq!(stops[0]["words_values"]["positions"], 1);
}

/// No ledger folder and no mark, nothing held and nothing resting, and a pair's fills of the last day at the most the provider
/// lists (what is after them is not seen): a signal decided before the start, within the day, is not taken, and the reason says the
/// fills were not all read. One fill fewer, or the rest read by the cursor, it is taken; a hundred and one are not all either.
#[test]
fn with_no_ledger_and_a_hundred_fills_a_signal_decided_before_the_start_is_not_taken() {
    let _one = super::super::auto::one_worker();
    let hour = 3_600_000;
    let long = Auto {
        enter_within_s: Some(10 * 24 * 3600),
        ..mark()
    };
    let fill = |i: usize| {
        json!({"fill_id": format!("f{i}"), "client_id": "manual-1",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1",
            "price": "150", "at": crate::clock::utc_timestamp(T0 / 1000 - 600)})
    };
    crate::fx_orders::behind::set_started(T0 + 1000);
    let run = |count: usize, page2: Option<usize>| {
        let m = Marked::unreviewed();
        let root = m.desk.dir.path();
        assert!(!root.join("fx").exists() && !root.join("ledger-made").exists());
        m.desk.fake.fills.borrow_mut().extend((0..count).map(fill));
        if let Some(more) = page2 {
            *m.desk.fake.fills_page2.borrow_mut() = Some((1000..1000 + more).map(fill).collect());
        }
        m.call(&long, &signal(true, T0 - 2 * hour));
        let skipped: Vec<Value> = m
            .lines("skip")
            .iter()
            .map(|l| l["reason"].clone())
            .collect();
        (m.desk.fake.placed().len(), skipped, m.stops())
    };
    let (placed, skipped, _) = run(100, None);
    assert_eq!(
        (placed, skipped),
        (0, vec![json!("BEFORE_START_FILLS_PARTIAL")])
    );
    let (placed, skipped, _) = run(101, None);
    assert_eq!(
        (placed, skipped),
        (0, vec![json!("BEFORE_START_FILLS_PARTIAL")])
    );
    let (placed, skipped, stops) = run(99, None);
    assert_eq!((placed, skipped.len(), stops.len()), (1, 0, 0));
    // 60 + 30 read by the cursor: all of them, and under the most for the pair.
    let (placed, skipped, _) = run(60, Some(30));
    assert_eq!((placed, skipped.len()), (1, 0));
    // A cursor that leaves the pair at its most after all the pages.
    let (placed, skipped, _) = run(60, Some(50));
    assert_eq!(
        (placed, skipped),
        (0, vec![json!("BEFORE_START_FILLS_PARTIAL")])
    );
    crate::fx_orders::behind::set_started(0);
}

/// While the ledgers are found behind the broker, the entries that come are not made into plans (each would be stopped and told of
/// again): they are left out with the reason and nobody is told again. Once the person has checked, the entries go; a start again
/// that finds it again tells once more.
#[test]
fn while_the_account_is_found_behind_the_entries_are_left_out_and_told_of_once() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    m.desk.fake.holds("p7", "EUR_USD", "BUY", "100", "1.1");
    for signal in [signal(true, T0), other("s48"), other("s49")] {
        m.call(&mark(), &signal);
        m.look();
    }
    assert!(m.desk.fake.placed().is_empty());
    assert_eq!(m.stops().len(), 1, "one plan was stopped");
    assert_eq!(m.events("fx_plan_stopped"), 1, "and told of once");
    let skipped: Vec<Value> = m
        .lines("skip")
        .iter()
        .map(|l| l["reason"].clone())
        .collect();
    assert_eq!(skipped, [json!("LEDGER_BEHIND"), json!("LEDGER_BEHIND")]);
    // The person checks (the numbers as shown).
    let body_ = json!({"account": m.desk.account.account_id, "human_confirmed": true,
        "accept_open": {"positions": 1, "orders": 0, "executions": 0,
            "ids": {"positions": ["p7"], "orders": [], "executions": []}}});
    let answer = crate::fx_orders::behind::checked(
        m.desk.dir.path(),
        &m.desk.account,
        &m.desk.fake,
        &body_,
        m.desk.fake.now.get(),
        &|_| {},
    );
    assert_eq!(answer.unwrap_or_else(|r| r).status, 200);
    m.call(&mark(), &other("s50"));
    assert_eq!(m.desk.fake.placed().len(), 1);
    // A start again finds it again: told once more.
    m.restart();
    for id in ["s51", "s52"] {
        m.call(&mark(), &other(id));
        m.look();
    }
    assert_eq!(m.events("fx_plan_stopped"), 2);
    assert_eq!(m.desk.fake.placed().len(), 1);
}

/// The fills are read ahead for an account that has no ledger at all (the first order is not to wait for them), once.
#[test]
fn the_fills_are_read_ahead_for_an_account_with_no_ledger() {
    let desk = Desk::unreviewed();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    assert!(!ledger.dir.exists());
    for _ in 0..3 {
        behind::read_ahead(
            &ledger,
            &desk.account,
            &desk.fake,
            desk.fake.now.get(),
            &|_| {},
        );
    }
    let calls = desk.fake.calls.borrow();
    assert_eq!(calls.iter().filter(|(m, _)| m == "fills.list").count(), 1);
}

/// The read of the fills is said once in the log, with how long it took, how many pairs, pages and rows, whether all were read and how
/// long before the reading the oldest fill was: and none of the numbers of the account, the orders or the prices.
#[test]
fn the_read_of_the_fills_is_said_in_the_log_with_times_only() {
    let desk = Desk::unreviewed();
    let now = desk.fake.now.get();
    let at = |hours: i64| crate::clock::utc_timestamp(now / 1000 - hours * 3600);
    for (id, hours) in [("q1s1t1", 5), ("q2s1t1", 2)] {
        desk.fake.fills.borrow_mut().push(json!({
            "fill_id": format!("F-{id}"), "client_id": format!("q{id}"), "side": "BUY", "quantity": "700",
            "price": "151.234", "instrument": {"market": "FX", "symbol": "USD_JPY"}, "at": at(hours),
            "position_id": "P-SECRET", "position_effect": "OPEN",
        }));
    }
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let said = RefCell::new(Vec::<Value>::new());
    for _ in 0..3 {
        behind::read_ahead(&ledger, &desk.account, &desk.fake, now, &|l| {
            said.borrow_mut().push(l)
        });
    }
    let said = said.into_inner();
    assert_eq!(said.len(), 1, "read once, said once: {said:?}");
    let line = &said[0];
    assert_eq!(
        (&line["event"], &line["ok"], &line["pairs"], &line["pages"]),
        (&json!("fx_fills_read"), &json!(true), &json!(1), &json!(1))
    );
    assert_eq!(
        (
            &line["rows"],
            &line["complete"],
            &line["oldest_hours_before"]
        ),
        (&json!(2), &json!(true), &json!(5.0))
    );
    assert!(line["took_ms"].is_u64());
    let text = line.to_string();
    for secret in [
        "a9",
        &desk.account.account_id,
        "151.234",
        "700",
        "P-SECRET",
        "F-q1",
        "q1s1t1",
        "USD_JPY",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

/// A read that fails is said once while it goes on failing (it is tried again every thirty seconds), and again for another
/// reason or after a read.
#[test]
fn a_fills_read_that_keeps_failing_is_said_once() {
    let desk = Desk::unreviewed();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let said = RefCell::new(Vec::<Value>::new());
    let look = |ms: i64| {
        desk.later(ms);
        behind::read_ahead(
            &ledger,
            &desk.account,
            &desk.fake,
            desk.fake.now.get(),
            &|l| said.borrow_mut().push(l),
        );
    };
    desk.fake.fills_fail.set(true);
    for _ in 0..4 {
        look(31_000);
    }
    assert_eq!(said.borrow().len(), 1, "{:?}", said.borrow());
    assert_eq!(
        (&said.borrow()[0]["ok"], &said.borrow()[0]["why"]),
        (&json!(false), &json!("NO_ANSWER"))
    );
    assert!(said.borrow()[0]["took_ms"].is_u64());
    // Read at last: said, as a read.
    desk.fake.fills_fail.set(false);
    look(31_000);
    assert_eq!(said.borrow().len(), 2);
    assert_eq!(said.borrow()[1]["ok"], true);
}

/// A broker that cannot be read stops the entries one after another (after the wait), and the person is told of the first stop
/// only; read once, the next stop (for another reason) is told of again.
#[test]
fn a_broker_that_stays_unreadable_is_told_of_once() {
    let _one = super::super::auto::one_worker();
    let m = Marked::unreviewed();
    m.desk.fake.positions_fail.set(true);
    for id in ["s47b", "s48", "s49"] {
        m.call(&mark(), &other(id));
        m.look();
        m.desk.later(60_000);
    }
    assert_eq!(
        m.stops().len(),
        3,
        "each is stopped (the broker is read again)"
    );
    assert!(m.stops().iter().all(|s| s["code"] == "LEDGER_CHECK_UNREAD"));
    assert_eq!(m.events("fx_plan_stopped"), 1, "and told of once");
    // Read, with something that no ledger explains: told of again (the reading came between).
    m.desk.fake.positions_fail.set(false);
    m.desk.fake.holds("p7", "EUR_USD", "BUY", "100", "1.1");
    m.call(&mark(), &other("s50"));
    assert_eq!(m.stops().last().unwrap()["code"], "LEDGER_BEHIND");
    assert_eq!(m.events("fx_plan_stopped"), 2);
}

/// The fills of "the last day" may begin at a boundary of the provider's day (0:00 or 6:00 in Japan; not written down): a signal
/// decided before the latest boundary that has passed when the fills are read is not taken, whatever the hour of the day, and one
/// decided at or after it is. The same with a ledger and without.
#[test]
fn a_signal_decided_before_the_latest_boundary_of_the_day_is_not_taken() {
    let _one = super::super::auto::one_worker();
    let (hour, minute) = (3_600_000, 60_000);
    let long = Auto {
        enter_within_s: Some(10 * 24 * 3600),
        ..mark()
    };
    // (when the fills are read, decided) -> taken? (the Service starts 10 minutes before the read)
    let run = |now: i64, decided: i64| -> bool {
        crate::fx_orders::behind::set_started(now - 10 * minute);
        let m = Marked::new();
        m.desk.fake.now.set(now);
        m.desk.fake.rate("USD_JPY", "150.000", "150.004", now);
        m.call(&long, &signal(true, decided));
        let taken = m.desk.fake.placed().len() == 1;
        if !taken {
            assert_eq!(m.lines("skip")[0]["reason"], "BEFORE_START_LONG_AGO");
        }
        taken
    };
    // Weeks with no change of the summer time of New York and with it (2026-03-08 and 2026-11-01): the same, as the hours are UTC's.
    for day in [
        "2026-12-10",
        "2026-03-09",
        "2026-03-05",
        "2026-11-02",
        "2026-10-29",
    ] {
        let day = crate::clock::parse_utc_timestamp(&format!("{day}T00:00:00Z")).unwrap() * 1000;
        // Each boundary (0:00 and 6:00 in Japan): a minute before, at, and a minute after (read 30 minutes after it).
        for cut_hour in [15, 21] {
            let cut = day + cut_hour * hour;
            let now = cut + 30 * minute;
            assert_eq!(crate::fx_orders::behind::latest_cut(now), cut);
            assert!(!run(now, cut - minute), "{cut_hour}: a minute before");
            assert!(run(now, cut), "{cut_hour}: at");
            assert!(run(now, cut + minute), "{cut_hour}: a minute after");
        }
        // 7:00 in Japan (22:00 UTC) is not a boundary: the signal of 6:30 (21:30 UTC), read at 7:10, is taken.
        let now = day + 22 * hour + 10 * minute;
        assert!(run(now, day + 21 * hour + 30 * minute));
        // Started between 6:00 and 7:00 in Japan (21:30 UTC), the signal of 5:30 (20:30 UTC) is not taken.
        let now = day + 21 * hour + 30 * minute;
        assert!(!run(now, day + 20 * hour + 30 * minute));
        // Started between 0:00 and 6:00 in Japan (16:00 UTC), the signal of 23:30 (14:30 UTC) is not taken.
        let now = day + 16 * hour;
        assert!(!run(now, day + 14 * hour + 30 * minute));
    }
    // A weekend between: Friday 2026-12-11 decided (6:00 in Japan, the daily bar), Monday 2026-12-14 (10:00 in Japan) started, the
    // week's signal is left out (more than 23 hours before).
    let day = crate::clock::parse_utc_timestamp("2026-12-10T00:00:00Z").unwrap() * 1000;
    assert!(!run(
        day + 4 * 24 * hour + hour,
        day + 24 * hour + 21 * hour
    ));
    crate::fx_orders::behind::set_started(0);
}

/// The reference is the time the fills were read, not the time the signal is looked at: read before a boundary, the fills are taken
/// to reach back to the boundary before it.
#[test]
fn the_boundary_is_counted_from_the_time_the_fills_were_read() {
    let _one = super::super::auto::one_worker();
    let (hour, minute) = (3_600_000, 60_000);
    let day = crate::clock::parse_utc_timestamp("2026-12-10T00:00:00Z").unwrap() * 1000;
    let long = Auto {
        enter_within_s: Some(10 * 24 * 3600),
        ..mark()
    };
    // Read at 20:50 UTC (5:50 in Japan), the boundary is 15:00 UTC.
    let read_at = day + 20 * hour + 50 * minute;
    crate::fx_orders::behind::set_started(read_at - 5 * minute);
    let m = Marked::unreviewed();
    m.desk.fake.now.set(read_at);
    m.desk.fake.rate("USD_JPY", "150.000", "150.004", read_at);
    let ledger = Ledger::new(m.desk.dir.path(), &m.desk.account.account_id);
    behind::read_ahead(&ledger, &m.desk.account, &m.desk.fake, read_at, &|_| {});
    // Ten minutes after, past 6:00 in Japan: a signal of 18:00 UTC is still taken (the fills read reach back to 15:00 UTC).
    m.desk.fake.now.set(read_at + 15 * minute);
    m.desk
        .fake
        .rate("USD_JPY", "150.000", "150.004", read_at + 15 * minute);
    m.call(&long, &signal(true, day + 18 * hour));
    assert_eq!(m.desk.fake.placed().len(), 1);
    crate::fx_orders::behind::set_started(0);
}

/// A person whose ledger is there and who starts the Service again at 9:00: the signal that was taken before is not looked at again
/// (nothing is sent twice, no reason is written), as before.
#[test]
fn a_taken_signal_is_not_looked_at_again_when_the_service_starts_after_the_boundary() {
    let _one = super::super::auto::one_worker();
    let m = Marked::new();
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1);
    // The Service starts again after a boundary, the signal decided before it (the record hands it over once more).
    m.restart();
    crate::fx_orders::behind::set_started(T0 + 3 * 3_600_000);
    m.desk.later(3 * 3_600_000);
    m.call(&mark(), &signal(true, T0));
    assert_eq!(m.desk.fake.placed().len(), 1, "not sent twice");
    assert!(m.lines("skip").is_empty(), "and not written off either");
    crate::fx_orders::behind::set_started(0);
}

/// A line of the auto ledger that is damaged (a byte changed, the length kept, so that no mark says it) stops what is decided from
/// that ledger, as a ledger that cannot be read does. Before, the line was left out, and the entry whose plan it was looked as if
/// it was never taken: the same signal was sent again, with a new plan, whether the position of the first was held or not.
mod damaged {
    use super::*;

    /// Puts an `X` in place of the first byte of the first line of `kind`, in the month file of the auto ledger.
    fn damage(m: &Marked, kind: &str) {
        let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
        let mut done = false;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "ndjson") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut out = String::new();
            for line in text.lines() {
                let v: Value = serde_json::from_str(line).unwrap_or(Value::Null);
                if !done && v["kind"] == kind {
                    out.push_str(&format!("X{}\n", &line[1..]));
                    done = true;
                } else {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            std::fs::write(&path, out).unwrap();
        }
        assert!(done, "a line of {kind}");
    }

    fn again(m: &Marked, signal: &Signal) -> Result<(), Response> {
        m.bind(Some(&mark()));
        called(
            m.desk.dir.path(),
            &m.desk.account,
            &m.desk.fake,
            &mark(),
            signal,
            &|_, _| m.record.get(),
            &|line| m.log.borrow_mut().push(line),
        )
    }

    fn unread(answer: Result<(), Response>) -> String {
        let response = answer.expect_err("the ledger cannot be read");
        assert_eq!(response.status, 503);
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        body["error"]["code"].as_str().unwrap().to_owned()
    }

    fn entries(m: &Marked) -> usize {
        m.desk
            .fake
            .placed()
            .iter()
            .filter(|o| o["position_effect"] == "OPEN")
            .count()
    }

    /// The plan line of the entry is damaged, the position is held (or not): the same signal is not sent again, with the Service
    /// running (its lines not kept, or the file written again) and started again, and after the person has checked.
    #[test]
    fn the_same_signal_is_not_sent_again_when_the_plan_line_of_its_entry_is_damaged() {
        let _one = super::super::super::auto::one_worker();
        for (started_again, held) in [(false, true), (false, false), (true, true), (true, false)] {
            let m = Marked::new();
            m.call(&mark(), &signal(true, T0));
            assert_eq!(entries(&m), 1);
            assert_eq!(m.desk.fake.positions.borrow().len(), 1, "held");
            if !held {
                m.desk.fake.positions.borrow_mut().clear();
            }
            damage(&m, "plan");
            if started_again {
                m.restart();
            }
            m.desk.later(2_000);
            // The record hands the same signal over again, and the look goes on.
            m.record.set(Some((true, T0)));
            let code = unread(again(&m, &signal(true, T0)));
            assert_eq!(code, "FX_LEDGER_UNREADABLE");
            assert!(m.look_fails(), "the look cannot read it either");
            assert_eq!(entries(&m), 1, "restarted {started_again}, held {held}");
            // The person has checked the broker (the Service is started again and the check went through): the damaged line stays
            // a damaged line, and nothing is sent.
            let checked = crate::fx_orders::behind::checked(
                m.desk.dir.path(),
                &m.desk.account,
                &m.desk.fake,
                &json!({"human_confirmed": true, "accept_open": {"positions": 1, "orders": 0,
                    "executions": 0, "ids": {"positions": [], "orders": [], "executions": []}}}),
                m.desk.fake.now.get(),
                &|_| {},
            );
            assert!(
                checked.is_err(),
                "a check does not make a damaged ledger readable"
            );
            crate::fx_orders::behind::reviewed(&ledger(m.desk.dir.path(), "a9"));
            assert_eq!(unread(again(&m, &signal(true, T0))), "FX_LEDGER_UNREADABLE");
            assert_eq!(entries(&m), 1);
        }
    }

    /// One byte of the ledger changed, at every place of every line (to a letter, to a line end, to a zero): no second entry goes
    /// out for the same signal, whether the ledger then reads as it is or cannot be read. The end of a line and the quote that
    /// closes its last text make a line look cut off, and such a line is left out only when nothing refers to what it was.
    #[test]
    fn no_second_entry_goes_out_for_a_byte_changed_anywhere_in_the_ledger() {
        no_second_entry_for_a_byte_changed(false);
    }

    /// The same, the answer of the broker to the entry lost (its result is not known).
    #[test]
    fn no_second_entry_goes_out_for_a_byte_changed_anywhere_when_the_result_is_unknown() {
        no_second_entry_for_a_byte_changed(true);
    }

    fn no_second_entry_for_a_byte_changed(lose_answer: bool) {
        let _one = super::super::super::auto::one_worker();
        let m = Marked::new();
        m.desk.fake.lose_answer.set(lose_answer);
        m.call(&mark(), &signal(true, T0));
        assert_eq!(entries(&m), 1);
        let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
        let month = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "ndjson"))
            .unwrap();
        let whole = std::fs::read(&month).unwrap();
        m.desk.later(2_000);
        let base = m.desk.fake.now.get();
        let mut went_on = Vec::new();
        let mut stopped = 0;
        for at in 0..whole.len() {
            for byte in [b'X', b'\n', 0_u8] {
                if whole[at] == byte {
                    continue;
                }
                let mut damaged = whole.clone();
                damaged[at] = byte;
                // A line that is still JSON (a letter of a name or a digit changed) is a line with other words: it is not a line
                // that is not JSON, and nothing can tell it from a line written so.
                if damaged.split(|&b| b == b'\n').all(|l| {
                    l.iter().all(u8::is_ascii_whitespace)
                        || serde_json::from_slice::<Value>(l).is_ok()
                }) {
                    continue;
                }
                std::fs::write(&month, &damaged).unwrap();
                m.desk.fake.now.set(base);
                crate::fx_orders::forgotten(&dir);
                m.record.set(Some((true, T0)));
                if let Err(response) = again(&m, &signal(true, T0)) {
                    assert_eq!(response.status, 503, "byte {at} -> {byte}");
                    stopped += 1;
                }
                // The look of the Worker goes on with the signals that wait (the clock goes back, for the signal is not to run out).
                m.desk.fake.now.set(base);
                m.desk.later(1_000);
                let _ = m.look_fails();
                if entries(&m) != 1 {
                    went_on.push((at, byte));
                    break;
                }
            }
            if !went_on.is_empty() {
                break;
            }
        }
        let text = String::from_utf8_lossy(&whole).into_owned();
        assert!(
            went_on.is_empty(),
            "a second entry went out for a change at {went_on:?} of {} bytes ({stopped} stopped): {}",
            whole.len(),
            went_on
                .first()
                .map(|(at, _)| text
                    .lines()
                    .scan(0, |end, l| {
                        *end += l.len() + 1;
                        Some((*end, l))
                    })
                    .find(|(end, _)| end > at)
                    .map(|(_, l)| l.chars().take(60).collect::<String>())
                    .unwrap_or_default())
                .unwrap_or_default()
        );
    }

    /// A plan line whose steps are gone (the key of them changed, a bracket): the looks took its first step, and there was none,
    /// so that every look of the auto orders panicked at it, at every look after it. It is a line that cannot be read now.
    #[test]
    fn a_plan_with_no_steps_is_a_damaged_line_and_no_look_panics_at_it() {
        let _one = super::super::super::auto::one_worker();
        let m = Marked::new();
        m.call(&mark(), &signal(true, T0));
        let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
        let month = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "ndjson"))
            .unwrap();
        let text = std::fs::read_to_string(&month).unwrap();
        for changed in [
            text.replacen("\"steps\"", "\"Xteps\"", 1),
            text.replacen("\"steps\":[", "\"steps\":{", 1)
                .replacen("}]", "}}", 1),
        ] {
            assert_ne!(changed, text);
            std::fs::write(&month, changed).unwrap();
            crate::fx_orders::forgotten(&dir);
            m.record.set(Some((true, T0)));
            for _ in 0..2 {
                m.desk.later(1_000);
                assert!(m.look_fails(), "the look says the ledger cannot be read");
            }
            assert_eq!(unread(again(&m, &signal(true, T0))), "FX_LEDGER_UNREADABLE");
            assert_eq!(entries(&m), 1);
        }
    }

    /// The signal line, the skip line and the step lines too: any damaged line stops it, not only the plan's.
    #[test]
    fn a_damaged_signal_step_or_skip_line_stops_the_ledger_as_well() {
        let _one = super::super::super::auto::one_worker();
        for kind in ["signal", "step", "plan"] {
            let m = Marked::new();
            m.desk.fake.lose_answer.set(true);
            m.call(&mark(), &signal(true, T0));
            damage(&m, kind);
            crate::fx_orders::forgotten(&ledger(m.desk.dir.path(), "a9").dir);
            m.desk.later(1_000);
            assert!(m.look_fails(), "{kind}");
            assert_eq!(unread(again(&m, &signal(true, T0))), "FX_LEDGER_UNREADABLE");
            // What was sent once is not sent again for the line that was lost (the step of the same `client_id`).
            assert_eq!(m.desk.fake.placed().len(), 1, "{kind}");
        }
    }

    /// A line cut off by a stop at the end of the file is not damage: the Service started again reads on, and closes it with the
    /// next line (the entry is not stopped, the exit closes what the entry opened).
    #[test]
    fn a_line_cut_off_at_the_end_is_not_damage_and_the_next_line_closes_it() {
        let _one = super::super::super::auto::one_worker();
        let m = Marked::new();
        m.call(&mark(), &signal(true, T0));
        let dir = ledger(m.desk.dir.path(), "a9").dir.clone();
        let month = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "ndjson"))
            .unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&month)
            .unwrap();
        std::io::Write::write_all(&mut file, b"{\"kind\":\"signal\",\"id\":\"q").unwrap();
        drop(file);
        m.restart();
        m.desk.later(BAR);
        m.call(&mark(), &signal(false, T0 + BAR));
        m.look();
        // The close went out, and the ledger was written behind the cut line.
        let closes = m
            .desk
            .fake
            .placed()
            .iter()
            .filter(|o| o["position_effect"] == "CLOSE")
            .count();
        assert_eq!(closes, 1, "{:?}", m.desk.fake.placed());
        assert_eq!(entries(&m), 1);
        let text = std::fs::read_to_string(&month).unwrap();
        assert_eq!(
            text.lines()
                .filter(|l| serde_json::from_str::<Value>(l).is_err())
                .count(),
            1,
            "only the cut line"
        );
    }
}

/// How many plans and signals the screen's reading of the automatic orders has, for a day in Japan or (none) as the screen asks.
fn auto_read(m: &Marked, day: Option<&str>) -> (usize, usize) {
    let answer = super::super::auto::read(
        m.desk.dir.path(),
        &m.desk.account,
        day,
        m.desk.fake.now.get(),
    );
    let body: Value = serde_json::from_slice(&answer.unwrap_or_else(|r| r).body).unwrap();
    let count = |key: &str| body[key].as_array().map_or(0, Vec::len);
    (count("plans"), count("signals"))
}

/// A call made just before and after midnight in Japan, and before and at nine (midnight in UTC): it is of its day in Japan when
/// a day is asked for, it is shown with no day asked for, and it leaves that reading a day later when it is settled.
#[test]
fn what_is_called_around_the_ends_of_a_day_is_of_its_day_in_japan() {
    let _one = super::super::auto::one_worker();
    for (at, day, not) in [
        ("2026-11-26T14:59:00Z", "2026-11-26", "2026-11-27"), // 23:59
        ("2026-11-26T15:00:00Z", "2026-11-27", "2026-11-26"), // 0:00
        ("2026-11-26T15:01:00Z", "2026-11-27", "2026-11-26"), // 0:01
        ("2026-11-26T23:59:00Z", "2026-11-27", "2026-11-26"), // 8:59
        ("2026-11-27T00:00:00Z", "2026-11-27", "2026-11-26"), // 9:00
        ("2026-11-27T00:01:00Z", "2026-11-27", "2026-11-26"), // 9:01
    ] {
        let m = Marked::new();
        let at = ms_of(&json!(at)).as_i64().unwrap();
        m.desk.later(at - m.desk.fake.now.get());
        m.call(&mark(), &signal(true, at));
        assert_eq!(auto_read(&m, Some(day)), (1, 1), "{at} {day}");
        assert_eq!(auto_read(&m, Some(not)), (0, 0), "{at} {not}");
        assert_eq!(auto_read(&m, None), (1, 1), "{at}");
        // The elapsed time is what is counted: a minute over midnight, nine hours over the other, to the end of the 24 hours.
        m.desk.later(60_000);
        assert_eq!(auto_read(&m, None).1, 1, "{at}");
        m.desk.later(9 * 3_600_000);
        assert_eq!(auto_read(&m, None).1, 1, "{at}");
        m.desk.later(24 * 3_600_000 - 9 * 3_600_000 - 60_000);
        assert_eq!(auto_read(&m, None).1, 1, "{at} at the end of the 24 hours");
        m.desk.later(1);
        assert_eq!(auto_read(&m, None).1, 0, "{at} a moment after");
    }
}

/// What has not been settled has no time limit: an entry that stands is on the screen's reading whatever its day, and a day asked
/// for shows only that day's.
#[test]
fn an_entry_that_stands_is_read_whatever_its_day() {
    let _one = super::super::auto::one_worker();
    let m = filled_and_unlisted();
    m.desk.later(10 * 24 * 3_600_000);
    assert_eq!(standing(&m).len(), 1);
    assert_eq!(auto_read(&m, None).0, 1, "the plan that stands");
    assert_eq!(
        auto_read(&m, Some("2026-11-18")).0,
        1,
        "the day it was called"
    );
    assert_eq!(auto_read(&m, Some("2026-11-28")).0, 0, "another day");
}

/// The close reached the broker and filled, and the list of positions is late (it still shows the position). What the stop put again
/// for a close that is not known does depends on what the broker says of the close itself and of the orders of the position:
/// - its record is read (filled, standing, filled in part): the close is known, and no stop is put for a position that is being
///   closed or is closed (the screen says none rests, and why);
/// - its record is not there but the orders can be read and none closes the position: the close is not known, and the stop that was
///   taken off is put again once, for the size the close was for, by the position's number;
/// - the orders cannot be read (and so the record cannot): nothing is put, for whether another order rests on the position is not
///   known; the screen says the state of the stop is not known.
#[test]
fn a_stop_is_put_for_a_close_of_no_known_record_and_not_for_one_the_broker_shows() {
    let _one = super::super::auto::one_worker();
    // (the broker's record of the close, the list of orders, stops put, the screen's `stop`)
    // (the close reached the broker, its record is read, stops put, the screen's `stop`)
    for (reaches, record_readable, stops_put, state) in [
        (true, true, 0, "MISSING"),
        (false, false, 1, "RESTING"),
        (true, false, 0, "UNKNOWN"),
    ] {
        // Reached and filled, with the list of positions late (it still shows the position): its orders cannot be read at the first
        // look, so that nothing is put; when the record is readable it is read after it and shows the close filled. Not reached:
        // the record is not there, and the orders are read.
        let m = exit_with_no_answer_then(reaches, false, &|_| {});
        if record_readable {
            m.desk.fake.list_fails.set(false);
        }
        for _ in 0..3 {
            m.desk.later(31_000);
            m.look();
        }
        let label = format!("reached {reaches}, record {record_readable}");
        assert_eq!(stop_orders(&m).len(), stops_put, "{label}");
        assert_eq!(closes_sent(&m), 1, "{label}");
        if let Some(row) = standing(&m).first() {
            assert_eq!(row["exit_unsettled"]["stop"], state, "{label}: {row}");
        }
    }
}

/// (QV's conditions 1 and 2 of a stop put for a close that is not known) The broker refuses the stop put again, whatever the reason:
/// no other order is sent in its place (no new entry, no stop of another size, no second stop), the looks go on, and a second look
/// and a Service started again do not send a second stop.
#[test]
fn a_stop_put_for_a_close_not_known_that_the_broker_refuses_is_not_replaced_or_sent_twice() {
    let _one = super::super::auto::one_worker();
    for (code, class) in [
        ("ERR-189", None),
        ("ERR-200", None),
        ("ERR-423", None),
        ("ORDER_NOT_ALLOWED", None),
        ("BROKER_REJECTED", None),
        ("SOMETHING_ELSE", Some("REFUSED")),
    ] {
        let m = exit_with_no_answer_then(false, true, &|m| {
            m.desk.fake.refuse_guards.set(9);
            *m.desk.fake.refuse_code.borrow_mut() = Some(code.to_owned());
            if let Some(class) = class {
                *m.desk.fake.refuse_class.borrow_mut() = Some(class.to_owned());
            }
        });
        let after_first = m.desk.fake.placed().len();
        let stops_first = stop_orders(&m).len();
        assert!(stops_first <= 1, "{code}: {stops_first}");
        for round in 0..6 {
            if round == 3 {
                super::super::auto::restarted();
            }
            m.desk.later(31_000);
            m.look();
        }
        assert_eq!(
            m.desk.fake.placed().len(),
            after_first,
            "{code}: nothing more is sent"
        );
        assert_eq!(new_orders(&m), 1, "{code}: no new entry");
        assert_eq!(closes_sent(&m), 1, "{code}: no second close");
        assert!(
            m.desk.fake.positions.borrow().len() == 1,
            "{code}: the position is still there"
        );
    }
}

/// (Route 2) The close did not reach the broker and the broker's orders cannot be read: whether a stop rests is not known, so none is
/// sent (`UNKNOWN`, never `MISSING`); the person is told once; when the orders are read again one stop is put, once, for the position.
/// A position that is another than the entry's (the side) gets none.
#[test]
fn no_stop_is_put_for_a_close_not_known_while_whether_one_rests_is_not_known() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer_then(false, false, &|m| m.desk.fake.list_fails.set(true));
    for round in 0..8 {
        if round == 4 {
            super::super::auto::restarted();
        }
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 0);
    assert_eq!(new_orders(&m), 1);
    assert_eq!(closes_sent(&m), 1);
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop"], "UNKNOWN", "{row}");
    assert_eq!(row["stop_not_put"], "PROTECTION_UNKNOWN", "{row}");
    assert_eq!(
        m.events("fx_auto_exit_unsettled"),
        2,
        "once, and once after a start again"
    );
    assert!(
        m.log
            .borrow()
            .iter()
            .filter(|l| l["event"] == "fx_auto_exit_unsettled")
            .all(|l| l["stop"] == "UNKNOWN")
    );
    // The orders can be read again: one stop, once.
    m.desk.fake.list_fails.set(false);
    for _ in 0..6 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 1);
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "RESTING");
    assert_eq!(closes_sent(&m), 1);
    // The position is the other side (not the entry's): none.
    let m = exit_with_no_answer_then(false, false, &|m| {
        m.desk.fake.positions.borrow_mut()[0]["side"] = json!("SELL");
    });
    for _ in 0..4 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 0);
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop"], "UNKNOWN", "{row}");
    assert_eq!(row["stop_not_put"], "POSITION_DIFFERS", "{row}");
}

/// The stop put for a close (or a part) that is not known is not put when the last rate read (of any age) is past its value, and is put
/// when it is not or when there is no rate to read: a value equal to the rate counts as past (bid for a long position). Both places
/// ask the same.
#[test]
fn a_stop_for_a_close_not_known_goes_unless_the_last_rate_read_is_past_its_value() {
    let _one = super::super::auto::one_worker();
    // (the rate left: bid, its age in ms; None: no rate) and whether the stop (149.707) is put.
    type Rate<'a> = Option<(&'a str, i64)>;
    let cases: [(Rate, bool, &str); 6] = [
        (None, true, "no rate"),
        (
            Some(("149.700", 3_600_000)),
            false,
            "an old rate past the value",
        ),
        (
            Some(("150.000", 3_600_000)),
            true,
            "an old rate not past it",
        ),
        (Some(("149.707", 0)), false, "a new rate equal to the value"),
        (Some(("149.708", 0)), true, "a new rate just above it"),
        (Some(("149.706", 0)), false, "a new rate just past it"),
    ];
    for (rate, put, what) in cases {
        let set = |m: &Marked| {
            m.desk.fake.no_quote.set(rate.is_none());
            if let Some((bid, age)) = rate {
                let at = m.desk.fake.now.get() - age;
                let ask = format!("{:.3}", bid.parse::<f64>().unwrap() + 0.004);
                m.desk.fake.rate("USD_JPY", bid, &ask, at);
            }
        };
        // A close (the whole).
        let m = exit_with_no_answer_then(false, false, &set);
        for _ in 0..3 {
            m.desk.later(31_000);
            m.look();
        }
        assert_eq!(stop_orders(&m).len(), usize::from(put), "close, {what}");
        let row = standing(&m)[0]["exit_unsettled"].clone();
        assert_eq!(
            row["stop"],
            if put { "RESTING" } else { "NOT_PLACEABLE" },
            "close, {what}: {row}"
        );
        // A part.
        let m = a_part_not_known(0.5, None, false);
        set(&m);
        let before = m.desk.fake.placed().len();
        looks(&m);
        assert_eq!(
            stops_after(&m, before).len(),
            usize::from(put),
            "part, {what}"
        );
        let row = standing(&m)[0]["exit_unsettled"].clone();
        assert_eq!(
            row["stop"],
            if put { "RESTING" } else { "NOT_PLACEABLE" },
            "part, {what}: {row}"
        );
    }
}

/// The same for a short position: its stop is above the entry and the rate read is the ask (past when the value is at or below it).
#[test]
fn a_stop_for_a_short_close_not_known_goes_unless_the_last_ask_read_is_past_its_value() {
    let _one = super::super::auto::one_worker();
    let short = |entry: bool, decided: i64| Signal {
        side: "short".to_owned(),
        ..signal(entry, decided)
    };
    for (ask_delta, put, what) in [
        ("-0.001", true, "the ask under the value"),
        ("0.000", false, "the ask equal to the value"),
        ("0.001", false, "the ask past the value"),
        ("none", true, "no rate"),
    ] {
        let m = Marked::new();
        m.call(&mark(), &short(true, T0));
        m.desk.later(BAR);
        m.desk.fake.drop_order.set(true);
        m.call(&mark(), &short(false, T0 + BAR));
        let value =
            dec(&m.lines("plan")[0]["steps"][0]["stop_price"]).expect("the stop of the entry");
        if ask_delta == "none" {
            m.desk.fake.no_quote.set(true);
        } else {
            let ask = value + Decimal::from_str(ask_delta).unwrap();
            let bid = ask - Decimal::from_str("0.004").unwrap();
            m.desk.fake.rate(
                "USD_JPY",
                &text(bid),
                &text(ask),
                m.desk.fake.now.get() - 3_600_000,
            );
        }
        for _ in 0..4 {
            m.desk.later(31_000);
            m.look();
        }
        let stops = m
            .desk
            .fake
            .placed()
            .iter()
            .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] == "STOP")
            .count();
        assert_eq!(stops, usize::from(put), "{what}");
    }
}

/// A stop put for a close that is not known, whose acceptance is not confirmed (the answer is lost and the broker's record is not to be
/// read): the screen says it was sent, not that it rests (`UNVERIFIED`), and what is told never says the broker accepted it; a second
/// one is not sent.
#[test]
fn a_stop_whose_acceptance_is_not_confirmed_is_not_said_to_be_on() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer_then(false, true, &|m| m.desk.fake.hide_record.set(true));
    assert_eq!(stop_orders(&m).len(), 1, "sent once");
    for round in 0..6 {
        if round == 3 {
            super::super::auto::restarted();
        }
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 1, "never a second one");
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["stop"], "UNVERIFIED", "{row}");
    let told: Vec<Value> = m
        .log
        .borrow()
        .iter()
        .filter(|l| l["event"] == "fx_auto_exit_unsettled")
        .cloned()
        .collect();
    assert!(!told.is_empty());
    for line in &told {
        assert_eq!(line["stop"], "UNVERIFIED", "{line}");
        let (_, text) = told_of(line).unwrap();
        assert!(
            !text.contains("受け付けました") && text.contains("確かめられていません"),
            "{text}"
        );
    }
}

/// The client id of the first step of the plan of a role ("exit", "part", "protect") of the ledger.
fn client_of(m: &Marked, role: &str) -> Value {
    m.lines("plan")
        .iter()
        .find(|p| p["auto"]["role"] == role)
        .and_then(|p| {
            p["steps"]
                .as_array()?
                .iter()
                .find(|s| s["kind"] == "MARKET" || s["kind"] == "OCO")
                .map(|s| s["client_id"].clone())
        })
        .unwrap_or_else(|| panic!("no plan of {role}"))
}

/// The broker comes to show an order of this name as it ended.
fn shown(m: &Marked, client_id: &Value, state: &str, filled: &str) {
    m.desk.fake.orders.borrow_mut().push(json!({
        "client_id": client_id, "order_id": format!("late-{state}"), "state": state,
        "filled_quantity": filled, "instrument": {"market": "FX", "symbol": "USD_JPY"},
    }));
}

/// (Route 3) A close that was not known and had a stop put for it is found filled later: the stop may rest with no position. Nothing
/// more is sent (no cancel, no second stop, no new order); the person is told once, the screen keeps the row; a stop the broker
/// shows ended is no more told.
#[test]
fn a_close_found_filled_later_leaves_a_stop_that_is_told_and_shown_and_not_cancelled() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer_then(false, true, &|_| {});
    assert_eq!(stop_orders(&m).len(), 1);
    assert_eq!(standing(&m)[0]["exit_unsettled"]["stop"], "RESTING");
    let sent = m.desk.fake.placed().len();
    let cancels = m.methods("orders.cancel");
    // The close was taken after all: the position is gone and the record is there.
    shown(&m, &client_of(&m, "exit"), "FILLED", "100");
    m.desk.fake.positions.borrow_mut().clear();
    for _ in 0..4 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(m.desk.fake.placed().len(), sent, "nothing more is sent");
    assert_eq!(
        m.methods("orders.cancel"),
        cancels,
        "the stop is not cancelled"
    );
    assert_eq!(m.events("fx_auto_stop_left"), 1, "told once");
    let row = standing(&m)[0].clone();
    assert_eq!(row["stands"], "OVER", "{row}");
    assert_eq!(row["exit_unsettled"]["kind"], "STOP_LEFT", "{row}");
    assert_eq!(row["exit_unsettled"]["stop"], "RESTING");
    assert_eq!(row["exit_unsettled"]["stop_size"], "100");
    assert!(row["exit_unsettled"]["position"].is_string());
    let (subject, text) = told_of(&json!({"event": "fx_auto_stop_left"})).unwrap();
    assert!(
        subject.contains("損切り")
            && text.contains("取り消しません")
            && text.contains("建玉が無い事を確かめてから")
            && text.contains("取り消さないでください")
    );
    assert!(
        !text.chars().any(|c| c.is_ascii_digit()),
        "no number goes out"
    );
    // The broker shows the stop ended (taken off by itself): the row goes.
    let stop_id = stop_orders(&m)[0]["client_id"].clone();
    for order in m.desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == stop_id {
            order["state"] = json!("CANCELLED");
        }
    }
    for _ in 0..3 {
        m.desk.later(31_000);
        m.look();
    }
    assert!(
        standing(&m)
            .iter()
            .all(|r| r["exit_unsettled"]["kind"] != "STOP_LEFT"),
        "{:?}",
        standing(&m)
    );
    assert_eq!(m.events("fx_auto_stop_left"), 1);
}

/// (Route 3, part) A part that was not known and had a stop put for it (for what the rules meant to leave, with the list still at the
/// quantity before the part) is found refused later: the stop covers less than the position. Nothing is put over it (not the whole,
/// not the difference); the person is told once and the screen shows the two sizes.
#[test]
fn a_part_found_refused_later_leaves_a_short_stop_that_is_told_and_nothing_is_put_over_it() {
    let _one = super::super::auto::one_worker();
    let m = a_part_not_known(0.3, None, false);
    let before = m.desk.fake.placed().len();
    looks(&m);
    assert_eq!(stops_after(&m, before).len(), 1);
    assert_eq!(stops_after(&m, before)[0]["quantity"], "70");
    assert_eq!(m.events("fx_auto_stop_short"), 0, "not known yet");
    let sent = m.desk.fake.placed().len();
    shown(&m, &client_of(&m, "part"), "REJECTED", "0");
    for _ in 0..6 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(
        m.desk.fake.placed().len(),
        sent,
        "no 100, no 30 over the 70"
    );
    assert_eq!(m.events("fx_auto_stop_short"), 1, "told once");
    let row = standing(&m)[0]["exit_unsettled"].clone();
    assert_eq!(row["kind"], "STOP_SHORT", "{row}");
    assert_eq!(row["stop_size"], "70");
    assert_eq!(row["position_size"], "100");
    super::super::auto::restarted();
    m.desk.later(31_000);
    m.look();
    assert_eq!(
        m.desk.fake.placed().len(),
        sent,
        "a start again sends nothing"
    );
    // Found filled instead: the stop is for what is left, nothing to tell.
    let m = a_part_not_known(0.3, None, false);
    looks(&m);
    shown(&m, &client_of(&m, "part"), "FILLED", "30");
    m.desk.fake.positions.borrow_mut()[0]["quantity"] = json!("70");
    for _ in 0..4 {
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(m.events("fx_auto_stop_short"), 0);
    assert!(standing(&m)[0]["exit_unsettled"].is_null());
}

/// A stop put for a close that is not known, whose answer is lost: the plan of it is in the ledger before anything is sent, so no
/// second one goes at any later look or after a Service started again.
#[test]
fn a_stop_put_for_a_close_not_known_whose_answer_is_lost_is_not_sent_twice() {
    let _one = super::super::auto::one_worker();
    let m = exit_with_no_answer_then(false, true, &|m| m.desk.fake.lose_answer.set(true));
    let stops = stop_orders(&m).len();
    assert_eq!(stops, 1, "put once");
    for round in 0..8 {
        if round % 3 == 2 {
            super::super::auto::restarted();
        }
        m.desk.later(31_000);
        m.look();
    }
    assert_eq!(stop_orders(&m).len(), 1, "never a second one");
    assert_eq!(new_orders(&m), 1);
}
