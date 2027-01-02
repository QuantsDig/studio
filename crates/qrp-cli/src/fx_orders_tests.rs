//! The orders pressed for by hand, against a broker that lives in memory. Every rate here is
//! made up; no order leaves the test.

use std::cell::{Cell, RefCell};

use super::*;

const T0: i64 = 1_795_000_000_000;

fn none(_: Value) {}

#[test]
fn what_fails_after_the_order_was_handed_over_does_not_say_it_was_not_sent() {
    // The lines of the ledger that go through after the broker took the market order: none, the result only, and so on.
    // The line that fails is the result of the order (the order may have arrived, the ledger does not know), the stop's `SENT`
    // line (the order's result is written, the stop is not handed over), or the result of the stop.
    for (through, words) in [
        (0u32, "SENT_NOT_WRITTEN"),
        (1, "SENT_THEN_STOPPED"),
        (2, "SENT_THEN_STOPPED"),
        (3, "SENT_THEN_STOPPED"),
        (4, "SENT_NOT_WRITTEN"),
    ] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.fake.fail_writes_after_place.set(Some((through, 99)));
        let (status, answer) = desk.press(&plan);
        super::FAIL_WRITES.with(|f| f.set((0, 0)));
        let error = &answer["error"];
        assert_eq!(status, 500, "through={through}");
        assert_eq!(error["code"], "FX_ORDER_SENT_UNRECORDED", "{answer}");
        assert_eq!(error["words_code"], words, "through={through} {answer}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("取引先へ渡しました"), "{message}");
        assert!(message.contains("取引先の画面で"), "{message}");
        // Neither that it was sent nor that it was not, and no word to press again.
        for not_said in ["送れませんでした", "送りました", "もう一度", "押し直"]
        {
            assert!(!message.contains(not_said), "{not_said}: {message}");
        }
        assert_eq!(error["words_values"]["cause"], "FX_LEDGER_NOT_WRITTEN");
    }
}

#[test]
fn a_ledger_that_cannot_be_written_before_anything_is_handed_over_says_it_was_not_sent() {
    // What was handed over by a press before does not make the next one say so (nothing is kept from one press to the next).
    let first = Desk::new();
    let (_, plan) = first.arm(buy(Some("20")));
    first.fake.fail_writes_after_place.set(Some((0, 99)));
    let (_, answer) = first.press(&plan);
    super::FAIL_WRITES.with(|f| f.set((0, 0)));
    assert_eq!(answer["error"]["code"], "FX_ORDER_SENT_UNRECORDED");
    for fails in [1u32, 2, 3] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        super::FAIL_WRITES.with(|f| f.set((0, fails)));
        let (status, answer) = desk.press(&plan);
        super::FAIL_WRITES.with(|f| f.set((0, 0)));
        assert_eq!(status, 500, "fails={fails}");
        assert_eq!(answer["error"]["code"], "FX_LEDGER_NOT_WRITTEN", "{answer}");
        assert_eq!(answer["error"]["words_code"], "ORDER_NOT_SENT", "{answer}");
        assert!(desk.fake.placed().is_empty(), "fails={fails}");
    }
}

/// A press answered as not sent (the line of the plan is written, the line that says the order is sent is not) leaves no plan that a
/// look sends later: nothing is handed over by the look, the plan is stopped, and pressing again is the one order.
#[test]
fn a_plan_answered_as_not_sent_is_not_sent_later_and_pressing_again_sends_once() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    // The plan's line goes through, the next line does not, once.
    super::FAIL_WRITES.with(|f| f.set((1, 1)));
    let (status, answer) = desk.press(&plan);
    super::FAIL_WRITES.with(|f| f.set((0, 0)));
    assert_eq!(status, 500, "{answer}");
    assert_eq!(answer["error"]["code"], "FX_LEDGER_NOT_WRITTEN", "{answer}");
    assert_eq!(answer["error"]["words_code"], "ORDER_NOT_SENT", "{answer}");
    assert!(desk.fake.placed().is_empty());
    // The plan is stopped in the ledger as not sent, and no look sends it.
    assert_eq!(plans_of(&desk)[0].0, "STOPPED");
    let stopped = desk.orders()["plans"][0]["stopped"].clone();
    assert_eq!(stopped["code"], "PLAN_NOT_SENT", "{stopped}");
    // It says the ledger could not be written or could not be read.
    assert!(
        stopped["message"]
            .as_str()
            .unwrap()
            .contains("記録に書けなかったか、読めなかったので"),
        "{stopped}"
    );
    // Nothing was sent: its words do not speak of a position with no stop.
    assert!(
        !stopped["message"]
            .as_str()
            .unwrap()
            .contains("損切り・利確は置いていません"),
        "{stopped}"
    );
    // (The clock stays within the time a plan made stands: the drafts are shared by the tests.)
    for _ in 0..3 {
        desk.later(5_000);
        desk.tick();
    }
    assert!(desk.fake.placed().is_empty(), "a look sent it");
    // Pressed again (a new plan, as the screen has the person arm it again): one order.
    let (_, again) = desk.arm(buy(Some("20")));
    assert_eq!(desk.press(&again).0, 200);
    assert_eq!(opens(&desk), 1);
    desk.later(5_000);
    desk.tick();
    assert_eq!(opens(&desk), 1);
}

/// The ledger keeps failing after the press: the plan is given up in memory, the looks send nothing, a press is refused while the plan
/// is not stopped in the ledger, and the stop is written once the ledger takes it.
#[test]
fn a_plan_answered_as_not_sent_sends_nothing_while_its_stop_cannot_be_written() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    // The line of the plan, then the order's line and the stop's fail, and a look's try at the stop too.
    super::FAIL_WRITES.with(|f| f.set((1, 3)));
    assert_eq!(desk.press(&plan).0, 500);
    assert_eq!(plans_of(&desk)[0].0, "RUNNING");
    desk.later(5_000);
    desk.tick();
    assert!(desk.fake.placed().is_empty());
    assert_eq!(
        plans_of(&desk)[0].0,
        "RUNNING",
        "the stop cannot be written yet"
    );
    // The ledger takes lines again: the next look writes the stop, and sends nothing.
    super::FAIL_WRITES.with(|f| f.set((0, 0)));
    desk.later(5_000);
    desk.tick();
    assert!(desk.fake.placed().is_empty());
    assert_eq!(plans_of(&desk)[0].0, "STOPPED");
    let (_, again) = desk.arm(buy(Some("20")));
    assert_eq!(desk.press(&again).0, 200);
    assert_eq!(opens(&desk), 1);
}

/// What a restart does to a plan given up (nothing but the plan's line is in the ledger): it is not sent, at any time after the press
/// (the boundary of the two minutes included), and it is stopped with the words of a restart, saying what is not known. A plan that
/// was not given up, in the process that wrote it, is sent at the first look as before.
#[test]
fn a_restart_never_sends_a_plan_that_no_line_says_was_sent() {
    let mut unexpected = Vec::new();
    for elapsed in [10_000, PLAN_MOST_MS - 1, PLAN_MOST_MS, PLAN_MOST_MS + 1] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        let pressed = desk.fake.now.get();
        super::FAIL_WRITES.with(|f| f.set((1, 99)));
        let (status, answer) = desk.post(json!({
            "plan_id": plan["plan_id"], "human_confirmed": true, "pressed_at": pressed
        }));
        super::FAIL_WRITES.with(|f| f.set((0, 0)));
        assert_eq!(status, 500);
        assert_eq!(answer["error"]["words_code"], "ORDER_NOT_SENT");
        assert!(desk.fake.placed().is_empty());
        forget_not_sent(&Ledger::new(desk.dir.path(), &desk.account.account_id));
        desk.later(elapsed);
        desk.tick();
        desk.later(5_000);
        desk.tick();
        if opens(&desk) != 0 {
            unexpected.push((elapsed, opens(&desk)));
        }
        let plans = plans_of(&desk);
        assert_eq!(plans[0].0, "STOPPED", "{elapsed}");
        let stopped = desk.orders()["plans"][0]["stopped"].clone();
        assert_eq!(stopped["code"], "PLAN_RESTARTED", "{stopped}");
        let message = stopped["message"].as_str().unwrap();
        assert!(
            message.contains("起動し直された") && message.contains("確かめてください"),
            "{message}"
        );
        assert!(!message.contains("損切りが付いていない"), "{message}");
    }
    assert!(unexpected.is_empty(), "orders sent: {unexpected:?}");
    // A plan that the process itself wrote and did not give up goes out at the first look, as the first press of it does.
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    assert_eq!(opens(&desk), 1);
}

/// The stop put again for a refused close (a plan of its own, with nothing sent) is treated the same: not sent after a restart, and
/// the words say that the position may have no stop.
#[test]
fn a_put_back_plan_found_unsent_after_a_restart_is_not_sent_and_says_the_position_may_have_no_stop()
{
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let now = desk.fake.now.get();
    let mut step = guard_step(
        1,
        "BUY",
        Decimal::new(100, 0),
        Some(json!({"price": "149.800"})),
        None,
    );
    step["position"] = json!("p0");
    step["when"] = json!("NOW");
    step["client_id"] = json!("put-1");
    step["text"] = json!(guard_text(&step));
    let line = json!({
        "kind": "plan", "plan_id": "put-plan", "account": desk.account.account_id, "pair": "USD_JPY",
        "action": "protect", "pressed_at": now, "confirmed_at": now, "steps": [step], "auto": Value::Null,
        "at_send": {"why": "CLOSE_REFUSED", "plan": "some-close"}, "at": now,
    });
    plan_line(&ledger, now, &line).ok().expect("written");
    forget_not_sent(&ledger);
    lock(&KEEP).fresh.remove("put-plan");
    let placed = desk.fake.placed().len();
    desk.later(5_000);
    desk.tick();
    assert_eq!(desk.fake.placed().len(), placed, "nothing is sent");
    let plans = fold(&desk.ledger()).0;
    let put = plans.iter().find(|p| p.id() == "put-plan").unwrap();
    let stopped = put.stopped.as_ref().expect("stopped");
    assert_eq!(stopped["code"], "PLAN_RESTARTED");
    assert!(
        stopped["message"]
            .as_str()
            .unwrap()
            .contains("損切りが付いていないかもしれません")
    );
}

/// How many new orders (not the stop after it) the broker has been handed.
/// The orders of the fake that close (the stops and takes put on positions).
fn closes(desk: &Desk) -> Vec<Value> {
    desk.fake
        .placed()
        .into_iter()
        .filter(|order| order["position_effect"] == "CLOSE")
        .collect()
}

/// A new order that the broker filled into two positions: no stop goes on any of them (one for the first one's quantity would leave the
/// other bare while the screen says it is guarded), the plan stops and says which positions are bare and not to press again, and an
/// AI's new order is held.
#[test]
fn a_new_order_filled_into_two_positions_puts_no_stop_and_holds_an_ais_new_order() {
    let desk = ai_desk();
    desk.fake.split_into.set(2);
    desk.fake.strict_sizes.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&plan);
    assert_eq!(status, 200, "{pressed}");
    assert_eq!(pressed["steps"][0]["state"], "FILLED", "{pressed}");
    assert_eq!(pressed["steps"][1]["state"], "SKIPPED", "{pressed}");
    assert!(closes(&desk).is_empty(), "{:?}", closes(&desk));
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    assert_eq!(pressed["stopped"]["code"], "PROTECT_PARTIAL", "{pressed}");
    assert_eq!(
        pressed["stopped"]["words_code"], "PROTECT_SPLIT",
        "{pressed}"
    );
    let message = pressed["stopped"]["message"].as_str().unwrap();
    assert!(message.contains("p0（50）・p1（50）"), "{message}");
    assert!(message.contains("もう一度押さず"), "{message}");
    assert!(message.contains("どの建玉にも付けていません"), "{message}");
    let (status, held) = ai_sends(&desk, "open");
    assert_eq!(
        (
            status,
            &held["error"]["code"],
            &held["error"]["words_values"]["why"]
        ),
        (409, &json!("FX_AI_HELD"), &json!("UNPROTECTED")),
        "{held}"
    );
    // The person looked: let go of.
    let id = desk.orders()["plans"][0]["plan_id"].clone();
    let answer = held::checked(
        desk.dir.path(),
        &desk.account,
        &json!({"plan_id": id, "human_confirmed": true}),
    );
    assert!(answer.is_ok());
    assert_eq!(ai_sends(&desk, "open").0, 200);
}

/// With a take-profit too, and with a broker that would refuse anything: nothing goes out for a split order, whatever the stop would
/// have been (no order for the first position's quantity, no second one for the take).
#[test]
fn a_new_order_filled_into_two_positions_sends_neither_stop_nor_take() {
    for refuse in [0, 9] {
        let desk = Desk::new();
        desk.fake.split_into.set(2);
        desk.fake.strict_sizes.set(true);
        desk.fake.refuse_guards.set(refuse);
        let mut intent = buy(Some("20"));
        intent["take_pips"] = json!("30");
        let (_, plan) = desk.arm(intent);
        let (_, pressed) = desk.press(&plan);
        assert!(closes(&desk).is_empty(), "{:?} {pressed}", closes(&desk));
        assert_eq!(
            pressed["stopped"]["words_code"], "PROTECT_SPLIT",
            "{pressed}"
        );
        let plans = fold(&desk.ledger()).0;
        assert_eq!(
            held::unprotected(&plans, &plans[0]).0,
            ["p0", "p1"],
            "{pressed}"
        );
    }
}

/// A list of fills that is behind (it has one of the two fills) is not taken for an order that was split, and no stop goes on the one
/// position it shows: it is read again (and the step says it is waiting to be confirmed, with nothing sent twice), until the plan's
/// two minutes are over. When the list catches up the order is seen split (no stop); when it does not, the plan stops and says so.
#[test]
fn a_list_of_fills_that_is_behind_is_read_again_and_no_stop_goes_on_part_of_it() {
    let desk = Desk::new();
    desk.fake.split_into.set(2);
    desk.fake.record_hides_fills.set(true);
    desk.fake.list_behind.set(1);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&plan);
    assert_eq!(status, 200, "{pressed}");
    assert_eq!(pressed["state"], "RUNNING", "{pressed}");
    assert_eq!(
        pressed["steps"][1]["reason"], "FILLS_UNCONFIRMED",
        "{pressed}"
    );
    assert!(closes(&desk).is_empty());
    desk.later(30_000);
    desk.tick();
    desk.later(30_000);
    desk.tick();
    assert!(closes(&desk).is_empty(), "waited for");
    assert_eq!(opens(&desk), 1, "the entry is not sent again");
    assert_eq!(plans_of(&desk)[0].0, "RUNNING");
    // It is not behind any more: both positions are read, and no stop goes on.
    desk.fake.list_behind.set(0);
    desk.later(11_000);
    desk.tick();
    assert!(closes(&desk).is_empty());
    let stopped = fold(&desk.ledger()).0[0].stopped.clone().unwrap();
    assert_eq!(stopped["words_code"], "PROTECT_SPLIT", "{stopped}");
    // Behind for good: after the two minutes the plan stops and says that what is read is not confirmed.
    let desk = Desk::new();
    desk.fake.split_into.set(2);
    desk.fake.record_hides_fills.set(true);
    desk.fake.list_behind.set(1);
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(PLAN_MOST_MS - 5_000);
    desk.tick();
    assert!(closes(&desk).is_empty(), "waited for");
    assert_eq!(plans_of(&desk)[0].0, "RUNNING");
    desk.later(10_000);
    desk.tick();
    assert!(closes(&desk).is_empty());
    let stopped = fold(&desk.ledger()).0[0].stopped.clone().unwrap();
    assert_eq!(stopped["code"], "PROTECT_PARTIAL", "{stopped}");
    assert_eq!(stopped["words_code"], "PROTECT_UNCONFIRMED", "{stopped}");
    let message = stopped["message"].as_str().unwrap();
    assert!(message.contains("p0（50）"), "{stopped}");
    assert!(message.contains("損切りが付いていません"), "{stopped}");
}

/// While a stop waits for its fills to be confirmed, the list of fills is read once in ten seconds (it is many reads at the broker);
/// the looks between read the list of positions only. A press of another plan in the while is not kept waiting (the waiting holds
/// nothing but the looks).
#[test]
fn the_fills_are_read_once_in_ten_seconds_while_a_stop_waits_for_them() {
    let desk = Desk::new();
    desk.fake.split_into.set(2);
    desk.fake.record_hides_fills.set(true);
    desk.fake.list_behind.set(1);
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let count = |method: &str| {
        desk.fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    };
    let (fills, positions) = (count("fills.list"), count("account.positions"));
    for _ in 0..4 {
        desk.later(2_000);
        desk.tick();
    }
    // Eight seconds of looks: no read of the fills, and the list of positions at most once a look.
    assert_eq!(
        count("fills.list"),
        fills,
        "the fills are not read again within ten seconds"
    );
    assert!(count("account.positions") - positions <= 4 * 2);
    assert_eq!(plans_of(&desk)[0].0, "RUNNING");
    desk.later(4_000);
    desk.tick();
    assert_eq!(
        count("fills.list"),
        fills + 1,
        "read again after ten seconds"
    );
    assert_eq!(opens(&desk), 1);
}

/// One position that holds all of what the order filled, with a list of fills that stays behind for good (it shows 60 of 100): the
/// broker's list of positions says the position holds 100, which is what the order filled, so the stop goes on at once, for the whole.
#[test]
fn one_position_the_list_of_positions_confirms_has_its_stop_at_once_though_the_fills_stay_behind() {
    let desk = ai_desk();
    desk.fake.strict_sizes.set(true);
    desk.fake.record_hides_fills.set(true);
    *desk.fake.list_quantity.borrow_mut() = Some("60".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(closes(&desk).len(), 1);
    assert_eq!(closes(&desk)[0]["close"]["positions"][0]["quantity"], "100");
    assert_eq!(ai_sends(&desk, "open").0, 200);
}

/// One position is read, the fills do not add up, and the broker's list of positions does not hold what the order filled on it (the
/// order was split and the rest is not read): no stop for the whole quantity goes on it (it is refused, or the position is guarded
/// in part while the screen says all), and the plan stops after the two minutes and says so; an AI's new order is held.
#[test]
fn a_split_order_of_which_one_position_is_read_gets_no_stop_and_is_told() {
    for strict in [false, true] {
        let desk = ai_desk();
        desk.fake.split_into.set(2);
        desk.fake.strict_sizes.set(strict);
        desk.fake.record_hides_fills.set(true);
        desk.fake.list_behind.set(1);
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(PLAN_MOST_MS + 1_000);
        desk.tick();
        let stopped = fold(&desk.ledger()).0[0].stopped.clone().unwrap();
        assert_eq!(
            stopped["words_code"], "PROTECT_UNCONFIRMED",
            "strict={strict} {stopped}"
        );
        assert!(closes(&desk).is_empty(), "strict={strict}");
        let (status, held) = ai_sends(&desk, "open");
        assert_eq!(
            (status, &held["error"]["words_values"]["why"]),
            (409, &json!("UNPROTECTED")),
            "strict={strict} {held}"
        );
    }
}

/// A new market order that filled in part and was cancelled or expired for the rest: the stop is not put (not for the order's whole
/// quantity, which the position does not hold, and not for the part, which is not what the person asked), the plan stops and says
/// how much was filled and that the position has no stop, and an AI's new order is held. Nothing filled: as before.
#[test]
fn a_new_order_filled_in_part_and_ended_gets_no_stop_and_says_so() {
    for ends in ["CANCELLED", "EXPIRED"] {
        let desk = ai_desk();
        desk.fake.strict_sizes.set(true);
        *desk.fake.part_fill.borrow_mut() = Some(("40".to_owned(), ends.to_owned()));
        let (_, plan) = desk.arm(buy(Some("20")));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{ends} {pressed}");
        assert_eq!(
            pressed["stopped"]["code"], "PROTECT_PART_FILLED",
            "{pressed}"
        );
        let message = pressed["stopped"]["message"].as_str().unwrap();
        assert!(message.contains("40 だけ約定"), "{message}");
        assert!(message.contains("損切りが付いていません"), "{message}");
        assert!(closes(&desk).is_empty(), "{:?}", closes(&desk));
        let (status, held) = ai_sends(&desk, "open");
        assert_eq!(
            (status, &held["error"]["words_values"]["why"]),
            (409, &json!("UNPROTECTED")),
            "{ends} {held}"
        );
    }
    // Nothing filled: no position, the plan is over as it was.
    let desk = Desk::new();
    *desk.fake.part_fill.borrow_mut() = Some(("0".to_owned(), "EXPIRED".to_owned()));
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert!(closes(&desk).is_empty());
}

/// A stop whose record says it was cancelled or expired as it was placed is not on the position: it is told as a refusal is (the plan
/// stops with `PROTECT_NOT_ATTACHED`, and an AI's new order is held).
#[test]
fn a_stop_recorded_as_ended_at_once_is_told_as_one_not_attached() {
    for ends in ["CANCELLED", "EXPIRED"] {
        let desk = ai_desk();
        *desk.fake.guard_ends_as.borrow_mut() = Some(ends.to_owned());
        let (_, plan) = desk.arm(buy(Some("20")));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{ends} {pressed}");
        assert_eq!(
            pressed["stopped"]["code"], "PROTECT_NOT_ATTACHED",
            "{pressed}"
        );
        assert_eq!(closes(&desk).len(), 1, "not sent again");
        let (status, held) = ai_sends(&desk, "open");
        assert_eq!(
            (status, &held["error"]["words_values"]["why"]),
            (409, &json!("UNPROTECTED")),
            "{ends} {held}"
        );
    }
}

/// A whole fill (one position) with a list that is behind, or a record with no fills, is not taken for a split one: the stop goes on
/// for the whole quantity and the plan is over.
#[test]
fn a_whole_fill_is_not_taken_for_a_split_one_when_the_list_of_fills_is_behind() {
    let desk = Desk::new();
    desk.fake.list_behind.set(1);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(closes(&desk)[0]["close"]["positions"][0]["quantity"], "100");
    // The fills of one position in several rows are one position of the whole quantity.
    let step = json!({"client_id": "c", "filled": "100"});
    let fills = json!([
        {"fill_id": "a", "client_id": "c", "position_id": "p1", "quantity": "60", "price": "150"},
        {"fill_id": "b", "client_id": "c", "position_id": "p1", "quantity": "40", "price": "150"},
        {"fill_id": "b", "client_id": "c", "position_id": "p1", "quantity": "40", "price": "150"},
    ]);
    let (opened, whole) = super::opened_in(&fills, &step);
    assert_eq!((opened.len(), whole), (1, true));
    assert_eq!(opened[0].size, Some(Decimal::from(100)));
    // Two positions, or a shortfall, is not whole; fills with no quantity are of one position or not.
    let split = json!([
        {"fill_id": "a", "client_id": "c", "position_id": "p1", "quantity": "60", "price": "150"},
        {"fill_id": "b", "client_id": "c", "position_id": "p2", "quantity": "40", "price": "150"},
    ]);
    assert!(super::opened_in(&split, &step).1);
    assert!(!super::opened_in(&split, &json!({"client_id": "c", "filled": "120"})).1);
    let no_size = json!([{"fill_id": "a", "client_id": "c", "position_id": "p1"}]);
    assert!(super::opened_in(&no_size, &step).1);
    let two = json!([
        {"fill_id": "a", "client_id": "c", "position_id": "p1"},
        {"fill_id": "b", "client_id": "c", "position_id": "p2"},
    ]);
    assert!(!super::opened_in(&two, &step).1);
}

fn opens(desk: &Desk) -> usize {
    desk.fake
        .placed()
        .iter()
        .filter(|order| order["position_effect"] == "OPEN")
        .count()
}

/// The plans of the ledger as (state, the states of their steps).
fn plans_of(desk: &Desk) -> Vec<(String, Vec<String>)> {
    fold(&desk.ledger())
        .0
        .iter()
        .map(|plan| {
            (
                plan.state().to_owned(),
                plan.steps
                    .iter()
                    .map(|step| format!("{}:{}", step["kind"], step["state"]))
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn a_ledger_that_cannot_be_written_after_the_order_went_takes_no_second_order() {
    // The lines of the ledger that go through after the broker took the market order: none (its result is not written), the
    // result only, or the result and the stop's `SENT` line and so on. Then every line fails.
    for through in 0..=4u32 {
        for recovers in [true, false] {
            let desk = Desk::new();
            let (_, plan) = desk.arm(buy(Some("20")));
            desk.fake.fail_writes_after_place.set(Some((through, 99)));
            let (status, _) = desk.press(&plan);
            let label = format!("through={through} recovers={recovers}");
            assert_eq!(status, 500, "{label}");
            assert_eq!(opens(&desk), 1, "{label}");
            if recovers {
                super::FAIL_WRITES.with(|f| f.set((0, 0)));
            }
            // The person presses again, and arms and presses a new one: nothing more is handed over.
            desk.later(1_000);
            desk.press(&plan);
            let (_, again) = desk.arm(buy(Some("20")));
            if again["plan_id"].is_string() {
                desk.press(&again);
            }
            assert_eq!(opens(&desk), 1, "after the presses: {label}");
            // The looks of the next minutes (each 30 seconds), and the two minutes an order of no known result is waited for.
            for _ in 0..8 {
                desk.later(30_000);
                desk.tick_fails();
            }
            assert_eq!(opens(&desk), 1, "after the looks: {label}");
            let plans = plans_of(&desk);
            if recovers {
                // What the broker took is now in the ledger: the order's result is written and the stop went once.
                assert_eq!(plans.len(), 1, "{plans:?} {label}");
                assert_eq!(plans[0].0, "DONE", "{plans:?} {label}");
                let stops = desk
                    .fake
                    .placed()
                    .iter()
                    .filter(|order| order["order_type"]["kind"] == "STOP")
                    .count();
                assert_eq!(stops, 1, "{label}");
            }
            super::FAIL_WRITES.with(|f| f.set((0, 0)));
        }
    }
}

#[test]
fn a_ledger_that_cannot_be_written_before_anything_is_sent_sends_nothing() {
    for fails in [1u32, 2, 3] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        super::FAIL_WRITES.with(|f| f.set((0, fails)));
        let (status, _) = desk.press(&plan);
        super::FAIL_WRITES.with(|f| f.set((0, 0)));
        assert_eq!(status, 500, "fails={fails}");
        assert!(desk.fake.placed().is_empty(), "fails={fails}");
    }
}

/// A broker in memory that takes the orders of provider.md §4.6.
struct Fake {
    now: Cell<i64>,
    quotes: RefCell<BTreeMap<String, Quote>>,
    equity: RefCell<String>,
    positions: RefCell<Vec<Value>>,
    orders: RefCell<Vec<Value>>,
    fills: RefCell<Vec<Value>>,
    /// Every call made, in order.
    calls: RefCell<Vec<(String, Value)>>,
    /// A cancel is answered as done and the order rests at the broker all the same (until the test says it is gone).
    cancel_keeps: Cell<bool>,
    /// A new market order that fills only this quantity and then ends in the given state (`CANCELLED`, `EXPIRED`).
    part_fill: RefCell<Option<(String, String)>>,
    /// The state the next protective orders have as they are placed (instead of `PENDING`).
    guard_ends_as: RefCell<Option<String>>,
    /// How many of the next protective orders are refused.
    refuse_guards: Cell<u32>,
    /// The code of the refusals of the protective orders (`BROKER_REJECTED` unless set).
    refuse_code: RefCell<Option<String>>,
    /// What the provider's `min_unit` is (`1` unless set; `null` or a word: it is not given or cannot be read).
    min_unit: RefCell<Value>,
    /// The class the provider gives to those refusals (`x-class`; none unless set).
    refuse_class: RefCell<Option<String>>,
    /// The next protective orders are refused for the company's rate (`RATE_LIMITED`).
    rate_limit_guards: Cell<u32>,
    /// The next order is taken and its answer is lost.
    lose_answer: Cell<bool>,
    /// The next `orders.place` is answered as the provider would have it said on the wire (read as the Service
    /// reads it: [`read_call`]); the flag is whether the broker took the order all the same.
    answer_as: RefCell<Option<(bool, Result<Value, qrp_provider::session::CallError>)>>,
    /// The same for the next `orders.cancel`; the flag is whether the broker cancelled the order all the same.
    cancel_as: RefCell<Option<(bool, Result<Value, qrp_provider::session::CallError>)>>,
    /// The records of the orders placed come with no `filled_quantity`.
    strip_filled: Cell<bool>,
    /// The next order is taken, with a record that only shows later.
    hide_record: Cell<bool>,
    /// `quote` answers none (the rate is not read), though the fake still prices what it fills.
    no_quote: Cell<bool>,
    /// The next order never reaches the broker (its answer is lost, and nothing is kept).
    drop_order: Cell<bool>,
    /// The order placed as the n-th call of `orders.place` (from 1) never reaches the broker, and its answer is
    /// lost (0: none).
    drop_place_number: Cell<u32>,
    /// The positions as read are these, whatever has happened since (a reading that is late).
    stale_positions: RefCell<Option<Vec<Value>>>,
    /// The stale reading is given for this many more calls; after them the positions are read as they stand, or
    /// not read at all when `fail_after_stale` is set.
    stale_for: Cell<Option<u32>>,
    fail_after_stale: Cell<bool>,
    /// The list of orders leaves out the orders that are filled (a position stands for them).
    list_hides_filled: Cell<bool>,
    /// The broker does not answer the reading of the positions while this is set.
    positions_fail: Cell<bool>,
    /// The broker does not answer the look-ups of orders (`orders.list`) while this is set.
    list_fails: Cell<bool>,
    /// The provider does not answer the list of fills while this is set.
    fills_fail: Cell<bool>,
    /// Fields added to the answer of the list of fills (`x-possibly_truncated`).
    fills_more: RefCell<Value>,
    /// A second page of fills, read with the cursor `c2` that the first page gives.
    fills_page2: RefCell<Option<Vec<Value>>>,
    /// Every page of the fills has another after it.
    always_next: Cell<bool>,
    /// The market order fills this far from the rate, against the one who orders.
    slip: Cell<Decimal>,
    /// The widest hours of the spread, as the history would measure them.
    wide: Cell<Option<Wide>>,
    /// The next new limits rest whatever the rate, and the next market orders are refused.
    rest_entries: Cell<u32>,
    /// A market order that opens is filled into this many positions (each its own fill), the first of the size given by `split_first` (or an equal part).
    split_into: Cell<usize>,
    /// A stop or a close of more than the position holds is refused (`ERR-423`, as the broker is read to).
    strict_sizes: Cell<bool>,
    /// The record of an order says its fills (`x-fills`) only when it is false.
    record_hides_fills: Cell<bool>,
    /// Fills listed by `fills.list` that are left out (the list is behind): the last this many.
    list_behind: Cell<usize>,
    /// The first fill that `fills.list` gives says this quantity (a list that has not all of a position yet).
    list_quantity: RefCell<Option<String>>,
    refuse_markets: Cell<u32>,
    /// The next cancels of the legs of a filled order are taken and not finished at once.
    slow_cancels: Cell<u32>,
    /// When the next cancel is taken, this folder is made (a place the mark is rewritten through, taken by a folder): the mark
    /// cannot be rewritten for what is sent after the cancel.
    block_after_cancel: RefCell<Option<std::path::PathBuf>>,
    /// After the next `orders.place` the ledger's lines go through this many and then fail (a full disk).
    fail_writes_after_place: Cell<Option<(u32, u32)>>,
    /// After the next `orders.cancel` the ledger's lines go through this many and then fail (the broker took the cancel, the
    /// ledger cannot say so).
    fail_writes_after_cancel: Cell<Option<(u32, u32)>>,
}

impl Fake {
    fn new() -> Fake {
        let fake = Fake {
            now: Cell::new(T0),
            quotes: RefCell::default(),
            equity: RefCell::new("10000".to_owned()),
            positions: RefCell::default(),
            orders: RefCell::default(),
            fills: RefCell::default(),
            calls: RefCell::default(),
            cancel_keeps: Cell::new(false),
            part_fill: RefCell::new(None),
            guard_ends_as: RefCell::new(None),
            refuse_guards: Cell::new(0),
            refuse_code: RefCell::new(None),
            refuse_class: RefCell::new(None),
            min_unit: RefCell::new(json!(1)),
            rate_limit_guards: Cell::new(0),
            lose_answer: Cell::new(false),
            answer_as: RefCell::new(None),
            cancel_as: RefCell::new(None),
            strip_filled: Cell::new(false),
            hide_record: Cell::new(false),
            no_quote: Cell::new(false),
            drop_order: Cell::new(false),
            drop_place_number: Cell::new(0),
            list_hides_filled: Cell::new(false),
            positions_fail: Cell::new(false),
            stale_positions: RefCell::new(None),
            stale_for: Cell::new(None),
            fail_after_stale: Cell::new(false),
            list_fails: Cell::new(false),
            fills_fail: Cell::new(false),
            fills_more: RefCell::new(json!({})),
            fills_page2: RefCell::new(None),
            always_next: Cell::new(false),
            slip: Cell::new(Decimal::ZERO),
            wide: Cell::new(None),
            rest_entries: Cell::new(0),
            split_into: Cell::new(1),
            strict_sizes: Cell::new(false),
            record_hides_fills: Cell::new(false),
            list_behind: Cell::new(0),
            list_quantity: RefCell::new(None),
            refuse_markets: Cell::new(0),
            slow_cancels: Cell::new(0),
            block_after_cancel: RefCell::new(None),
            fail_writes_after_place: Cell::new(None),
            fail_writes_after_cancel: Cell::new(None),
        };
        fake.rate("USD_JPY", "150.000", "150.004", T0);
        fake
    }

    fn rate(&self, pair: &str, bid: &str, ask: &str, at: i64) {
        let d = |t: &str| Decimal::from_str(t).unwrap();
        self.quotes.borrow_mut().insert(
            pair.to_owned(),
            Quote {
                bid: d(bid),
                ask: d(ask),
                at,
                source_t: at - 20,
            },
        );
    }

    fn holds(&self, id: &str, pair: &str, side: &str, size: &str, price: &str) {
        self.positions.borrow_mut().push(json!({
            "instrument": {"market": "FX", "symbol": pair}, "side": side, "quantity": size,
            "avg_price": price, "position_id": id, "opened_at": "2026-11-27T00:00:00Z",
        }));
    }

    /// The cancels taken and not finished are finished.
    fn finish_cancels(&self) {
        for order in self.orders.borrow_mut().iter_mut() {
            for leg in order["x-legs"].as_array_mut().into_iter().flatten() {
                if leg["status"] == "CANCELING" {
                    leg["status"] = json!("CANCELED");
                }
            }
        }
    }

    fn placed(&self) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(method, _)| method == "orders.place")
            .map(|(_, params)| params.clone())
            .collect()
    }

    fn place(&self, params: &Value) -> Called {
        let called = self.place_of(params);
        // A disk that fails after the broker took the order: the ledger's lines from here on go through as many as said (the
        // first is the result of the order), and then fail.
        if let Some(fails) = self.fail_writes_after_place.take() {
            super::FAIL_WRITES.with(|f| f.set(fails));
        }
        called
    }

    fn place_of(&self, params: &Value) -> Called {
        let id = params["client_id"].clone();
        if let Some(known) = self.orders.borrow().iter().find(|o| o["client_id"] == id) {
            return Called::Ok(known.clone());
        }
        if self.drop_order.replace(false) {
            return Called::Unknown("TIMEOUT".to_owned());
        }
        let nth = self
            .calls
            .borrow()
            .iter()
            .filter(|(method, _)| method == "orders.place")
            .count();
        if nth as u32 == self.drop_place_number.get() {
            return Called::Unknown("TIMEOUT".to_owned());
        }
        let pair = params["instrument"]["symbol"].as_str().unwrap().to_owned();
        let side = params["side"].as_str().unwrap();
        let kind = params["order_type"]["kind"].as_str().unwrap();
        let open = params["position_effect"] == "OPEN";
        let mut record = params.clone();
        record["filled_quantity"] = json!("0");
        let quote = self.quotes.borrow()[&pair];
        // A new limit with its stop (IFD・IFDOCO) fills at once when the rate is at its price.
        let at_entry = kind == "LIMIT" && open && params["protect"].is_object();
        let rests = at_entry && self.rest_entries.get() > 0;
        if rests {
            self.rest_entries.set(self.rest_entries.get() - 1);
        }
        if kind == "MARKET" && self.refuse_markets.get() > 0 {
            self.refuse_markets.set(self.refuse_markets.get() - 1);
            return Called::Refused("BROKER_REJECTED".to_owned());
        }
        let reached = at_entry && !rests && {
            let limit = dec(&params["order_type"]["price"]).unwrap();
            if side == "BUY" {
                quote.ask <= limit
            } else {
                quote.bid >= limit
            }
        };
        if at_entry {
            let protect = &params["protect"];
            let mut legs = vec![
                json!({"role": "entry", "status": if reached { "EXECUTED" } else { "ORDERED" }}),
            ];
            if protect["limit_price"].is_string() {
                legs.push(json!({"role": "take_profit", "status": if reached { "ORDERED" } else { "WAITING" }}));
            }
            legs.push(
                json!({"role": "stop_loss", "status": if reached { "ORDERED" } else { "WAITING" }}),
            );
            record["x-legs"] = json!(legs);
        }
        if kind == "MARKET" || reached {
            let price = if side == "BUY" {
                quote.ask + self.slip.get()
            } else {
                quote.bid - self.slip.get()
            };
            let bound = dec(&params["order_type"]["bound"]);
            let outside = bound.is_some_and(|b| if side == "BUY" { price > b } else { price < b });
            if outside {
                record["state"] = json!("EXPIRED");
                record["reason"] = json!("PRICE_BOUND");
            } else {
                let count = self.fills.borrow().len();
                if open && self.split_into.get() > 1 {
                    // One order, several positions: each part is a fill of its own, and a position of its own.
                    let whole = dec(&params["quantity"]).unwrap();
                    let parts = self.split_into.get();
                    let part = (whole / Decimal::from(parts as u64)).floor();
                    let mut left = whole;
                    let mut made = Vec::new();
                    for i in 0..parts {
                        let size = if i + 1 == parts { left } else { part };
                        left -= size;
                        let position = format!("p{}", count + i);
                        self.holds(&position, &pair, side, &text(size), &text(price));
                        let fill = json!({
                            "fill_id": format!("f{}", count + i), "client_id": id, "side": side,
                            "instrument": {"market": "FX", "symbol": pair},
                            "quantity": text(size), "price": text(price), "fee": "0",
                            "at": "2026-11-27T00:00:01.25Z", "position_id": position,
                            "position_effect": params["position_effect"], "realized_pnl": Value::Null,
                        });
                        self.fills.borrow_mut().push(fill.clone());
                        made.push(fill);
                    }
                    record["state"] = json!("FILLED");
                    record["filled_quantity"] = params["quantity"].clone();
                    record["avg_price"] = json!(text(price));
                    record["x-timing"] = json!({"round_trip_ms": 40, "lookup_ms": 15});
                    if !self.record_hides_fills.get() {
                        record["x-fills"] = json!(made);
                    }
                    self.orders.borrow_mut().push(record.clone());
                    return Called::Ok(record);
                }
                let position = if open {
                    let position = format!("p{count}");
                    self.holds(
                        &position,
                        &pair,
                        side,
                        params["quantity"].as_str().unwrap(),
                        &text(price),
                    );
                    position
                } else {
                    let target = &params["close"]["positions"][0];
                    let mut held = self.positions.borrow_mut();
                    let Some(at) = held.iter().position(|p| p["position_id"] == target["id"])
                    else {
                        return Called::Refused("ORDER_NOT_ALLOWED".to_owned());
                    };
                    let left =
                        dec(&held[at]["quantity"]).unwrap() - dec(&target["quantity"]).unwrap();
                    if left.is_zero() {
                        held.remove(at);
                    } else {
                        held[at]["quantity"] = json!(text(left));
                    }
                    target["id"].as_str().unwrap().to_owned()
                };
                self.fills.borrow_mut().push(json!({
                    "fill_id": format!("f{count}"), "client_id": id, "side": side,
                    "instrument": {"market": "FX", "symbol": pair},
                    "quantity": params["quantity"], "price": text(price), "fee": "0",
                    "at": "2026-11-27T00:00:01.25Z", "position_id": position,
                    "position_effect": params["position_effect"],
                    "realized_pnl": if open { Value::Null } else { json!("0") },
                }));
                record["state"] = json!("FILLED");
                record["filled_quantity"] = params["quantity"].clone();
                record["avg_price"] = json!(text(price));
                record["x-timing"] = json!({"round_trip_ms": 40, "lookup_ms": 15});
                if open && let Some((part, ends)) = self.part_fill.borrow().clone() {
                    for held in self.positions.borrow_mut().iter_mut() {
                        if held["position_id"] == json!(position) {
                            held["quantity"] = json!(part);
                        }
                    }
                    if let Some(fill) = self.fills.borrow_mut().last_mut() {
                        fill["quantity"] = json!(part);
                    }
                    record["state"] = json!(ends);
                    record["filled_quantity"] = json!(part);
                }
                if !self.record_hides_fills.get() {
                    record["x-fills"] = json!([self.fills.borrow().last()]);
                }
            }
        } else {
            if self.rate_limit_guards.get() > 0 {
                self.rate_limit_guards.set(self.rate_limit_guards.get() - 1);
                return Called::Later("RATE_LIMITED".to_owned());
            }
            if self.refuse_guards.get() > 0 {
                self.refuse_guards.set(self.refuse_guards.get() - 1);
                let code = self
                    .refuse_code
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| "BROKER_REJECTED".to_owned());
                return match self.refuse_class.borrow().clone() {
                    Some(class) => Called::RefusedAs(code, class),
                    None => Called::Refused(code),
                };
            }
            if self.strict_sizes.get() && !open {
                let target = &params["close"]["positions"][0];
                let held = self.positions.borrow();
                let too_much = held
                    .iter()
                    .find(|p| p["position_id"] == target["id"])
                    .is_some_and(|p| dec(&target["quantity"]) > dec(&p["quantity"]));
                if too_much {
                    return Called::Refused("BROKER_REJECTED".to_owned());
                }
            }
            record["state"] = json!(
                self.guard_ends_as
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| "PENDING".to_owned())
            );
        }
        if self.strip_filled.get() {
            record.as_object_mut().unwrap().remove("filled_quantity");
        }
        if self.hide_record.replace(false) {
            record["x-hidden"] = json!(true);
            self.orders.borrow_mut().push(record);
            return Called::Unknown("TIMEOUT".to_owned());
        }
        self.orders.borrow_mut().push(record.clone());
        if self.lose_answer.replace(false) {
            return Called::Unknown("TIMEOUT".to_owned());
        }
        Called::Ok(record)
    }
}

impl Venue for Fake {
    fn spec(&self) -> Result<Value, Response> {
        Ok(json!({"features": {"orders.place": {
        "position_effects": ["OPEN", "CLOSE"], "min_unit": self.min_unit.borrow().clone(),
        "order_types": [
            {"kind": "MARKET", "position_effect": "OPEN", "bound": true},
            {"kind": "LIMIT", "position_effect": "OPEN", "attach": "AT_ENTRY", "protect": ["STOP", "OCO"]},
            {"kind": "MARKET", "position_effect": "CLOSE"},
            {"kind": "LIMIT", "position_effect": "CLOSE", "attach": "AFTER_FILL"},
            {"kind": "STOP", "position_effect": "CLOSE", "attach": "AFTER_FILL"},
            {"kind": "OCO", "position_effect": "CLOSE", "attach": "AFTER_FILL"},
        ]}}}))
    }

    fn call(&self, method: &str, params: &Value) -> Called {
        self.calls
            .borrow_mut()
            .push((method.to_owned(), params.clone()));
        match method {
            "account.positions" if self.positions_fail.get() => {
                Called::Unknown("TIMEOUT".to_owned())
            }
            "account.positions"
                if self.stale_for.get() == Some(0) && self.fail_after_stale.get() =>
            {
                Called::Unknown("TIMEOUT".to_owned())
            }
            "account.positions" if self.stale_for.get() == Some(0) => {
                Called::Ok(json!({"positions": self.positions.borrow().clone()}))
            }
            "account.positions" if self.stale_for.get().is_some() => {
                let left = self.stale_for.get().unwrap_or(0);
                self.stale_for.set(Some(left - 1));
                Called::Ok(json!({"positions": self
                    .stale_positions
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| self.positions.borrow().clone())}))
            }
            "account.positions" => Called::Ok(json!({"positions": self
                .stale_positions
                .borrow()
                .clone()
                .unwrap_or_else(|| self.positions.borrow().clone())})),
            "account.balance" => Called::Ok(json!({"balances": [{
                "currency": "JPY", "cash": *self.equity.borrow(),
                "buying_power": *self.equity.borrow(), "net_liquidation": *self.equity.borrow(),
            }]})),
            "fills.list" if self.fills_fail.get() => Called::Unknown("TIMEOUT".to_owned()),
            "fills.list" if params["cursor"] == "c2" => {
                let mut answer =
                    json!({"fills": self.fills_page2.borrow().clone().unwrap_or_default()});
                if self.always_next.get() {
                    answer["next_cursor"] = json!("c2");
                }
                Called::Ok(answer)
            }
            "fills.list" => {
                let mut shown = self.fills.borrow().clone();
                shown.truncate(shown.len().saturating_sub(self.list_behind.get()));
                if let (Some(quantity), Some(first)) =
                    (self.list_quantity.borrow().clone(), shown.first_mut())
                {
                    first["quantity"] = json!(quantity);
                }
                let mut answer = json!({"fills": shown});
                if self.fills_page2.borrow().is_some() {
                    answer["next_cursor"] = json!("c2");
                }
                for (key, value) in self.fills_more.borrow().as_object().into_iter().flatten() {
                    answer[key.as_str()] = value.clone();
                }
                Called::Ok(answer)
            }
            "orders.list" if self.list_fails.get() => Called::Unknown("TIMEOUT".to_owned()),
            "orders.list" => Called::Ok(json!({"orders": self
                .orders
                .borrow()
                .iter()
                .filter(|o| o["x-hidden"].is_null())
                .filter(|o| !(self.list_hides_filled.get() && o["state"] == "FILLED"))
                .filter(|o| params["client_id"].is_null() || o["client_id"] == params["client_id"])
                .cloned()
                .collect::<Vec<_>>()})),
            "orders.cancel" if self.cancel_as.borrow().is_some() => {
                let (taken, wire) = self.cancel_as.borrow_mut().take().unwrap();
                if taken {
                    let _ = self.call("orders.cancel", params);
                    self.calls.borrow_mut().pop();
                }
                read_call(method, params, wire)
            }
            "orders.cancel" => {
                if let Some(fails) = self.fail_writes_after_cancel.take() {
                    super::FAIL_WRITES.with(|f| f.set(fails));
                }
                if let Some(path) = self.block_after_cancel.borrow_mut().take() {
                    std::fs::create_dir(path).unwrap();
                }
                let mut orders = self.orders.borrow_mut();
                let legs_rest = |o: &Value| {
                    o["x-legs"].as_array().is_some_and(|legs| {
                        legs.iter()
                            .any(|l| l["role"] != "entry" && l["status"] == "ORDERED")
                    })
                };
                match orders.iter_mut().find(|o| {
                    o["client_id"] == params["client_id"]
                        && (o["state"] == "PENDING" || o["state"] == "FILLED" && legs_rest(o))
                }) {
                    Some(order) if order["state"] == "FILLED" => {
                        // An IFDOCO filled: what is taken off is its legs.
                        let slow = self.slow_cancels.get() > 0;
                        if slow {
                            self.slow_cancels.set(self.slow_cancels.get() - 1);
                        }
                        for leg in order["x-legs"].as_array_mut().unwrap() {
                            if leg["role"] != "entry" {
                                leg["status"] = json!(if slow { "CANCELING" } else { "CANCELED" });
                            }
                        }
                        Called::Ok(order.clone())
                    }
                    Some(order) if self.cancel_keeps.get() => {
                        let mut shown = order.clone();
                        shown["state"] = json!("CANCELLED");
                        Called::Ok(shown)
                    }
                    Some(order) => {
                        order["state"] = json!("CANCELLED");
                        Called::Ok(order.clone())
                    }
                    None => Called::Refused("CANCEL_NOT_ALLOWED".to_owned()),
                }
            }
            "orders.place" => {
                let Some((taken, wire)) = self.answer_as.borrow_mut().take() else {
                    return self.place(params);
                };
                if taken {
                    let _ = self.place(params);
                }
                read_call(method, params, wire)
            }
            _ => Called::Refused("METHOD_NOT_FOUND".to_owned()),
        }
    }

    fn quote(&self, pair: &str) -> Option<Quote> {
        if self.no_quote.get() {
            return None;
        }
        self.quotes.borrow().get(pair).copied()
    }

    fn now(&self) -> i64 {
        self.now.get()
    }

    fn wide_spread(&self, _pair: &str) -> Option<Wide> {
        self.wide.get()
    }
}

fn account(stage: u8, hedging: bool) -> BoundAccount {
    BoundAccount {
        account_id: "a9".to_owned(),
        version: 1,
        name: "為替".to_owned(),
        provider: "fake".to_owned(),
        account: "FAKE-FX".to_owned(),
        currency: "JPY".to_owned(),
        label: None,
        env: Some("REAL".to_owned()),
        stage,
        budget: None,
        hedging,
        ai_trading: false,
        consent_at: "2026-11-27T00:00:00Z".to_owned(),
        saved_at: "2026-11-27T00:00:00Z".to_owned(),
    }
}

fn body(answer: Answer) -> (u16, Value) {
    let response = answer.unwrap_or_else(|r| r);
    (
        response.status,
        serde_json::from_slice(&response.body).unwrap(),
    )
}

struct Desk {
    dir: tempfile::TempDir,
    account: BoundAccount,
    fake: Fake,
}

impl Desk {
    /// A desk whose ledgers are said to match the broker (the person's check, as after the first order of a start): what
    /// the tests of an order do not start from a broker that holds what the ledger does not.
    fn new() -> Desk {
        let desk = Desk::unreviewed();
        behind::reviewed(&Ledger::new(desk.dir.path(), &desk.account.account_id));
        desk
    }

    /// A desk as a Service that has just started has it: nothing of the ledgers is compared with the broker yet.
    fn unreviewed() -> Desk {
        Desk {
            dir: tempfile::tempdir().unwrap(),
            account: account(2, false),
            fake: Fake::new(),
        }
    }

    fn post(&self, body_: Value) -> (u16, Value) {
        let now = self.fake.now.get();
        body(post(
            self.dir.path(),
            &self.account,
            &self.fake,
            &body_,
            now,
            &none,
        ))
    }

    /// The first press: what one more press would send.
    fn arm(&self, mut intent: Value) -> (u16, Value) {
        intent["dry_run"] = json!(true);
        self.post(intent)
    }

    /// The second press of the plan.
    fn press(&self, plan: &Value) -> (u16, Value) {
        self.post(json!({"plan_id": plan["plan_id"], "human_confirmed": true,
            "pressed_at": self.fake.now.get() - 20}))
    }

    fn later(&self, ms: i64) {
        self.fake.now.set(self.fake.now.get() + ms);
        // The rate keeps coming.
        let mut quotes = self.fake.quotes.borrow_mut();
        for quote in quotes.values_mut() {
            quote.at = self.fake.now.get();
        }
    }

    fn tick_fails(&self) -> bool {
        tick(
            self.dir.path(),
            &self.account,
            &self.fake,
            self.fake.now.get(),
            &none,
        )
        .is_err()
    }

    fn tick(&self) -> bool {
        tick(
            self.dir.path(),
            &self.account,
            &self.fake,
            self.fake.now.get(),
            &none,
        )
        .unwrap_or_else(|_| panic!("the look failed"))
    }

    fn held(&self) -> Value {
        body(held(
            self.dir.path(),
            &self.account,
            &self.fake,
            self.fake.now.get(),
        ))
        .1
    }

    fn orders(&self) -> Value {
        body(orders(
            self.dir.path(),
            &self.account,
            &self.fake,
            None,
            self.fake.now.get(),
        ))
        .1
    }

    fn ledger(&self) -> Vec<Value> {
        Ledger::new(self.dir.path(), "a9")
            .lines()
            .ok()
            .unwrap()
            .to_vec()
    }
}

fn buy(stop: Option<&str>) -> Value {
    let mut intent = json!({"pair": "USD_JPY", "action": "open", "side": "BUY", "size": "100",
        "bound_pips": "2"});
    if let Some(stop) = stop {
        intent["stop_pips"] = json!(stop);
    }
    intent
}

fn check<'a>(plan: &'a Value, name: &str) -> &'a Value {
    plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or(&Value::Null)
}

#[test]
fn the_first_press_shows_the_steps_and_sends_nothing() {
    let desk = Desk::new();
    let (status, plan) = desk.arm(buy(Some("20")));
    assert_eq!(status, 200, "{plan}");
    let steps = plan["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["kind"], "MARKET");
    assert_eq!(steps[0]["position_effect"], "OPEN");
    // The ask and two pips.
    assert_eq!(steps[0]["bound"], "150.024");
    assert_eq!(steps[1]["kind"], "STOP");
    assert_eq!(steps[1]["when"], "AFTER_FILL");
    assert_eq!(plan["expires_at"], T0 + PLAN_FOR_MS);
    assert_eq!(check(&plan, "leverage")["effective"], "1.5");
    assert!(check(&plan, "stop_present")["warning"].is_null());
    assert!(desk.fake.placed().is_empty());
    assert!(desk.ledger().is_empty());
    // The id heads the orders' own, which the broker takes as letters and digits up to 36.
    for step in steps {
        let id = step["client_id"].as_str().unwrap();
        assert!(
            id.len() <= 36 && id.bytes().all(|b| b.is_ascii_alphanumeric()),
            "{id}"
        );
    }
}

#[test]
fn the_second_press_sends_what_was_shown_and_puts_the_stop_on_the_fill() {
    let desk = Desk::new();
    desk.fake.slip.set(Decimal::new(3, 3));
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.later(400);
    // A press that carries other numbers changes nothing: only the plan's id is read.
    let (status, pressed) = desk.post(json!({"plan_id": plan["plan_id"], "human_confirmed": true,
        "pressed_at": T0 + 380, "size": "5000", "stop_pips": "1"}));
    assert_eq!(status, 200, "{pressed}");
    assert_eq!(pressed["state"], "DONE");
    let placed = desk.fake.placed();
    assert_eq!(placed.len(), 2);
    assert_eq!(placed[0]["quantity"], "100");
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "MARKET", "bound": "150.024"})
    );
    assert_eq!(placed[0]["position_effect"], "OPEN");
    assert_eq!(placed[0]["client_id"], plan["steps"][0]["client_id"]);
    // Filled at 150.007: the stop is 20 pips under the fill, on the position the fill opened.
    assert_eq!(
        placed[1]["order_type"],
        json!({"kind": "STOP", "stop_price": "149.807"})
    );
    assert_eq!(placed[1]["side"], "SELL");
    assert_eq!(placed[1]["position_effect"], "CLOSE");
    assert_eq!(
        placed[1]["close"],
        json!({"positions": [{"id": "p0", "quantity": "100"}]})
    );
    // The slip against the rate shown, in pips; times in ms.
    assert_eq!(pressed["steps"][0]["slip_pips"], "0.3");
    assert_eq!(pressed["steps"][0]["ms"]["press_to_received"], 20);
    // Pressed again (a doubled click, a retry of the screen): the same answer, nothing sent.
    let (status, again) = desk.press(&plan);
    assert_eq!((status, &again["state"]), (200, &json!("DONE")));
    assert_eq!(desk.fake.placed().len(), 2);
    // The position is shown guarded.
    let held = desk.held();
    assert_eq!(held["positions"][0]["protect"]["stop_price"], "149.807");
    assert_eq!(held["positions"][0]["protect"]["covered"], true);
    assert_eq!(held["positions"][0]["origin"], "qrp");
    // Times are UTC ms for the screen, whatever form the provider gave.
    assert_eq!(held["positions"][0]["opened_at"], 1_795_737_600_000_i64);
    assert_eq!(pressed["steps"][0]["position"], "p0");
    assert_eq!(held["limits"]["size_unit"], "1");
    assert!(held["limits"].get("size_max").is_none());
    assert!(held["limits"].get("leverage_max_without_stop").is_none());
    assert_eq!(held["limits"]["hedging"], false);
    // The ledger has the plan, its steps and the fill, with the price.
    let lines = desk.ledger();
    assert_eq!(lines[0]["kind"], "plan");
    assert_eq!(lines[0]["pressed_at"], T0 + 380);
    assert!(
        lines
            .iter()
            .any(|l| l["kind"] == "fill" && l["price"] == "150.007" && l["origin"] == "qrp")
    );
    let seen = desk.orders();
    assert_eq!(seen["plans"][0]["plan_id"], plan["plan_id"]);
    assert_eq!(seen["fills"][0]["at"], 1_795_737_601_250_i64);
}

#[test]
fn the_log_line_has_times_and_pips_and_no_price() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(None));
    let lines = RefCell::new(Vec::new());
    let answer = post(
        desk.dir.path(),
        &desk.account,
        &desk.fake,
        &json!({"plan_id": plan["plan_id"], "human_confirmed": true, "pressed_at": T0 - 30}),
        T0,
        &|line| lines.borrow_mut().push(line),
    );
    assert_eq!(body(answer).0, 200);
    let lines = lines.into_inner();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["event"], "fx_order");
    assert_eq!(lines[0]["slip_pips"], "0");
    assert_eq!(lines[0]["press_to_received_ms"], 30);
    assert_eq!(lines[0]["provider_round_trip_ms"], 40);
    assert_eq!(lines[0]["provider_lookup_ms"], 15);
    // The rate the fill is measured against: when it came, its own time, and from it on.
    assert_eq!(lines[0]["origin"], "manual");
    assert_eq!(lines[0]["at_send"]["tick_received"], T0);
    assert_eq!(lines[0]["at_send"]["tick_source_t"], T0 - 20);
    assert_eq!(lines[0]["at_send"]["tick_to_sent_ms"], -30);
    assert_eq!(lines[0]["at_decided"], Value::Null);
    let written = lines[0].to_string();
    assert!(!written.contains("150."), "{written}");
}

#[test]
fn a_press_needs_the_person_and_a_plan_that_is_still_good() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(None));
    let (status, refused) = desk.post(json!({"plan_id": plan["plan_id"]}));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (400, &json!("HUMAN_CONFIRMATION_REQUIRED"))
    );
    // The rate went past the bound that was shown.
    desk.fake.rate("USD_JPY", "150.100", "150.104", T0);
    let (status, refused) = desk.press(&plan);
    assert_eq!(
        (status, &refused["error"]["code"]),
        (409, &json!("FX_PLAN_STALE"))
    );
    // Thirty seconds on.
    desk.fake.rate("USD_JPY", "150.000", "150.004", T0);
    let (_, plan) = desk.arm(buy(None));
    desk.later(PLAN_FOR_MS);
    let (status, refused) = desk.press(&plan);
    assert_eq!(
        (status, &refused["error"]["code"]),
        (409, &json!("FX_PLAN_EXPIRED"))
    );
    // A plan nobody made, and one of another account.
    let (status, _) = desk.post(json!({"plan_id": "zz", "human_confirmed": true}));
    assert_eq!(status, 409);
    assert!(desk.fake.placed().is_empty());
    assert!(desk.ledger().is_empty());
}

#[test]
fn the_press_asks_nothing_of_the_provider_before_the_order() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(None));
    let before = desk.fake.calls.borrow().len();
    desk.press(&plan);
    assert_eq!(desk.fake.calls.borrow()[before].0, "orders.place");
}

#[test]
fn a_position_gone_between_the_presses_is_the_brokers_to_refuse() {
    let desk = Desk::new();
    desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.000");
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p9", "size": "100"}));
    desk.fake.positions.borrow_mut().clear();
    let (status, pressed) = desk.press(&plan);
    assert_eq!(status, 200);
    assert_eq!(pressed["steps"][0]["state"], "REJECTED");
    assert_eq!(pressed["steps"][0]["reason"], "ORDER_NOT_ALLOWED");
    assert!(desk.fake.positions.borrow().is_empty());
}

#[test]
fn one_plan_at_a_time() {
    let desk = Desk::new();
    desk.fake.lose_answer.set(true);
    let (_, first) = desk.arm(buy(None));
    let (_, second) = desk.arm(buy(None));
    desk.press(&first);
    // The first is on its way (its answer was lost): the second is neither sent nor made anew.
    let (status, refused) = desk.press(&second);
    assert_eq!(
        (status, &refused["error"]["code"]),
        (409, &json!("FX_PLAN_BUSY"))
    );
    let (status, refused) = desk.arm(buy(None));
    assert_eq!(
        (status, &check(&refused, "busy")["ok"]),
        (409, &json!(false))
    );
    assert_eq!(desk.fake.placed().len(), 1);
}

/// The person's own orders have no fixed size or leverage limit (2026-12-30): what they type, in whole units of the
/// venue's, is what is confirmed, sent and asked of the provider, once each.
#[test]
fn a_size_over_one_hundred_and_a_leverage_over_twice_the_account_go_as_typed() {
    let desk = Desk::new();
    // 200 with a stop: the plan, the press and the order are 200, and one of each.
    let mut more = buy(Some("20"));
    more["size"] = json!("200");
    let (status, plan) = desk.arm(more);
    assert_eq!(status, 200, "{plan}");
    assert!(
        plan["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["name"] != "size_limit")
    );
    assert_eq!(plan["steps"][0]["size"], "200");
    assert!(
        plan["ai_refused"].as_str().is_some(),
        "an AI is still held to 100"
    );
    let (status, pressed) = desk.press(&plan);
    assert_eq!(
        (status, &pressed["state"]),
        (200, &json!("DONE")),
        "{pressed}"
    );
    let placed = desk.fake.placed();
    assert_eq!(
        placed
            .iter()
            .filter(|o| o["position_effect"] == "OPEN")
            .count(),
        1
    );
    assert_eq!(placed[0]["quantity"], "200");
    assert_eq!(desk.fake.positions.borrow()[0]["quantity"], "200");
    // 200 held at 150 against 10,000 is 3 times: another 100 with no stop is taken (it was refused above 2 times),
    // with the warning and the leverage said.
    let mut add = buy(None);
    add["action"] = json!("add");
    let (status, plan) = desk.arm(add);
    assert_eq!(status, 200, "{plan}");
    assert_eq!(check(&plan, "leverage")["ok"], true);
    assert_eq!(check(&plan, "leverage")["effective"], "4.5");
    assert!(
        check(&plan, "leverage")["warning"]
            .as_str()
            .unwrap()
            .contains("4.5")
    );
    assert!(check(&plan, "leverage").get("limit").is_none());
    assert_eq!(
        check(&plan, "stop_present")["warning"],
        "損切りが付いていません"
    );
    let (status, pressed) = desk.press(&plan);
    assert_eq!(
        (status, &pressed["state"]),
        (200, &json!("DONE")),
        "{pressed}"
    );
    let placed = desk.fake.placed();
    let adds: Vec<&Value> = placed
        .iter()
        .filter(|o| o["position_effect"] == "OPEN")
        .collect();
    assert_eq!(adds.len(), 2);
    assert_eq!(adds[1]["quantity"], "100");
    // An account whose worth cannot be read: no leverage to say, and the order is not refused for it.
    *desk.fake.equity.borrow_mut() = "0".to_owned();
    let (status, plan) = desk.arm(buy(None));
    assert_eq!(status, 200, "{plan}");
    assert!(check(&plan, "leverage").get("effective").is_none());
}

/// What is still asked of every order: the unit of the venue, the position for a close, the budget.
#[test]
fn what_is_kept_is_still_refused_the_unit_the_position_and_the_budget() {
    let mut desk = Desk::new();
    *desk.fake.min_unit.borrow_mut() = json!(100);
    let mut off = buy(Some("20"));
    off["size"] = json!("250");
    let (status, refused) = desk.arm(off);
    assert_eq!(status, 409);
    assert_eq!(check(&refused, "unit")["ok"], false);
    assert_eq!(check(&refused, "unit")["step"], "100");
    assert!(desk.fake.placed().is_empty());
    let mut ok = buy(Some("20"));
    ok["size"] = json!("1000");
    assert_eq!(desk.arm(ok).0, 200);
    assert_eq!(desk.held()["limits"]["size_unit"], "100");
    // A close over the position is refused.
    desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.000");
    let close = json!({"pair": "USD_JPY", "action": "close", "position": "p9", "size": "200"});
    let (status, refused) = desk.arm(close);
    assert_eq!(status, 409, "{refused}");
    assert_eq!(check(&refused, "size_limit")["ok"], false);
    // A budget of the account is exceeded by a large order: refused, and nothing is sent.
    desk.fake.positions.borrow_mut().clear();
    desk.account.budget = Some("1000".to_owned());
    let mut big = buy(Some("20"));
    big["size"] = json!("200");
    let (status, refused) = desk.arm(big);
    assert_eq!(status, 409, "{refused}");
    assert_eq!(check(&refused, "margin_limit")["ok"], false);
    assert!(desk.fake.placed().is_empty());
}

/// A unit the venue does not give, or gives as something that is not a positive number, is not guessed at.
#[test]
fn a_unit_that_cannot_be_read_is_not_made_up_and_the_order_is_refused() {
    for given in [json!(null), json!("many"), json!(0), json!(-100)] {
        let desk = Desk::new();
        *desk.fake.min_unit.borrow_mut() = given.clone();
        let (status, refused) = desk.arm(buy(Some("20")));
        assert_eq!(status, 409, "{given}: {refused}");
        assert_eq!(check(&refused, "unit")["ok"], false, "{given}");
        assert!(desk.fake.placed().is_empty());
        assert!(desk.held()["limits"]["size_unit"].is_null(), "{given}");
    }
}

/// Closing the whole of a position is not held to the unit (a unit that cannot be read, a position the broker shows
/// with an odd quantity after a partial fill must be closable); a part is.
#[test]
fn the_whole_of_a_position_is_closed_whatever_the_unit_and_a_part_is_not() {
    let desk = Desk::new();
    *desk.fake.min_unit.borrow_mut() = json!(null);
    desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.000");
    desk.fake.holds("p8", "USD_JPY", "BUY", "133.5", "150.000");
    let close = |position: &str, size: &str| json!({"pair": "USD_JPY", "action": "close", "position": position, "size": size});
    // A part, with a unit that cannot be read: refused.
    let (status, refused) = desk.arm(close("p9", "60"));
    assert_eq!(status, 409, "{refused}");
    assert_eq!(check(&refused, "unit")["ok"], false);
    // The whole: no unit is asked, and the close goes (once, for what the position holds).
    let (status, plan) = desk.arm(close("p9", "100"));
    assert_eq!(status, 200, "{plan}");
    assert!(
        plan["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["name"] != "unit")
    );
    let (status, pressed) = desk.press(&plan);
    assert_eq!(
        (status, &pressed["state"]),
        (200, &json!("DONE")),
        "{pressed}"
    );
    // An odd quantity, with a unit of 1 that it is not a multiple of: the whole still goes.
    *desk.fake.min_unit.borrow_mut() = json!(1);
    let (status, refused) = desk.arm(close("p8", "50.5"));
    assert_eq!(status, 409, "{refused}");
    let (status, plan) = desk.arm(close("p8", "133.5"));
    assert_eq!(status, 200, "{plan}");
    let (status, pressed) = desk.press(&plan);
    assert_eq!(
        (status, &pressed["state"]),
        (200, &json!("DONE")),
        "{pressed}"
    );
    let closes = desk
        .fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "CLOSE")
        .count();
    assert_eq!(closes, 2);
}

/// An AI keeps the two limits the person's orders had: asked at its press; the person's press of the same plan goes.
#[test]
fn an_ai_keeps_the_size_and_leverage_limits_the_persons_orders_no_longer_have() {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    desk.account.budget = Some("100000".to_owned());
    let mut more = buy(Some("20"));
    more["size"] = json!("200");
    let (status, plan) = desk.arm(more);
    assert_eq!(status, 200, "{plan}");
    desk.later(400);
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (403, &json!("FX_AI_LIMIT")),
        "{refused}"
    );
    assert!(desk.fake.placed().is_empty());
    // The same plan, pressed by the person, goes.
    let (status, pressed) = desk.press(&plan);
    assert_eq!(
        (status, &pressed["state"]),
        (200, &json!("DONE")),
        "{pressed}"
    );
    assert_eq!(desk.fake.placed()[0]["quantity"], "200");
    // No stop and more than twice the account: an AI is refused, 100 held already.
    let mut add = buy(None);
    add["action"] = json!("add");
    let (status, plan) = desk.arm(add);
    assert_eq!(status, 200, "{plan}");
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (403, &json!("FX_AI_LIMIT")),
        "{refused}"
    );
    // 100 with a stop is within what an AI keeps, whatever is held: the AI's press goes.
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, sent) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(status, 200, "{sent}");
    assert_eq!(
        desk.fake.placed().last().unwrap()["order_type"]["kind"],
        "STOP"
    );
}

#[test]
fn hedging_is_the_accounts_setting() {
    let mut desk = Desk::new();
    desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.000");
    let sell = json!({"pair": "USD_JPY", "action": "open", "side": "SELL", "size": "100",
        "bound_pips": "2", "stop_pips": "20"});
    let (status, refused) = desk.arm(sell.clone());
    assert_eq!(status, 409);
    assert_eq!(check(&refused, "hedge")["ok"], false);
    desk.account.hedging = true;
    let (status, plan) = desk.arm(sell);
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["steps"][0]["bound"], "149.98");
}

#[test]
fn an_account_below_the_ordering_stage_and_an_old_rate_are_refused() {
    let mut desk = Desk::new();
    desk.account.stage = 1;
    let (status, refused) = desk.arm(buy(None));
    assert_eq!(
        (status, &check(&refused, "stage")["ok"]),
        (409, &json!(false))
    );
    desk.account.stage = 2;
    desk.fake.now.set(T0 + QUOTE_FRESH_MS + 1);
    let (status, refused) = desk.arm(buy(None));
    assert_eq!(
        (status, &check(&refused, "quote")["ok"]),
        (409, &json!(false))
    );
}

/// The stage asked of the first press is asked of the press too: an account lowered below 2 between the two presses sends nothing,
/// whatever the action (a close, a stop put again and a cancel are refused at the first press of such an account as well).
#[test]
fn an_account_lowered_below_the_ordering_stage_after_the_first_press_sends_nothing() {
    let mut desk = Desk::new();
    desk.account.hedging = true;
    desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
    desk.fake.holds("p8", "USD_JPY", "BUY", "100", "150.000");
    let (_, guarded) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p9",
        "stop_pips": "20"}),
    );
    desk.press(&guarded);
    let id = desk.fake.placed()[0]["client_id"].clone();
    let before = desk.fake.placed().len();
    let intents = [
        buy(Some("20")),
        json!({"pair": "USD_JPY", "action": "close", "position": "p8", "size": "100"}),
        json!({"pair": "USD_JPY", "action": "protect", "position": "p8", "stop_pips": "20"}),
        json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id]}),
    ];
    for intent in intents {
        desk.account.stage = 2;
        let (status, plan) = desk.arm(intent.clone());
        assert_eq!(status, 200, "{plan}");
        desk.account.stage = 1;
        let (status, refused) = desk.press(&plan);
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("FX_STAGE_LOWERED")),
            "{intent}"
        );
        assert_eq!(desk.fake.placed().len(), before, "{intent}");
        // The plan is gone (nothing was written either): it is made again once the stage is back.
        desk.account.stage = 2;
        let (status, refused) = desk.press(&plan);
        assert_eq!(
            (status, &refused["error"]["code"]),
            (409, &json!("FX_PLAN_EXPIRED"))
        );
        assert_eq!(desk.orders()["plans"].as_array().unwrap().len(), 1);
    }
    // An AI's press is asked too.
    desk.account.ai_trading = true;
    desk.account.budget = Some("10000".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.later(400);
    desk.account.stage = 1;
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (409, &json!("FX_STAGE_LOWERED"))
    );
    assert_eq!(desk.fake.placed().len(), before);
    // Stage 2 again, planned again: sent.
    desk.account.stage = 2;
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&plan);
    assert_eq!((status, &pressed["state"]), (200, &json!("DONE")));
}

/// A plan pressed at stage 2 is not stopped by a stage lowered after: it goes on to put the stop on what it opened, and what
/// is already on its way is looked up (nothing is left open with no stop).
#[test]
fn a_plan_pressed_before_the_stage_was_lowered_goes_on_to_its_stop() {
    let mut desk = Desk::new();
    desk.fake.lose_answer.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&plan);
    assert_eq!((status, &pressed["state"]), (200, &json!("RUNNING")));
    desk.account.stage = 1;
    desk.later(1_000);
    assert!(!desk.tick());
    assert_eq!(desk.orders()["plans"][0]["state"], "DONE");
    assert_eq!(desk.held()["positions"][0]["protect"]["covered"], true);
}

#[test]
fn an_order_with_no_answer_is_looked_up_and_never_sent_again() {
    let desk = Desk::new();
    desk.fake.lose_answer.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&plan);
    assert_eq!(status, 200);
    assert_eq!(pressed["state"], "RUNNING");
    assert_eq!(pressed["steps"][0]["state"], "UNKNOWN");
    // The next look finds it filled, and goes on to the stop.
    desk.later(1_000);
    assert!(!desk.tick());
    let market: Vec<Value> = desk
        .fake
        .placed()
        .into_iter()
        .filter(|o| o["order_type"]["kind"] == "MARKET")
        .collect();
    assert_eq!(market.len(), 1);
    assert_eq!(desk.orders()["plans"][0]["state"], "DONE");
    assert_eq!(desk.held()["positions"][0]["protect"]["covered"], true);
}

#[test]
fn an_order_that_is_never_found_stops_the_plan() {
    let desk = Desk::new();
    desk.fake.hide_record.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(5_000);
    assert!(desk.tick());
    desk.later(UNKNOWN_FOR_MS);
    assert!(!desk.tick());
    let seen = desk.orders();
    assert_eq!(seen["plans"][0]["state"], "STOPPED");
    assert_eq!(seen["plans"][0]["stopped"]["code"], "ORDER_UNKNOWN");
    assert!(
        !seen["plans"][0]["stopped"]["message"]
            .as_str()
            .unwrap()
            .contains("損切りが付いていない"),
        "{seen}"
    );
    assert_eq!(desk.fake.placed().len(), 1);
}

#[test]
fn a_stop_refused_for_the_rate_is_sent_again_sooner() {
    let desk = Desk::new();
    desk.fake.rate_limit_guards.set(1);
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    // Every order is sent once, and says so to the provider.
    assert!(desk.fake.placed().iter().all(|o| o["x-first_send"] == true));
    // The entry and the refused stop.
    assert_eq!(desk.fake.placed().len(), 2);
    desk.later(PROTECT_RATE_GAP_MS - 1);
    desk.tick();
    assert_eq!(desk.fake.placed().len(), 2);
    desk.later(1);
    desk.tick();
    assert_eq!(desk.fake.placed().len(), 3);
    assert_eq!(desk.held()["positions"][0]["protect"]["covered"], true);
}

#[test]
fn a_stop_that_is_not_taken_is_tried_three_times_and_then_said() {
    let desk = Desk::new();
    desk.fake.refuse_guards.set(2);
    *desk.fake.refuse_class.borrow_mut() = Some("TEMPORARY".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "RUNNING");
    // Not before the gap.
    desk.later(1_000);
    assert!(desk.tick());
    assert_eq!(desk.fake.placed().len(), 2);
    desk.later(PROTECT_GAP_MS);
    assert!(desk.tick());
    desk.later(PROTECT_GAP_MS);
    assert!(!desk.tick());
    let placed = desk.fake.placed();
    // Each try is an order of its own name.
    let names: Vec<&str> = placed[1..]
        .iter()
        .map(|o| o["client_id"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 3);
    assert!(names[0] != names[1] && names[1] != names[2]);
    assert_eq!(desk.held()["positions"][0]["protect"]["covered"], true);

    // Refused every time: the plan stops, the position stays, and no market order closes it.
    let desk = Desk::new();
    desk.fake.refuse_guards.set(3);
    *desk.fake.refuse_class.borrow_mut() = Some("TEMPORARY".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    for _ in 0..3 {
        desk.later(PROTECT_GAP_MS);
        desk.tick();
    }
    let seen = desk.orders();
    assert_eq!(seen["plans"][0]["stopped"]["code"], "PROTECT_NOT_ATTACHED");
    assert_eq!(desk.fake.placed().len(), 4);
    assert!(desk.held()["positions"][0]["protect"].is_null());
    assert_eq!(desk.fake.positions.borrow().len(), 1);
}

#[test]
fn a_stop_refused_by_the_rules_or_a_right_is_not_sent_again_and_is_said_at_once() {
    for code in [
        "ORDER_NOT_ALLOWED",
        "TERMS_ACCEPT_REQUIRED",
        "READ_ONLY_STAGE",
        "AUTH_REQUIRED",
        "ACCOUNT_AMBIGUOUS",
    ] {
        let desk = Desk::new();
        desk.fake.refuse_guards.set(1);
        *desk.fake.refuse_code.borrow_mut() = Some(code.to_owned());
        let (_, plan) = desk.arm(buy(Some("20")));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{code}: {pressed}");
        assert_eq!(pressed["stopped"]["code"], "PROTECT_NOT_ATTACHED", "{code}");
        // The entry and the one refused stop: nothing more, however long it waits.
        for _ in 0..4 {
            desk.later(PROTECT_GAP_MS);
            desk.tick();
        }
        assert_eq!(desk.fake.placed().len(), 2, "{code}: not sent again");
        assert_eq!(desk.fake.positions.borrow().len(), 1);
        assert!(desk.held()["positions"][0]["protect"].is_null());
    }
}

/// A refusal that the provider did not class as temporary (a class of another kind, or none given) is not sent
/// again with the same value, whatever its code: the broker said no to it, and the person is told at once.
#[test]
fn a_stop_refused_with_no_class_or_another_class_than_temporary_is_not_sent_again() {
    for class in [
        None,
        Some("VALUE"),
        Some("POSITION"),
        Some("CLOCK"),
        Some("OTHER"),
    ] {
        let desk = Desk::new();
        desk.fake.refuse_guards.set(1);
        *desk.fake.refuse_class.borrow_mut() = class.map(str::to_owned);
        let (_, plan) = desk.arm(buy(Some("20")));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{class:?}: {pressed}");
        assert_eq!(
            pressed["stopped"]["code"], "PROTECT_NOT_ATTACHED",
            "{class:?}"
        );
        for _ in 0..4 {
            desk.later(PROTECT_GAP_MS);
            desk.tick();
        }
        assert_eq!(desk.fake.placed().len(), 2, "{class:?}: not sent again");
        assert!(desk.held()["positions"][0]["protect"].is_null());
    }
}

#[test]
fn the_class_of_a_refusal_is_the_providers_and_is_not_guessed() {
    let detail = json!({"x-class": "TEMPORARY", "x-broker_code": "ERR-5003"});
    assert_eq!(
        refusal("BROKER_REJECTED".to_owned(), Some(&detail)),
        Called::RefusedAs("BROKER_REJECTED".to_owned(), "TEMPORARY".to_owned())
    );
    for detail in [
        None,
        Some(json!({})),
        Some(json!({"x-class": null})),
        Some(json!({"x-class": 5003})),
        Some(json!({"x-broker_code": "ERR-5003"})),
    ] {
        assert_eq!(
            refusal("BROKER_REJECTED".to_owned(), detail.as_ref()),
            Called::Refused("BROKER_REJECTED".to_owned()),
            "{detail:?}"
        );
    }
}

/// What the person is told when the stop is not attached depends on what the positions show then: the position
/// stands (it is not guarded), it is gone, or they could not be read.
#[test]
fn what_is_said_of_a_stop_not_attached_follows_what_the_positions_show() {
    let said = |setup: &dyn Fn(&Desk)| {
        let desk = Desk::new();
        desk.fake.refuse_guards.set(1);
        let (_, plan) = desk.arm(buy(Some("20")));
        setup(&desk);
        let (_, pressed) = desk.press(&plan);
        pressed["stopped"]["message"].as_str().unwrap().to_owned()
    };
    let stands = said(&|_| {});
    assert!(stands.contains("守られていません"), "{stands}");
    let gone = said(&|desk| {
        desk.fake
            .stale_positions
            .replace(Some(Vec::new()))
            .map(drop)
            .unwrap_or(())
    });
    assert!(gone.contains("もう取引先にない"), "{gone}");
    let unread = said(&|desk| desk.fake.positions_fail.set(true));
    assert!(unread.contains("読めませんでした"), "{unread}");
    assert_ne!(stands, gone);
    assert_ne!(stands, unread);
}

#[test]
fn a_stop_the_broker_refused_is_sent_again_with_the_same_price_only_three_times() {
    let desk = Desk::new();
    desk.fake.refuse_guards.set(3);
    *desk.fake.refuse_class.borrow_mut() = Some("TEMPORARY".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "RUNNING");
    for _ in 0..4 {
        desk.later(PROTECT_GAP_MS);
        desk.tick();
    }
    let placed = desk.fake.placed();
    // The entry, then the stop three times (a name of its own each), the same price each time; then it stops.
    assert_eq!(placed.len(), 4, "{placed:?}");
    let prices: Vec<&Value> = placed[1..]
        .iter()
        .map(|o| &o["order_type"]["stop_price"])
        .collect();
    assert!(
        prices.iter().all(|p| *p == prices[0] && p.is_string()),
        "{prices:?}"
    );
    assert_eq!(
        desk.orders()["plans"][0]["stopped"]["code"],
        "PROTECT_NOT_ATTACHED"
    );
    assert!(desk.held()["positions"][0]["protect"].is_null());
}

#[test]
fn a_stop_with_no_answer_is_looked_up_and_never_sent_again() {
    let desk = Desk::new();
    // The stop is the second order; it never reaches the broker and its answer is lost.
    desk.fake.drop_place_number.set(2);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "RUNNING", "{pressed}");
    let before = desk.fake.calls.borrow().len();
    for _ in 0..4 {
        desk.later(PROTECT_GAP_MS);
        desk.tick();
    }
    assert_eq!(desk.fake.placed().len(), 2, "the stop is not sent again");
    let looked = desk.fake.calls.borrow()[before..]
        .iter()
        .filter(|(method, _)| method == "orders.list")
        .count();
    assert!(looked >= 1, "it is looked up");
    assert_eq!(
        desk.orders()["plans"][0]["stopped"]["code"],
        "ORDER_UNKNOWN"
    );
    // The stop is what has no known result, so the position may have none: said (the order itself, whose result is not
    // known in the test below, has no such words).
    let message = desk.orders()["plans"][0]["stopped"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.ends_with("建玉に損切りが付いていないかもしれません。"),
        "{message}"
    );
}

#[test]
fn a_market_order_outside_its_bound_opens_nothing_and_skips_the_stop() {
    let desk = Desk::new();
    desk.fake.slip.set(Decimal::new(5, 2));
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE");
    assert_eq!(pressed["steps"][0]["state"], "EXPIRED");
    assert_eq!(pressed["steps"][0]["reason"], "PRICE_BOUND");
    assert_eq!(pressed["steps"][1]["state"], "SKIPPED");
    assert_eq!(desk.fake.placed().len(), 1);
}

#[test]
fn closing_a_half_takes_the_stop_off_and_puts_it_back_on_the_rest() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    assert_eq!(status, 200, "{plan}");
    let kinds: Vec<&str> = plan["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["CANCEL", "MARKET", "STOP"]);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let placed = desk.fake.placed();
    let (close, stop) = (&placed[2], &placed[3]);
    assert_eq!(close["position_effect"], "CLOSE");
    assert_eq!(close["side"], "SELL");
    assert_eq!(
        close["close"],
        json!({"positions": [{"id": "p0", "quantity": "50"}]})
    );
    // The same price as before, for what is left.
    assert_eq!(
        stop["order_type"],
        json!({"kind": "STOP", "stop_price": "149.804"})
    );
    assert_eq!(stop["quantity"], "50");
    let held = desk.held();
    assert_eq!(held["positions"][0]["size"], "50");
    assert_eq!(held["positions"][0]["protect"]["covered"], true);
    assert_eq!(
        held["positions"][0]["protect"]["client_ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // More than is held is refused.
    let (status, _) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "60"}));
    assert_eq!(status, 409);
}

#[test]
fn closing_all_takes_the_stop_off_first() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(pressed["steps"].as_array().unwrap().len(), 2);
    assert!(desk.fake.positions.borrow().is_empty());
    assert!(
        desk.fake
            .orders
            .borrow()
            .iter()
            .all(|o| o["state"] != "PENDING")
    );
}

#[test]
fn a_stop_that_was_already_filled_stops_the_close() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
    // Between the presses the stop is reached at the broker.
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["state"] == "PENDING" {
            order["state"] = json!("FILLED");
        }
    }
    let before = desk.fake.placed().len();
    let (_, pressed) = desk.press(&plan);
    // The cancel is refused and the stop is found filled: the market order is not sent.
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    assert_eq!(pressed["stopped"]["code"], "CANCEL_NOT_DONE");
    assert_eq!(desk.fake.placed().len(), before);
}

#[test]
fn protect_puts_a_stop_and_a_limit_as_one_order_and_cancel_takes_it_off() {
    let desk = Desk::new();
    desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
    let (status, plan) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p9",
        "stop_pips": "20", "take_price": "149.5"}),
    );
    assert_eq!(status, 200, "{plan}");
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE");
    let placed = desk.fake.placed();
    // A short position: the stop is above, the order that closes it buys.
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "OCO", "stop_price": "150.2", "limit_price": "149.5"})
    );
    assert_eq!(placed[0]["side"], "BUY");
    assert_eq!(desk.held()["positions"][0]["origin"], "outside");
    let id = placed[0]["client_id"].clone();
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id]}));
    assert_eq!(status, 200, "{plan}");
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert!(desk.held()["positions"][0]["protect"].is_null());
    // An order that is not QRP's is not cancelled from here.
    let (status, _) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": ["other"]}));
    assert_eq!(status, 409);
}

#[test]
fn a_fill_made_elsewhere_is_noted_as_from_outside() {
    let desk = Desk::new();
    desk.fake.fills.borrow_mut().push(json!({
        "fill_id": "x1", "client_id": null, "side": "BUY", "quantity": "100", "price": "150.001",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "at": "2026-11-27T00:00:01Z",
        "position_id": "p7", "position_effect": "OPEN",
    }));
    let seen = desk.orders();
    assert_eq!(seen["fills"][0]["origin"], "outside");
    // Noted once.
    assert_eq!(desk.orders()["fills"].as_array().unwrap().len(), 1);
}

#[test]
fn a_plan_that_does_not_end_is_stopped_after_two_minutes() {
    let desk = Desk::new();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_class.borrow_mut() = Some("TEMPORARY".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(PLAN_MOST_MS + 1_000);
    assert!(!desk.tick());
    assert_eq!(
        desk.orders()["plans"][0]["stopped"]["code"],
        "PLAN_TIMED_OUT"
    );
    assert_eq!(desk.fake.placed().len(), 2);
}

/// A step sent before is read before the two minutes are counted: an order that was taken (and
/// filled, or left resting) while nobody looked is not a plan that did not end.
#[test]
fn a_plan_nobody_looked_at_for_two_minutes_is_read_before_it_is_stopped() {
    // A new limit with its stop, away from the rate: it rests.
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    desk.later(PLAN_MOST_MS + 600_000);
    assert!(!desk.tick());
    let orders = desk.orders();
    assert_eq!(orders["plans"][0]["state"], "DONE", "{orders}");
    assert!(orders["plans"][0]["stopped"].is_null(), "{orders}");
    assert_eq!(desk.fake.placed().len(), 1);
    // The same, filled at the broker in the meantime: the record says so, and its stop rests.
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        order["state"] = json!("FILLED");
        order["filled_quantity"] = order["quantity"].clone();
        for leg in order["x-legs"].as_array_mut().unwrap() {
            leg["status"] = json!(if leg["role"] == "entry" {
                "EXECUTED"
            } else {
                "ORDERED"
            });
        }
    }
    desk.later(PLAN_MOST_MS + 600_000);
    assert!(!desk.tick());
    let orders = desk.orders();
    assert_eq!(orders["plans"][0]["state"], "DONE", "{orders}");
    assert_eq!(
        orders["plans"][0]["steps"][0]["state"], "FILLED",
        "{orders}"
    );
    assert_eq!(desk.fake.placed().len(), 1);
}

/// A fill the ledger has is not taken back by a later record that reads as less (another leg
/// of the order read, the executions not read): the plan stays through.
#[test]
fn a_filled_entry_stays_filled_when_its_record_later_reads_as_waiting() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("0"));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    for state in ["PENDING", "PARTIALLY_FILLED", "UNKNOWN"] {
        for order in desk.fake.orders.borrow_mut().iter_mut() {
            order["state"] = json!(state);
            order["filled_quantity"] = json!("0");
        }
        desk.later(60_000);
        let orders = desk.orders();
        assert_eq!(orders["plans"][0]["state"], "DONE", "{state}: {orders}");
        assert_eq!(
            orders["plans"][0]["steps"][0]["state"], "FILLED",
            "{orders}"
        );
        assert_eq!(orders["plans"][0]["steps"][0]["filled"], "100", "{orders}");
    }
    desk.later(PLAN_MOST_MS);
    assert!(!desk.tick());
    assert!(desk.orders()["plans"][0]["stopped"].is_null());
    assert_eq!(desk.held()["positions"][0]["protect"]["covered"], true);
}

/// A plan that stops while nobody presses says so once in the log (the Service tells the
/// person from it), without a price or a size.
#[test]
fn a_plan_stopped_by_the_look_is_said_once() {
    let desk = Desk::new();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_class.borrow_mut() = Some("TEMPORARY".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(PLAN_MOST_MS + 1_000);
    let said = std::cell::RefCell::new(Vec::new());
    let look = || {
        tick(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            desk.fake.now.get(),
            &|line: Value| said.borrow_mut().push(line),
        )
        .unwrap_or_else(|_| panic!("the look failed"))
    };
    assert!(!look());
    let stops: Vec<Value> = said
        .borrow()
        .iter()
        .filter(|line| line["event"] == "fx_plan_stopped")
        .cloned()
        .collect();
    assert_eq!(
        stops,
        [
            json!({"event": "fx_plan_stopped", "pair": "USD_JPY", "action": "open",
            "code": "PLAN_TIMED_OUT"})
        ]
    );
    said.borrow_mut().clear();
    assert!(!look());
    assert!(said.borrow().is_empty(), "{:?}", said.borrow());
}

/// A position held for longer than a month is still QRP's, with its stop: the ledger is read
/// from its first month.
#[test]
fn a_position_held_over_a_month_keeps_its_origin_and_its_stop() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    while desk.tick() {
        desk.later(1_000);
    }
    let before = desk.held()["positions"][0].clone();
    assert_eq!(before["origin"], "qrp", "{before}");
    assert!(before["protect"]["stop_price"].is_string(), "{before}");
    desk.later(70 * 86_400_000);
    let after = desk.held()["positions"][0].clone();
    assert_eq!(after["origin"], "qrp", "{after}");
    assert_eq!(after["protect"], before["protect"]);
}

/// The term the provider gave for a resting stop shows on the position, warns from three
/// days before, and once the broker has cancelled the stop by it, the position says so. The
/// person is told once a stage.
#[test]
fn the_term_of_a_resting_stop_is_shown_and_told_before_and_after() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    while desk.tick() {
        desk.later(1_000);
    }
    let row = || desk.held()["positions"][0].clone();
    // The provider gave no term: nothing is shown or told.
    assert!(row()["protect"]["expires_at"].is_null(), "{}", row());
    assert!(row()["guard_term"].is_null());
    // 2026-12-27 06:00 in Japan.
    let term = "2026-12-26T21:00:00Z";
    let term_ms = 1_798_318_800_000_i64;
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["order_type"]["kind"] == "STOP" {
            order["expires_at"] = json!(term);
        }
    }
    let far = row();
    assert_eq!(far["protect"]["expires_at"], term_ms, "{far}");
    assert!(far["guard_term"].is_null(), "{far}");
    let mut told = std::collections::BTreeSet::new();
    let news = |told: &mut std::collections::BTreeSet<String>| {
        guard_news("a9", desk.held()["positions"].as_array().unwrap(), told)
    };
    assert!(news(&mut told).is_empty());
    // Two days before.
    desk.fake.now.set(term_ms - 2 * 86_400_000);
    desk.later(0);
    let soon = row();
    assert_eq!(soon["guard_term"], "SOON");
    assert!(
        soon["warning"]
            .as_str()
            .unwrap()
            .contains("2026-12-27 06:00"),
        "{soon}"
    );
    assert_eq!(news(&mut told), ["SOON"]);
    assert!(news(&mut told).is_empty());
    // The day before.
    desk.fake.now.set(term_ms - 3_600_000);
    desk.later(0);
    assert_eq!(row()["guard_term"], "NEXT_DAY");
    assert_eq!(news(&mut told), ["NEXT_DAY"]);
    // The broker cancelled it by its term: the position is left without a stop.
    desk.fake.now.set(term_ms + 3_600_000);
    desk.later(0);
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["order_type"]["kind"] == "STOP" {
            order["state"] = json!("EXPIRED");
        }
    }
    let gone = row();
    assert!(gone["protect"].is_null(), "{gone}");
    assert_eq!(gone["guard_term"], "EXPIRED");
    assert!(
        gone["warning"]
            .as_str()
            .unwrap()
            .contains("損切りがありません")
    );
    assert_eq!(news(&mut told), ["EXPIRED"]);
    assert!(news(&mut told).is_empty());
}

/// Made-up spreads: narrow all day, wide from 5:00 to 5:44 in Japan on each of four days.
#[test]
fn the_widest_hours_are_measured_from_the_bars() {
    let day0 = 1_795_737_600_000_i64 - 9 * 3_600_000;
    let mut bars = Vec::new();
    for day in 0..4 {
        for minute in 0..1440 {
            let spread = match minute {
                300..=344 => 9.0 + f64::from(day),
                // One narrow minute inside does not end the hours.
                _ => 0.5,
            };
            let spread = if minute == 320 { 0.5 } else { spread };
            bars.push((
                day0 + i64::from(day) * 86_400_000 + i64::from(minute) * 60_000,
                spread,
            ));
        }
    }
    let wide = wide_of(&bars).unwrap();
    assert_eq!((wide.from, wide.to, wide.days), (300, 344, 4));
    // The median of 9, 10, 11 and 12.
    assert_eq!(wide.pips, Decimal::from(11));
    assert_eq!(
        wide.json(),
        json!({"pips": "11", "from": "5:00", "to": "5:45", "days": 4})
    );
    // Two days are not a measure.
    assert_eq!(wide_of(&bars[..2 * 1440]), None);
    assert_eq!(wide_of(&[]), None);
}

#[test]
fn a_stop_nearer_than_the_spread_gets_is_warned_of_and_not_refused() {
    let desk = Desk::new();
    desk.fake.wide.set(Some(Wide {
        pips: Decimal::from(11),
        from: 300,
        to: 344,
        days: 4,
    }));
    // Ten pips: nearer than the spread gets.
    let (status, plan) = desk.arm(buy(Some("10")));
    assert_eq!(status, 200, "{plan}");
    let warning = check(&plan, "spread_window")["warning"].as_str().unwrap();
    assert!(
        warning.contains("5:00〜5:45") && warning.contains("11 pips"),
        "{warning}"
    );
    assert_eq!(plan["estimates"]["wide_spread"]["pips"], "11");
    // Twenty pips: no warning. No stop: no line of this check (the stop's own warning says it).
    let (_, plan) = desk.arm(buy(Some("20")));
    assert_eq!(
        check(&plan, "spread_window"),
        &json!({"name": "spread_window", "ok": true, "stop_pips": "20"})
    );
    let (_, plan) = desk.arm(buy(None));
    assert!(check(&plan, "spread_window").is_null());
    // The position's row: the stop is 20 pips under the fill; the rate falls to 8 pips from it.
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let held = desk.held();
    assert_eq!(
        held["positions"][0]["protect"]["stop_distance_pips"],
        "19.6"
    );
    assert!(held["positions"][0]["protect"]["spread_warning"].is_null());
    assert_eq!(held["positions"][0]["wide_spread"]["from"], "5:00");
    desk.fake.rate("USD_JPY", "149.884", "149.888", T0);
    let held = desk.held();
    assert_eq!(held["positions"][0]["protect"]["stop_distance_pips"], "8");
    assert!(held["positions"][0]["protect"]["spread_warning"].is_string());
    assert_eq!(
        held["positions"][0]["warning"],
        held["positions"][0]["protect"]["spread_warning"]
    );
    // With no measure there is no warning.
    desk.fake.wide.set(None);
    assert!(desk.held()["positions"][0]["protect"]["spread_warning"].is_null());
}

fn ifdoco(limit_pips: &str) -> Value {
    json!({"pair": "USD_JPY", "action": "open", "side": "BUY", "size": "100", "entry": "IFDOCO",
        "limit_pips": limit_pips, "stop_pips": "10", "take_pips": "20"})
}

#[test]
fn ifdoco_sends_the_stop_and_the_take_in_the_same_order() {
    let desk = Desk::new();
    let (status, plan) = desk.arm(ifdoco("0"));
    assert_eq!(status, 200, "{plan}");
    let steps = plan["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "one order: {plan}");
    assert_eq!(steps[0]["kind"], "LIMIT");
    assert_eq!(steps[0]["price"], "150.004");
    assert_eq!(steps[0]["protect"]["kind"], "OCO");
    assert_eq!(steps[0]["protect"]["stop_price"], "149.904");
    assert_eq!(steps[0]["protect"]["limit_price"], "150.204");
    assert!(desk.fake.placed().is_empty());
    let lines = RefCell::new(Vec::new());
    let now = desk.fake.now.get();
    let (status, _) = body(post(
        desk.dir.path(),
        &desk.account,
        &desk.fake,
        &json!({"plan_id": plan["plan_id"], "human_confirmed": true, "pressed_at": now - 20}),
        now,
        &|line| lines.borrow_mut().push(line),
    ));
    assert_eq!(status, 200);
    let placed = desk.fake.placed();
    assert_eq!(placed.len(), 1, "nothing after the fill: {placed:?}");
    assert_eq!(
        placed[0]["order_type"],
        json!({"kind": "LIMIT", "price": "150.004"})
    );
    assert_eq!(placed[0]["protect"]["stop_price"], "149.904");
    let line = lines
        .borrow()
        .iter()
        .find(|l| l["event"] == "fx_order")
        .cloned()
        .expect("the log line");
    assert_eq!(line["entry"], "IFDOCO");
    assert_eq!(line["protect_with_entry"], true);
    assert_eq!(line["slip_pips"], "0");
    assert!(
        !line.to_string().contains("150.0"),
        "no price in the log: {line}"
    );
    let held = desk.held();
    let row = &held["positions"][0];
    assert_eq!(row["protect"]["covered"], true, "{held}");
    assert_eq!(row["protect"]["stop_price"], "149.904");
}

#[test]
fn ifdoco_needs_a_stop_and_ifd_is_a_stop_alone() {
    let desk = Desk::new();
    let mut intent = ifdoco("0");
    intent.as_object_mut().unwrap().remove("stop_pips");
    let (_, plan) = desk.arm(intent);
    assert_eq!(check(&plan, "entry_stop")["ok"], false, "{plan}");
    let mut intent = ifdoco("0");
    intent.as_object_mut().unwrap().remove("take_pips");
    let (status, plan) = desk.arm(intent);
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["steps"][0]["protect"]["kind"], "STOP");
    assert_eq!(plan["steps"][0]["entry"], "IFD");
}

#[test]
fn an_ifdoco_away_from_the_rate_is_looked_at_for_a_while_and_left_resting() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    assert_eq!(plan["steps"][0]["price"], "149.954");
    let (status, _) = desk.press(&plan);
    assert_eq!(status, 200);
    assert!(desk.tick(), "still looked at");
    desk.later(ENTRY_LOOK_MS + 1);
    desk.tick();
    let orders = desk.orders();
    assert_eq!(orders["plans"][0]["state"], "DONE", "{orders}");
    assert!(desk.held()["positions"].as_array().unwrap().is_empty());
}

#[test]
fn closing_a_position_of_an_ifdoco_takes_its_legs_off_first() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("0"));
    desk.press(&plan);
    let position = desk.held()["positions"][0]["position"].clone();
    desk.later(1_000);
    let (status, plan) = desk.arm(
        json!({"pair": "USD_JPY", "action": "close", "position": position,
        "size": "100"}),
    );
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["steps"][0]["kind"], "CANCEL", "{plan}");
    desk.press(&plan);
    for _ in 0..5 {
        desk.later(1_000);
        desk.tick();
    }
    assert!(
        desk.held()["positions"].as_array().unwrap().is_empty(),
        "{}",
        desk.orders()
    );
    let cancels = desk
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == "orders.cancel")
        .count();
    assert_eq!(cancels, 1);
}

#[test]
fn a_market_order_logs_how_long_the_position_went_without_its_stop() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("10")));
    let lines = RefCell::new(Vec::new());
    let now = desk.fake.now.get();
    body(post(
        desk.dir.path(),
        &desk.account,
        &desk.fake,
        &json!({"plan_id": plan["plan_id"], "human_confirmed": true, "pressed_at": now - 20}),
        now,
        &|line| lines.borrow_mut().push(line),
    ));
    let line = lines
        .borrow()
        .iter()
        .find(|l| l["event"] == "fx_order_protect")
        .cloned()
        .expect("the protect line");
    assert!(line["unguarded_ms"].is_i64(), "{line}");
    assert_eq!(line["kind"], "STOP");
    let entry = lines
        .borrow()
        .iter()
        .find(|l| l["event"] == "fx_order")
        .cloned()
        .unwrap();
    assert_eq!(entry["entry"], "MARKET");
    assert_eq!(entry["protect_with_entry"], false);
}

#[test]
fn cancelling_a_resting_ifdoco_takes_it_off_and_one_filled_meanwhile_keeps_its_stop() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    desk.later(ENTRY_LOOK_MS + 1);
    desk.tick();
    let id = desk.fake.placed()[0]["client_id"].clone();
    let (status, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
    assert_eq!(status, 200, "{cancel}");
    assert_eq!(cancel["steps"][0]["entry_only"], true);
    desk.press(&cancel);
    desk.later(1_000);
    desk.tick();
    let order = desk
        .fake
        .orders
        .borrow()
        .iter()
        .find(|o| o["client_id"] == id)
        .cloned()
        .unwrap();
    assert_eq!(order["state"], "CANCELLED");

    // Another one, filled between the arming and the press.
    desk.later(1_000);
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    desk.later(ENTRY_LOOK_MS + 1);
    desk.tick();
    let id = desk.fake.placed().last().unwrap()["client_id"].clone();
    let (_, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
    for order in desk
        .fake
        .orders
        .borrow_mut()
        .iter_mut()
        .filter(|o| o["client_id"] == id)
    {
        order["state"] = json!("FILLED");
        order["x-legs"] = json!([{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "ORDERED"}]);
    }
    desk.press(&cancel);
    let cancels = desk
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == "orders.cancel")
        .count();
    assert_eq!(cancels, 1, "the filled one is not cancelled");
    let orders = desk.orders();
    let last = orders["plans"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["stopped"]["code"], "ENTRY_FILLED", "{last}");
}

#[test]
fn a_resting_ifdoco_whose_record_cannot_be_read_is_not_cancelled() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    desk.later(ENTRY_LOOK_MS + 1);
    desk.tick();
    let id = desk.fake.placed()[0]["client_id"].clone();
    let (_, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
    // The broker's record goes out of sight.
    for order in desk
        .fake
        .orders
        .borrow_mut()
        .iter_mut()
        .filter(|o| o["client_id"] == id)
    {
        order["x-hidden"] = json!(true);
    }
    desk.press(&cancel);
    for _ in 0..20 {
        desk.later(1_000);
        desk.tick();
    }
    let cancels = desk
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == "orders.cancel")
        .count();
    assert_eq!(cancels, 0, "nothing is cancelled blind");
    let orders = desk.orders();
    let last = orders["plans"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["stopped"]["code"], "ENTRY_UNKNOWN", "{last}");
}

/// The same cancel of a resting IFDOCO, the look at its record waiting for the record to be read: in the process that was pressed in it
/// goes on waiting and stops with `ENTRY_UNKNOWN` at the end (the test before), and is not taken for a plan nothing was sent of. Found
/// not sent by a Service started again (no line says it was sent), it is stopped at once (`PLAN_RESTARTED`) and nothing is cancelled.
#[test]
fn a_cancel_waiting_for_the_record_of_an_ifdoco_is_told_from_one_found_again_after_a_restart() {
    for restarted in [false, true] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(ifdoco("5"));
        desk.press(&plan);
        desk.later(ENTRY_LOOK_MS + 1);
        desk.tick();
        let id = desk.fake.placed()[0]["client_id"].clone();
        let (_, cancel) =
            desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
        for order in desk
            .fake
            .orders
            .borrow_mut()
            .iter_mut()
            .filter(|o| o["client_id"] == id)
        {
            order["x-hidden"] = json!(true);
        }
        desk.press(&cancel);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        if restarted {
            forget_not_sent(&ledger);
            lock(&KEEP).fresh.clear();
        }
        desk.later(1_000);
        desk.tick();
        let orders = desk.orders();
        let last = orders["plans"].as_array().unwrap().last().unwrap().clone();
        if restarted {
            assert_eq!(last["stopped"]["code"], "PLAN_RESTARTED", "{last}");
        } else {
            assert_eq!(last["state"], "RUNNING", "{last}");
            assert!(last["stopped"].is_null(), "{last}");
            for _ in 0..20 {
                desk.later(1_000);
                desk.tick();
            }
            let orders = desk.orders();
            let last = orders["plans"].as_array().unwrap().last().unwrap().clone();
            assert_eq!(last["stopped"]["code"], "ENTRY_UNKNOWN", "{last}");
        }
        let cancels = desk
            .fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == "orders.cancel")
            .count();
        assert_eq!(
            cancels, 0,
            "nothing is cancelled blind: restarted {restarted}"
        );
    }
}

#[test]
fn a_resting_ifdoco_already_gone_is_noted_as_cancelled_without_a_call() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(ifdoco("5"));
    desk.press(&plan);
    desk.later(ENTRY_LOOK_MS + 1);
    desk.tick();
    let id = desk.fake.placed()[0]["client_id"].clone();
    let (_, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
    for order in desk
        .fake
        .orders
        .borrow_mut()
        .iter_mut()
        .filter(|o| o["client_id"] == id)
    {
        order["state"] = json!("EXPIRED");
    }
    desk.press(&cancel);
    let cancels = desk
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == "orders.cancel")
        .count();
    assert_eq!(cancels, 0);
    let orders = desk.orders();
    let last = orders["plans"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["state"], "DONE", "{last}");
    assert_eq!(last["steps"][0]["state"], "CANCELLED");
}

#[test]
fn on_the_first_of_a_month_the_plans_and_fills_of_the_month_before_are_still_read_once() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let before = desk.orders();
    assert_eq!(before["plans"].as_array().unwrap().len(), 1);
    let fills = before["fills"].as_array().unwrap().len();
    assert!(fills > 0);
    let day = day_of(desk.fake.now.get());
    // 2026-12-01 03:00 UTC: 31 days back is in October.
    desk.later(1_796_094_000_000 - desk.fake.now.get());
    let seen = body(orders(
        desk.dir.path(),
        &desk.account,
        &desk.fake,
        Some(&day),
        desk.fake.now.get(),
    ))
    .1;
    assert_eq!(seen["plans"].as_array().unwrap().len(), 1, "{seen}");
    assert_eq!(seen["fills"].as_array().unwrap().len(), fills, "{seen}");
    // Nothing was noted again as outside.
    let ledger = desk.ledger();
    let noted = ledger.iter().filter(|l| l["kind"] == "fill").count();
    assert_eq!(noted, fills);
}

/// With no margin held, the ratio a provider sends is a filler and is not passed on.
#[test]
fn a_margin_ratio_is_given_only_while_some_margin_is_held() {
    let held = json!({"x-margin": "620", "x-margin_ratio": "1620.9"});
    assert_eq!(margin_ratio(&held), json!("1620.9"));
    for margin in [json!("0"), json!("0.000"), json!(0), Value::Null] {
        let none = json!({"x-margin": margin, "x-margin_ratio": "9223372036854775807"});
        assert_eq!(margin_ratio(&none), Value::Null, "{none}");
    }
    assert_eq!(margin_ratio(&json!({"x-margin": "620"})), Value::Null);
}

#[path = "fx_auto_tests.rs"]
mod auto;

/// A line written behind is in the file at once, in the order written, whichever ledger
/// reads it; the month's turn leaves none behind.
#[test]
fn a_line_written_behind_is_read_at_once_and_in_the_order_written() {
    let dir = tempfile::tempdir().unwrap();
    let kinds = || -> Vec<String> {
        Ledger::new(dir.path(), "a9")
            .lines()
            .ok()
            .unwrap()
            .iter()
            .map(|l| l["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    let ledger = Ledger::new(dir.path(), "a9");
    assert!(ledger.append_behind(T0, json!({"kind": "signal"})).is_ok());
    assert_eq!(kinds(), ["signal"]);
    // A plan whose first step is an order is written behind too; one that begins by taking
    // an order off is not.
    let order = json!({"kind": "plan", "steps": [{"n": 1, "kind": "LIMIT"}]});
    assert!(plan_line(&ledger, T0, &order).is_ok());
    assert!(ledger.behind.borrow().is_some());
    assert!(ledger.append(T0, json!({"kind": "step"})).is_ok());
    assert!(ledger.behind.borrow().is_none());
    assert_eq!(kinds(), ["signal", "plan", "step"]);
    let cancel = json!({"kind": "plan", "steps": [{"n": 1, "kind": "CANCEL"}]});
    assert!(plan_line(&ledger, T0, &cancel).is_ok());
    assert!(ledger.behind.borrow().is_none());
    // The next month's file: the line behind in the month before is not left behind.
    assert!(ledger.append_behind(T0, json!({"kind": "signal"})).is_ok());
    let next_month = T0 + 40 * 86_400_000;
    assert!(
        ledger
            .append_behind(next_month, json!({"kind": "note"}))
            .is_ok()
    );
    let behind = ledger
        .behind
        .borrow()
        .as_ref()
        .map(|(path, _)| path.clone());
    assert_eq!(
        behind,
        Some(
            dir.path()
                .join("fx/manual/a9")
                .join(format!("{}.ndjson", month_of(next_month)))
        )
    );
    drop(ledger);
    assert_eq!(
        kinds(),
        ["signal", "plan", "step", "plan", "signal", "note"]
    );
}

/// The lines kept are what reading every file again gives, whatever is done to the files in
/// between: lines added, a month begun, a file written again, cut short, or taken away.
#[test]
fn the_lines_kept_are_the_lines_of_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::at(dir.path().join("ledger"), "a");
    let same = || {
        let whole = read_whole(&ledger.months().unwrap()).unwrap().0;
        assert_eq!(*ledger.lines().ok().unwrap(), whole);
        whole.len()
    };
    let kept = || lock(&KEEP).ledgers.contains_key(&ledger.dir);
    // No directory yet.
    assert_eq!(same(), 0);
    assert!(
        ledger
            .append(T0, json!({"kind": "signal", "id": 1}))
            .is_ok()
    );
    assert_eq!(same(), 1);
    assert!(kept());
    // Lines added behind what was read, and a line cut off (not whole JSON) among them.
    let month = dir
        .path()
        .join("ledger")
        .join(format!("{}.ndjson", month_of(T0)));
    for n in 2..40 {
        assert!(
            ledger
                .append_behind(T0, json!({"kind": "note", "n": n}))
                .is_ok()
        );
        if n == 20 {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&month)
                .unwrap();
            file.write_all(b"{\"kind\":\"no\n").unwrap();
        }
        assert_eq!(same(), n);
    }
    // Whoever holds the lines read before keeps them as they were.
    let before = ledger.lines().ok().unwrap();
    assert!(ledger.append(T0, json!({"kind": "note", "n": 40})).is_ok());
    assert_eq!(same(), 40);
    assert_eq!(before.len(), 39);
    // The next month begins, and the month before gets one more line after it.
    let next = T0 + 40 * 86_400_000;
    assert!(
        ledger
            .append(next, json!({"kind": "note", "n": 41}))
            .is_ok()
    );
    assert_eq!(same(), 41);
    assert!(ledger.append(T0, json!({"kind": "note", "n": 42})).is_ok());
    assert_eq!(same(), 42);
    assert_eq!(ledger.lines().ok().unwrap()[40]["n"], 42);
    // A line whose end is not written yet is read as reading the file whole reads it.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&month)
        .unwrap();
    file.write_all(b"{\"kind\":\"note\"}").unwrap();
    assert_eq!(same(), 43);
    file.write_all(b"\n{\"kind\":").unwrap();
    assert_eq!(same(), 43);
    file.write_all(b"\"note\"}\n").unwrap();
    assert_eq!(same(), 44);
    // The file written again: longer with another end, of the same length, and shorter.
    let text = std::fs::read_to_string(&month).unwrap();
    std::fs::write(&month, text.replace("\"n\":40", "\"n\":400")).unwrap();
    assert_eq!(same(), 44);
    assert_eq!(ledger.lines().ok().unwrap()[39]["n"], 400);
    std::fs::write(&month, "{\"kind\":\"fill\"}\n").unwrap();
    assert_eq!(same(), 2);
    // A month taken away, and everything.
    std::fs::remove_file(&month).unwrap();
    assert_eq!(same(), 1);
    // The whole ledger taken away after it was read here is not an empty ledger: it is not read (see `unread`).
    std::fs::remove_dir_all(dir.path().join("ledger")).unwrap();
    assert!(ledger.lines().is_err());
}

/// What is kept has a most: the ledger read least lately is let go of, and a ledger larger
/// than the most alone is read whole each time and lets go of no other.
#[test]
fn the_lines_kept_have_a_most() {
    let dir = tempfile::tempdir().unwrap();
    let line = format!("{}\n", json!({"kind": "note", "text": "x".repeat(1 << 10)}));
    let ledger = |name: &str, lines: usize| {
        let at = dir.path().join(name);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("2026-12.ndjson"), line.repeat(lines)).unwrap();
        Ledger::at(at, "a")
    };
    let mut keep = Keep {
        ledgers: BTreeMap::new(),
        reads: 0,
        known: BTreeSet::new(),
        marks: BTreeMap::new(),
        cut: BTreeSet::new(),
        fresh: BTreeSet::new(),
    };
    let read = |keep: &mut Keep, ledger: &Ledger| {
        keep.read(&ledger.dir, &ledger.months().unwrap()).unwrap()
    };
    let most = usize::try_from(KEPT_BYTES_MOST).unwrap() / line.len();
    let (small, half, other) = (
        ledger("small", 3),
        ledger("half", most / 2),
        ledger("other", most / 2),
    );
    assert_eq!(read(&mut keep, &small).unwrap().len(), 3);
    assert_eq!(read(&mut keep, &half).unwrap().len(), most / 2);
    assert_eq!(keep.ledgers.len(), 2);
    // Too large alone: read, not kept, and the others stay.
    let large = ledger("large", most + 1);
    assert_eq!(read(&mut keep, &large).unwrap().len(), most + 1);
    assert_eq!(keep.ledgers.len(), 2);
    // Too much together: the one read least lately goes.
    assert_eq!(read(&mut keep, &small).unwrap().len(), 3);
    assert_eq!(read(&mut keep, &other).unwrap().len(), most / 2);
    assert!(keep.bytes() <= KEPT_BYTES_MOST);
    let kept: Vec<&PathBuf> = keep.ledgers.keys().collect();
    assert_eq!(kept, [&other.dir, &small.dir]);
    // Too many: no more than the most are kept.
    for n in 0..KEPT_LEDGERS_MOST + 3 {
        assert!(read(&mut keep, &ledger(&format!("n{n}"), 1)).is_some());
    }
    assert_eq!(keep.ledgers.len(), KEPT_LEDGERS_MOST);
}

/// A line cut off while it was written (the file ends without a newline, here inside a
/// character) takes neither the line written after it nor the lines of its month with it:
/// only the cut line is left out, by the lines kept and by reading the files whole alike.
#[test]
fn a_line_cut_off_leaves_out_only_itself() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::new(dir.path(), "a9");
    assert!(
        ledger
            .append(T0, json!({"kind": "plan", "n": 1, "steps": [{"n": 1}]}))
            .is_ok()
    );
    assert_eq!(ledger.lines().ok().unwrap().len(), 1);
    let month = dir
        .path()
        .join("fx/manual/a9")
        .join(format!("{}.ndjson", month_of(T0)));
    let mut bytes = std::fs::read(&month).unwrap();
    let whole = bytes.len();
    bytes.extend_from_slice(br#"{"kind":"step","text":""#);
    bytes.extend_from_slice(&"約".as_bytes()[..2]);
    std::fs::write(&month, &bytes).unwrap();
    assert_eq!(ledger.lines().ok().unwrap().len(), 1);
    assert!(ledger.append(T0, json!({"kind": "step", "n": 2})).is_ok());
    assert!(ledger.append(T0, json!({"kind": "step", "n": 3})).is_ok());
    let numbers = |lines: &[Value]| -> Vec<u64> {
        lines.iter().filter_map(|line| line["n"].as_u64()).collect()
    };
    assert_eq!(numbers(&ledger.lines().ok().unwrap()), [1, 2, 3]);
    assert_eq!(
        numbers(&read_whole(&ledger.months().unwrap()).unwrap().0),
        [1, 2, 3]
    );
    // Nothing written before was taken away, and the cut line was closed once.
    let after = std::fs::read(&month).unwrap();
    assert_eq!(after[..bytes.len()], bytes[..]);
    assert_eq!(after[bytes.len()], b'\n');
    assert!(whole < bytes.len());
    assert_eq!(after.iter().filter(|&&b| b == b'\n').count(), 4);
}

/// What an AI's tool of the screen sends in the second press's place.
fn by_ai(plan: &Value, now: i64) -> Value {
    json!({"plan_id": plan["plan_id"], "by": "webmcp:some-ai.1", "pressed_at": now - 20})
}

#[test]
fn an_ai_sends_nothing_for_an_account_that_does_not_let_ais_send() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.later(400);
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (403, &json!("AI_TRADING_OFF")),
        "{refused}"
    );
    assert!(desk.fake.placed().is_empty());
    assert!(desk.ledger().is_empty());
    // The plan is still the person's to press.
    let (status, pressed) = desk.press(&plan);
    assert_eq!((status, &pressed["state"]), (200, &json!("DONE")));
    // The person's own plan names no sender, in the answer, the list or the ledger.
    assert!(pressed.get("by").is_none());
    assert!(desk.orders()["plans"][0].get("by").is_none());
    assert!(desk.ledger().iter().all(|line| line.get("by").is_none()));
    assert_eq!(desk.held()["limits"]["ai_trading"], false);
}

#[test]
fn an_ai_sends_what_the_press_would_for_an_account_that_lets_ais_send() {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    desk.account.budget = Some("10000".to_owned());
    desk.fake.slip.set(Decimal::new(3, 3));
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.later(400);
    let (status, sent) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(status, 200, "{sent}");
    assert_eq!(
        (&sent["state"], &sent["by"]),
        (&json!("DONE"), &json!("webmcp:some-ai.1"))
    );
    // The same orders as the person's press of the same plan: the order and its stop.
    let placed = desk.fake.placed();
    assert_eq!(placed.len(), 2);
    assert_eq!(placed[0]["quantity"], "100");
    assert_eq!(placed[0]["client_id"], plan["steps"][0]["client_id"]);
    assert_eq!(placed[1]["order_type"]["kind"], "STOP");
    // Who sent it is in the ledger's plan line and in the list.
    let lines = desk.ledger();
    let of_plan: Vec<&Value> = lines.iter().filter(|l| l["kind"] == "plan").collect();
    assert_eq!(of_plan.len(), 1);
    assert_eq!(of_plan[0]["by"], "webmcp:some-ai.1");
    assert_eq!(desk.orders()["plans"][0]["by"], "webmcp:some-ai.1");
    assert_eq!(desk.held()["limits"]["ai_trading"], true);
    // Sent again: the same answer, and nothing more is sent.
    let (status, again) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!((status, &again["state"]), (200, &json!("DONE")));
    assert_eq!(desk.fake.placed().len(), 2);
}

#[test]
fn what_an_ai_may_not_plan_is_refused_as_the_persons_is() {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    desk.account.budget = Some("10000".to_owned());
    // More than an AI may send (the person's own orders have no such limit): planned, and refused at an AI's press.
    let mut intent = buy(Some("20"));
    intent["size"] = json!("101");
    let (status, plan) = desk.arm(intent);
    assert_eq!(status, 200, "{plan}");
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (403, &json!("FX_AI_LIMIT")),
        "{refused}"
    );
    assert!(desk.fake.placed().is_empty());
    // A plan that was never made, or has run out, is not sent.
    let (status, gone) = desk.post(json!({"plan_id": "zz", "by": "webmcp:some-ai"}));
    assert_eq!(
        (status, &gone["error"]["code"]),
        (409, &json!("FX_PLAN_EXPIRED"))
    );
    assert!(desk.fake.placed().is_empty());
}

#[test]
fn a_sender_is_a_name_after_webmcp_and_never_with_the_persons_confirmation() {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    desk.account.budget = Some("10000".to_owned());
    let (_, plan) = desk.arm(buy(Some("20")));
    let long = format!("webmcp:{}", "a".repeat(41));
    for by in [
        json!("some-ai"),
        json!("mcp:some-ai"),
        json!("webmcp:"),
        json!("webmcp:some ai"),
        json!("webmcp:名前"),
        json!(long),
        json!(true),
    ] {
        let (status, refused) = desk.post(json!({"plan_id": plan["plan_id"], "by": by}));
        assert_eq!(
            (status, &refused["error"]["code"]),
            (400, &json!("INVALID_FX_ORDER")),
            "{by}: {refused}"
        );
    }
    let (status, both) = desk.post(json!({"plan_id": plan["plan_id"], "by": "webmcp:some-ai",
        "human_confirmed": true}));
    assert_eq!(
        (status, &both["error"]["code"]),
        (400, &json!("INVALID_FX_ORDER"))
    );
    assert!(desk.fake.placed().is_empty());
    assert!(desk.ledger().is_empty());
}

#[test]
fn the_budget_of_the_account_is_the_most_its_positions_may_need_as_margin() {
    let mut desk = Desk::new();
    // No budget: the person's order is not looked at for one.
    let (status, plan) = desk.arm(buy(Some("20")));
    assert_eq!(status, 200, "{plan}");
    assert!(check(&plan, "margin_limit").is_null());
    // 100 at 150 is worth 15,000, whose margin is one in 25: 600.
    desk.account.budget = Some("1000".to_owned());
    let (status, plan) = desk.arm(buy(Some("20")));
    assert_eq!(status, 200, "{plan}");
    let within = check(&plan, "margin_limit");
    assert_eq!(
        (&within["ok"], &within["limit"]),
        (&json!(true), &json!("1000"))
    );
    assert_eq!(within["effective"], "600");
    // With a position held, the same order needs 1,200: refused, with a stop or without.
    desk.fake.holds("p9", "USD_JPY", "BUY", "100", "150.000");
    let mut add = buy(Some("20"));
    add["action"] = json!("add");
    let (status, refused) = desk.arm(add.clone());
    assert_eq!(status, 409, "{refused}");
    assert_eq!(check(&refused, "margin_limit")["ok"], false);
    assert_eq!(check(&refused, "margin_limit")["effective"], "1200");
    // A larger budget takes it; one that is not a number of yen takes nothing.
    desk.account.budget = Some("1200".to_owned());
    assert_eq!(desk.arm(add.clone()).0, 200);
    desk.account.budget = Some("much".to_owned());
    let (status, refused) = desk.arm(add);
    assert_eq!(
        (status, &check(&refused, "margin_limit")["ok"]),
        (409, &json!(false))
    );
    assert!(desk.fake.placed().is_empty());
}

#[test]
fn an_ai_sends_nothing_for_an_account_with_no_budget() {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.later(400);
    let (status, refused) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(
        (status, &refused["error"]["code"]),
        (403, &json!("AI_BUDGET_REQUIRED")),
        "{refused}"
    );
    assert!(desk.fake.placed().is_empty());
    // The plan is still the person's to press: an account with no budget takes theirs.
    let (status, pressed) = desk.press(&plan);
    assert_eq!((status, &pressed["state"]), (200, &json!("DONE")));
}

// ---------------------------------------------------------------------------------------
// What the person puts in is not rounded: a value off the grid (a tenth of a pip, and the price
// of a tenth of a pip) is refused, and nothing is sent.

/// Whether a check of the name failed in the plan's answer.
fn failed(plan: &Value, name: &str) -> bool {
    plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == name && c["ok"] == false)
}

#[test]
fn a_distance_off_the_tenth_of_a_pip_is_refused_and_nothing_is_sent() {
    let desk = Desk::new();
    let asked = |key: &str, value: &str, mut intent: Value| {
        intent[key] = json!(value);
        intent
    };
    let cases = [
        ("stop_pips", asked("stop_pips", "20.05", buy(None))),
        ("take_pips", asked("take_pips", "30.25", buy(Some("20")))),
        ("bound_pips", asked("bound_pips", "2.01", buy(Some("20")))),
        ("limit_pips", asked("limit_pips", "0.15", ifdoco("0"))),
        ("stop_pips", asked("stop_pips", "10.05", ifdoco("0"))),
        ("take_pips", asked("take_pips", "20.01", ifdoco("0"))),
    ];
    for (key, intent) in cases {
        let (status, plan) = desk.arm(intent);
        assert_eq!(status, 409, "{key}: {plan}");
        assert_eq!(plan["error"]["code"], "FX_ORDER_REFUSED", "{key}: {plan}");
        assert!(failed(&plan, "pip_step"), "{key}: {plan}");
        assert!(
            plan["error"]["message"].as_str().unwrap().contains(key),
            "the message names the field: {plan}"
        );
    }
    // The same asked to be sent at once (a press with no plan shown) sends nothing either.
    let (status, _) = desk.post(buy(Some("20.05")));
    assert_ne!(status, 200);
    assert!(desk.fake.placed().is_empty());
    assert!(desk.ledger().is_empty(), "nothing was written");
    // Whole tenths are taken, as before.
    let (status, plan) = desk.arm(asked("stop_pips", "20.1", buy(None)));
    assert_eq!(status, 200, "{plan}");
}

#[test]
fn a_price_or_a_distance_off_the_grid_is_refused_when_protecting_a_position() {
    let desk = Desk::new();
    desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
    let protect = |extra: Value| {
        let mut intent = json!({"pair": "USD_JPY", "action": "protect", "position": "p9"});
        for (key, value) in extra.as_object().unwrap() {
            intent[key] = value.clone();
        }
        intent
    };
    // A yen pair's price is of three places.
    for (key, value) in [
        ("take_price", "149.5004"),
        ("stop_price", "150.2005"),
        ("stop_pips", "20.05"),
        ("take_pips", "30.01"),
    ] {
        let (status, plan) = desk.arm(protect(json!({key: value})));
        assert_eq!(status, 409, "{key}: {plan}");
        assert_eq!(plan["error"]["code"], "FX_ORDER_REFUSED", "{key}: {plan}");
        let name = if key.ends_with("price") {
            "price_step"
        } else {
            "pip_step"
        };
        assert!(failed(&plan, name), "{key}: {plan}");
        assert!(
            plan["error"]["message"].as_str().unwrap().contains(key),
            "{plan}"
        );
    }
    let (status, plan) = desk.arm(protect(json!({"stop_price": "150.2004"})));
    assert_eq!(status, 409, "{plan}");
    assert_eq!(check(&plan, "price_step")["step"], "0.001");
    assert!(failed(&plan, "price_step"));
    assert!(desk.fake.placed().is_empty());
    // On the grid, the price is as it was put in (not moved).
    let (status, plan) = desk.arm(protect(
        json!({"stop_price": "150.200", "take_price": "149.5"}),
    ));
    assert_eq!(status, 200, "{plan}");
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE");
    assert_eq!(
        desk.fake.placed()[0]["order_type"],
        json!({"kind": "OCO", "stop_price": "150.2", "limit_price": "149.5"})
    );
    // A pair of five places.
    desk.fake.holds("p8", "EUR_USD", "SELL", "100", "1.10000");
    let (status, plan) = desk.arm(
        json!({"pair": "EUR_USD", "action": "protect", "position": "p8", "stop_price": "1.100001"}),
    );
    assert_eq!(status, 409, "{plan}");
    assert_eq!(check(&plan, "price_step")["step"], "0.00001");
}

#[test]
fn what_is_made_from_the_distances_is_fitted_toward_the_entry_price_and_never_to_the_nearer() {
    let desk = Desk::new();
    // The rate is finer than the grid of a yen pair (three places): a buy's bound is 2 pips over the ask, the most it
    // pays, fitted down (150.0246 -> 150.024, not 150.025); a sell's is fitted up.
    desk.fake
        .rate("USD_JPY", "149.9994", "150.0046", desk.fake.now.get());
    let (status, plan) = desk.arm(buy(None));
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["steps"][0]["bound"], "150.024");
    let mut sell = buy(None);
    sell["side"] = json!("SELL");
    let (status, plan) = desk.arm(sell);
    assert_eq!(status, 200, "{plan}");
    // 149.9994 - 0.02 = 149.9794 -> 149.98, not 149.979.
    assert_eq!(plan["steps"][0]["bound"], "149.98");
    // A position whose average price is finer than the grid: the stop and the take, by pips from it, go toward it.
    desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.0004");
    desk.fake.holds("p2", "USD_JPY", "SELL", "100", "150.0004");
    let protect = |id: &str| {
        desk.arm(
            json!({"pair": "USD_JPY", "action": "protect", "position": id,
            "stop_pips": "20", "take_pips": "30"}),
        )
    };
    // A buy: the stop 149.8004 -> 149.801 (toward 150.0004), the take 150.3004 -> 150.300 (toward it).
    let (status, plan) = protect("p1");
    assert_eq!(status, 200, "{plan}");
    let step = plan["steps"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(step["stop_price"], "149.801", "{plan}");
    assert_eq!(step["take_price"], "150.3", "{plan}");
    // A sell: the stop 150.2004 -> 150.2, the take 149.7004 -> 149.701.
    let (status, plan) = protect("p2");
    assert_eq!(status, 200, "{plan}");
    let step = plan["steps"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(step["stop_price"], "150.2", "{plan}");
    assert_eq!(step["take_price"], "149.701", "{plan}");
    assert!(desk.fake.placed().is_empty());
}

// ---------------------------------------------------------------------------------------
// What the answer of a call that writes comes to: only a plain refusal is "not taken".

/// An error of the provider as it comes on the wire.
fn wire_error(code: &str, retryable: bool) -> Result<Value, qrp_provider::session::CallError> {
    Err(qrp_provider::session::CallError::Provider(
        qrp_provider::ProviderError {
            code: code.to_owned(),
            message: "x".to_owned(),
            retryable,
            needs_human: false,
            detail: None,
        },
    ))
}

#[test]
fn a_call_that_writes_is_not_taken_as_refused_unless_the_provider_plainly_says_so() {
    let params = json!({"client_id": "c1"});
    let place = |wire| read_call("orders.place", &params, wire);
    // Plainly not taken: refused.
    for code in [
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
    ] {
        assert_eq!(
            place(wire_error(code, false)),
            Called::Refused(code.to_owned()),
            "{code}"
        );
        // The same code said to be one to try again is not plain: nothing is assumed.
        assert_eq!(
            place(wire_error(code, true)),
            Called::Unknown(code.to_owned()),
            "{code} retryable"
        );
    }
    // Never handed over: later.
    for code in ["CONNECT", "NOT_READY", "SESSION_BUSY", "RATE_LIMITED"] {
        assert_eq!(
            place(wire_error(code, true)),
            Called::Later(code.to_owned()),
            "{code}"
        );
        assert_eq!(
            place(wire_error(code, false)),
            Called::Unknown(code.to_owned()),
            "{code} not retryable"
        );
    }
    // The rest may have been taken: unknown.
    for (code, retryable) in [
        ("TIMEOUT", true),
        ("TIMEOUT", false),
        ("INTERNAL", false),
        ("INTERNAL", true),
        ("SOMETHING_NEW", false),
        ("SOMETHING_NEW", true),
        ("BROKER_5003", true),
    ] {
        assert_eq!(
            place(wire_error(code, retryable)),
            Called::Unknown(code.to_owned()),
            "{code}"
        );
    }
    assert_eq!(
        place(Err(qrp_provider::session::CallError::Timeout)),
        Called::Unknown("TIMEOUT".to_owned())
    );
    assert_eq!(
        place(Err(qrp_provider::session::CallError::Closed(
            "eof".to_owned()
        ))),
        Called::Unknown("CONNECTION_CLOSED".to_owned())
    );
    // Cancel and amend are read the same way; what only reads keeps the plain reading.
    assert_eq!(
        read_call("orders.cancel", &params, wire_error("INTERNAL", false)),
        Called::Unknown("INTERNAL".to_owned())
    );
    assert_eq!(
        read_call("orders.amend", &params, wire_error("SOMETHING_NEW", true)),
        Called::Unknown("SOMETHING_NEW".to_owned())
    );
    assert_eq!(
        read_call("orders.list", &params, wire_error("INTERNAL", false)),
        Called::Refused("INTERNAL".to_owned())
    );
    assert_eq!(
        read_call("orders.list", &params, wire_error("SOMETHING_NEW", true)),
        Called::Later("SOMETHING_NEW".to_owned())
    );
}

#[test]
fn an_answer_to_a_place_that_is_not_the_record_of_the_order_is_unknown() {
    let params = json!({"client_id": "c1"});
    let place = |answer: Value| read_call("orders.place", &params, Ok(answer));
    let bad = Called::Unknown("BAD_ANSWER".to_owned());
    assert!(place(json!({"client_id": "c1", "state": "PENDING", "filled_quantity": "0"})).is_ok());
    assert!(
        place(json!({"client_id": "c1", "state": "PENDING"})).is_ok(),
        "no number: read by the record"
    );
    assert_eq!(place(json!({"client_id": "c1"})), bad, "no state");
    assert_eq!(place(json!({"state": "FILLED"})), bad, "no name");
    assert_eq!(
        place(json!({"client_id": "other", "state": "FILLED"})),
        bad,
        "another order's"
    );
    assert_eq!(
        place(json!({"client_id": "c1", "state": 3})),
        bad,
        "state is not text"
    );
    assert_eq!(place(json!({})), bad);
    assert_eq!(place(json!(null)), bad);
    assert_eq!(place(json!("ok")), bad);
    assert_eq!(place(json!([])), bad);
}

impl Called {
    fn is_ok(&self) -> bool {
        matches!(self, Called::Ok(_))
    }
}

#[test]
fn a_filled_quantity_that_is_missing_or_not_a_number_is_not_read_as_nothing_filled() {
    let record = |state: &str, filled: Value| {
        let mut r = json!({"client_id": "c1", "state": state});
        if !filled.is_null() {
            r["filled_quantity"] = filled;
        }
        r
    };
    // A number: as the provider wrote it.
    let read = of_record(&record("FILLED", json!("100")));
    assert_eq!(
        (&read["state"], &read["filled"]),
        (&json!("FILLED"), &json!("100"))
    );
    let read = of_record(&record("CANCELLED", json!("0")));
    assert_eq!(
        (&read["state"], &read["filled"]),
        (&json!("CANCELLED"), &json!("0"))
    );
    let read = of_record(&record("CANCELLED", json!(40)));
    assert_eq!(
        (&read["state"], &read["filled"]),
        (&json!("CANCELLED"), &json!("40"))
    );
    // Not a number: what the state says of the fill is not known, and no number is made up.
    for given in [
        Value::Null,
        json!(""),
        json!("  "),
        json!("many"),
        json!("-1"),
        json!(true),
        json!([]),
    ] {
        for state in ["FILLED", "PARTIALLY_FILLED", "CANCELLED", "EXPIRED"] {
            let read = of_record(&record(state, given.clone()));
            assert_eq!(read["state"], "UNKNOWN", "{state} {given}");
            assert_eq!(
                read["reason"], "FILLED_QUANTITY_UNREADABLE",
                "{state} {given}"
            );
            assert!(
                read.get("filled").is_none_or(Value::is_null),
                "{state} {given}: {read}"
            );
        }
        // Nothing is said of a fill by a pending or a refused order: its state stays.
        for state in ["PENDING", "REJECTED"] {
            let read = of_record(&record(state, given.clone()));
            assert_eq!(read["state"], state, "{state} {given}");
            assert!(
                read.get("filled").is_none_or(Value::is_null),
                "{state} {given}: {read}"
            );
        }
    }
    // The provider says that it could not read the number: the same, whatever it wrote.
    let mut flagged = record("CANCELLED", json!("0"));
    flagged["x-filled_quantity_unknown"] = json!(true);
    assert_eq!(of_record(&flagged)["state"], "UNKNOWN");
}

// ---------------------------------------------------------------------------------------
// The cancel of a resting order before a close: what its answer says is what it is, and what it does not say is
// not read as "not cancelled".

/// A position with its stop resting, and the plan that closes all of it (a cancel, then the market order).
fn closing_all(desk: &Desk) -> Value {
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
    assert_eq!(status, 200, "{plan}");
    plan
}

fn calls_of(desk: &Desk, method: &str) -> usize {
    desk.fake
        .calls
        .borrow()
        .iter()
        .filter(|(m, _)| m == method)
        .count()
}

fn closes_placed(desk: &Desk) -> usize {
    desk.fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "CLOSE" && o["order_type"]["kind"] == "MARKET")
        .count()
}

/// The answer is the record of the stop, cancelled: the close goes at once, whether the list can be read or not and
/// whatever it shows (a cancelled order may be gone from it), with one cancel and no look-up.
#[test]
fn a_cancel_answered_as_cancelled_is_not_waited_on_the_list() {
    for list_fails in [false, true] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        for order in desk.fake.orders.borrow_mut().iter_mut() {
            order["x-hidden"] = json!(true);
        }
        desk.fake.list_fails.set(list_fails);
        let lists = calls_of(&desk, "orders.list");
        let (_, pressed) = desk.press(&plan);
        assert_eq!(
            pressed["state"], "DONE",
            "list_fails={list_fails}: {pressed}"
        );
        assert_eq!(calls_of(&desk, "orders.cancel"), 1);
        assert_eq!(
            calls_of(&desk, "orders.list"),
            lists,
            "the list is not asked"
        );
        assert_eq!(closes_placed(&desk), 1);
    }
}

/// An order of legs (IFD・IFDOCO) is not read as gone from the answer alone: the list is read.
#[test]
fn a_cancel_answer_of_an_order_with_legs_is_checked_on_the_list() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let id = plan["steps"][0]["cancel"].clone();
    let answer = json!({"client_id": id, "state": "CANCELLED", "filled_quantity": "100",
        "x-legs": [{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "CANCELED"}]});
    *desk.fake.cancel_as.borrow_mut() = Some((false, Ok(answer)));
    // The list still shows the stop resting (the answer was wrong, or early): the close does not go.
    let (_, pressed) = desk.press(&plan);
    assert_ne!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(closes_placed(&desk), 0);
    assert!(calls_of(&desk, "orders.list") >= 1);
}

/// A clear refusal (nothing to cancel there): the list is read at once, and the stop that is found gone is not an
/// error; one that still rests stops the close.
#[test]
fn a_refused_cancel_reads_the_list_once_and_never_cancels_twice() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        order["state"] = json!("EXPIRED");
    }
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(calls_of(&desk, "orders.cancel"), 1);
    assert_eq!(closes_placed(&desk), 1);
}

/// The answer is lost and the list cannot be read: it is not known whether the stop was cancelled. That is said as
/// such (not as "not cancelled"), the close is not sent, and the cancel is not asked again.
#[test]
fn a_cancel_whose_result_cannot_be_read_is_said_to_be_unconfirmed_not_as_not_done() {
    for answer in [
        Err(qrp_provider::session::CallError::Timeout),
        wire_error("INTERNAL", false),
        Ok(json!({"unexpected": true})),
    ] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        *desk.fake.cancel_as.borrow_mut() = Some((true, answer));
        desk.fake.list_fails.set(true);
        let (_, pressed) = desk.press(&plan);
        for _ in 0..4 {
            desk.later(5_000);
            desk.tick();
        }
        let seen = desk.orders();
        let ours = seen["plans"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["plan_id"] == pressed["plan_id"])
            .unwrap();
        let stopped = &ours["stopped"];
        assert_eq!(stopped["code"], "CANCEL_UNCONFIRMED", "{pressed} {seen}");
        let message = stopped["message"].as_str().unwrap();
        assert!(message.contains("確かめられません"), "{message}");
        assert!(!message.contains("取り消せませんでした"), "{message}");
        assert_eq!(closes_placed(&desk), 0);
        assert_eq!(calls_of(&desk, "orders.cancel"), 1, "never asked again");
    }
}

/// The cancel went through at the broker, its answer was lost, and the list can be read: the stop is found gone and
/// the close goes.
#[test]
fn a_cancel_whose_answer_was_lost_is_found_cancelled_on_the_list() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    *desk.fake.cancel_as.borrow_mut() =
        Some((true, Err(qrp_provider::session::CallError::Timeout)));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(calls_of(&desk, "orders.cancel"), 1);
    assert_eq!(closes_placed(&desk), 1);
}

/// The stop was cancelled and nothing says how much of it was filled (IBKR's record of a row it could not find): not
/// "nothing filled". The close is not sent, and the person is told.
#[test]
fn a_cancelled_stop_with_no_filled_quantity_stops_what_follows() {
    for flagged in [false, true] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        let id = plan["steps"][0]["cancel"].clone();
        let mut answer = json!({"client_id": id, "state": "CANCELLED"});
        if flagged {
            answer["x-filled_quantity_unknown"] = json!(true);
            answer["filled_quantity"] = json!("0");
        }
        *desk.fake.cancel_as.borrow_mut() = Some((true, Ok(answer)));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{pressed}");
        assert_eq!(
            pressed["stopped"]["code"], "CANCEL_FILLED_UNKNOWN",
            "{pressed}"
        );
        assert_eq!(closes_placed(&desk), 0);
        assert_eq!(calls_of(&desk, "orders.cancel"), 1);
    }
}

/// The same, found on the list (the cancel's answer was lost).
#[test]
fn a_cancelled_stop_found_on_the_list_with_no_filled_quantity_stops_what_follows() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    *desk.fake.cancel_as.borrow_mut() =
        Some((true, Err(qrp_provider::session::CallError::Timeout)));
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        order.as_object_mut().unwrap().remove("filled_quantity");
    }
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    assert_eq!(
        pressed["stopped"]["code"], "CANCEL_FILLED_UNKNOWN",
        "{pressed}"
    );
    assert_eq!(closes_placed(&desk), 0);
}

// ---------------------------------------------------------------------------------------
// What a stop of a plan says of the stop and the take-profit it did not put.

/// A new market order whose fill quantity is not read: the plan waits, and is stopped when it has waited as long as it
/// may. It says that no stop was put (it was to be put on the fill).
#[test]
fn a_new_order_whose_filled_quantity_is_not_read_says_that_no_stop_was_put() {
    let desk = Desk::new();
    desk.fake.strip_filled.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "RUNNING", "{pressed}");
    for _ in 0..6 {
        desk.later(30_000);
        desk.tick();
    }
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert_eq!(ours["state"], "STOPPED", "{ours}");
    let message = ours["stopped"]["message"].as_str().unwrap();
    assert!(
        message
            .contains("損切り・利確は置いていません。建玉ができていれば、損切りのない状態です。"),
        "{message}"
    );
    assert!(
        desk.fake
            .placed()
            .iter()
            .all(|o| o["order_type"]["kind"] != "STOP"),
        "no stop was put"
    );
}

/// A close that took the stop off and then has no known result: the person is told that what was taken off was not
/// put again. A stop that was not taken off (the cancel was not done) is not said to have been.
#[test]
fn a_close_with_no_known_result_says_that_the_stop_taken_off_was_not_put_again() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    desk.fake.hide_record.set(true);
    let (_, pressed) = desk.press(&plan);
    for _ in 0..4 {
        desk.later(30_000);
        desk.tick();
    }
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert_eq!(ours["stopped"]["code"], "ORDER_UNKNOWN", "{ours}");
    let message = ours["stopped"]["message"].as_str().unwrap();
    assert!(
        message.contains(
            "外した損切り・利確は付け直していません。建玉が残っていれば、損切りのない状態です。"
        ),
        "{message}"
    );
    // Nothing taken off, nothing to say: the cancel was not done (the stop was filled meanwhile).
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["state"] == "PENDING" {
            order["state"] = json!("FILLED");
        }
    }
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["stopped"]["code"], "CANCEL_NOT_DONE", "{pressed}");
    assert!(
        !pressed["stopped"]["message"]
            .as_str()
            .unwrap()
            .contains("付け直していません")
    );
}

// ---------------------------------------------------------------------------------------
// A close after a cancel: what is said when it does not finish, and what is done when the cancelled order had been
// partly filled.

/// The stop that was taken off for a close is not put again when the close is not known or refused: the stop of the
/// position is gone, which the person is told, unless another stop still rests on it.
#[test]
fn a_whole_close_that_does_not_finish_says_that_the_stop_taken_off_is_not_put_again() {
    // Not known (its record does not show): stopped as unknown.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.hide_record.set(true);
    let (_, pressed) = desk.press(&plan);
    for _ in 0..4 {
        desk.later(30_000);
        desk.tick();
    }
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert_eq!(ours["stopped"]["code"], "ORDER_UNKNOWN", "{ours}");
    let message = ours["stopped"]["message"].as_str().unwrap();
    assert!(
        message.contains("外した損切り・利確は付け直していません"),
        "{message}"
    );
    // Not known: nothing is put again for it (it may have been filled).
    assert!(put_backs(&desk).is_empty());
    // Refused by the company (answered, the close is known not to have been done): the stop is put again, once, and the
    // plan is not "stopped" (no message of its own). The words are in `notice`, on the answer to the press and on the
    // day's orders.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    assert!(pressed["stopped"].is_null(), "{pressed}");
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let words = "外した損切り・利確を付け直しました";
    assert!(
        pressed["notice"].as_str().unwrap().contains(words),
        "{pressed}"
    );
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert!(ours["notice"].as_str().unwrap().contains(words), "{ours}");
    // Pressed again: the same answer.
    let (_, again) = desk.press(&plan);
    assert!(again["notice"].as_str().unwrap().contains(words), "{again}");
    assert_eq!(put_backs(&desk).len(), 1);
}

/// A close that is refused while another stop still rests on the position says nothing of a stop; a close that is
/// done has no notice.
#[test]
fn a_refused_close_with_another_stop_resting_and_a_done_close_have_no_notice() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let (status, other) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p0",
        "stop_pips": "30"}),
    );
    assert_eq!(status, 200, "{other}");
    let (_, put) = desk.press(&other);
    assert_eq!(put["state"], "DONE", "{put}");
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    assert!(pressed["notice"].is_null(), "{pressed}");
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let (_, done) = desk.press(&plan);
    assert_eq!(done["state"], "DONE", "{done}");
    assert!(done["notice"].is_null(), "{done}");
}

/// Another stop that still rests on the position (put after the plan was made, so not taken off by it) is not
/// "no stop": the words are not said.
#[test]
fn another_stop_that_rests_is_not_called_no_stop() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    // A stop put on the position after the close was made: the close's plan does not take it off.
    let (status, other) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p0",
        "stop_pips": "30"}),
    );
    assert_eq!(status, 200, "{other}");
    let (_, put) = desk.press(&other);
    assert_eq!(put["state"], "DONE", "{put}");
    desk.fake.hide_record.set(true);
    let (_, pressed) = desk.press(&plan);
    for _ in 0..4 {
        desk.later(30_000);
        desk.tick();
    }
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert_eq!(ours["stopped"]["code"], "ORDER_UNKNOWN", "{ours}");
    let message = ours["stopped"]["message"].as_str().unwrap();
    assert!(!message.contains("付け直していません"), "{message}");
}

/// The stop that was cancelled had been partly filled: the close is not sent at the size pressed for, nothing is cut
/// down, and the person is told (with the words about the stop).
#[test]
fn a_cancelled_order_that_was_partly_filled_stops_the_close_before_it_is_sent() {
    for lost_answer in [false, true] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        let stop_id = plan["steps"][0]["cancel"].clone();
        for order in desk.fake.orders.borrow_mut().iter_mut() {
            if order["client_id"] == stop_id {
                order["filled_quantity"] = json!("30");
            }
        }
        if lost_answer {
            *desk.fake.cancel_as.borrow_mut() =
                Some((true, Err(qrp_provider::session::CallError::Timeout)));
        }
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "lost={lost_answer}: {pressed}");
        assert_eq!(
            pressed["stopped"]["code"], "CANCEL_PART_FILLED",
            "{pressed}"
        );
        let message = pressed["stopped"]["message"].as_str().unwrap();
        assert!(
            message.contains("一部約定していたので、決済は送っていません"),
            "{message}"
        );
        assert!(message.contains("もう一度押してください"), "{message}");
        assert!(
            message.contains("外した損切り・利確は付け直していません"),
            "{message}"
        );
        assert_eq!(
            closes_placed(&desk),
            0,
            "nothing was sent at the size pressed for"
        );
        assert_eq!(calls_of(&desk, "orders.cancel"), 1);
    }
}

/// A cancel of an order that was not filled is as before: the close goes.
#[test]
fn a_cancelled_order_that_was_not_filled_lets_the_close_go() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(closes_placed(&desk), 1);
}

/// A cancel with nothing after it is done as it was, whether or not the order had been partly filled: the close that
/// is stopped for a part fill is the one that follows a cancel.
#[test]
fn a_cancel_with_no_step_after_it_is_done_though_the_order_was_partly_filled() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, held) = (0, desk.held());
    let stop = held["positions"][0]["protect"]["client_ids"][0].clone();
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == stop {
            order["filled_quantity"] = json!("30");
        }
    }
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [stop]}));
    assert_eq!(status, 200, "{plan}");
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert!(pressed["stopped"].is_null(), "{pressed}");
}

/// The words about the stop are said for a close that is not done, and not for one that is (a stop put after it
/// that is not known has its own words).
#[test]
fn the_words_about_the_stop_not_put_again_follow_the_close_and_the_stop_after_it() {
    let step = |kind: &str, state: &str, extra: Value| {
        let mut s = json!({"kind": kind, "state": state, "position": "p0"});
        for (k, v) in extra.as_object().unwrap() {
            s[k] = v.clone();
        }
        s
    };
    let plan = |close: &str, stop: &str| PlanState {
        plan: json!({"plan_id": "x", "action": "close"}),
        steps: vec![
            step("CANCEL", "CANCELLED", json!({"cancel": "s0"})),
            step("MARKET", close, json!({"position_effect": "CLOSE"})),
            step(
                "STOP",
                stop,
                json!({"position_effect": "CLOSE", "when": "AFTER"}),
            ),
        ],
        stopped: None,
    };
    // The close is not done, the stop after it is not sent: said.
    let plans = [plan("UNKNOWN", "PLANNED")];
    assert!(protect_not_put(Some(&plans), &plans[0]).is_some());
    // The close is done, the stop after it was sent and is not known: not said (it may rest).
    let plans = [plan("FILLED", "UNKNOWN")];
    assert!(protect_not_put(Some(&plans), &plans[0]).is_none());
    // The close is done and the stop is still to be put: said.
    let plans = [plan("FILLED", "PLANNED")];
    assert!(protect_not_put(Some(&plans), &plans[0]).is_some());
}

/// A half close that is refused: the stop for the rest (the position holds more than that) is not sent, and the stop that was taken off
/// is put back as it was.
#[test]
fn a_refused_half_close_puts_the_stop_that_was_taken_off_back_at_its_own_size() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    assert_eq!(status, 200, "{plan}");
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    // The stop after it is for the rest (50), which the position does not hold (nothing was closed): it is not sent at 50 or at 100
    // made up here, and the stop that was taken off is put back as it was (100), by its own plan.
    assert_eq!(pressed["steps"][2]["state"], "SKIPPED", "{pressed}");
    assert_eq!(pressed["steps"][2]["reason"], "CLOSE_NOT_DONE", "{pressed}");
    let last = closes(&desk)
        .into_iter()
        .rfind(|o| o["order_type"]["kind"] == "STOP")
        .expect("a stop was put");
    assert_eq!(last["close"]["positions"][0]["quantity"], "100", "{last}");
    assert!(
        pressed["notice"]
            .as_str()
            .unwrap()
            .contains("付け直しました"),
        "{pressed}"
    );
}

/// A close that filled in part while the list of positions is behind (it still shows the position as it was before the close): the stop
/// for the rest is waited for, not refused at once; when the list catches up it is put for the rest the person was shown, and when it
/// does not the plan stops at its two minutes and says the sizes.
/// A whole close the broker refused after a part of the position was closed, with the stop that was taken off still resting at the
/// broker (its cancel was answered as done): no stop is put again, and the words say that the old one remains (for more than what is
/// left), not that the position has none. With no old stop resting, the words say the position has none.
#[test]
fn a_part_closed_position_says_whether_the_stop_taken_off_still_rests() {
    for keeps in [true, false] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        desk.fake.cancel_keeps.set(keeps);
        desk.fake.refuse_markets.set(1);
        let mut left = desk.fake.positions.borrow().clone();
        left[0]["quantity"] = json!("40");
        *desk.fake.stale_positions.borrow_mut() = Some(left);
        let (_, pressed) = desk.press(&plan);
        let put = fold(&desk.ledger())
            .0
            .into_iter()
            .find(|p| p.plan["at_send"]["why"] == "CLOSE_REFUSED");
        let stopped = match &put {
            Some(put) => put.stopped.clone(),
            None => Some(pressed["stopped"].clone()),
        }
        .expect("stopped");
        assert_eq!(stopped["code"], "CLOSE_REFUSED_PART_CLOSED", "{stopped}");
        let message = stopped["message"].as_str().unwrap();
        assert!(message.contains("付け直していません"), "{message}");
        assert_eq!(
            message.contains("前の損切り・利確が残っている見込み"),
            keeps,
            "{message}"
        );
        assert_eq!(
            message.contains("損切りは付いていない見込みです"),
            !keeps,
            "{message}"
        );
    }
}

/// (Manual) The stop put on what is left after a part of the position was closed is refused, or answered as cancelled or expired, as it
/// is put: the plan stops with `PROTECT_NOT_ATTACHED` and says it; nothing is put in its place. One that the broker took and ended
/// later is not told (known, for a later round): the plan is done.
#[test]
fn the_stop_put_for_what_is_left_after_a_part_close_that_is_refused_or_ended_as_put_stops_and_says_so()
 {
    let placed_stops = |desk: &Desk| {
        desk.fake
            .placed()
            .iter()
            .filter(|o| o["order_type"]["kind"] == "STOP")
            .count()
    };
    for (refuse, ends_as) in [
        (1, None),
        (0, Some("REJECTED")),
        (0, Some("CANCELLED")),
        (0, Some("EXPIRED")),
    ] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) =
            desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
        let before = placed_stops(&desk);
        desk.fake.refuse_guards.set(refuse);
        *desk.fake.guard_ends_as.borrow_mut() = ends_as.map(str::to_owned);
        let (_, pressed) = desk.press(&plan);
        let what = format!("refuse {refuse}, ends as {ends_as:?}: {pressed}");
        assert_eq!(pressed["state"], "STOPPED", "{what}");
        assert_eq!(pressed["stopped"]["code"], "PROTECT_NOT_ATTACHED", "{what}");
        assert!(
            pressed["stopped"]["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty()),
            "{what}"
        );
        for _ in 0..3 {
            desk.later(3_000);
            desk.tick();
        }
        assert!(placed_stops(&desk) <= before + 1, "{what}: no second stop");
    }
    // Taken by the broker (resting), and ended there afterwards: the plan is done and nothing is said (not told yet).
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["order_type"]["kind"] == "STOP" {
            order["state"] = json!("CANCELLED");
        }
    }
    desk.later(3_000);
    desk.tick();
    let last = fold(&desk.ledger()).0.pop().unwrap();
    assert_eq!(last.state(), "DONE");
    assert!(last.stopped.is_none());
}

/// A close of part of a position, whose stop (taken off first) the broker answered as cancelled and still rests: the stop for what is
/// left is not put beside it (two stops would close more than the position holds). It is waited for, with the broker read at each look;
/// put, at the size of what is left, once the old one is gone; and when it is still there at the end of the plan's two minutes nothing
/// is put and the plan says the old stop remains. A close with nothing left resting puts its stop in the answer to the press, as before.
#[test]
fn the_stop_for_what_is_left_after_a_part_close_waits_for_the_old_stop_that_still_rests() {
    let stops = |desk: &Desk| {
        desk.fake
            .placed()
            .iter()
            .filter(|o| o["order_type"]["kind"] == "STOP")
            .count()
    };
    for (keeps, gone) in [(false, false), (true, true), (true, false)] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) =
            desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
        let before = stops(&desk);
        desk.fake.cancel_keeps.set(keeps);
        let (_, pressed) = desk.press(&plan);
        if !keeps {
            assert_eq!(pressed["state"], "DONE", "{pressed}");
            assert_eq!(stops(&desk), before + 1, "put in the answer to the press");
            continue;
        }
        assert_eq!(pressed["state"], "RUNNING", "{pressed}");
        assert_eq!(stops(&desk), before, "the old stop rests: none is put");
        for _ in 0..3 {
            desk.later(3_000);
            desk.tick();
        }
        assert_eq!(stops(&desk), before, "waited for");
        if gone {
            for order in desk.fake.orders.borrow_mut().iter_mut() {
                if order["order_type"]["kind"] == "STOP" {
                    order["state"] = json!("CANCELLED");
                }
            }
            desk.later(3_000);
            desk.tick();
            assert_eq!(stops(&desk), before + 1, "put once the old one is gone");
            let put = desk
                .fake
                .placed()
                .into_iter()
                .rfind(|o| o["order_type"]["kind"] == "STOP")
                .unwrap();
            assert_eq!(put["close"]["positions"][0]["quantity"], "50");
            assert_eq!(fold(&desk.ledger()).0.pop().unwrap().state(), "DONE");
        } else {
            desk.later(PLAN_MOST_MS);
            desk.tick();
            assert_eq!(stops(&desk), before, "never put beside the one that rests");
            let stopped = fold(&desk.ledger())
                .0
                .pop()
                .unwrap()
                .stopped
                .expect("stopped");
            assert_eq!(stopped["code"], "CLOSE_DONE_GUARD_REMAINS", "{stopped}");
            assert!(
                stopped["message"]
                    .as_str()
                    .unwrap()
                    .contains("前の損切り・利確が残っている見込み")
            );
        }
    }
}

#[test]
fn a_list_of_positions_behind_after_a_part_close_is_waited_for() {
    for catches_up in [true, false] {
        let desk = ai_desk();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) =
            desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
        let before = desk.fake.positions.borrow().clone();
        *desk.fake.stale_positions.borrow_mut() = Some(before);
        desk.fake
            .stale_for
            .set(Some(if catches_up { 2 } else { 1_000 }));
        let stops = |desk: &Desk| {
            closes(desk)
                .into_iter()
                .filter(|o| o["order_type"]["kind"] == "STOP")
                .count()
        };
        let base = stops(&desk);
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "RUNNING", "{pressed}");
        assert_eq!(
            pressed["steps"][2]["reason"], "FILLS_UNCONFIRMED",
            "{pressed}"
        );
        assert_eq!(stops(&desk), base, "waited for");
        desk.later(3_000);
        desk.tick();
        desk.later(3_000);
        desk.tick();
        if catches_up {
            assert_eq!(stops(&desk), base + 1, "put once the list is right");
            let put = closes(&desk)
                .into_iter()
                .rfind(|o| o["order_type"]["kind"] == "STOP")
                .unwrap();
            assert_eq!(put["close"]["positions"][0]["quantity"], "50");
        } else {
            assert_eq!(stops(&desk), base);
            desk.later(PLAN_MOST_MS);
            desk.tick();
            let stopped = fold(&desk.ledger())
                .0
                .pop()
                .unwrap()
                .stopped
                .expect("stopped");
            assert_eq!(stopped["code"], "PROTECT_SIZE_CHANGED", "{stopped}");
            assert_eq!(stops(&desk), base);
        }
    }
}

/// A close that went through in part (the position holds another quantity than the rest the plan said), or a position that changed
/// before the stop for the rest was sent: no stop of another size goes on, the plan stops and says the sizes.
#[test]
fn a_stop_for_the_rest_is_not_sent_when_the_position_holds_another_quantity() {
    let desk = ai_desk();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "50"}));
    assert_eq!(status, 200, "{plan}");
    let before = closes(&desk).len();
    // The position changes between the press and the look at it (30 of it was closed elsewhere).
    desk.fake.positions.borrow_mut()[0]["quantity"] = json!("70");
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    assert_eq!(
        pressed["stopped"]["code"], "PROTECT_SIZE_CHANGED",
        "{pressed}"
    );
    assert_eq!(pressed["steps"][2]["state"], "SKIPPED", "{pressed}");
    assert_eq!(pressed["steps"][2]["reason"], "SIZE_CHANGED", "{pressed}");
    // The old stop is gone: the position is said to have none.
    let message = pressed["stopped"]["message"].as_str().unwrap();
    assert!(
        message.contains("建玉に損切りが付いていません"),
        "{message}"
    );
    assert!(!message.contains("残っている見込み"), "{message}");
    assert_eq!(pressed["stopped"]["words_values"]["old_rests"], false);
    // Only the close (the stop taken off and the close: no new stop).
    let stops_after = closes(&desk)
        .into_iter()
        .skip(before)
        .filter(|o| o["order_type"]["kind"] == "STOP")
        .count();
    assert_eq!(stops_after, 0);
    assert_eq!(ai_sends(&desk, "open").0, 409);
}

/// The words for a size that changed: when the stop that was taken off is thought to still rest at the broker (its cancel was answered as
/// done, or the orders could not be read), they say that the old stop is thought to rest and that its size may not fit what is left,
/// and do not say that the position has none (a person who believed it would put a second stop on). (Where the close was done in whole
/// and the old stop rests, the plan stops earlier with `CLOSE_DONE_GUARD_REMAINS`; these words are for a close filled in part.)
#[test]
fn the_words_for_a_size_that_changed_say_when_the_old_stop_is_thought_to_rest() {
    let (planned, left) = (Decimal::from(50), Some(Decimal::from(70)));
    let words_of = |left: Option<Decimal>, rests: Option<bool>| {
        let state = super::size_changed_state(left, rests);
        (state, super::size_changed_words(planned, left, state))
    };
    let rests = "前の損切り・利確が残っている見込み";
    let none = "建玉に損切りが付いていません";
    let unknown = "建玉に損切りが付いているかは分かりません";
    for (left, read, state, says) in [
        (left, Some(true), Some(true), rests),
        (left, Some(false), Some(false), none),
        // The orders or the position could not be read: not said either way.
        (left, None, None, unknown),
        // The quantity left could not be read and nothing is known to rest: not said that there is no stop.
        (None, Some(false), None, unknown),
        (None, None, None, unknown),
        // Something rests: said, whether or not the quantity left was read.
        (None, Some(true), Some(true), rests),
    ] {
        let (got, message) = words_of(left, read);
        assert_eq!(got, state, "{message}");
        for phrase in [rests, none, unknown] {
            assert_eq!(message.contains(phrase), phrase == says, "{message}");
        }
    }
    let (_, message) = words_of(left, Some(false));
    assert!(
        message.contains("（50）") && message.contains("（70）"),
        "{message}"
    );
    assert!(
        words_of(None, None)
            .1
            .contains("読めませんでした）、損切り")
    );
}

// ---------------------------------------------------------------------------------------
// The words about the stop not put again are not kept once the position is closed, and are kept while it may be left.

fn refused_whole_close(desk: &Desk) -> Value {
    let plan = closing_all(desk);
    desk.fake.refuse_markets.set(1);
    // The stop put again is refused too: what the notice says then is what these tests follow.
    desk.fake.refuse_guards.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    assert!(pressed["notice"].is_string(), "{pressed}");
    pressed
}

fn notice_of(desk: &Desk, plan_id: &Value) -> Value {
    let seen = desk.orders();
    seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == *plan_id)
        .unwrap()["notice"]
        .clone()
}

fn close_plan(desk: &Desk, size: &str) -> Value {
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": size}));
    assert_eq!(status, 200, "{plan}");
    plan
}

/// Pressed again and the whole close went through: the earlier plan's words are gone.
#[test]
fn the_notice_goes_when_a_later_plan_closes_the_whole_position() {
    let desk = Desk::new();
    let refused = refused_whole_close(&desk);
    desk.later(1_000);
    let again = close_plan(&desk, "100");
    let (_, done) = desk.press(&again);
    assert_eq!(done["state"], "DONE", "{done}");
    assert_eq!(done["steps"][0]["state"], "FILLED", "{done}");
    assert!(notice_of(&desk, &refused["plan_id"]).is_null());
}

/// A stop put again that is reached later closes the position: the words that went while it rested do not come back.
#[test]
fn the_notice_does_not_come_back_when_a_stop_put_later_is_reached() {
    let desk = Desk::new();
    let refused = refused_whole_close(&desk);
    desk.later(1_000);
    let (status, put) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p0",
        "stop_pips": "30"}),
    );
    assert_eq!(status, 200, "{put}");
    let (_, put) = desk.press(&put);
    assert_eq!(put["state"], "DONE", "{put}");
    assert!(
        notice_of(&desk, &refused["plan_id"]).is_null(),
        "a stop rests"
    );
    // It is reached: filled at the broker, and the position is gone.
    let stop = put["steps"][0]["client_id"].clone();
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == stop {
            order["state"] = json!("FILLED");
            order["filled_quantity"] = json!("100");
        }
    }
    desk.fake.positions.borrow_mut().clear();
    desk.later(1_000);
    desk.tick();
    let seen = desk.orders();
    let stop_step = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["steps"].as_array().unwrap().clone())
        .find(|s| s["client_id"] == stop)
        .unwrap();
    assert_eq!(stop_step["state"], "FILLED", "{stop_step}");
    assert!(
        notice_of(&desk, &refused["plan_id"]).is_null(),
        "the position is closed"
    );
}

/// A later close that was refused, is not known, or is only a part of the size leaves the words.
#[test]
fn the_notice_stays_when_a_later_close_is_refused_not_known_or_only_a_part() {
    // Refused again.
    let desk = Desk::new();
    let refused = refused_whole_close(&desk);
    desk.later(1_000);
    desk.fake.refuse_markets.set(1);
    let again = close_plan(&desk, "100");
    let (_, second) = desk.press(&again);
    assert_eq!(second["steps"][0]["state"], "REJECTED", "{second}");
    assert!(notice_of(&desk, &refused["plan_id"]).is_string());
    // Not known.
    let desk = Desk::new();
    let refused = refused_whole_close(&desk);
    desk.later(1_000);
    desk.fake.hide_record.set(true);
    let again = close_plan(&desk, "100");
    desk.press(&again);
    assert!(notice_of(&desk, &refused["plan_id"]).is_string());
    // Only a part (half) closed: what is left has no stop.
    let desk = Desk::new();
    let refused = refused_whole_close(&desk);
    desk.later(1_000);
    let half = close_plan(&desk, "50");
    let (_, done) = desk.press(&half);
    assert_eq!(done["steps"][0]["state"], "FILLED", "{done}");
    assert!(notice_of(&desk, &refused["plan_id"]).is_string());
}

// ---------------------------------------------------------------------------------------
// The stop taken off for a close that the broker refused is put again, once.

/// Looks over the account for three minutes, and puts the clock back: the drafts of all the tests are kept in one table that a
/// look throws the old ones out of by the clock it has (see `restart_and_back`).
fn looks_long_after(desk: &Desk) {
    let was = desk.fake.now.get();
    for _ in 0..6 {
        desk.later(30_000);
        desk.tick();
    }
    desk.fake.now.set(was);
    for quote in desk.fake.quotes.borrow_mut().values_mut() {
        quote.at = was;
    }
}

/// The plans made to put a stop again for a close that was refused, as the ledger has them.
fn put_backs(desk: &Desk) -> Vec<Value> {
    desk.ledger()
        .into_iter()
        .filter(|l| l["kind"] == "plan" && l["at_send"]["why"] == "CLOSE_REFUSED")
        .collect()
}

/// The resting protective orders at the broker (the fake's).
fn resting_guards(desk: &Desk) -> Vec<Value> {
    desk.fake
        .orders
        .borrow()
        .iter()
        .filter(|o| o["state"] == "PENDING")
        .cloned()
        .collect()
}

/// The stop and take-profit prices the first guard of the ledger had (the values the plan read from the fill).
fn first_levels(desk: &Desk) -> (Value, Value) {
    let plans = fold(&desk.ledger()).0;
    let guard = plans
        .iter()
        .flat_map(|p| &p.steps)
        .find(|s| matches!(s["kind"].as_str(), Some("STOP" | "OCO")) && s["stop_price"].is_string())
        .cloned()
        .expect("a guard with its price");
    (guard["stop_price"].clone(), guard["take_price"].clone())
}

fn buy_with_take() -> Value {
    let mut intent = buy(Some("20"));
    intent["take_pips"] = json!("30");
    intent
}

fn closing_all_with_take(desk: &Desk) -> Value {
    let (_, plan) = desk.arm(buy_with_take());
    desk.press(&plan);
    desk.later(1_000);
    let (status, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
    assert_eq!(status, 200, "{plan}");
    plan
}

/// A whole close that the broker refuses, after its stop was taken off: the stop is put again at the value it had, once
/// for the close, and however many times the plan is read again (after a restart the ledger says it was done).
#[test]
fn a_whole_close_the_broker_refused_puts_the_stop_again_once() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let (stop, _) = first_levels(&desk);
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let puts = put_backs(&desk);
    assert_eq!(puts.len(), 1, "{puts:?}");
    assert_eq!(puts[0]["at_send"]["plan"], pressed["plan_id"]);
    assert_eq!(puts[0]["action"], "protect");
    assert!(puts[0]["auto"].is_null(), "a hand-made close has no signal");
    assert_eq!(puts[0]["steps"][0]["kind"], "STOP");
    assert_eq!(puts[0]["steps"][0]["stop_price"], stop);
    assert_eq!(puts[0]["steps"][0]["size"], "100");
    assert_eq!(puts[0]["steps"][0]["position"], "p0");
    assert_eq!(
        resting_guards(&desk).len(),
        1,
        "one stop rests at the broker"
    );
    let placed = desk.fake.placed().len();

    // A restart: the plan is read from the ledger and taken again, as the look of the Service does after it starts, and
    // the ledger is the memory: nothing is put again.
    let ledger = Ledger::new(desk.dir.path(), "a9");
    let mut plans = fold(&ledger.lines().ok().unwrap()).0;
    let refused = plans
        .iter_mut()
        .find(|p| p.plan["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert!(
        advance(
            &desk.account,
            &ledger,
            &desk.fake,
            refused,
            desk.fake.now.get(),
            &none
        )
        .is_ok()
    );
    looks_long_after(&desk);
    assert_eq!(put_backs(&desk).len(), 1);
    assert_eq!(desk.fake.placed().len(), placed, "nothing more was sent");
    assert_eq!(resting_guards(&desk).len(), 1);
}

/// A position as the broker lists it after the refused close: the same one (`p0`, long) with this many, or what `more` changes.
fn position_now(size: &str) -> Value {
    json!({
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": size,
        "avg_price": "150.000", "position_id": "p0", "opened_at": "2026-11-27T00:00:00Z",
    })
}

/// What a refused close comes to when the broker's own answer about the position is not what the ledger expects: nothing is put again
/// (so no stop goes to a position that is gone, or for more than was asked, or beside one the broker already has), the plan says
/// what is known (and not that there is no stop when the position is gone), and the quantity of a stop put again is the one taken off.
#[test]
fn a_stop_is_put_again_only_where_the_broker_agrees() {
    // (what the broker lists, its code)
    let refused = |read: &dyn Fn(&Desk)| {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        desk.fake.refuse_markets.set(1);
        read(&desk);
        let (_, pressed) = desk.press(&plan);
        (desk, pressed)
    };
    let said = |pressed: &Value| {
        (
            pressed["stopped"]["code"].as_str().unwrap_or("").to_owned(),
            pressed["stopped"]["message"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
        )
    };
    // The position is gone: the close is taken as done, and it is not said that there is no stop.
    let (desk, pressed) = refused(&|d| {
        d.fake
            .stale_positions
            .replace(Some(vec![]))
            .map_or((), drop)
    });
    let (code, message) = said(&pressed);
    assert_eq!(code, "CLOSE_REFUSED_POSITION_GONE", "{pressed}");
    assert!(message.contains("決済が済んでいる見込み"), "{message}");
    assert!(!message.contains("損切りのない状態"), "{message}");
    assert!(!message.contains("損切りは付いていません"), "{message}");
    assert!(put_backs(&desk).is_empty());
    assert!(resting_guards(&desk).is_empty());
    // The positions are not read.
    let (desk, pressed) = refused(&|d| d.fake.positions_fail.set(true));
    assert_eq!(
        said(&pressed).0,
        "CLOSE_REFUSED_POSITION_UNREAD",
        "{pressed}"
    );
    assert!(said(&pressed).1.contains("付いているか分かりません"));
    assert!(put_backs(&desk).is_empty());
    // Less is left than the order that was taken off had: nothing is put, and the words say that a part was closed.
    let (desk, pressed) = refused(&|d| {
        d.fake
            .stale_positions
            .replace(Some(vec![position_now("40")]));
    });
    assert_eq!(said(&pressed).0, "CLOSE_REFUSED_PART_CLOSED", "{pressed}");
    assert!(said(&pressed).1.contains("一部だけ決済された見込み"));
    assert!(put_backs(&desk).is_empty());
    // More is left than it had: put for what it had, never for more.
    let (desk, pressed) = refused(&|d| {
        d.fake
            .stale_positions
            .replace(Some(vec![position_now("200")]));
    });
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let puts = put_backs(&desk);
    assert_eq!(puts.len(), 1, "{pressed}");
    assert_eq!(puts[0]["steps"][0]["size"], "100");
    // The other side: not the position that was to be closed.
    let (desk, pressed) = refused(&|d| {
        let mut other = position_now("100");
        other["side"] = json!("SELL");
        d.fake.stale_positions.replace(Some(vec![other]));
    });
    assert_eq!(
        said(&pressed).0,
        "CLOSE_REFUSED_POSITION_DIFFERS",
        "{pressed}"
    );
    assert!(put_backs(&desk).is_empty());
    // The fills show a close of the position (the list of positions is late, or the answer of the close was wrong).
    let (desk, pressed) = refused(&|d| {
        let now = d.fake.now.get();
        d.fake.fills.borrow_mut().push(json!({
            "fill_id": "closed", "client_id": "other", "position_id": "p0", "position_effect": "CLOSE",
            "quantity": "100", "price": "150", "at": crate::clock::utc_timestamp((now + 5_000) / 1000),
        }));
    });
    assert_eq!(said(&pressed).0, "CLOSE_REFUSED_CLOSED_SEEN", "{pressed}");
    assert!(put_backs(&desk).is_empty());
    // A stop of the position rests at the broker that the ledger does not know: not put beside it.
    let (desk, pressed) = refused(&|d| {
        d.fake.orders.borrow_mut().push(json!({
            "client_id": "by-hand", "state": "PENDING", "instrument": {"symbol": "USD_JPY"},
            "side": "SELL", "order_type": {"kind": "STOP"}, "position_effect": "CLOSE",
            "close": {"positions": [{"id": "p0"}]}, "quantity": "100",
        }));
    });
    assert_eq!(
        said(&pressed).0,
        "CLOSE_REFUSED_GUARD_AT_BROKER",
        "{pressed}"
    );
    assert!(put_backs(&desk).is_empty());
    // The broker agrees: as before.
    let (desk, pressed) = refused(&|_| {});
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(put_backs(&desk).len(), 1);
}

/// What was taken off is put again with its take-profit as one order; a take-profit that the rate has passed is left out and
/// said; a stop that the rate has passed is not put at all (the broker would take it at once), and the person is told.
#[test]
fn the_take_profit_goes_back_with_the_stop_and_a_passed_level_is_told() {
    // Both, as one order.
    let desk = Desk::new();
    let plan = closing_all_with_take(&desk);
    let (stop, take) = first_levels(&desk);
    assert!(take.is_string(), "the entry had a take-profit");
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    let puts = put_backs(&desk);
    assert_eq!(puts.len(), 1, "{pressed}");
    assert_eq!(puts[0]["steps"][0]["kind"], "OCO");
    assert_eq!(puts[0]["steps"][0]["stop_price"], stop);
    assert_eq!(puts[0]["steps"][0]["take_price"], take);
    assert!(puts[0]["at_send"]["take_dropped"].is_null());

    // The rate is past the take-profit: the stop alone, and the notice says the take-profit was not put.
    let desk = Desk::new();
    let plan = closing_all_with_take(&desk);
    let (stop, take) = first_levels(&desk);
    desk.fake.refuse_markets.set(1);
    desk.fake
        .rate("USD_JPY", "151.500", "151.504", desk.fake.now.get());
    let (_, pressed) = desk.press(&plan);
    let puts = put_backs(&desk);
    assert_eq!(puts.len(), 1, "{pressed}");
    assert_eq!(puts[0]["steps"][0]["kind"], "STOP");
    assert_eq!(puts[0]["steps"][0]["stop_price"], stop);
    assert!(puts[0]["steps"][0]["take_price"].is_null());
    assert_eq!(puts[0]["at_send"]["take_dropped"], take);
    let notice = pressed["notice"].as_str().unwrap();
    assert!(notice.contains("付け直しました"), "{notice}");
    assert!(notice.contains("利確の値"), "{notice}");

    // The rate is past the stop: nothing is put, the plan is stopped with the words, and nothing was sent.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    desk.fake
        .rate("USD_JPY", "149.000", "149.004", desk.fake.now.get());
    let placed = desk.fake.placed().len();
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    assert_eq!(
        pressed["stopped"]["code"], "CLOSE_REFUSED_STOP_PAST",
        "{pressed}"
    );
    let message = pressed["stopped"]["message"].as_str().unwrap();
    assert!(message.contains("最後に受け取ったレート"), "{message}");
    assert!(message.contains("損切りのない状態"), "{message}");
    assert!(put_backs(&desk).is_empty());
    assert!(resting_guards(&desk).is_empty());
    // The close was the only call: nothing else went out (the close that was refused counts).
    assert_eq!(desk.fake.placed().len(), placed + 1);
    // Taken again: nothing is put (the plan is stopped and the ledger says so).
    looks_long_after(&desk);
    assert!(put_backs(&desk).is_empty());
}

/// The stop put again that is refused, or whose result is not known, says so: the position may have no stop.
#[test]
fn a_stop_put_again_that_is_refused_or_not_known_says_the_position_may_have_none() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    desk.fake.refuse_guards.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(put_backs(&desk).len(), 1);
    let notice = pressed["notice"].as_str().unwrap();
    assert!(notice.contains("置けませんでした"), "{notice}");
    assert!(notice.contains("損切りのない状態"), "{notice}");
    let puts = fold(&desk.ledger()).0;
    let put = puts
        .iter()
        .find(|p| p.plan["at_send"]["why"] == "CLOSE_REFUSED")
        .unwrap();
    assert_eq!(
        put.stopped.as_ref().unwrap()["code"],
        "PROTECT_NOT_ATTACHED"
    );
    assert_eq!(put_backs(&desk).len(), 1, "once, though it was refused");
    // The plan is read from the ledger again (a restart) and nothing rests at the broker: it is still not put a second time,
    // for the ledger has the plan that was made for this close.
    let ledger = Ledger::new(desk.dir.path(), "a9");
    let mut plans = fold(&ledger.lines().ok().unwrap()).0;
    let refused = plans
        .iter_mut()
        .find(|p| p.plan["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert!(
        advance(
            &desk.account,
            &ledger,
            &desk.fake,
            refused,
            desk.fake.now.get(),
            &none
        )
        .is_ok()
    );
    assert_eq!(put_backs(&desk).len(), 1);
    assert!(resting_guards(&desk).is_empty());
    looks_long_after(&desk);
    assert_eq!(put_backs(&desk).len(), 1);

    // Taken and the answer lost: not known, which is said (the stop may rest).
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    desk.fake.hide_record.set(true);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(put_backs(&desk).len(), 1, "{pressed}");
    let notice = pressed["notice"].as_str().unwrap();
    assert!(notice.contains("置けたか分かりません"), "{notice}");
    assert!(notice.contains("確かめてください"), "{notice}");
}

/// The words about the stop are joined to what the stop said with a full stop between, whether or not the words
/// before ended with one (`CANCEL_FILLED_UNKNOWN` and `CANCEL_UNCONFIRMED` end without one).
#[test]
fn the_words_about_the_stop_are_joined_with_a_full_stop() {
    let said = "外した損切り・利確は付け直していません";
    // CANCEL_FILLED_UNKNOWN: the cancel was answered with no quantity.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let id = plan["steps"][0]["cancel"].clone();
    *desk.fake.cancel_as.borrow_mut() =
        Some((true, Ok(json!({"client_id": id, "state": "CANCELLED"}))));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(
        pressed["stopped"]["code"], "CANCEL_FILLED_UNKNOWN",
        "{pressed}"
    );
    let message = pressed["stopped"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("確かめてください。{said}")),
        "{message}"
    );
    assert!(!message.contains("。。"), "{message}");
    // A sentence that already ends with a full stop gets none more.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.hide_record.set(true);
    let (_, _) = desk.press(&plan);
    for _ in 0..4 {
        desk.later(30_000);
        desk.tick();
    }
    let seen = desk.orders();
    let ours = seen["plans"].as_array().unwrap().last().unwrap().clone();
    let message = ours["stopped"]["message"].as_str().unwrap();
    assert!(
        message.contains(said) && !message.contains("。。"),
        "{message}"
    );
}

// ---------------------------------------------------------------------------------------
// The cancel step says how much of the order was filled before it was cancelled.

/// A resting order of QRP's (an OCO put on a position), partly filled to `filled` at the broker, and a plan that
/// only cancels it.
fn cancel_only_of_a_part_filled_order(desk: &Desk, filled: Option<&str>) -> (Value, Value) {
    desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
    let (_, plan) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p9",
        "stop_pips": "20", "take_price": "149.5"}),
    );
    desk.press(&plan);
    let id = desk.fake.placed()[0]["client_id"].clone();
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == id {
            match filled {
                Some(n) => order["filled_quantity"] = json!(n),
                None => {
                    order.as_object_mut().unwrap().remove("filled_quantity");
                }
            }
        }
    }
    let (status, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id]}));
    assert_eq!(status, 200, "{cancel}");
    (cancel, id)
}

#[test]
fn a_cancel_step_says_what_was_filled_before_it_was_cancelled() {
    // The answer of the cancel says it (the cancelled record with its quantity).
    let desk = Desk::new();
    let (cancel, _) = cancel_only_of_a_part_filled_order(&desk, Some("30"));
    let (_, pressed) = desk.press(&cancel);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(pressed["steps"][0]["state"], "CANCELLED", "{pressed}");
    assert_eq!(pressed["steps"][0]["filled"], "30", "{pressed}");
    // The answer was lost: the order's record on the list says it.
    let desk = Desk::new();
    let (cancel, _) = cancel_only_of_a_part_filled_order(&desk, Some("30"));
    *desk.fake.cancel_as.borrow_mut() =
        Some((true, Err(qrp_provider::session::CallError::Timeout)));
    desk.press(&cancel);
    desk.later(1_000);
    desk.tick();
    let seen = desk.orders();
    let ours = seen["plans"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(ours["steps"][0]["state"], "CANCELLED", "{ours}");
    assert_eq!(ours["steps"][0]["filled"], "30", "{ours}");
    // Nothing filled: a known zero is written as zero.
    let desk = Desk::new();
    let (cancel, _) = cancel_only_of_a_part_filled_order(&desk, Some("0"));
    let (_, pressed) = desk.press(&cancel);
    assert_eq!(pressed["steps"][0]["filled"], "0", "{pressed}");
}

/// A quantity that is not known is not written as zero: the step has none, and the plan stops as before.
#[test]
fn a_cancel_step_with_no_known_quantity_has_no_filled() {
    let desk = Desk::new();
    let (cancel, _) = cancel_only_of_a_part_filled_order(&desk, None);
    let (_, pressed) = desk.press(&cancel);
    assert_eq!(
        pressed["stopped"]["code"], "CANCEL_FILLED_UNKNOWN",
        "{pressed}"
    );
    assert!(pressed["steps"][0].get("filled").is_none(), "{pressed}");
}

/// The legs of a filled IFD・IFDOCO that were cancelled: the order's own fill is not "what was filled before it was
/// cancelled", so the cancel step has no `filled`, and the close that follows goes as before.
#[test]
fn a_cancel_step_of_the_legs_of_a_filled_order_has_no_filled() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let id = plan["steps"][0]["cancel"].clone();
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == id {
            order["state"] = json!("FILLED");
            order["filled_quantity"] = json!("100");
            order["x-legs"] = json!([{"role": "entry", "status": "EXECUTED"},
                {"role": "stop_loss", "status": "CANCELED"}]);
        }
    }
    *desk.fake.cancel_as.borrow_mut() =
        Some((false, Err(qrp_provider::session::CallError::Timeout)));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][0]["state"], "CANCELLED", "{pressed}");
    assert!(pressed["steps"][0].get("filled").is_none(), "{pressed}");
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(closes_placed(&desk), 1);
}

/// A full fill before the cancel is not a new rule for the plan: the close is stopped as for any part (nothing was
/// cancelled that rested), and the step says what was filled.
#[test]
fn a_cancel_step_that_says_what_was_filled_changes_nothing_else_of_the_plan() {
    let desk = Desk::new();
    let plan = closing_all(&desk);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(pressed["steps"][0]["filled"], "0", "{pressed}");
    assert_eq!(closes_placed(&desk), 1);
}

/// The take-profit alone (a limit that closes, no stop) partly filled, then cancelled by a plan of its own: the
/// position that is left has no stop, and the cancel step says how much was filled before it was cancelled. This is
/// the way to this case from QuantsDig: only an order QuantsDig put (that rests, or is partly filled) can be
/// cancelled from here; an order made at the broker's screen is refused (`order` check).
#[test]
fn a_take_profit_alone_that_was_partly_filled_and_is_cancelled_says_what_was_filled() {
    let desk = Desk::new();
    desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
    let (status, plan) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": "p9",
        "take_price": "149.5"}),
    );
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["steps"][0]["kind"], "LIMIT", "{plan}");
    desk.press(&plan);
    let id = desk.fake.placed()[0]["client_id"].clone();
    assert_eq!(desk.fake.placed()[0]["order_type"]["kind"], "LIMIT");
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == id {
            // The synthetic broker cancels what rests: 40 of it were taken before the cancel.
            order["filled_quantity"] = json!("40");
        }
    }
    let (status, cancel) =
        desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
    assert_eq!(status, 200, "{cancel}");
    let (_, pressed) = desk.press(&cancel);
    assert_eq!(pressed["steps"][0]["state"], "CANCELLED", "{pressed}");
    assert_eq!(pressed["steps"][0]["filled"], "40", "{pressed}");
    // An order of the broker's own screen is not cancelled from here.
    let (status, refused) = desk.arm(
        json!({"pair": "USD_JPY", "action": "cancel", "client_ids": ["made-at-the-brokers-screen"]}),
    );
    assert_eq!(status, 409, "{refused}");
}

/// An IFD・IFDOCO whose limit is found gone before the cancel is sent (cancelled elsewhere, or expired): the step
/// says what was filled when the record has the number, and nothing when it has none.
#[test]
fn an_entry_found_gone_before_the_cancel_says_what_was_filled_or_nothing() {
    for (quantity, wanted) in [(Some("40"), Some("40")), (None, None)] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(ifdoco("5"));
        desk.press(&plan);
        desk.later(ENTRY_LOOK_MS + 1);
        desk.tick();
        let id = desk.fake.placed()[0]["client_id"].clone();
        let (_, cancel) =
            desk.arm(json!({"pair": "USD_JPY", "action": "cancel", "client_ids": [id.clone()]}));
        for order in desk.fake.orders.borrow_mut().iter_mut() {
            if order["client_id"] == id {
                order["state"] = json!("CANCELLED");
                match quantity {
                    Some(n) => order["filled_quantity"] = json!(n),
                    None => {
                        order.as_object_mut().unwrap().remove("filled_quantity");
                    }
                }
            }
        }
        let (_, pressed) = desk.press(&cancel);
        let step = &pressed["steps"][0];
        assert_eq!(step["state"], "CANCELLED", "{pressed}");
        assert_eq!(step["reason"], "ALREADY_GONE", "{pressed}");
        match wanted {
            Some(n) => assert_eq!(step["filled"], n, "{pressed}"),
            None => assert!(step.get("filled").is_none(), "{pressed}"),
        }
    }
}

/// 2026-12-31: a ledger that cannot be read (out of open files, a refused permission, a file that is not one) is an error, not an
/// empty ledger. Read as empty, it showed no plan and no order whose result was unknown, and a second market order went out.
mod unread {
    use super::*;

    /// Which lines of a ledger are left out as cut off by a stop, and which make it unreadable.
    #[test]
    fn a_line_that_is_not_json_is_left_out_only_when_it_was_cut_off() {
        let path = Path::new("2026-12.ndjson");
        let read = |bytes: &[u8]| parsed(bytes, path, true).map(|(lines, _)| lines);
        let ok = |bytes: &[u8]| read(bytes).unwrap().len();
        // Cut off: the start of a JSON text, ended early (at the end of the file or closed by the next line); an empty line;
        // zeros a power cut leaves; a line of JSON that this version does not know the kind of is a line.
        assert_eq!(
            ok(b"{\"kind\":\"note\"}\n{\"kind\":\"ste\n{\"kind\":\"note\"}\n"),
            2
        );
        assert_eq!(ok(b"{\"kind\":\"note\"}\n{\"kind\":\"step\",\"at\":"), 1);
        assert_eq!(ok(b"{\"kind\":\"note\"}\n\n\r\n{\"kind\":\"x\"}\r\n"), 2);
        assert_eq!(ok(b"{\"kind\":\"note\"}\n{\"kind\":\"no\0\0\0"), 1);
        assert_eq!(ok(b"{\"kind\":\"note\"}\n\0\0\0\0\n{\"kind\":\"x\"}\n"), 2);
        assert_eq!(ok(b"{\"kind\":\"something-new\",\"n\":1}\n[1,2]\n"), 2);
        // Cut inside a character (the first two bytes of a three-byte one).
        let mut cut = b"{\"kind\":\"".to_vec();
        cut.extend_from_slice(&"日".as_bytes()[..2]);
        assert_eq!(ok(&cut), 0);
        // Not cut off: a byte changed in a line (same length), a line joined to a cut one, something that is not JSON, and bytes that
        // are not text in the middle of a line.
        for bad in [
            &b"{\"kind\":\"note\"}\nX\"kind\":\"step\"}\n"[..],
            &b"{\"kind\":\"note\"}\n{\"kind\":\"st{\"kind\":\"note\"}\n"[..],
            &b"{\"kind\":\"note\"}\nnot a line\n"[..],
            &b"{\"kind\":\"note\"}\n{\"kind\":\"\xff\"}\n"[..],
            &b"{\"kind\":\"note\"}\n{\"kind\":\"x\"}}\n"[..],
        ] {
            let error = read(bad).unwrap_err();
            let text = error.to_string();
            // Where, and nothing of the line.
            assert!(text.contains("2026-12.ndjson の 2 行目"), "{text}");
            assert!(!text.contains("step") && !text.contains("note"), "{text}");
        }
        // The number of the line is not said for lines read on from what was kept.
        let error = parsed(b"{\"kind\":\"x\"}\nX\n", path, false).unwrap_err();
        assert!(
            error.to_string().contains("後から足された壊れた行"),
            "{error}"
        );
    }

    /// A line of the ledger that is damaged (one byte, the length kept, so that no mark says it) makes the ledger unreadable, whether
    /// its lines were kept or not, and not the ledger only on the first read: one cut off by a stop, and closed by the next line,
    /// does not.
    #[test]
    fn a_damaged_line_makes_the_ledger_unreadable_whether_its_lines_are_kept_or_not() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let month = ledger.months().unwrap().pop().unwrap();
        assert!(ledger.lines().is_ok());
        assert!(lock(&KEEP).ledgers.contains_key(&ledger.dir), "kept");
        let (_, second) = desk.arm(buy(None));
        let sure = std::fs::read_to_string(&month).unwrap();
        // One line of the plan is damaged, in place. Kept: the file written again is read again (its time is not the time kept).
        let damaged = sure.replacen('{', "X", 1);
        assert_eq!(damaged.len(), sure.len());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&month, &damaged).unwrap();
        for kept in [true, false] {
            if !kept {
                forgotten(&ledger.dir);
            }
            let (status, error) = body(Err(ledger.lines().expect_err("damaged")));
            assert_eq!(
                (status, &error["error"]["code"]),
                (503, &json!("FX_LEDGER_UNREADABLE")),
                "kept: {kept}"
            );
            let message = error["error"]["message"].as_str().unwrap();
            assert!(
                message.contains(".ndjson の 1 行目が壊れています"),
                "{message}"
            );
        }
        // Nothing is sent or planned from it, a press included (the plan was shown before).
        let sent = desk.fake.placed().len();
        let (status, _) = desk.press(&second);
        assert_eq!(status, 503);
        assert_eq!(desk.fake.placed().len(), sent);
        // Put back: read again, as it was.
        std::fs::write(&month, &sure).unwrap();
        forgotten(&ledger.dir);
        assert!(ledger.lines().is_ok());
        // A damaged line added behind what was kept is found by the read of what was added.
        assert!(lock(&KEEP).ledgers.contains_key(&ledger.dir), "kept");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&month)
            .unwrap();
        file.write_all(b"not a line\n").unwrap();
        assert_eq!(body(Err(ledger.lines().expect_err("damaged"))).0, 503);
        // A line cut off, and closed by the next line written: the ledger reads on, with every line of its own.
        std::fs::write(&month, &sure).unwrap();
        forgotten(&ledger.dir);
        let whole = ledger.lines().ok().unwrap().len();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&month)
            .unwrap();
        file.write_all(b"{\"kind\":\"step\",\"plan_id\":\"x")
            .unwrap();
        assert_eq!(ledger.lines().ok().unwrap().len(), whole);
        assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
        forgotten(&ledger.dir);
        assert_eq!(ledger.lines().ok().unwrap().len(), whole + 1);
    }

    /// One byte of a manual ledger changed, at every place of every line (to a letter, to a line end, to a zero): the ledger cannot
    /// be read, or it holds every plan it did. The end of a line, and the quote that closes its last text, make a line look cut off,
    /// and such a line is left out only when nothing refers to what it was.
    #[test]
    fn a_byte_changed_anywhere_leaves_the_ledger_unreadable_or_with_its_plans() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let month = ledger.months().unwrap().pop().unwrap();
        let whole = std::fs::read(&month).unwrap();
        let ids = |lines: &[Value]| -> Vec<String> {
            fold(lines)
                .0
                .iter()
                .map(|p| p.plan["plan_id"].to_string())
                .collect()
        };
        let before = ids(&ledger.lines().ok().unwrap());
        assert_eq!(before.len(), 1);
        let (mut stopped, mut left_out) = (0, 0);
        for at in 0..whole.len() {
            for byte in [b'X', b'\n', 0_u8] {
                let mut damaged = whole.clone();
                damaged[at] = byte;
                if damaged.split(|&b| b == b'\n').all(|l| {
                    l.iter().all(u8::is_ascii_whitespace)
                        || serde_json::from_slice::<Value>(l).is_ok()
                }) {
                    continue;
                }
                std::fs::write(&month, &damaged).unwrap();
                forgotten(&ledger.dir);
                match ledger.lines() {
                    Err(error) => {
                        assert_eq!(body(Err(error)).0, 503, "{at} {byte}");
                        stopped += 1;
                    }
                    Ok(lines) => {
                        assert_eq!(
                            ids(&lines),
                            before,
                            "a plan left out for a change at {at} -> {byte}"
                        );
                        left_out += 1;
                    }
                }
            }
        }
        assert!(stopped > 0 && left_out > 0, "{stopped} {left_out}");
    }

    /// A line cut off in the middle of the ledger (a write that stopped, closed by the next) and what comes after it: when no line
    /// refers to what it was, the ledger reads on; when one does (it may be a plan whose order went out), it cannot be read.
    #[test]
    fn a_cut_line_in_the_middle_is_left_out_only_when_no_line_refers_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::at(dir.path().join("ledger"), "q");
        assert!(
            ledger
                .append(
                    T0,
                    json!({"kind": "plan", "plan_id": "p1", "steps": [{"n": 1}]})
                )
                .is_ok()
        );
        let month = ledger.months().unwrap().pop().unwrap();
        let add = |bytes: &[u8]| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&month)
                .unwrap();
            file.write_all(bytes).unwrap();
        };
        // A plan cut off, and a line of another plan after it: nothing refers to the cut one.
        add(b"{\"kind\":\"plan\",\"plan_id\":\"p2\",\"ste");
        assert!(
            ledger
                .append(
                    T0,
                    json!({"kind": "step", "plan_id": "p1", "n": 1, "set": {}})
                )
                .is_ok()
        );
        forgotten(&ledger.dir);
        assert_eq!(fold(&ledger.lines().ok().unwrap()).0.len(), 1);
        // A line of the plan that was cut off: what it was may have been sent.
        assert!(
            ledger
                .append(
                    T0,
                    json!({"kind": "step", "plan_id": "p2", "n": 1, "set": {}})
                )
                .is_ok()
        );
        forgotten(&ledger.dir);
        assert_eq!(
            body(Err(ledger
                .lines()
                .expect_err("refers to a plan with no line")))
            .0,
            503
        );
        // Kept lines: the line that refers is added behind what was read.
        std::fs::write(&month, b"").unwrap();
        forgotten(&ledger.dir);
        assert!(
            ledger
                .append(
                    T0,
                    json!({"kind": "plan", "plan_id": "p1", "steps": [{"n": 1}]})
                )
                .is_ok()
        );
        add(b"{\"kind\":\"plan\",\"plan_id\":\"p2\",\"ste");
        assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
        assert!(ledger.lines().is_ok());
        assert!(
            ledger
                .append(
                    T0,
                    json!({"kind": "step", "plan_id": "p2", "n": 1, "set": {}})
                )
                .is_ok()
        );
        assert_eq!(body(Err(ledger.lines().expect_err("refers"))).0, 503);
    }

    /// The last line that says an order is sent is the one damaged, and nothing is written behind it (so the plan reads as not sent).
    /// The plan is not sent again, whatever the broker answers to the look for it: the order is found, it is not found yet (not
    /// taken, not shown yet, a market order that was filled and left the list), or the look fails. It is read as sent; a plan that is
    /// never found is stopped (`ORDER_UNKNOWN`), with nothing sent.
    #[test]
    fn a_plan_whose_last_sent_line_is_lost_is_never_sent_again() {
        for (hidden, wait_ms, stopped) in [
            (false, 1_000, false),
            (true, 1_000, false),
            (true, UNKNOWN_FOR_MS + 1_000, true),
        ] {
            let desk = Desk::new();
            let (_, plan) = desk.arm(buy(None));
            desk.press(&plan);
            assert_eq!(desk.fake.placed().len(), 1);
            let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
            let month = ledger.months().unwrap().pop().unwrap();
            let text = std::fs::read_to_string(&month).unwrap();
            let mut kept: Vec<&str> = Vec::new();
            for line in text.lines() {
                kept.push(line);
                if line.contains("\"kind\":\"step\"") && line.contains("SENT") {
                    break;
                }
            }
            assert_eq!(kept.len(), 2, "{kept:?}");
            // The end of the line that says it is sent is damaged (its last brace is a line end).
            let damaged = format!("{}\n{}\n\n", kept[0], kept[1].strip_suffix('}').unwrap());
            std::fs::write(&month, damaged).unwrap();
            forgotten(&ledger.dir);
            // The process that read it is another: the plan is not one it wrote.
            lock(&KEEP).fresh.clear();
            if hidden {
                desk.fake.orders.borrow_mut()[0]["x-hidden"] = json!(true);
            }
            desk.later(1_000);
            desk.tick();
            desk.later(wait_ms);
            desk.tick();
            assert_eq!(
                desk.fake.placed().len(),
                1,
                "hidden {hidden} wait {wait_ms}"
            );
            let plans = desk.orders();
            assert_eq!(plans["plans"][0]["state"] == "STOPPED", stopped, "{plans}");
            if stopped {
                assert_eq!(plans["plans"][0]["stopped"]["code"], "ORDER_UNKNOWN");
            }
        }
    }

    /// A plan that this process wrote, in a ledger a line was left out of, is sent as any: the order is not held back.
    #[test]
    fn a_plan_written_now_is_sent_in_a_ledger_a_line_was_left_out_of() {
        let desk = Desk::new();
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let (_, first) = desk.arm(buy(None));
        desk.press(&first);
        let month = ledger.months().unwrap().pop().unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&month)
            .unwrap();
        file.write_all(b"{\"kind\":\"note\",\"plan_id\":\"x")
            .unwrap();
        drop(file);
        forgotten(&ledger.dir);
        let (_, second) = desk.arm(buy(None));
        desk.press(&second);
        assert!(ledger.lines().is_ok());
        assert!(ledger.has_cut());
        assert_eq!(desk.fake.placed().len(), 2);
    }

    /// A damaged line is said as what it is: the answer has words of its own with the file and the line, the state of the ledger
    /// carries them, and the person is told (once, after the time) that waiting does not mend it and how to go on.
    #[test]
    fn a_damaged_line_is_said_with_its_file_and_line_and_told_as_one_that_waiting_does_not_mend() {
        let desk = Desk::new();
        let (_, id) = desk.arm(buy(None));
        desk.press(&id);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let month = ledger.months().unwrap().pop().unwrap();
        let sure = std::fs::read_to_string(&month).unwrap();
        std::fs::write(&month, sure.replacen('{', "X", 1)).unwrap();
        forgotten(&ledger.dir);
        let (status, answer) = body(Err(ledger.lines().expect_err("damaged")));
        assert_eq!(status, 503);
        let error = &answer["error"];
        assert_eq!(error["code"], "FX_LEDGER_UNREADABLE");
        assert_eq!(error["words_code"], "LEDGER_DAMAGED");
        assert_eq!(error["words_values"]["line"], 1);
        assert_eq!(error["words_values"]["kind"], "manual");
        assert_eq!(
            error["words_values"]["month"],
            month.file_name().unwrap().to_str().unwrap()
        );
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("待っても直りません"), "{message}");
        assert!(
            message.contains("データの場所の下の fx/manual/ の、口座のフォルダの中"),
            "{message}"
        );
        assert!(
            message.contains("新しい注文も、決済も、送った注文の見回りも止めています"),
            "{message}"
        );
        assert!(
            !message.contains(&desk.account.account_id),
            "no account in the words: {message}"
        );
        assert!(
            message.contains("取引先の画面で建玉と注文を確かめてください"),
            "{message}"
        );
        // A file that cannot be opened is another thing: no words of a damaged line.
        let told = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let tell = |subject: &str, text: &str| {
            told.borrow_mut()
                .push((subject.to_owned(), text.to_owned()))
        };
        let lines = std::cell::RefCell::new(Vec::<Value>::new());
        let write = |line: Value| lines.borrow_mut().push(line);
        let look = |now: i64| {
            look_account(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                now,
                &tell,
                &write,
            )
        };
        let t = T0 + 10_000_000;
        assert!(look(t));
        assert_eq!(
            serde_json::from_slice::<Value>(&ledger_states(desk.dir.path(), &desk.account).body)
                .unwrap()["ledgers"]["manual"]["state"],
            "UNREADABLE"
        );
        let states =
            serde_json::from_slice::<Value>(&ledger_states(desk.dir.path(), &desk.account).body)
                .unwrap();
        assert_eq!(states["ledgers"]["manual"]["damaged"]["line"], 1);
        assert_eq!(states["ledgers"]["manual"]["damaged"]["kind"], "manual");
        assert!(
            states["ledgers"]["manual"]["damaged"]["month"]
                .as_str()
                .unwrap()
                .ends_with(".ndjson")
        );
        assert!(told.borrow().is_empty());
        assert!(look(t + LEDGER_UNREAD_TELLS_MS));
        assert!(look(t + LEDGER_UNREAD_TELLS_MS + 60_000));
        let told_now = told.borrow().clone();
        assert_eq!(told_now.len(), 1, "{told_now:?}");
        assert_eq!(told_now[0].0, super::super::auto::LEDGER_DAMAGED_SUBJECT);
        assert!(told_now[0].1.contains("待っても直りません"));
        assert!(
            told_now[0]
                .1
                .contains("fx/manual/ か fx/auto/ の、口座のフォルダの中")
        );
        assert!(told_now[0].1.contains("決済も、送った注文の見回りも"));
        assert!(
            told_now[0]
                .1
                .contains("作り直す前に、取引先の建玉と注文を確かめてください")
        );
        let events: Vec<String> = lines
            .borrow()
            .iter()
            .filter_map(|l| l["event"].as_str().map(str::to_owned))
            .collect();
        assert!(
            events.contains(&"fx_ledger_damaged_long".to_owned()),
            "{events:?}"
        );
        assert!(
            !events.contains(&"fx_ledger_unreadable_long".to_owned()),
            "{events:?}"
        );
        // Put back: read again, the words are gone.
        std::fs::write(&month, &sure).unwrap();
        forgotten(&ledger.dir);
        assert!(look(t + LEDGER_UNREAD_TELLS_MS + 120_000));
        assert!(
            serde_json::from_slice::<Value>(&ledger_states(desk.dir.path(), &desk.account).body)
                .unwrap()["ledgers"]["manual"]
                .get("damaged")
                .is_none()
        );
    }

    /// What is cut off at the end of a month that is not the last has the next month's lines after it: as in the middle of a file,
    /// it is left out only when no line refers to what it was, and the file is said when one does.
    #[test]
    fn a_cut_line_at_the_end_of_a_month_before_the_last_is_in_the_middle_of_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::at(dir.path().join("ledger"), "q");
        let at = |month: &str| {
            crate::clock::parse_utc_timestamp(&format!("{month}-15T00:00:00Z")).unwrap() * 1000
        };
        assert!(
            ledger
                .append(
                    at("2027-01"),
                    json!({"kind": "plan", "plan_id": "p1", "steps": [{"n": 1}]})
                )
                .is_ok()
        );
        let first = ledger.months().unwrap().pop().unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&first)
            .unwrap();
        file.write_all(b"{\"kind\":\"plan\",\"plan_id\":\"p2\",\"ste")
            .unwrap();
        drop(file);
        assert!(
            ledger
                .append(
                    at("2027-02"),
                    json!({"kind": "step", "plan_id": "p2", "n": 1, "set": {}})
                )
                .is_ok()
        );
        assert_eq!(ledger.months().unwrap().len(), 2);
        forgotten(&ledger.dir);
        let (status, answer) = body(Err(ledger
            .lines()
            .expect_err("a line refers to the cut plan")));
        assert_eq!(status, 503);
        assert_eq!(answer["error"]["words_code"], "LEDGER_DAMAGED");
        assert_eq!(
            answer["error"]["words_values"]["month"],
            first.file_name().unwrap().to_str().unwrap()
        );
    }

    /// A plan with no steps is not a plan that is done: the results of orders that were sent would be gone with it, and what guards
    /// against a second order with them. It is a damaged line.
    #[test]
    fn a_manual_plan_with_no_steps_is_a_damaged_line_not_a_plan_that_is_done() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let month = ledger.months().unwrap().pop().unwrap();
        let sure = std::fs::read_to_string(&month).unwrap();
        std::fs::write(&month, sure.replacen("\"steps\"", "\"Xteps\"", 1)).unwrap();
        forgotten(&ledger.dir);
        assert!(desk.tick_fails());
        let (status, answer) = body(Err(ledger.lines().expect_err("a plan with no steps")));
        assert_eq!(status, 503);
        assert_eq!(answer["error"]["words_code"], "LEDGER_DAMAGED");
        let sent = desk.fake.placed().len();
        let (_, second) = desk.arm(buy(None));
        assert!(second["plan_id"].is_null(), "{second}");
        assert_eq!(desk.fake.placed().len(), sent);
    }

    /// A look that panics at one account is made again at the next look, and does not keep the looks at the others from being made;
    /// the person is told once, when every look of that account has panicked for two minutes.
    #[test]
    fn a_look_that_panics_at_one_account_does_not_stop_the_others_and_is_told() {
        let told = std::cell::RefCell::new(Vec::<String>::new());
        let tell = |subject: &str, _: &str| told.borrow_mut().push(subject.to_owned());
        let lines = std::cell::RefCell::new(Vec::<Value>::new());
        let write = |line: Value| lines.borrow_mut().push(line);
        let looks = std::cell::Cell::new(0);
        let every = |panics: bool| {
            let mut again = Vec::new();
            for key in ["test-panic/a", "test-panic/b", "test-panic/c"] {
                again.push(guarded_look(key, &tell, &write, || {
                    assert!(!(panics && key == "test-panic/b"), "the look panics");
                    looks.set(looks.get() + 1);
                    false
                }));
            }
            again
        };
        assert_eq!(
            every(true),
            [false, true, false],
            "the others are looked at, and b is looked at again"
        );
        assert_eq!(looks.get(), 2);
        assert!(told.borrow().is_empty(), "not told at the first look");
        // Every look of it has panicked for two minutes.
        lock(&LOOK_PANICS).get_mut("test-panic/b").unwrap().0 -= LOOK_PANIC_TELLS_MS + 1;
        every(true);
        every(true);
        assert_eq!(told.borrow().len(), 1, "told once");
        let events: Vec<String> = lines
            .borrow()
            .iter()
            .filter_map(|l| l["event"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(
            events
                .iter()
                .filter(|e| *e == "fx_look_panicked_long")
                .count(),
            1,
            "{events:?}"
        );
        // It looks fine again: it ends.
        every(false);
        assert!(lock(&LOOK_PANICS).get("test-panic/b").is_none());
        assert!(
            lines
                .borrow()
                .iter()
                .any(|l| l["event"] == "fx_look_panicked" && l["state"] == "end")
        );
    }

    /// A line is read as any JSON value is (`serde_json::from_slice`): the same value, the same refusals; and it says whether it is a
    /// plan with no steps: the last `kind` and the last `steps` written decide it, as the object that is made has them.
    #[test]
    fn a_line_is_read_as_json_and_a_plan_with_no_steps_is_told() {
        let texts: [&str; 24] = [
            r#"{"kind":"plan","plan_id":"p","steps":[{"n":1}]}"#,
            r#"{"kind":"plan","plan_id":"p"}"#,
            r#"{"kind":"plan","plan_id":"p","steps":[]}"#,
            r#"{"kind":"plan","plan_id":"p","steps":{}}"#,
            r#"{"kind":"plan","plan_id":"p","steps":null}"#,
            r#"{"kind":"plan","plan_id":"p","steps":[{"n":1}],"steps":[]}"#,
            r#"{"kind":"plan","plan_id":"p","steps":[],"steps":[{"n":1}]}"#,
            r#"{"kind":"step","kind":"plan","plan_id":"p"}"#,
            r#"{"kind":"plan","kind":"step","plan_id":"p"}"#,
            r#"{"kind":"step","plan_id":"p","n":1,"set":{"state":"SENT"}}"#,
            r#"{"kind":"planned","steps":[]}"#,
            r#"{"kind":["plan"]}"#,
            r#"{"plan_id":"p"}"#,
            r#"{}"#,
            r#"  {"kind":"plan","steps":[{"n":1}]}  "#,
            r#"{"at":1.5e3,"big":18446744073709551615,"neg":-1,"s":"a\u00e9\n","nested":{"a":[1,{"b":null}]}}"#,
            r#"[1,2]"#,
            r#"5"#,
            r#""plan""#,
            r#"{"kind":"plan","steps":[{"n":1}]} x"#,
            r#"{"kind":"plan","steps":[{"n":1}]"#,
            r#"{"kind":"plan","steps":[{"n":1}],}"#,
            r#"{"kind":"plan" "steps":[]}"#,
            "",
        ];
        for text in texts {
            let expected = serde_json::from_slice::<Value>(text.as_bytes());
            for read in [read_line_bytes(text.as_bytes()), read_text_line(text)] {
                assert_eq!(read.is_ok(), expected.is_ok(), "{text}");
                let (Ok((line, plan_without_steps)), Ok(expected)) = (read, &expected) else {
                    continue;
                };
                assert_eq!(&line, expected, "{text}");
                let wanted = expected["kind"] == "plan"
                    && expected["steps"].as_array().is_none_or(Vec::is_empty);
                assert_eq!(plan_without_steps, wanted, "{text}");
            }
        }
    }

    /// The words say whose ledger a file is of (`fx/manual/` or `fx/auto/`), from its path, and never the account.
    #[test]
    fn the_kind_of_a_ledger_is_said_from_its_place() {
        assert_eq!(kind_of(Path::new("/d/fx/auto/a9/2027-01.ndjson")), "auto");
        assert_eq!(
            kind_of(Path::new("/d/fx/manual/a9/2027-01.ndjson")),
            "manual"
        );
        assert_eq!(kind_of(Path::new("/d/fx/auto/a9")), "auto");
        assert_eq!(
            kind_of(Path::new("/d/fx/manual/auto/2027-01.ndjson")),
            "manual"
        );
        let error = parsed(b"X\n", Path::new("/d/fx/auto/a9/2027-01.ndjson"), true).unwrap_err();
        let (status, answer) = body(Err(unread(error)));
        assert_eq!(status, 503);
        assert_eq!(answer["error"]["words_values"]["kind"], "auto");
        assert!(!answer.to_string().contains("a9"), "{answer}");
    }

    /// A plan the process that wrote it stopped on between its line and the line that says it is sent sent nothing (the line is
    /// written first). In a ledger with no line left out as cut off, a Service that started again does not send it, at any time after the
    /// press: it stops it (`PLAN_RESTARTED`). (In one a line was left out of, it is looked for first.)
    #[test]
    fn a_plan_stopped_on_before_it_was_sent_is_not_sent_by_a_service_started_again() {
        for after_ms in [1_000, PLAN_MOST_MS - 1_000, PLAN_MOST_MS + 1_000] {
            let desk = Desk::new();
            let (_, plan) = desk.arm(buy(None));
            desk.press(&plan);
            let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
            let month = ledger.months().unwrap().pop().unwrap();
            let text = std::fs::read_to_string(&month).unwrap();
            let first = text.lines().next().unwrap();
            assert!(first.contains("\"kind\":\"plan\""));
            std::fs::write(&month, format!("{first}\n")).unwrap();
            // The mark holds the length at the line that says it is sent: a stop before it has none.
            let _ = std::fs::remove_dir_all(desk.dir.path().join("ledger-made"));
            forgotten(&ledger.dir);
            lock(&KEEP).fresh.clear();
            desk.fake.orders.borrow_mut().clear();
            desk.fake.calls.borrow_mut().clear();
            desk.later(after_ms);
            desk.tick();
            assert!(!ledger.has_cut());
            assert!(desk.fake.placed().is_empty(), "after {after_ms}");
            let plans = desk.orders();
            assert_eq!(plans["plans"][0]["state"], "STOPPED", "{plans}");
            assert_eq!(plans["plans"][0]["stopped"]["code"], "PLAN_RESTARTED");
        }
    }

    /// A manual ledger with a damaged line at rest (no plan open): the light look of the worker finds it, as it finds a file it
    /// cannot read, when the ledger is small enough to be kept; a larger ledger is found by the next read of the orders.
    #[test]
    fn a_damaged_line_is_found_by_the_light_look_of_a_ledger_that_is_kept() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let month = ledger.months().unwrap().pop().unwrap();
        let sure = std::fs::read_to_string(&month).unwrap();
        std::fs::write(&month, sure.replacen('{', "X", 1)).unwrap();
        forgotten(&ledger.dir);
        assert!(probe_account(
            desk.dir.path(),
            &desk.account,
            T0,
            &|_, _| {},
            &|_| {}
        ));
        let answer = ledger_states(desk.dir.path(), &desk.account);
        let state = serde_json::from_slice::<Value>(&answer.body).unwrap();
        assert_eq!(state["ledgers"]["manual"]["state"], "UNREADABLE");
    }

    /// The month file is put aside and a directory stands in its place: opening it fails with something other than "not
    /// found" (what out of open files and a refused permission do too). Gives where it was put.
    pub(super) fn unreadable(ledger: &Ledger) -> PathBuf {
        let file = ledger.months().unwrap().pop().expect("a month file");
        let aside = file.with_extension("aside");
        std::fs::rename(&file, &aside).unwrap();
        std::fs::create_dir(&file).unwrap();
        aside
    }

    pub(super) fn readable(aside: &Path) {
        let file = aside.with_extension("ndjson");
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(aside, file).unwrap();
    }

    fn unreadable_answer(answer: Result<Arc<Vec<Value>>, Response>) -> (u16, Value) {
        let (status, body) = body(Err(answer.expect_err("the ledger is not read")));
        (status, body["error"]["code"].clone())
    }

    #[test]
    fn a_ledger_that_cannot_be_read_is_an_error_not_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::at(dir.path().join("ledger"), "q");
        // Never written here: there is nothing to read.
        assert!(ledger.lines().ok().unwrap().is_empty());
        assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
        assert_eq!(ledger.lines().ok().unwrap().len(), 1);
        // The month cannot be read: not the lines kept, not none.
        let aside = unreadable(&ledger);
        assert_eq!(
            unreadable_answer(ledger.lines()),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        // Nor after the process was started again (nothing is kept).
        forgotten(&ledger.dir);
        assert_eq!(
            unreadable_answer(ledger.lines()),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        // Readable again: the lines are there.
        readable(&aside);
        assert_eq!(ledger.lines().ok().unwrap().len(), 1);
        // A ledger taken away after it was read or written here is unreadable, not new.
        std::fs::remove_dir_all(&ledger.dir).unwrap();
        assert_eq!(
            unreadable_answer(ledger.lines()),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        // A ledger nothing was written to or read from is empty.
        let fresh = Ledger::at(dir.path().join("another"), "q");
        assert!(fresh.lines().ok().unwrap().is_empty());
        // The limit: after the process starts again a ledger taken away cannot be told from one never written.
        forgotten(&ledger.dir);
        assert!(ledger.lines().ok().unwrap().is_empty());
    }

    /// The manual look of one account (the tick, the log and the person told): a ledger that cannot be read for minutes is
    /// said in the log (once when it begins, once when it ends) and told to the person once, with the words about the
    /// orders left at the broker; and the look is made again.
    #[test]
    fn the_manual_look_of_an_account_tells_a_ledger_that_cannot_be_read_once_and_in_the_log() {
        let desk = Desk::new();
        let (_, id) = desk.arm(buy(None));
        desk.press(&id);
        let told = std::cell::RefCell::new(Vec::<(String, String)>::new());
        let tell = |subject: &str, text: &str| {
            told.borrow_mut()
                .push((subject.to_owned(), text.to_owned()))
        };
        let lines = std::cell::RefCell::new(Vec::<Value>::new());
        let write = |line: Value| lines.borrow_mut().push(line);
        let look = |now: i64| {
            look_account(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                now,
                &tell,
                &write,
            )
        };
        let states = || -> Vec<String> {
            lines
                .borrow()
                .iter()
                .filter(|l| l["event"] == "fx_ledger_unreadable")
                .map(|l| l["state"].as_str().unwrap().to_owned())
                .collect()
        };
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let aside = unreadable(&ledger);
        let t = T0 + 10_000_000;
        assert!(look(t), "a look that failed is made again");
        assert_eq!(states(), ["begin"]);
        assert!(look(t + 5_000));
        assert_eq!(states(), ["begin"], "not at every look");
        assert!(told.borrow().is_empty(), "not told in the first minutes");
        let sent = desk.fake.placed().len();
        // Minutes later: told once, with no pair, price, size or account in it, and with what is left alone at the broker.
        assert!(look(t + LEDGER_UNREAD_TELLS_MS));
        assert!(look(t + LEDGER_UNREAD_TELLS_MS + 60_000));
        let told_now = told.borrow().clone();
        assert_eq!(told_now.len(), 1, "told once: {told_now:?}");
        assert_eq!(told_now[0].0, super::super::auto::LEDGER_UNREAD_SUBJECT);
        assert!(told_now[0].1.contains("取り消しも付け直しもしません"));
        assert!(
            lines
                .borrow()
                .iter()
                .any(|l| l["event"] == "fx_ledger_unreadable_long")
        );
        // Nothing was sent or taken back while it could not be read.
        assert_eq!(desk.fake.placed().len(), sent);
        // Readable again: it ends, once.
        readable(&aside);
        let back = t + LEDGER_UNREAD_TELLS_MS + 120_000;
        assert!(
            look(back),
            "the time it was not read is still open: the looks go on"
        );
        assert_eq!(
            states(),
            ["begin"],
            "not over at the first look that reads it"
        );
        assert!(look(back + 60_000));
        assert!(
            !look(back + LEDGER_READ_AGAIN_MS),
            "over, and the looks may stop"
        );
        assert_eq!(states(), ["begin", "end"]);
        assert_eq!(told.borrow().len(), 1);
    }

    #[test]
    fn no_order_is_sent_or_planned_while_the_ledger_cannot_be_read() {
        let desk = Desk::new();
        desk.fake.lose_answer.set(true);
        let (_, first) = desk.arm(buy(None));
        let (_, second) = desk.arm(buy(None));
        desk.press(&first);
        assert_eq!(desk.fake.placed().len(), 1);
        // The first one's result is not known. The ledger cannot be read: the second is not sent, as it was not when it could.
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let aside = unreadable(&ledger);
        let code = |(status, answer): (u16, Value)| (status, answer["error"]["code"].clone());
        assert_eq!(
            code(desk.press(&second)),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        assert_eq!(
            code(desk.arm(buy(None))),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        // The looks do not judge a plan from an unread ledger either.
        let look = tick(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            desk.fake.now.get(),
            &none,
        );
        assert!(look.is_err());
        assert!(
            held(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                desk.fake.now.get()
            )
            .is_err()
        );
        // The process is started again meanwhile: still not.
        forgotten(&ledger.dir);
        assert_eq!(
            code(desk.press(&second)),
            (503, json!("FX_LEDGER_UNREADABLE"))
        );
        assert_eq!(desk.fake.placed().len(), 1);
        // Readable again: the first is looked at again, and the second is not sent over it.
        readable(&aside);
        assert_eq!(code(desk.press(&second)), (409, json!("FX_PLAN_BUSY")));
        assert_eq!(desk.fake.placed().len(), 1);
    }
}

/// 2026-12-31: a ledger whose mark ("it was made") is there and whose lines are gone is not an empty ledger, in a Service that was
/// started again either: nothing is sent or judged from it until the person has made it again.
mod made {
    use super::*;

    fn code(answer: (u16, Value)) -> (u16, Value) {
        (answer.0, answer.1["error"]["code"].clone())
    }

    fn mark(desk: &Desk, kind: &str) -> PathBuf {
        desk.dir
            .path()
            .join("ledger-made")
            .join(format!("{kind}-{}.json", desk.account.account_id))
    }

    fn states(desk: &Desk) -> Value {
        let answer = ledger_states(desk.dir.path(), &desk.account);
        serde_json::from_slice::<Value>(&answer.body).unwrap()["ledgers"].clone()
    }

    fn restart_with(desk: &Desk, kind: &str, confirmed: bool, accept_open: bool) -> (u16, Value) {
        let log = |_: Value| {};
        body(ledger_restart(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            &json!({"kind": kind, "human_confirmed": confirmed, "accept_open": if accept_open { crate::fx_orders::seen_now(&desk.fake, &desk.account) } else { Value::Null }}),
            desk.fake.now.get(),
            &log,
        ))
    }

    fn restart(desk: &Desk, kind: &str, confirmed: bool) -> (u16, Value) {
        restart_with(desk, kind, confirmed, false)
    }

    /// The restart as a person makes it: the first press reads the broker and is told to wait, the next after the wait goes through.
    fn restart_after_wait(desk: &Desk, kind: &str, accept_open: bool) -> (u16, Value) {
        let first = restart_with(desk, kind, true, accept_open);
        assert!([409, 200].contains(&first.0), "{first:?}");
        if first.0 == 200 {
            return first;
        }
        desk.later(RESTART_AFTER_READ_MS + 1);
        restart_with(desk, kind, true, accept_open)
    }

    /// The folder `fx/` is taken away, and the process is started again (it remembers nothing).
    fn gone(desk: &Desk) {
        std::fs::remove_dir_all(desk.dir.path().join("fx")).unwrap();
        forgotten(&Ledger::new(desk.dir.path(), &desk.account.account_id).dir);
    }

    /// The person's restart of a ledger that was made and is gone has looked at what the broker holds: the orders after it are not
    /// stopped for the same thing again.
    #[test]
    fn a_restart_the_person_made_is_a_check_of_the_broker() {
        let desk = Desk::unreviewed();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        assert!(behind::is_reviewed(&ledger), "nothing held: it passed");
        // The Service started again, and the ledger is gone.
        behind::forget_account(&desk.dir.path().join("fx").join(&desk.account.account_id));
        gone(&desk);
        assert!(!behind::is_reviewed(&ledger));
        let (status, answer) = restart_after_wait(&desk, "manual", true);
        assert_eq!(
            (status, &answer["restarted"]),
            (200, &json!(true)),
            "{answer}"
        );
        assert!(behind::is_reviewed(&ledger));
    }

    /// QV scenario 4: the result of the first order is not known, the Service is started again, the ledger is gone, and a second
    /// order is pressed: it is not sent, as it is not while the ledger is there.
    #[test]
    fn a_made_ledger_that_is_gone_after_a_restart_stops_the_orders() {
        let desk = Desk::new();
        desk.fake.lose_answer.set(true);
        let (_, first) = desk.arm(buy(None));
        let (_, second) = desk.arm(buy(None));
        // Not made yet: no mark, and new.
        assert_eq!(states(&desk)["manual"]["state"], "NEW");
        assert!(!mark(&desk, "manual").exists());
        desk.press(&first);
        assert_eq!(desk.fake.placed().len(), 1);
        assert!(
            mark(&desk, "manual").exists(),
            "the mark is written with the first line"
        );
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        gone(&desk);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        assert!(
            states(&desk)["manual"]["since"].is_null(),
            "the worker has not looked yet"
        );
        // The worker looks: when it first found it so is told.
        let seen = std::cell::RefCell::new(Vec::<Value>::new());
        let write = |line: Value| seen.borrow_mut().push(line);
        let tell = |_: &str, _: &str| {};
        let at = desk.fake.now.get();
        assert!(look_account(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            at,
            &tell,
            &write
        ));
        assert!(
            seen.borrow()
                .iter()
                .any(|l| l["event"] == "fx_ledger_unreadable" && l["why"] == "missing"),
            "{seen:?}"
        );
        assert_eq!(states(&desk)["manual"]["since"], json!(at));
        assert_eq!(code(desk.press(&second)), (503, json!("FX_LEDGER_MISSING")));
        assert_eq!(code(desk.arm(buy(None))), (503, json!("FX_LEDGER_MISSING")));
        assert!(
            desk.tick_fails(),
            "the look does not judge from a gone ledger"
        );
        assert_eq!(desk.fake.placed().len(), 1, "no second order");
    }

    /// The folder is there and has no month (emptied): the same.
    #[test]
    fn a_made_ledger_whose_folder_was_emptied_is_missing_too() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        for month in ledger.months().unwrap() {
            std::fs::remove_file(month).unwrap();
        }
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        assert_eq!(code(desk.arm(buy(None))), (503, json!("FX_LEDGER_MISSING")));
    }

    /// A ledger made before the marks were has its mark made at the first look, and nothing is stopped for it.
    #[test]
    fn a_ledger_made_before_the_marks_gets_its_mark_and_is_not_stopped() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        std::fs::remove_dir_all(desk.dir.path().join("ledger-made")).unwrap();
        forgotten(&Ledger::new(desk.dir.path(), &desk.account.account_id).dir);
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        assert!(mark(&desk, "manual").exists());
        // And now it is gone: stopped.
        gone(&desk);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
    }

    /// A mark that cannot be written stops the order before it is sent: the folder of the marks is a file here.
    #[test]
    fn no_order_is_sent_when_the_mark_cannot_be_written() {
        let desk = Desk::new();
        std::fs::write(desk.dir.path().join("ledger-made"), b"in the way").unwrap();
        let (status, _) = desk.arm(buy(None));
        assert_ne!(status, 200, "not even a plan is written");
        assert_eq!(desk.fake.placed().len(), 0);
        // The mark is put before the line: no line is left that a look could send from.
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        assert!(!ledger.dir.exists(), "no line was written");
        // Nor by the person's mark of a binding (a line of the ledger as well).
        let adopt = super::super::auto::adopted(
            desk.dir.path(),
            &desk.account.account_id,
            ("USD_JPY", &json!({"id": "s1"})),
            None,
            T0,
        );
        assert!(adopt.is_err());
        assert!(!ledger.dir.exists());
        // The ledger is not found "not made" where the place of the marks cannot be looked at (on Windows a file of that name
        // answers "not found" for what is under it): it is an error, not a first start.
        assert!(made(&ledger.dir).is_err());
        assert!(ledger.months().is_err());
        // Put right: nothing stands in the way of the next plan, and it is sent (no plan was left behind to hold it).
        std::fs::remove_file(desk.dir.path().join("ledger-made")).unwrap();
        let (status, plan) = desk.arm(buy(None));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(desk.press(&plan).0, 200);
        assert_eq!(desk.fake.placed().len(), 1);
    }

    /// A line is not written to a ledger that was made and is gone, and no ledger is made again by it: the person's mark of a
    /// binding (put, changed, taken off) writes a line before it reads the ledger, and that must not take the stop away.
    #[test]
    fn a_line_does_not_make_a_gone_ledger_again() {
        let desk = Desk::new();
        let id = desk.account.account_id.clone();
        let auto = super::super::auto::ledger(desk.dir.path(), &id);
        auto.append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        std::fs::remove_dir_all(&auto.dir).unwrap();
        forgotten(&auto.dir);
        let strategy = json!({"id": "s1", "version": 1});
        let put: super::super::auto::Auto = serde_json::from_value(
            json!({"account": id, "size": "100", "cross_pips": "0.3", "marked_at": 1}),
        )
        .unwrap();
        for mark in [Some(&put), None] {
            let answer =
                super::super::auto::adopted(desk.dir.path(), &id, ("USD_JPY", &strategy), mark, T0);
            let (status, answer) = body(Err(answer.expect_err("refused")));
            assert_eq!(
                (status, &answer["error"]["code"]),
                (503, &json!("FX_LEDGER_MISSING"))
            );
            assert!(
                answer["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("作り直")
            );
            assert!(!auto.dir.exists(), "the folder was not made again");
            assert!(mark_of(&auto.dir).unwrap().exists(), "the mark stays");
            assert_eq!(states(&desk)["auto"]["state"], "MISSING");
        }
        // The same for a ledger that was written to or read here and is taken away meanwhile.
        let manual = Ledger::new(desk.dir.path(), &id);
        manual
            .append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        std::fs::remove_dir_all(&manual.dir).unwrap();
        assert_eq!(
            manual
                .append(T0, json!({"kind": "note", "n": 2}))
                .err()
                .map(|r| r.status),
            Some(503)
        );
        assert!(!manual.dir.exists());
    }

    /// The person made it again: the ledger starts empty, orders go on, and the mark is made again with the first line. Not
    /// while the ledger is there, and not without the person's word.
    #[test]
    fn the_ledger_is_made_again_only_when_it_is_missing_and_the_person_says_so() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        // There: not made again.
        let (status, answer) = restart(&desk, "manual", true);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (409, &json!("FX_LEDGER_NOT_MISSING"))
        );
        assert!(mark(&desk, "manual").exists());
        gone(&desk);
        // Not said by the person.
        assert_eq!(restart(&desk, "manual", false).0, 400);
        assert_eq!(restart(&desk, "other", true).0, 400);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        // The other ledger (auto) was never made: it is not stopped, and cannot be made again.
        assert_eq!(states(&desk)["auto"]["state"], "NEW");
        assert_eq!(restart(&desk, "auto", true).0, 409);
        // The broker is read. What it holds is told first (the first order made a position there).
        let (status, answer) = restart(&desk, "manual", true);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (409, &json!("FX_LEDGER_BROKER_HOLDS"))
        );
        assert!(answer["positions"].as_u64().unwrap() + answer["orders"].as_u64().unwrap() > 0);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        // Said again with the held known: a restart waits for what is on its way to the broker, and says how long.
        let (status, answer) = restart_with(&desk, "manual", true, true);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (409, &json!("FX_LEDGER_RESTART_WAIT"))
        );
        assert_eq!(answer["ready_in_ms"], json!(RESTART_AFTER_READ_MS));
        desk.later(RESTART_AFTER_READ_MS - 1_000);
        assert_eq!(
            restart_with(&desk, "manual", true, true).1["ready_in_ms"],
            json!(1_000)
        );
        desk.later(1_000);
        let (status, answer) = restart_with(&desk, "manual", true, true);
        assert_eq!(
            (status, &answer["restarted"]),
            (200, &json!(true)),
            "{answer}"
        );
        assert_eq!(answer["checked"], "NOW_AT_BROKER_ONLY");
        assert!(!mark(&desk, "manual").exists());
        assert_eq!(states(&desk)["manual"]["state"], "NEW");
        // Lines go on, from an empty ledger, and make the mark again. (Not a plan armed here: the clock was moved 30 seconds, and
        // arming prunes the plans other tests have armed, which share the table of plans.)
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        ledger
            .append(desk.fake.now.get(), json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        assert!(mark(&desk, "manual").exists());
        assert_eq!(states(&desk)["manual"]["state"], "OK");
    }

    /// The manual and the auto ledger have a mark each: one gone does not stop the other, and the names of the marks carry the
    /// kind and the account (characters a file name allows on every system).
    #[test]
    fn the_manual_and_the_auto_ledger_have_a_mark_each() {
        let desk = Desk::new();
        let id = desk.account.account_id.clone();
        let manual = Ledger::new(desk.dir.path(), &id);
        let auto = super::super::auto::ledger(desk.dir.path(), &id);
        manual
            .append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        auto.append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        assert!(mark(&desk, "manual").exists() && mark(&desk, "auto").exists());
        let name = mark(&desk, "auto")
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(
            !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']),
            "{name}"
        );
        std::fs::remove_dir_all(&auto.dir).unwrap();
        forgotten(&auto.dir);
        assert_eq!(states(&desk)["auto"]["state"], "MISSING");
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        assert!(manual.lines().is_ok());
        assert_eq!(auto.lines().err().map(|r| r.status), Some(503));
    }

    /// The position is in one month's file and the close sent for it in the next month's: the next month's file cannot be read,
    /// and the whole ledger is unread (not the position alone, which would show no close). Nothing is sent meanwhile.
    #[test]
    fn a_month_that_cannot_be_read_makes_the_whole_ledger_unread() {
        let desk = Desk::new();
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let later = T0 + 40 * 86_400_000;
        ledger
            .append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        ledger
            .append(later, json!({"kind": "note", "n": 2}))
            .ok()
            .unwrap();
        let months = ledger.months().unwrap();
        assert_eq!(months.len(), 2, "{months:?}");
        let file = months[1].clone();
        let aside = file.with_extension("aside");
        std::fs::rename(&file, &aside).unwrap();
        std::fs::create_dir(&file).unwrap();
        forgotten(&ledger.dir);
        let error = ledger.lines().expect_err("the ledger is not read");
        assert_eq!(body(Err(error)).1["error"]["code"], "FX_LEDGER_UNREADABLE");
        // Readable again: all the lines, both months.
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&aside, &file).unwrap();
        assert_eq!(ledger.lines().ok().unwrap().len(), 2);
    }

    /// One month's file taken away while another month's is there: the ledger is missing (the mark names the months lines were
    /// written to). Put back, it is read again; and a restart that goes through takes the month that is gone out and keeps the
    /// other.
    #[test]
    fn one_month_taken_away_while_another_is_there_makes_the_ledger_missing() {
        let desk = Desk::new();
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let later = T0 + 40 * 86_400_000;
        ledger
            .append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        ledger
            .append(later, json!({"kind": "note", "n": 2}))
            .ok()
            .unwrap();
        let months = ledger.months().unwrap();
        let (first, kept) = (months[0].clone(), std::fs::read(&months[0]).unwrap());
        std::fs::remove_file(&first).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        assert_eq!(
            states(&desk)["manual"]["missing_months"],
            json!([month_of(T0)])
        );
        assert_eq!(ledger.lines().err().map(|r| r.status), Some(503));
        // Put back: read again, all of it.
        std::fs::write(&first, &kept).unwrap();
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        assert_eq!(ledger.lines().ok().unwrap().len(), 2);
        // Gone again, and made again by the person (nothing at the broker): the other month stays, the gone one goes out.
        std::fs::remove_file(&first).unwrap();
        forgotten(&ledger.dir);
        let (status, answer) = restart_after_wait(&desk, "manual", false);
        assert_eq!(
            (status, &answer["restarted"]),
            (200, &json!(true)),
            "{answer}"
        );
        assert_eq!(answer["missing_months"], json!([month_of(T0)]));
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        assert_eq!(ledger.lines().ok().unwrap().len(), 1);
    }

    fn mark_text(desk: &Desk, kind: &str) -> String {
        std::fs::read_to_string(mark(desk, kind)).unwrap()
    }

    /// The least length the mark says the month file has, and the month file.
    fn floor_of(desk: &Desk) -> (u64, PathBuf) {
        let mark: Value = serde_json::from_str(&mark_text(desk, "manual")).unwrap();
        let (month, least) = mark["months"]
            .as_object()
            .unwrap()
            .iter()
            .next_back()
            .map(|(m, l)| (m.clone(), l.as_u64().unwrap()))
            .unwrap();
        let file = desk
            .dir
            .path()
            .join("fx/manual")
            .join(&desk.account.account_id)
            .join(format!("{month}.ndjson"));
        (least, file)
    }

    /// The least length is the month file as it was when the line that says the order is sent was synced, and the lines after it
    /// (the answer, the fills) are not in it.
    #[test]
    fn the_mark_has_the_length_of_the_month_file_when_the_order_was_sent() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        let pressed = desk.press(&plan);
        assert_eq!(pressed.0, 200, "{pressed:?}");
        let (least, file) = floor_of(&desk);
        let length = std::fs::metadata(&file).unwrap().len();
        assert!(least > 0 && least < length, "{least} < {length}");
        // The line that says it is sent is the last the floor holds.
        let text = std::fs::read_to_string(&file).unwrap();
        let held: Vec<Value> = text[..least as usize]
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(held.last().unwrap()["set"]["state"], "SENT", "{held:?}");
    }

    /// The lines after the one that says the order is sent are gone (a copy of the file from just then): the month is not
    /// missing (the floor is held), and the order reads as one whose answer is not known: no second order is sent.
    #[test]
    fn lines_after_the_sent_line_gone_leave_an_order_that_is_not_known_and_stop_the_next() {
        let desk = Desk::new();
        let (_, first) = desk.arm(buy(None));
        let (_, second) = desk.arm(buy(None));
        desk.press(&first);
        assert_eq!(desk.fake.placed().len(), 1);
        let (least, file) = floor_of(&desk);
        let bytes = std::fs::read(&file).unwrap();
        std::fs::write(&file, &bytes[..least as usize]).unwrap();
        forgotten(&Ledger::new(desk.dir.path(), &desk.account.account_id).dir);
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        let (status, answer) = desk.press(&second);
        assert_ne!(status, 200, "{answer}");
        assert_eq!(desk.fake.placed().len(), 1, "no second order");
    }

    /// Shorter than the floor (even empty, a file of no bytes) is missing; longer is not.
    #[test]
    fn a_month_file_shorter_than_its_floor_is_missing_and_a_longer_one_is_not() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let (least, file) = floor_of(&desk);
        let bytes = std::fs::read(&file).unwrap();
        let restart_of = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            forgotten(&Ledger::new(desk.dir.path(), &desk.account.account_id).dir);
            states(&desk)["manual"].clone()
        };
        assert_eq!(restart_of(&bytes[..least as usize - 1])["state"], "MISSING");
        let empty = restart_of(&[]);
        assert_eq!(empty["state"], "MISSING");
        assert_eq!(empty["missing_months"].as_array().unwrap().len(), 1);
        assert_eq!(restart_of(&bytes[..least as usize])["state"], "OK");
        let mut longer = bytes.clone();
        longer.extend_from_slice(b"{\"kind\":\"note\",\"at\":1}\n");
        assert_eq!(restart_of(&longer)["state"], "OK");
        // The whole of it, as it was: read again.
        assert_eq!(restart_of(&bytes)["state"], "OK");
    }

    /// A month's place that is a folder has no length to compare with the floor: it is not read, not "short". (A folder is 4096 bytes
    /// here, about 64 on a Mac, 0 on Windows: the floor is made larger than all of them so that the length of a folder cannot pass
    /// as a month here and cannot fail there.)
    #[test]
    fn a_folder_in_place_of_a_month_is_unreadable_whatever_its_length_is() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let original = mark_text(&desk, "manual");
        for floor in [0u64, 1, 100_000] {
            let mut text: Value = serde_json::from_str(&original).unwrap();
            let month = text["months"]
                .as_object()
                .unwrap()
                .keys()
                .next()
                .unwrap()
                .clone();
            text["months"][&month] = json!(floor);
            std::fs::write(mark(&desk, "manual"), text.to_string()).unwrap();
            let aside = super::unread::unreadable(&ledger);
            forgotten(&ledger.dir);
            assert_eq!(states(&desk)["manual"]["state"], "UNREADABLE", "{floor}");
            assert_eq!(
                code(desk.arm(buy(None))),
                (503, json!("FX_LEDGER_UNREADABLE"))
            );
            // Not a ledger to be made again: it is not missing.
            assert_eq!(
                code(restart(&desk, "manual", true)),
                (409, json!("FX_LEDGER_NOT_MISSING"))
            );
            super::unread::readable(&aside);
            std::fs::write(mark(&desk, "manual"), &original).unwrap();
            forgotten(&ledger.dir);
            assert_eq!(states(&desk)["manual"]["state"], "OK");
        }
    }

    /// A wait for a restart that began when the ledger was missing does not carry over to the next time it is missing.
    #[test]
    fn the_wait_of_a_restart_is_forgotten_when_the_ledger_is_not_missing_any_more() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let fx = desk.dir.path().join("fx");
        let aside = desk.dir.path().join("fx.aside");
        std::fs::rename(&fx, &aside).unwrap();
        forgotten(&ledger.dir);
        let first = restart_with(&desk, "manual", true, true);
        assert_eq!(
            code(first.clone()),
            (409, json!("FX_LEDGER_RESTART_WAIT")),
            "{first:?}"
        );
        // It is back (a disk that was not mounted), and looked at: not missing.
        std::fs::rename(&aside, &fx).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        // Long after, it is gone again: the wait is not counted from the read of the time before.
        desk.later(10 * RESTART_AFTER_READ_MS);
        std::fs::rename(&fx, &aside).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(
            code(restart_with(&desk, "manual", true, true)),
            (409, json!("FX_LEDGER_RESTART_WAIT"))
        );
        // And one that went through leaves nothing behind either.
        desk.later(RESTART_AFTER_READ_MS + 1);
        assert_eq!(restart_with(&desk, "manual", true, true).0, 200);
        assert!(lock(&RESTART_READS).get(&ledger.dir).is_none());
    }

    /// What the person accepted is what they were shown: a position that came in during the wait of 30 seconds, one that went, or a
    /// "yes" with no count brings the HOLDS answer again, with what is held now, and nothing is made again.
    #[test]
    fn an_accepted_restart_is_only_for_what_was_shown() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        gone(&desk);
        let ask = |accept: Value| {
            body(ledger_restart(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                &json!({"kind": "manual", "human_confirmed": true, "accept_open": accept}),
                desk.fake.now.get(),
                &|_: Value| {},
            ))
        };
        let (status, shown) = ask(Value::Null);
        assert_eq!(
            (status, &shown["error"]["code"]),
            (409, &json!("FX_LEDGER_BROKER_HOLDS"))
        );
        assert_eq!(shown["positions"], 1);
        let seen = json!({"positions": shown["positions"], "orders": shown["orders"],
            "pairs": shown["pairs"], "ids": shown["ids"]});
        // A "yes" that names nothing is not taken.
        assert_eq!(ask(json!(true)).0, 400);
        assert_eq!(ask(json!({"positions": 1})).0, 409);
        // Accepted as shown: the wait.
        let (status, wait) = ask(seen.clone());
        assert_eq!(
            (status, &wait["error"]["code"]),
            (409, &json!("FX_LEDGER_RESTART_WAIT"))
        );
        // Another position came in meanwhile: the HOLDS again, with the one more.
        desk.later(RESTART_AFTER_READ_MS + 1);
        desk.fake.holds("p9", "EUR_JPY", "BUY", "100", "160.000");
        let (status, again) = ask(seen.clone());
        assert_eq!(
            (status, &again["error"]["code"]),
            (409, &json!("FX_LEDGER_BROKER_HOLDS"))
        );
        assert_eq!(again["positions"], 2);
        assert_eq!(
            states(&desk)["manual"]["state"],
            "MISSING",
            "not made again"
        );
        // One of the same count but another is not what was shown either.
        desk.fake.positions.borrow_mut().remove(0);
        let (status, other) = ask(seen.clone());
        assert_eq!(
            (status, &other["error"]["code"]),
            (409, &json!("FX_LEDGER_BROKER_HOLDS"))
        );
        // Shown what is held now, and said: through.
        let now_seen = json!({"positions": other["positions"], "orders": other["orders"],
            "pairs": other["pairs"], "ids": other["ids"]});
        assert_eq!(ask(now_seen).0, 200);
    }

    /// The orders the broker holds are asked for with no day: one left from an earlier day is open too.
    #[test]
    fn the_orders_held_are_asked_for_with_no_day() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        gone(&desk);
        let _ = restart(&desk, "manual", true);
        let calls = desk.fake.calls.borrow();
        let lists: Vec<&Value> = calls
            .iter()
            .filter(|(m, _)| m == "orders.list")
            .map(|(_, p)| p)
            .collect();
        assert!(!lists.is_empty());
        assert!(lists.iter().all(|p| p["day"].is_null()), "{lists:?}");
    }

    /// The first line of a month that was being written when the Service stopped: the month is `pending`. With no file nothing
    /// was written for it (nothing was sent), so it is dropped and the ledger goes on; with a file it is a month of the ledger.
    #[test]
    fn a_month_that_was_being_started_when_the_service_stopped_is_dropped_or_kept() {
        let desk = Desk::new();
        let id = desk.account.account_id.clone();
        let ledger = Ledger::new(desk.dir.path(), &id);
        std::fs::create_dir_all(desk.dir.path().join("ledger-made")).unwrap();
        // Stopped after the mark and before the line, the first line of all: a new ledger.
        std::fs::write(
            mark(&desk, "manual"),
            br#"{"made_at":1,"months":{},"pending":["2026-12"]}"#,
        )
        .unwrap();
        assert_eq!(states(&desk)["manual"]["state"], "NEW");
        let (status, plan) = desk.arm(buy(None));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(desk.press(&plan).0, 200);
        // Stopped after the line of a month and before the mark settled it.
        ledger
            .append(T0 + 40 * 86_400_000, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        let mut text: Value = serde_json::from_str(&mark_text(&desk, "manual")).unwrap();
        let months = text["months"].as_object_mut().unwrap();
        let later = months.keys().next_back().unwrap().clone();
        months.remove(&later);
        text["pending"] = json!([later]);
        std::fs::write(mark(&desk, "manual"), text.to_string()).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        let settled: Value = serde_json::from_str(&mark_text(&desk, "manual")).unwrap();
        assert!(settled["months"][&later].is_u64(), "{settled}");
        assert_eq!(settled["pending"], json!([]));
        // And that month's file taken away now is missing.
        std::fs::remove_file(ledger.dir.join(format!("{later}.ndjson"))).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
    }

    /// The form of the mark before months were kept: read as "made", and given the months it has; with none, missing. A mark
    /// that cannot be read stops the ledger (it is not "no mark").
    #[test]
    fn a_mark_of_the_form_before_months_is_taken_up_and_a_broken_mark_stops() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        std::fs::write(mark(&desk, "manual"), br#"{"made_at": 5}"#).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "OK");
        let taken: Value = serde_json::from_str(&mark_text(&desk, "manual")).unwrap();
        assert_eq!(taken["months"].as_object().unwrap().len(), 1);
        // No month at all: missing, as before.
        std::fs::write(mark(&desk, "manual"), br#"{"made_at": 5}"#).unwrap();
        std::fs::remove_dir_all(desk.dir.path().join("fx")).unwrap();
        forgotten(&ledger.dir);
        assert_eq!(states(&desk)["manual"]["state"], "MISSING");
        // Broken: not "no mark", and nothing is sent or written.
        for broken in [&b""[..], b"{", b"[]", br#"{"made_at":"x"}"#] {
            std::fs::write(mark(&desk, "manual"), broken).unwrap();
            forgotten(&ledger.dir);
            assert_eq!(states(&desk)["manual"]["state"], "UNREADABLE", "{broken:?}");
            assert_eq!(
                code(desk.arm(buy(None))),
                (503, json!("FX_LEDGER_UNREADABLE"))
            );
        }
        assert_eq!(desk.fake.placed().len(), 1);
    }

    /// The mark cannot be rewritten when the order is to be sent: it is not sent, the plan is stopped (not left waiting), and once
    /// what was in the way is gone the next order goes.
    #[test]
    fn an_order_is_not_sent_when_the_mark_cannot_be_rewritten_and_the_plan_is_stopped() {
        let desk = Desk::new();
        let (_, first) = desk.arm(buy(None));
        let (_, plan) = desk.arm(buy(None));
        assert_eq!(desk.press(&first).0, 200);
        assert_eq!(desk.fake.placed().len(), 1);
        // The place the mark is rewritten through is taken by a folder.
        let tmp = mark(&desk, "manual").with_extension("json.tmp");
        std::fs::create_dir(&tmp).unwrap();
        let (status, pressed) = desk.press(&plan);
        assert_eq!(status, 200, "{pressed}");
        assert_eq!(pressed["state"], "STOPPED", "{pressed}");
        assert_eq!(pressed["stopped"]["code"], "LEDGER_MARK_NOT_WRITTEN");
        // The step has its SENT line (written before the mark) and a line after it that says it was not sent: in the state it
        // returns and in the ledger it is not an order of which nothing is known.
        assert_eq!(pressed["steps"][0]["state"], "SKIPPED", "{pressed}");
        assert_eq!(pressed["steps"][0]["reason"], "NOT_SENT_MARK_NOT_WRITTEN");
        assert_eq!(desk.fake.placed().len(), 1, "nothing more was sent");
        std::fs::remove_dir(&tmp).unwrap();
        let (status, plan) = desk.arm(buy(None));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(desk.press(&plan).0, 200);
        assert_eq!(desk.fake.placed().len(), 2);
    }

    /// A close takes the stop off first (a cancel) and then closes. The mark is needed before the cancel: when it cannot be written
    /// nothing goes out, so the position keeps its stop and no close is left half done.
    #[test]
    fn a_close_whose_mark_cannot_be_written_sends_nothing_and_leaves_the_stop() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
        let tmp = mark(&desk, "manual").with_extension("json.tmp");
        std::fs::create_dir(&tmp).unwrap();
        let (status, pressed) = desk.press(&plan);
        assert_eq!(status, 200, "{pressed}");
        assert_eq!(pressed["stopped"]["code"], "LEDGER_MARK_NOT_WRITTEN");
        assert_eq!(calls_of(&desk, "orders.cancel"), 0, "no cancel went out");
        assert_eq!(closes_placed(&desk), 0);
        assert!(
            pressed["stopped"]["message"]
                .as_str()
                .unwrap()
                .contains("取引先には何も出していません")
        );
        assert!(
            desk.fake
                .orders
                .borrow()
                .iter()
                .any(|o| o["state"] == "PENDING"),
            "the stop still rests"
        );
        // Put right: the next close goes through whole.
        std::fs::remove_dir(&tmp).unwrap();
        desk.later(1_000);
        let (_, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
        let (_, done) = desk.press(&plan);
        assert_eq!(done["state"], "DONE", "{done}");
        assert_eq!(closes_placed(&desk), 1);
    }

    /// After the first thing a plan sent, a mark that cannot be rewritten does not stop the rest: the close follows the cancel (a
    /// position without its stop is the worse of the two), it is said in the log, and what the plan says is not "nothing was sent".
    #[test]
    fn a_close_goes_on_when_the_mark_fails_only_after_its_cancel() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
        let tmp = mark(&desk, "manual").with_extension("json.tmp");
        *desk.fake.block_after_cancel.borrow_mut() = Some(tmp.clone());
        let lines = std::cell::RefCell::new(Vec::<Value>::new());
        let (status, pressed) = body(post(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            &json!({"plan_id": plan["plan_id"], "human_confirmed": true,
                "pressed_at": desk.fake.now.get() - 20}),
            desk.fake.now.get(),
            &|line| lines.borrow_mut().push(line),
        ));
        assert_eq!(status, 200, "{pressed}");
        assert_eq!(pressed["state"], "DONE", "{pressed}");
        assert_eq!(calls_of(&desk, "orders.cancel"), 1);
        assert_eq!(closes_placed(&desk), 1, "the close followed the cancel");
        assert!(
            lines
                .borrow()
                .iter()
                .any(|l| l["event"] == "fx_ledger_mark_not_written"),
            "{:?}",
            lines.borrow()
        );
    }

    /// A mark held open by another program for a moment is waited for a little, and anything else (or too long) is an error.
    #[test]
    fn a_mark_held_for_a_moment_is_waited_for_and_no_other_error_is_tried_again() {
        let slept = std::cell::Cell::new(0u32);
        let sleep = |_: std::time::Duration| slept.set(slept.get() + 1);
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let mut left = 3;
        let done = retried_while_busy(
            || {
                if left > 0 {
                    left -= 1;
                    Err(denied())
                } else {
                    Ok(7)
                }
            },
            &sleep,
        );
        assert_eq!(done.unwrap(), 7);
        assert_eq!(slept.get(), 3);
        // Held for good: it gives up with the error, after the tries (some 140 ms of waits, not more).
        slept.set(0);
        let tries = std::cell::Cell::new(0u32);
        let held: std::io::Result<()> = retried_while_busy(
            || {
                tries.set(tries.get() + 1);
                Err(denied())
            },
            &sleep,
        );
        assert!(held.is_err());
        assert_eq!(tries.get(), BUSY_TRIES);
        assert!(BUSY_WAIT * (BUSY_TRIES - 1) <= std::time::Duration::from_millis(200));
        // Another error is not tried again.
        slept.set(0);
        let other: std::io::Result<()> = retried_while_busy(
            || Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
            &sleep,
        );
        assert!(other.is_err());
        assert_eq!(slept.get(), 0);
    }

    /// While a month is missing, no line is written, the binding's mark included, and the mark of the ledger stays as it was.
    #[test]
    fn a_month_that_is_missing_is_not_made_up_by_a_line_and_the_mark_stays() {
        let desk = Desk::new();
        let id = desk.account.account_id.clone();
        let auto = super::super::auto::ledger(desk.dir.path(), &id);
        auto.append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        auto.append(T0 + 40 * 86_400_000, json!({"kind": "note", "n": 2}))
            .ok()
            .unwrap();
        let before = mark_text(&desk, "auto");
        let first = auto.months().unwrap().remove(0);
        std::fs::remove_file(first).unwrap();
        forgotten(&auto.dir);
        let strategy = json!({"id": "s1", "version": 1});
        for _ in 0..2 {
            let answer = super::super::auto::adopted(
                desk.dir.path(),
                &id,
                ("USD_JPY", &strategy),
                None,
                T0 + 40 * 86_400_000,
            );
            assert_eq!(
                body(Err(answer.expect_err("refused"))).1["error"]["code"],
                "FX_LEDGER_MISSING"
            );
            assert_eq!(mark_text(&desk, "auto"), before, "the mark is as it was");
        }
        assert_eq!(states(&desk)["auto"]["state"], "MISSING");
    }

    /// What the mark adds to one order, measured (`cargo test --release -- --ignored --nocapture what_the_mark_adds`): the rewrite
    /// before an order is sent (`seal`), and the check of the months at each read (`months`), with a ledger of some size.
    #[test]
    #[ignore]
    fn what_the_mark_adds_to_an_order() {
        let desk = Desk::new();
        let id = desk.account.account_id.clone();
        let ledger = Ledger::new(desk.dir.path(), &id);
        let line = json!({"kind": "note", "text": "x".repeat(200)});
        for n in 0..4_000 {
            ledger.append_behind(T0 + n, line.clone()).ok().unwrap();
        }
        ledger.append(T0 + 4_000, line.clone()).ok().unwrap();
        let stats = |mut times: Vec<f64>| {
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            (times[times.len() / 2], times[times.len() - 1])
        };
        let mut seals = Vec::new();
        let mut appends = Vec::new();
        let mut months = Vec::new();
        for n in 0..300 {
            let at = T0 + 5_000 + n;
            let started = std::time::Instant::now();
            ledger.append(at, line.clone()).ok().unwrap();
            appends.push(started.elapsed().as_secs_f64() * 1e3);
            let started = std::time::Instant::now();
            ledger.seal(at).unwrap();
            seals.push(started.elapsed().as_secs_f64() * 1e3);
            let started = std::time::Instant::now();
            ledger.months().unwrap();
            months.push(started.elapsed().as_secs_f64() * 1e3);
        }
        let ((am, ax), (sm, sx), (mm, mx)) = (stats(appends), stats(seals), stats(months));
        eprintln!("append (synced line): median {am:.3} ms, max {ax:.3} ms");
        eprintln!("seal (mark rewrite): median {sm:.3} ms, max {sx:.3} ms");
        eprintln!("months (listing + mark check): median {mm:.3} ms, max {mx:.3} ms");
    }

    /// A ledger that is not one of the Service's own (a test's, a copy) has no mark and behaves as before.
    #[test]
    fn a_ledger_in_another_place_has_no_mark() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::at(dir.path().join("ledger"), "q");
        assert!(mark_of(&ledger.dir).is_none());
        ledger
            .append(T0, json!({"kind": "note", "n": 1}))
            .ok()
            .unwrap();
        assert!(!dir.path().join("ledger-made").exists());
    }

    // ---- A closing order the broker has and the ledger does not know ----

    fn calls_of(desk: &Desk, method: &str) -> usize {
        desk.fake
            .calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }

    /// The restart as a person makes it, and the clock put back after the wait: `arm` throws out the plans of any desk whose time has
    /// passed, in all the tests at once (they share the table of them), so no test arms after the clock was moved on by half a minute.
    fn restart_and_back(desk: &Desk, accept_open: bool) -> (u16, Value) {
        let was = desk.fake.now.get();
        let answer = restart_after_wait(desk, "manual", accept_open);
        desk.fake.now.set(was);
        for quote in desk.fake.quotes.borrow_mut().values_mut() {
            quote.at = was;
        }
        answer
    }

    fn protect(position: &str) -> Value {
        json!({"pair": "USD_JPY", "action": "protect", "position": position,
            "stop_pips": "20", "take_price": "149.5"})
    }

    fn refused_as(answer: &(u16, Value)) -> (u16, Value) {
        (answer.0, answer.1["error"]["code"].clone())
    }

    /// A stop and take-profit put by hand; the ledger is gone and made again; pressing protect again would put a second one
    /// that closes the same position. It is not sent (and nothing is cancelled); the person is told.
    #[test]
    fn a_stop_is_not_put_beside_one_the_broker_has_after_the_ledger_was_made_again() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (status, plan) = desk.arm(protect("p9"));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        assert_eq!(desk.fake.placed().len(), 1);
        gone(&desk);
        let (status, answer) = restart_and_back(&desk, true);
        assert_eq!(status, 200, "{answer}");
        // The ledger does not know the order now: the position shows no protection.
        assert!(desk.held()["positions"][0]["protect"].is_null());
        let answer = desk.arm(protect("p9"));
        assert_eq!(refused_as(&answer), (409, json!("FX_GUARD_AT_BROKER")));
        let said = answer.1["error"]["message"].as_str().unwrap();
        assert!(
            said.contains("この建玉の決済の注文（損切り・利確）が1件待っています"),
            "{said}"
        );
        assert!(
            said.contains("取り消してから、付け直してください"),
            "{said}"
        );
        assert_eq!(answer.1["error"]["words_code"], "GUARD_AT_BROKER_OF");
        assert_eq!(answer.1["error"]["words_values"], json!({"count": 1}));
        assert_eq!(desk.fake.placed().len(), 1, "no second order");
        assert_eq!(calls_of(&desk, "orders.cancel"), 0, "and nothing taken off");
    }

    /// With the ledger there the replacement is as it was: the one it knows is taken off, then the new one is put.
    #[test]
    fn a_stop_the_ledger_knows_is_replaced_as_before() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (_, plan) = desk.arm(protect("p9"));
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        let (status, plan) = desk.arm(protect("p9"));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(plan["steps"][0]["kind"], "CANCEL");
        assert_eq!(plan["warnings"], json!([]));
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        assert_eq!(calls_of(&desk, "orders.cancel"), 1);
        assert_eq!(desk.fake.placed().len(), 2);
    }

    /// Ordinary use is not held back: two positions of one pair, each with its own stop the ledger knows; a position with none.
    #[test]
    fn what_the_ledger_knows_does_not_stop_a_protect() {
        let desk = Desk::new();
        for id in ["p1", "p2", "p3"] {
            desk.fake.holds(id, "USD_JPY", "SELL", "100", "150.000");
        }
        for id in ["p1", "p2", "p3"] {
            let (status, plan) = desk.arm(protect(id));
            assert_eq!(status, 200, "{id}: {plan}");
            assert_eq!(desk.press(&plan).1["state"], "DONE", "{id}");
        }
        assert_eq!(desk.fake.placed().len(), 3);
        // Taking them off, or putting the same again, is the same.
        let (status, plan) = desk.arm(protect("p2"));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        // A stop-only protect of a long position beside the shorts' stops: the other way round, not the same side.
        desk.fake.holds("p4", "USD_JPY", "BUY", "100", "150.000");
        let (status, plan) = desk.arm(
            json!({"pair": "USD_JPY", "action": "protect", "position": "p4",
            "stop_price": "149.5"}),
        );
        assert_eq!(status, 200, "{plan}");
    }

    /// A closing order of the broker's that names another position is not this position's; one that names nothing may be.
    #[test]
    fn an_order_for_another_position_is_let_by_and_one_that_names_none_is_not() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "SELL", "100", "150.000");
        desk.fake.holds("p2", "USD_JPY", "SELL", "100", "150.000");
        let theirs = |close: Value| {
            let mut order = json!({"client_id": "outside-1", "instrument": {"market": "FX", "symbol": "USD_JPY"},
                "side": "BUY", "quantity": "100", "order_type": {"kind": "STOP", "stop_price": "150.5"},
                "position_effect": "CLOSE", "state": "PENDING", "filled_quantity": "0"});
            if !close.is_null() {
                order["close"] = close;
            }
            order
        };
        desk.fake.orders.borrow_mut().push(theirs(
            json!({"positions": [{"id": "p2", "quantity": "100"}]}),
        ));
        let (status, plan) = desk.arm(protect("p1"));
        assert_eq!(
            status, 200,
            "another position's order is not in the way: {plan}"
        );
        // For p2 it is the position's own: refused.
        let answer = desk.arm(protect("p2"));
        assert_eq!(refused_as(&answer), (409, json!("FX_GUARD_AT_BROKER")));
        // The record names no position: it may be this one's, and it is not put beside.
        desk.fake.orders.borrow_mut().clear();
        desk.fake.orders.borrow_mut().push(theirs(Value::Null));
        let answer = desk.arm(protect("p1"));
        assert_eq!(refused_as(&answer), (409, json!("FX_GUARD_AT_BROKER")));
        let said = answer.1["error"]["message"].as_str().unwrap();
        assert!(said.contains("決済の注文かもしれない注文が1件"), "{said}");
        assert!(
            said.contains("別の建玉の物なら、この建玉の損切り・利確は取引先の画面で付けてください"),
            "{said}"
        );
        assert_eq!(answer.1["error"]["words_code"], "GUARD_AT_BROKER_MAYBE");
        // A new order that opens (not a closing one), a market order, one the same way, another pair, one that is done: none of them.
        let mut others = Vec::new();
        for edit in [
            json!({"position_effect": "OPEN"}),
            json!({"order_type": {"kind": "MARKET"}}),
            json!({"side": "SELL"}),
            json!({"instrument": {"market": "FX", "symbol": "EUR_JPY"}}),
            json!({"state": "CANCELLED"}),
            json!({"state": "FILLED"}),
        ] {
            let mut order = theirs(Value::Null);
            for (k, v) in edit.as_object().unwrap() {
                order[k] = v.clone();
            }
            others.push(order);
        }
        *desk.fake.orders.borrow_mut() = others;
        let (status, plan) = desk.arm(protect("p1"));
        assert_eq!(status, 200, "{plan}");
    }

    /// The legs of a limit with its stop that filled (an automatic entry's, say) are a guard too: of the position its fill
    /// opened, which the record names in its fills.
    #[test]
    fn the_resting_legs_of_a_filled_entry_are_in_the_way_of_its_own_position_only() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.000");
        desk.fake.holds("p2", "USD_JPY", "BUY", "100", "150.000");
        let entry = |position: Option<&str>| {
            let mut order = json!({"client_id": "entry-1", "instrument": {"market": "FX", "symbol": "USD_JPY"},
                "side": "BUY", "quantity": "100", "order_type": {"kind": "LIMIT", "price": "150"},
                "position_effect": "OPEN", "protect": {"stop_price": "149.5"}, "state": "FILLED",
                "filled_quantity": "100",
                "x-legs": [{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "ORDERED"}]});
            if let Some(id) = position {
                order["x-fills"] = json!([{"fill_id": "f1", "position_id": id}]);
            }
            order
        };
        let stop = |id: &str| json!({"pair": "USD_JPY", "action": "protect", "position": id, "stop_price": "149.4"});
        *desk.fake.orders.borrow_mut() = vec![entry(Some("p1"))];
        assert_eq!(
            refused_as(&desk.arm(stop("p1"))),
            (409, json!("FX_GUARD_AT_BROKER"))
        );
        assert_eq!(desk.arm(stop("p2")).0, 200, "its fill opened the other one");
        // The record does not say which position: it may be either.
        *desk.fake.orders.borrow_mut() = vec![entry(None)];
        assert_eq!(
            refused_as(&desk.arm(stop("p2"))),
            (409, json!("FX_GUARD_AT_BROKER"))
        );
        // Its legs are gone: not in the way.
        let mut done = entry(Some("p1"));
        done["x-legs"] = json!([{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "CANCELED"}]);
        *desk.fake.orders.borrow_mut() = vec![done];
        assert_eq!(desk.arm(stop("p1")).0, 200);
    }

    /// The list of the broker's orders cannot be read: a stop is not put on a guess (the safe side), and a close still goes.
    #[test]
    fn when_the_orders_cannot_be_read_a_stop_is_not_put_and_a_close_is_told() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        desk.fake.list_fails.set(true);
        let answer = desk.arm(protect("p9"));
        assert_eq!(refused_as(&answer), (503, json!("FX_ORDERS_UNREAD")));
        assert!(
            answer.1["error"]["message"]
                .as_str()
                .unwrap()
                .contains("何も出していません")
        );
        // Taking the guards off puts nothing and is not held back for the read.
        let (status, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p9", "size": "100"}));
        assert_eq!(status, 200, "{plan}");
        assert!(
            plan["warnings"][0]["message"]
                .as_str()
                .unwrap()
                .contains("読めなかった"),
            "{plan}"
        );
        desk.fake.list_fails.set(false);
        let (status, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p9", "size": "100"}));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(plan["warnings"], json!([]));
    }

    /// A close is not held back for an order the ledger does not know; it is told that one rests, and nothing is cancelled for it.
    #[test]
    fn a_close_is_told_of_a_stop_the_ledger_does_not_know() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (_, plan) = desk.arm(protect("p9"));
        desk.press(&plan);
        gone(&desk);
        assert_eq!(restart_and_back(&desk, true).0, 200);
        let (status, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p9", "size": "100"}));
        assert_eq!(status, 200, "{plan}");
        let said = plan["warnings"][0]["message"].as_str().unwrap();
        assert!(
            said.contains("1件待っています") && said.contains("取り消しません"),
            "{said}"
        );
        assert_eq!(
            plan["steps"].as_array().unwrap().len(),
            1,
            "only the close: {plan}"
        );
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        assert_eq!(calls_of(&desk, "orders.cancel"), 0);
    }

    /// Between the two presses an order appears at the broker (put at its screen): at the press the list is read again and nothing is
    /// sent, the stop the ledger knows is not taken off, and the plan says why.
    #[test]
    fn an_order_that_appears_before_the_press_stops_the_plan_before_anything_is_sent() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (_, first) = desk.arm(protect("p9"));
        assert_eq!(desk.press(&first).1["state"], "DONE");
        let (status, plan) = desk.arm(protect("p9"));
        assert_eq!(status, 200, "{plan}");
        assert_eq!(plan["steps"][0]["kind"], "CANCEL");
        desk.fake
            .orders
            .borrow_mut()
            .push(json!({"client_id": "outside-1",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100",
            "order_type": {"kind": "STOP", "stop_price": "150.5"}, "position_effect": "CLOSE",
            "close": {"positions": [{"id": "p9", "quantity": "100"}]},
            "state": "PENDING", "filled_quantity": "0"}));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{pressed}");
        assert_eq!(pressed["stopped"]["code"], "GUARD_AT_BROKER");
        assert_eq!(pressed["words_code"], "GUARD_AT_BROKER_OF");
        assert_eq!(pressed["words_values"], json!({"count": 1}));
        assert_eq!(desk.fake.placed().len(), 1, "no second stop");
        assert_eq!(
            calls_of(&desk, "orders.cancel"),
            0,
            "the known stop stays on"
        );
        assert!(
            pressed["steps"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["state"] == "SKIPPED"),
            "{pressed}"
        );
        // The list cannot be read at the press: the same, with its own word.
        let (status, plan) = {
            desk.fake.orders.borrow_mut().pop();
            desk.arm(protect("p9"))
        };
        assert_eq!(status, 200, "{plan}");
        desk.fake.list_fails.set(true);
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["stopped"]["code"], "GUARD_UNREAD", "{pressed}");
        assert_eq!(desk.fake.placed().len(), 1);
        assert_eq!(calls_of(&desk, "orders.cancel"), 0);
    }

    /// At the press the broker's positions cannot be read: that is not the position gone. Nothing is sent, the stop the ledger knows
    /// is not taken off, and the plan says so with the words' code.
    #[test]
    fn when_the_positions_cannot_be_read_at_the_press_nothing_is_sent() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (_, first) = desk.arm(protect("p9"));
        assert_eq!(desk.press(&first).1["state"], "DONE");
        let (status, plan) = desk.arm(protect("p9"));
        assert_eq!(status, 200, "{plan}");
        desk.fake.positions_fail.set(true);
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{pressed}");
        assert_eq!(pressed["stopped"]["code"], "GUARD_UNREAD");
        assert_eq!(pressed["words_code"], "GUARD_UNREAD");
        assert_eq!(desk.fake.placed().len(), 1, "no second stop");
        assert_eq!(
            calls_of(&desk, "orders.cancel"),
            0,
            "the known stop stays on"
        );
    }

    /// The position is gone at the press (closed meanwhile): the check lets the plan go on, and the broker's refusal of a stop for
    /// a position that is not there stops it.
    #[test]
    fn when_the_position_is_gone_at_the_press_the_broker_refusal_stops_the_plan() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (status, plan) = desk.arm(protect("p9"));
        assert_eq!(status, 200, "{plan}");
        desk.fake.positions.borrow_mut().clear();
        desk.fake.refuse_guards.set(1);
        let (_, pressed) = desk.press(&plan);
        assert_eq!(pressed["state"], "STOPPED", "{pressed}");
        assert_eq!(pressed["stopped"]["code"], "PROTECT_NOT_ATTACHED");
    }

    /// The broker's list as a provider that lists one row a leg gives it: no `close`, no position, no `x-legs`, the order's kind not
    /// said; the legs of a filled IFDOCO are two rows of one parent. They are counted as what may be for the position (two), and
    /// a stop is not put beside them.
    #[test]
    fn rows_a_leg_that_name_no_position_are_counted_as_may_be_this_ones() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.000");
        let leg = |id: &str| {
            json!({"client_id": id, "broker_order_id": "R1", "instrument": {"market": "FX", "symbol": "USD_JPY"},
                "side": "SELL", "quantity": "100", "position_effect": "CLOSE", "state": "PENDING", "filled_quantity": "0"})
        };
        *desk.fake.orders.borrow_mut() = vec![leg("g1"), leg("g2")];
        let answer = desk.arm(json!({"pair": "USD_JPY", "action": "protect", "position": "p1", "stop_price": "149.4"}));
        assert_eq!(refused_as(&answer), (409, json!("FX_GUARD_AT_BROKER")));
        assert_eq!(answer.1["error"]["words_code"], "GUARD_AT_BROKER_MAYBE");
        assert_eq!(answer.1["error"]["words_values"], json!({"count": 2}));
    }

    /// A provider that says the legs of a filled IFDOCO only in the record of the parent order (with the broker's number of it, and
    /// no row of the legs beside it, as the synthetic broker does): the legs are counted, a stop is not put beside them, and the
    /// confirmation counts them in `guards`.
    #[test]
    fn legs_said_only_in_the_parent_record_are_counted_with_the_brokers_number_too() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.000");
        let parent = json!({"client_id": "e1", "broker_order_id": "R1", "state": "FILLED",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100",
            "position_effect": "OPEN", "filled_quantity": "100",
            "x-legs": [{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "ORDERED"}]});
        *desk.fake.orders.borrow_mut() = vec![parent];
        let stop = json!({"pair": "USD_JPY", "action": "protect", "position": "p1", "stop_price": "149.4"});
        let answer = desk.arm(stop);
        assert_eq!(refused_as(&answer), (409, json!("FX_GUARD_AT_BROKER")));
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        gone(&desk);
        let (status, shown) = restart_with(&desk, "manual", true, false);
        assert_eq!(status, 409, "{shown}");
        assert_eq!(shown["guards"], json!(1), "{shown}");
    }

    /// What the provider remembers of a filled IFDOCO whose legs are gone still says its legs rest: the provider marks it
    /// (`x-from_memory`), and a marked record is not counted. An unmarked one, with the same legs, is.
    #[test]
    fn a_record_marked_as_remembered_is_not_counted_and_one_unmarked_is() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.000");
        let mut parent = json!({"client_id": "e1", "broker_order_id": "R1", "state": "FILLED",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100",
            "position_effect": "OPEN", "filled_quantity": "100",
            "x-legs": [{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "ORDERED"}]});
        let stop = json!({"pair": "USD_JPY", "action": "protect", "position": "p1", "stop_price": "149.4"});
        *desk.fake.orders.borrow_mut() = vec![parent.clone()];
        assert_eq!(
            refused_as(&desk.arm(stop.clone())),
            (409, json!("FX_GUARD_AT_BROKER"))
        );
        parent["x-from_memory"] = json!(true);
        *desk.fake.orders.borrow_mut() = vec![parent];
        assert_eq!(desk.arm(stop).0, 200, "marked: not counted");
    }

    fn outside_oco(position: &str) -> Value {
        json!({"client_id": "outside-1", "instrument": {"market": "FX", "symbol": "USD_JPY"},
            "side": "BUY", "quantity": "100", "order_type": {"kind": "OCO", "stop_price": "150.5", "limit_price": "149.5"},
            "position_effect": "CLOSE", "close": {"positions": [{"id": position, "quantity": "100"}]},
            "state": "PENDING", "filled_quantity": "0"})
    }

    /// A position that is not in the ledger and has no stop in it is said not to be known to have none (`stop_known: false`), with
    /// how many closing orders rest at the broker for it; the fields that were there mean what they meant.
    #[test]
    fn a_position_outside_the_ledger_says_that_its_stop_is_not_known() {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let row = || desk.held()["positions"][0].clone();
        let before = row();
        assert_eq!(before["origin"], "outside");
        assert!(before["protect"].is_null());
        assert_eq!(before["stop_known"], json!(false));
        assert_eq!(before["closing_orders_at_broker"], json!(0), "read: none");
        // An order at the broker that the ledger does not know (read again after the kept list is old).
        desk.fake.orders.borrow_mut().push(outside_oco("p9"));
        desk.later(ORDERS_KEPT_MS + 1);
        let after = row();
        assert!(
            after["protect"].is_null(),
            "the field still means the ledger's"
        );
        assert_eq!(after["stop_known"], json!(false));
        assert_eq!(after["closing_orders_at_broker"], json!(1));
        // An order named for another position is not counted.
        desk.fake.orders.borrow_mut()[0] = outside_oco("p1");
        desk.later(ORDERS_KEPT_MS + 1);
        assert_eq!(row()["closing_orders_at_broker"], json!(0));
    }

    /// A position the ledger knows a stop of, or that this program opened, says its stop is known, and no orders are read for it.
    #[test]
    fn a_position_with_a_stop_in_the_ledger_or_opened_by_it_says_the_stop_is_known_and_reads_no_orders()
     {
        let desk = Desk::new();
        desk.fake.holds("p9", "USD_JPY", "SELL", "100", "150.000");
        let (_, plan) = desk.arm(protect("p9"));
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        let whole_lists = || {
            desk.fake
                .calls
                .borrow()
                .iter()
                .filter(|(m, p)| m == "orders.list" && p["client_id"].is_null())
                .count()
        };
        let listed = whole_lists();
        let rows = desk.held()["positions"].clone();
        assert_eq!(
            whole_lists(),
            listed,
            "no list of all the orders read for it"
        );
        assert_eq!(rows[0]["origin"], "outside");
        assert_eq!(rows[0]["protect"]["covered"], json!(true));
        assert_eq!(rows[0]["stop_known"], json!(true));
        assert!(rows[0]["closing_orders_at_broker"].is_null());
        // Opened by this program, with none: the ledger knows it has none.
        let desk = Desk::new();
        let (_, open) = desk.arm(buy(None));
        assert_eq!(desk.press(&open).1["state"], "DONE");
        let rows = desk.held()["positions"].clone();
        let mine = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["origin"] == "qrp")
            .unwrap();
        assert_eq!(mine["stop_known"], json!(true));
        assert!(mine["protect"].is_null());
        assert!(mine["closing_orders_at_broker"].is_null());
    }

    /// A position whose stop the ledger took off and nothing rests on says it is not covered (`covered: false`, not no word).
    #[test]
    fn a_position_whose_stop_was_taken_off_says_it_is_not_covered() {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        desk.fake.refuse_markets.set(1);
        desk.fake.refuse_guards.set(9);
        desk.press(&plan);
        let rows = desk.held()["positions"].clone();
        let row = &rows[0];
        assert_eq!(row["protect"]["covered"], json!(false), "{row}");
        assert_eq!(row["protect"]["size"], json!("0"), "{row}");
        assert_eq!(row["protect"]["client_ids"], json!([]), "{row}");
        assert!(row["protect"]["stop_price"].is_null(), "{row}");
    }

    /// While a line cannot be written to the ledger, the ledger's word on a stop is not the whole of it (`stop_known: false` for a
    /// position with no stop of its own in it), and the ledger says since when it could not be written, until a line is.
    #[test]
    fn a_ledger_that_cannot_be_written_says_so_and_does_not_vouch_for_the_stops() {
        let desk = Desk::new();
        let (_, open) = desk.arm(buy(None));
        assert_eq!(desk.press(&open).1["state"], "DONE");
        let known = |desk: &Desk| desk.held()["positions"][0]["stop_known"].clone();
        let since = |desk: &Desk| {
            let answer: Value =
                serde_json::from_slice(&ledger_states(desk.dir.path(), &desk.account).body)
                    .unwrap();
            answer["ledgers"]["manual"]["not_written_since"].clone()
        };
        assert_eq!(known(&desk), json!(true));
        assert!(since(&desk).is_null());
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        FAIL_WRITES.with(|f| f.set((0, 1)));
        assert!(
            ledger
                .append(desk.fake.now.get(), json!({"kind": "note"}))
                .is_err()
        );
        assert_eq!(known(&desk), json!(false));
        assert_eq!(since(&desk), json!(desk.fake.now.get()));
        // A line is written: it is known again.
        assert!(
            ledger
                .append(desk.fake.now.get() + 1, json!({"kind": "note"}))
                .is_ok()
        );
        assert_eq!(known(&desk), json!(true));
        assert!(since(&desk).is_null());
    }

    /// The broker's orders are read once for the answer however many positions and however often it is asked for (kept for a few
    /// seconds), read again when old or when something was pressed; when they cannot be read the count is null (not 0).
    #[test]
    fn the_orders_read_for_the_answer_about_positions_are_kept_a_few_seconds() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "SELL", "100", "150.000");
        desk.fake.holds("p2", "USD_JPY", "SELL", "100", "150.000");
        let lists = || {
            desk.fake
                .calls
                .borrow()
                .iter()
                .filter(|(m, p)| m == "orders.list" && p["client_id"].is_null())
                .count()
        };
        for _ in 0..3 {
            desk.held();
        }
        assert_eq!(lists(), 1, "once for two positions and three answers");
        desk.later(ORDERS_KEPT_MS - 1_000);
        desk.held();
        assert_eq!(lists(), 1);
        desk.later(2_000);
        desk.held();
        assert_eq!(lists(), 2, "old: read again");
        // A press drops what is kept.
        let (_, plan) = desk.arm(json!({"pair": "USD_JPY", "action": "protect", "position": "p1", "stop_price": "150.4"}));
        assert_eq!(desk.press(&plan).1["state"], "DONE");
        let rows = desk.held()["positions"].clone();
        assert_eq!(rows[1]["closing_orders_at_broker"], json!(0));
        // Unreadable: null, and the answer is still given.
        desk.later(ORDERS_KEPT_MS + 1);
        desk.fake.list_fails.set(true);
        let rows = desk.held()["positions"].clone();
        assert_eq!(rows[1]["stop_known"], json!(false));
        assert!(rows[1]["closing_orders_at_broker"].is_null());
    }

    /// What is kept is bounded: what is old is dropped when something is kept, and counts that would take more than the bound are
    /// not kept (the orders are then read at each answer, and the answer is the same).
    #[test]
    fn the_kept_counts_drop_what_is_old_and_are_held_to_a_bound() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "SELL", "100", "150.000");
        let old = (PathBuf::from("/nowhere/old"), "a0".to_owned());
        lock(&KEPT_ORDERS).insert(
            old.clone(),
            (desk.fake.now.get() - ORDERS_KEPT_MS - 1, None),
        );
        let mine = (
            desk.dir.path().to_path_buf(),
            desk.account.account_id.clone(),
        );
        assert_eq!(
            desk.held()["positions"][0]["closing_orders_at_broker"],
            json!(0)
        );
        assert!(
            !lock(&KEPT_ORDERS).contains_key(&old),
            "the old one is dropped"
        );
        assert!(lock(&KEPT_ORDERS).contains_key(&mine));
        assert!(kept_bytes(&lock(&KEPT_ORDERS)) <= ORDERS_KEPT_BYTES);
        // Positions enough to take more than the bound: not kept, and the answers are the same.
        let big = Desk::new();
        for n in 0..3_000 {
            big.fake
                .holds(&format!("p{n:05}"), "USD_JPY", "SELL", "1", "150.000");
        }
        let rows = big.held()["positions"].clone();
        assert_eq!(rows.as_array().unwrap().len(), 3_000);
        assert_eq!(rows[0]["closing_orders_at_broker"], json!(0));
        let key = (big.dir.path().to_path_buf(), big.account.account_id.clone());
        assert!(
            !lock(&KEPT_ORDERS).contains_key(&key),
            "over the bound: not kept"
        );
    }

    /// The confirmation of the restart tells how many stops of filled entries rest (they are not among the orders), and what the
    /// person has to say back (`accept_open`) is the same as before.
    #[test]
    fn the_restart_counts_the_stops_of_filled_entries_apart_from_the_orders() {
        let desk = Desk::new();
        desk.fake.holds("p1", "USD_JPY", "BUY", "100", "150.000");
        desk.fake.orders.borrow_mut().push(json!({"client_id": "entry-1",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "100",
            "order_type": {"kind": "LIMIT", "price": "150"}, "position_effect": "OPEN",
            "protect": {"stop_price": "149.5"}, "state": "FILLED", "filled_quantity": "100",
            "x-fills": [{"fill_id": "f1", "position_id": "p1"}],
            "x-legs": [{"role": "entry", "status": "EXECUTED"}, {"role": "stop_loss", "status": "ORDERED"}]}));
        let (_, plan) = desk.arm(json!({"pair": "USD_JPY", "action": "protect", "position": "p1", "stop_price": "149.4"}));
        assert_eq!(plan["error"]["code"], "FX_GUARD_AT_BROKER");
        // The ledger is made and gone.
        let (_, buy_plan) = desk.arm(buy(None));
        desk.press(&buy_plan);
        gone(&desk);
        let (status, answer) = restart_with(&desk, "manual", true, false);
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["error"]["code"], "FX_LEDGER_BROKER_HOLDS");
        assert_eq!(answer["guards"], json!(1));
        assert_eq!(
            answer["orders"],
            json!(0),
            "a filled entry is not an open order"
        );
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains("損切り・利確（IFD・IFDOCO の脚）は「未約定の注文」の数に入れていません")
        );
        // What it said is enough to say back (the same fields as before).
        let said = json!({"positions": answer["positions"], "orders": answer["orders"], "pairs": answer["pairs"], "ids": answer["ids"]});
        let first = body(ledger_restart(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            &json!({"kind": "manual", "human_confirmed": true, "accept_open": said}),
            desk.fake.now.get(),
            &|_: Value| {},
        ));
        assert!([200, 409].contains(&first.0), "{first:?}");
        if first.0 == 409 {
            desk.later(RESTART_AFTER_READ_MS + 1);
            let second = body(ledger_restart(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                &json!({"kind": "manual", "human_confirmed": true, "accept_open": said}),
                desk.fake.now.get(),
                &|_: Value| {},
            ));
            assert_eq!(second.0, 200, "{second:?}");
        }
    }
}

/// The ledger cannot be read when the words about the stop are made: the note of the stop is written all the same, and the words say
/// that whether another stop rests on the position is not known (they do not say it is none, and they do not say nothing).
#[test]
fn the_words_about_the_stop_say_when_the_ledger_could_not_be_read() {
    let step = |kind: &str, state: &str, extra: Value| {
        let mut s = json!({"kind": kind, "state": state, "position": "p0"});
        for (k, v) in extra.as_object().unwrap() {
            s[k] = v.clone();
        }
        s
    };
    let plan = PlanState {
        plan: json!({"plan_id": "x", "action": "close"}),
        steps: vec![
            step("CANCEL", "CANCELLED", json!({"cancel": "s0"})),
            step("MARKET", "UNKNOWN", json!({"position_effect": "CLOSE"})),
        ],
        stopped: None,
    };
    let unread = protect_not_put(None, &plan).expect("said");
    assert!(unread.contains("台帳を読めないので"), "{unread}");
    assert!(unread.contains("分かりません"), "{unread}");
    // What the plan's own steps say stays as it was: a stop to put after the fill is not put.
    let waiting = PlanState {
        plan: json!({"plan_id": "y", "action": "open"}),
        steps: vec![step(
            "STOP",
            "PLANNED",
            json!({"position_effect": "CLOSE", "when": "AFTER_FILL"}),
        )],
        stopped: None,
    };
    assert_eq!(
        protect_not_put(None, &waiting),
        protect_not_put(Some(&[]), &waiting)
    );
    // `stop` with the ledger unread (a month file that cannot be read): the note is written, and the words are those of the unread
    // ledger. (A ledger that is gone is not written to: see `a_line_does_not_make_a_gone_ledger_again`.)
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::at(dir.path().join("ledger"), "q");
    assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
    assert_eq!(ledger.lines().ok().unwrap().len(), 1);
    let aside = unread::unreadable(&ledger);
    let mut plan = plan;
    assert!(
        stop(
            &ledger,
            &mut plan,
            // (A later month: the month that cannot be read cannot be written either.)
            T0 + 40 * 86_400_000,
            "ORDER_UNKNOWN",
            "結果が分かりません"
        )
        .is_ok()
    );
    let message = plan.stopped.as_ref().unwrap()["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.starts_with("結果が分かりません。台帳を読めないので"),
        "{message}"
    );
    unread::readable(&aside);
    assert_eq!(
        ledger.lines().ok().unwrap().len(),
        2,
        "the note is in the ledger"
    );
    // The plan's JSON carries the code of those words (a screen in another language says them); nothing is stored for it.
    assert_eq!(plan.json()["words_code"], "LEDGER_UNREAD");
}

/// What the looks say of a ledger that cannot be read, looked at every 30 seconds for `minutes` and found as `found(t)`
/// (t = ms since the first look): the lines the looks gave, as `begin`, `long` and `end`, and whether the time is still open.
fn looks_of(key: &str, minutes: i64, found: &dyn Fn(i64) -> Found) -> (Vec<String>, bool) {
    let mut said = Vec::new();
    let mut open = false;
    let mut t = 0;
    while t <= minutes * 60_000 {
        let (lines, now_open) = ledger_look(key, found(t), T0 + t);
        for line in lines {
            said.push(match line["event"].as_str().unwrap() {
                "fx_ledger_unreadable_long" => "long".to_owned(),
                _ => line["state"].as_str().unwrap().to_owned(),
            });
        }
        open = now_open;
        t += 30_000;
    }
    (said, open)
}

/// The times a ledger could not be read, as the looks count them: one time is one `begin`, at most one `long` (what the person is
/// told of) and one `end`, however it flaps inside, and a look that found nothing out counts for neither.
#[test]
fn a_time_the_ledger_cannot_be_read_is_said_once_however_it_flaps() {
    const MIN: i64 = 60_000;
    // A: unreadable all the time: begin, and the person told once at five minutes; the time stays open.
    let (said, open) = looks_of("manual/x/a", 20, &|_| Found::Unread);
    assert_eq!(said, ["begin", "long"]);
    assert!(open);
    // B: read once in four minutes, unreadable the rest: one time, told once.
    let (said, open) = looks_of("manual/x/b", 60, &|t| {
        if t % (4 * MIN) == 0 && t > 0 {
            Found::Read
        } else {
            Found::Unread
        }
    });
    assert_eq!(said, ["begin", "long"], "B");
    assert!(open);
    // C: read once in six and a half minutes: one time, told once (not nine times).
    let (said, _) = looks_of("manual/x/c", 60, &|t| {
        if t % (6 * MIN + 30_000) == 0 && t > 0 {
            Found::Read
        } else {
            Found::Unread
        }
    });
    assert_eq!(said, ["begin", "long"], "C");
    // D: unreadable, with a look that failed for another reason between (the broker answers 502): that is not a look that
    // read it, and does not set the clock back.
    let (said, _) = looks_of("manual/x/d", 20, &|t| {
        if t % (2 * MIN) == 0 && t > 0 {
            Found::Unknown
        } else {
            Found::Unread
        }
    });
    assert_eq!(said, ["begin", "long"], "D");
    // A blip: not read at one look, read again at once: nothing told, and the time is over when it has been read for the
    // time that it takes (the lines are for the log only).
    let (said, open) = looks_of("manual/x/blip", 20, &|t| {
        if t == 0 { Found::Unread } else { Found::Read }
    });
    assert_eq!(said, ["begin", "end"]);
    assert!(!open);
    // Over, and unreadable again: a new time, told again once.
    let (said, _) = looks_of("manual/x/again", 60, &|t| {
        if (10 * MIN..30 * MIN).contains(&t) {
            Found::Read
        } else {
            Found::Unread
        }
    });
    assert_eq!(said, ["begin", "long", "end", "begin", "long"]);
    // Read, then nothing known for five minutes, then read: not read for the time it takes (only two looks read it).
    let key = "manual/x/unknown-between";
    ledger_look(key, Found::Unread, T0);
    assert!(ledger_look(key, Found::Read, T0 + 30_000).0.is_empty());
    let mut t = 60_000;
    while t <= 60_000 + LEDGER_READ_AGAIN_MS {
        assert!(ledger_look(key, Found::Unknown, T0 + t).0.is_empty());
        t += 30_000;
    }
    assert!(ledger_look(key, Found::Read, T0 + t).0.is_empty(), "no end");
    // Read at every look from there: over once, after the time it takes.
    let mut ends = 0;
    for n in 1..=12 {
        let (lines, _) = ledger_look(key, Found::Read, T0 + t + n * 30_000);
        ends += lines.iter().filter(|l| l["state"] == "end").count();
    }
    assert_eq!(ends, 1);
    // How long the time was: to the last look that could not read it.
    let key = "manual/x/for";
    ledger_look(key, Found::Unread, T0);
    ledger_look(key, Found::Unread, T0 + 100_000);
    assert!(ledger_look(key, Found::Read, T0 + 130_000).0.is_empty());
    let (end, open) = ledger_look(key, Found::Read, T0 + 130_000 + LEDGER_READ_AGAIN_MS);
    assert_eq!(end[0]["state"], "end");
    assert_eq!(end[0]["for_ms"], 100_000);
    assert!(!open);
    // What a look found: only a look that was made through read it.
    let unread: Result<(), Response> = Err(unread(std::io::Error::other("no")));
    let other: Result<(), Response> = Err(Response::error(502, "UPSTREAM", "x"));
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::at(dir.path().join("ledger"), "q");
    assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
    Found::start();
    assert_eq!(Found::of(&Ok(()), &ledger.dir), Found::Read);
    assert_eq!(Found::of(&unread, &ledger.dir), Found::Unread);
    // Failed for another reason before the ledger was read: nothing is known. After it was read: it was read.
    assert_eq!(Found::of(&other, &ledger.dir), Found::Unknown);
    assert!(ledger.lines().is_ok());
    assert_eq!(Found::of(&other, &ledger.dir), Found::Read);
    // Another ledger's read is not this one's, and what was read before the look began is not of the look.
    assert_eq!(
        Found::of(&other, &dir.path().join("another")),
        Found::Unknown
    );
    Found::start();
    assert_eq!(Found::of(&other, &ledger.dir), Found::Unknown);
    // D, the other way: the broker's failure comes after the ledger was read (it is readable): read at every look, so the time
    // is over after the time it takes, not before.
    let (said, open) = looks_of("manual/x/d-after", 20, &|t| {
        if t < 60_000 {
            Found::Unread
        } else {
            Found::Read
        }
    });
    assert_eq!(said, ["begin", "end"]);
    assert!(!open);
    // No account, pair or path in the lines, and the long one is what the person is told of.
    for line in ledger_look("manual/x/a-test", Found::Unread, T0)
        .0
        .into_iter()
        .chain(
            ledger_look(
                "manual/x/a-test",
                Found::Unread,
                T0 + LEDGER_UNREAD_TELLS_MS,
            )
            .0,
        )
    {
        assert!(!line.to_string().contains("a-test"), "{line}");
    }
    assert!(
        super::auto::told_of(&json!({"event": "fx_ledger_unreadable_long"})).is_some()
            && super::auto::told_of(&json!({"event": "fx_ledger_unreadable", "state": "begin"}))
                .is_none()
    );
}

/// A ledger behind the broker (R67), for the orders pressed by hand and the person's check.
mod behind_the_broker {
    use super::*;

    fn stopped(pressed: &Value) -> Value {
        pressed["stopped"].clone()
    }

    fn checked(desk: &Desk, accept: Value) -> (u16, Value) {
        let mut body_ = json!({"account": desk.account.account_id, "human_confirmed": true});
        if !accept.is_null() {
            body_["accept_open"] = accept;
        }
        body(behind::checked(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            &body_,
            desk.fake.now.get(),
            &none,
        ))
    }

    /// A position nobody's ledger explains stops the first order pressed, nothing is sent; the person's check (with the counts
    /// they saw) lets the next go, and the check is asked of again when the Service has started again.
    #[test]
    fn a_pressed_order_is_stopped_for_what_no_ledger_explains_until_the_person_checks() {
        let desk = Desk::unreviewed();
        desk.fake.holds("p7", "EUR_USD", "BUY", "100", "1.1");
        let (_, plan) = desk.arm(buy(None));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(stopped(&pressed)["code"], "LEDGER_BEHIND", "{pressed}");
        assert!(desk.fake.placed().is_empty());
        // Said again, with what it is: and the counts they must name.
        let (status, answer) = checked(&desk, Value::Null);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (409, &json!("FX_LEDGER_BROKER_HOLDS")),
            "{answer}"
        );
        assert_eq!(
            (
                answer["positions"].clone(),
                answer["orders"].clone(),
                answer["executions"].clone()
            ),
            (json!(1), json!(0), json!(0))
        );
        assert_eq!(answer["ids"]["positions"], json!(["p7"]));
        // Counts that are not what is there: not accepted.
        let wrong = json!({"positions": 2, "orders": 0, "executions": 0});
        assert_eq!(checked(&desk, wrong).0, 409);
        // `true` does not say what it was.
        assert_eq!(checked(&desk, json!(true)).0, 400);
        let right = json!({"positions": 1, "orders": 0, "executions": 0});
        // The counts alone are not what was shown: the numbers too.
        assert_eq!(checked(&desk, right.clone()).0, 409);
        // The same count, another position (put in its place since it was shown): not accepted.
        let swapped = json!({"positions": 1, "orders": 0, "executions": 0,
            "ids": {"positions": ["p8"], "orders": [], "executions": []}});
        assert_eq!(checked(&desk, swapped).0, 409);
        let right = json!({"positions": 1, "orders": 0, "executions": 0,
            "ids": {"positions": ["p7"], "orders": [], "executions": []}});
        let (status, answer) = checked(&desk, right);
        assert_eq!(
            (status, &answer["checked"]),
            (200, &json!(true)),
            "{answer}"
        );
        assert_eq!(answer["lasts_until"], "SERVICE_STOPPED");
        desk.fake
            .rate("USD_JPY", "150.000", "150.004", desk.fake.now.get());
        let (_, plan) = desk.arm(buy(None));
        let (_, pressed) = desk.press(&plan);
        assert!(stopped(&pressed).is_null(), "{pressed}");
        assert_eq!(desk.fake.placed().len(), 1);
        // A Service that started again asks again.
        behind::forget_account(&desk.dir.path().join("fx").join(&desk.account.account_id));
        let (_, plan) = desk.arm(buy(None));
        let (_, pressed) = desk.press(&plan);
        assert_eq!(stopped(&pressed)["code"], "LEDGER_BEHIND");
    }

    /// Two positions that no ledger explains, whose numbers do not come in the order the text of them sorts in: the person's check
    /// passes with the numbers as shown, or in any order.
    #[test]
    fn the_numbers_of_several_positions_are_compared_whatever_their_order() {
        let desk = Desk::unreviewed();
        desk.fake.holds("9", "EUR_USD", "BUY", "100", "1.1");
        desk.fake.holds("10", "USD_JPY", "BUY", "100", "150");
        let (status, shown) = checked(&desk, Value::Null);
        assert_eq!(status, 409);
        let ids = shown["ids"]["positions"].clone();
        assert_eq!(ids, json!(["10", "9"]));
        let said = |order: Value| {
            json!({"positions": 2, "orders": 0, "executions": 0,
                "ids": {"positions": order, "orders": [], "executions": []}})
        };
        assert_eq!(checked(&desk, said(json!(["9", "10"]))).0, 200);
        behind::forget_account(&desk.dir.path().join("fx").join(&desk.account.account_id));
        assert_eq!(checked(&desk, said(ids)).0, 200);
    }

    #[test]
    fn the_check_needs_the_person_and_a_broker_that_can_be_read() {
        let desk = Desk::unreviewed();
        let no = body(behind::checked(
            desk.dir.path(),
            &desk.account,
            &desk.fake,
            &json!({"account": desk.account.account_id}),
            T0,
            &none,
        ));
        assert_eq!(no.0, 400);
        desk.fake.positions_fail.set(true);
        let (status, answer) = checked(&desk, Value::Null);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (503, &json!("FX_LEDGER_BROKER_UNREAD"))
        );
        desk.fake.positions_fail.set(false);
        // Nothing unexplained: no counts are asked for.
        assert_eq!(checked(&desk, Value::Null).0, 200);
    }

    /// The state of the list of ledgers says `UNREADABLE` while the worker's last look could not read the ledger, and is `OK`
    /// again once it reads.
    #[test]
    fn the_state_says_unreadable_while_the_lines_cannot_be_read() {
        use self::unread::{readable, unreadable};
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let state = || {
            let answer = ledger_states(desk.dir.path(), &desk.account);
            serde_json::from_slice::<Value>(&answer.body).unwrap()["ledgers"]["manual"]["state"]
                .clone()
        };
        assert_eq!(state(), "OK");
        let aside = unreadable(&ledger);
        // Not read by a look yet: nothing says it. The look does.
        let key = format!(
            "manual/{}/{}",
            desk.dir.path().display(),
            desk.account.account_id
        );
        let (_, _) = ledger_look(&key, Found::Unread, T0);
        assert_eq!(state(), "UNREADABLE");
        readable(&aside);
        let (_, _) = ledger_look(&key, Found::Read, T0 + 1_000);
        assert_eq!(state(), "OK");
    }

    /// The light look does not read the ledger through whatever its size: nothing is parsed or kept, so that no other read waits for
    /// it (a ledger larger than the kept bytes is read whole, with the lock of the kept lines held, by `lines`), and a ledger that
    /// is gone is found as `lines` finds it.
    #[test]
    fn the_light_look_at_a_large_manual_ledger_reads_nothing_through_and_finds_it_gone() {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        // Some 6 MB of lines in the month (larger than what is kept).
        let month = ledger.months().unwrap().pop().unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&month)
            .unwrap();
        let filler = format!("{}\n", json!({"kind": "note", "pad": "x".repeat(900)}));
        for _ in 0..(6 << 20) / filler.len() {
            file.write_all(filler.as_bytes()).unwrap();
        }
        drop(file);
        // Learnt as it is now (the mark's lower bound follows the file).
        assert!(ledger.lines().is_ok());
        let reads = KEEP_READS_HERE.with(|n| n.get());
        for _ in 0..3 {
            assert!(!probe_account(
                desk.dir.path(),
                &desk.account,
                T0,
                &|_, _| {},
                &|_| {}
            ));
        }
        assert_eq!(
            KEEP_READS_HERE.with(|n| n.get()),
            reads,
            "no read of the lines was made"
        );
        // Gone: found, told as missing.
        std::fs::remove_dir_all(desk.dir.path().join("fx")).unwrap();
        forgotten(&ledger.dir);
        assert!(probe_account(
            desk.dir.path(),
            &desk.account,
            T0 + 1_000,
            &|_, _| {},
            &|_| {}
        ));
        let answer = ledger_states(desk.dir.path(), &desk.account);
        let state = serde_json::from_slice::<Value>(&answer.body).unwrap();
        assert_eq!(state["ledgers"]["manual"]["state"], "MISSING");
    }

    /// An account whose only ledger is the manual one, with no plan open: nothing reads the ledger, so the light look of the worker
    /// finds that it cannot be read (the state says `UNREADABLE`), tells the person once after two minutes, and reads it again
    /// once it can.
    #[test]
    fn a_manual_ledger_that_cannot_be_read_with_no_plan_open_is_found_and_told_of() {
        use self::unread::{readable, unreadable};
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(None));
        desk.press(&plan);
        assert_eq!(desk.orders()["plans"][0]["state"], "DONE");
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        let state = || {
            let answer = ledger_states(desk.dir.path(), &desk.account);
            serde_json::from_slice::<Value>(&answer.body).unwrap()["ledgers"]["manual"]["state"]
                .clone()
        };
        let told = std::cell::RefCell::new(Vec::<String>::new());
        let said = std::cell::RefCell::new(Vec::<Value>::new());
        let probe = |at: i64| {
            probe_account(
                desk.dir.path(),
                &desk.account,
                at,
                &|subject, _| told.borrow_mut().push(subject.to_owned()),
                &|line| said.borrow_mut().push(line),
            )
        };
        assert!(!probe(T0));
        assert_eq!(state(), "OK");
        let aside = unreadable(&ledger);
        // Found by the first light look: the state, and the look goes on (the worker is woken).
        assert!(probe(T0 + 30_000));
        assert_eq!(state(), "UNREADABLE");
        assert!(told.borrow().is_empty());
        // Not told before two minutes, told once after, whatever the number of looks.
        assert!(probe(T0 + 30_000 + LEDGER_UNREAD_TELLS_MS - 1));
        assert!(told.borrow().is_empty());
        for n in 0..3 {
            assert!(probe(T0 + 30_000 + LEDGER_UNREAD_TELLS_MS + n * 30_000));
        }
        assert_eq!(told.borrow().len(), 1, "{:?}", told.borrow());
        // Readable again: read by the looks for five minutes, and it is over.
        readable(&aside);
        let at = T0 + 400_000;
        assert!(probe(at));
        assert!(probe(at + LEDGER_READ_AGAIN_MS - 1));
        assert!(!probe(at + LEDGER_READ_AGAIN_MS));
        assert_eq!(state(), "OK");
        // An account with no ledger and no mark has nothing to read.
        let other = Desk::new();
        assert!(!probe_account(
            other.dir.path(),
            &other.account,
            T0,
            &|_, _| {},
            &|_| {}
        ));
    }
}

/// A desk whose ledger has a plan that stopped (the order filled, its stop refused), as if it was pressed at `at`. It is pressed
/// at the usual time and its lines are written again: the drafts are shared by the tests, and one made at another time would take
/// the others' away.
fn stopped_at(at: i64) -> Desk {
    let made = Desk::new();
    made.fake.refuse_guards.set(1);
    *made.fake.refuse_code.borrow_mut() = Some("ORDER_NOT_ALLOWED".to_owned());
    let (_, plan) = made.arm(buy(Some("20")));
    let (_, pressed) = made.press(&plan);
    assert_eq!(pressed["state"], "STOPPED", "{pressed}");
    let desk = Desk::new();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    for line in made.ledger() {
        assert!(ledger.append(at, line).is_ok());
    }
    desk.later(at - desk.fake.now.get());
    desk
}

/// How many plans and fills are in the answer the screen reads (it asks for no day).
fn shown(desk: &Desk) -> (usize, usize) {
    let seen = desk.orders();
    let count = |key: &str| seen[key].as_array().unwrap().len();
    (count("plans"), count("fills"))
}

/// Just before and after midnight in Japan, and before and at nine (midnight in UTC): what is pressed is shown at once, over the
/// next end of a day of either clock, and up to a day after; and it is of its day in Japan when a day is asked for.
#[test]
fn what_is_pressed_around_the_ends_of_a_day_is_shown_for_a_day() {
    for (at, day, not) in [
        ("2026-11-26T14:59:00Z", "2026-11-26", "2026-11-27"), // 23:59
        ("2026-11-26T15:00:00Z", "2026-11-27", "2026-11-26"), // 0:00
        ("2026-11-26T15:01:00Z", "2026-11-27", "2026-11-26"), // 0:01
        ("2026-11-26T18:00:00Z", "2026-11-27", "2026-11-26"), // 3:00
        ("2026-11-26T23:59:00Z", "2026-11-27", "2026-11-26"), // 8:59
        ("2026-11-27T00:00:00Z", "2026-11-27", "2026-11-26"), // 9:00
        ("2026-11-27T00:01:00Z", "2026-11-27", "2026-11-26"), // 9:01
    ] {
        let desk = stopped_at(ms_of(&json!(at)).as_i64().unwrap());
        assert_eq!(shown(&desk), (1, 1), "{at}");
        assert_eq!(desk.orders()["plans"][0]["state"], "STOPPED", "{at}");
        for (asked, count) in [(day, 1), (not, 0)] {
            let seen = body(orders(
                desk.dir.path(),
                &desk.account,
                &desk.fake,
                Some(asked),
                desk.fake.now.get(),
            ))
            .1;
            assert_eq!(
                seen["plans"].as_array().unwrap().len(),
                count,
                "{at} {asked}"
            );
            assert_eq!(
                seen["fills"].as_array().unwrap().len(),
                count,
                "{at} {asked}"
            );
        }
        // A minute later (over the midnight), nine hours later (over the other), and to the end of the 24 hours.
        desk.later(60_000);
        assert_eq!(shown(&desk), (1, 1), "{at}");
        desk.later(9 * 3_600_000);
        assert_eq!(shown(&desk), (1, 1), "{at}");
        desk.later(LATELY_MS - 9 * 3_600_000 - 60_000);
        assert_eq!(shown(&desk), (1, 1), "{at}");
        desk.later(1);
        // Past the 24 hours a plan that stopped with a position left with no stop stays (until the person has looked); its fill is
        // of the day before.
        assert_eq!(shown(&desk), (1, 0), "{at}");
    }
}

/// A plan that is over leaves the answer after the 24 hours, and a plan that stopped with no stop on the position does not.
#[test]
fn a_plan_that_is_over_leaves_the_list_after_a_day_and_one_that_stopped_unguarded_does_not() {
    // (The plans are counted: the fake provider's fills carry a time of their own, not the clock's.)
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    assert_eq!(desk.press(&plan).1["state"], "DONE");
    assert_eq!(shown(&desk).0, 1);
    desk.later(LATELY_MS);
    assert_eq!(shown(&desk).0, 1, "at the end of the 24 hours");
    desk.later(1);
    assert_eq!(shown(&desk).0, 0, "a moment after");
    let unguarded = stopped_at(T0 - 3 * LATELY_MS);
    unguarded.later(4 * LATELY_MS);
    assert_eq!(shown(&unguarded).0, 1, "stopped three days ago");
    // The person has looked: it leaves.
    let id = unguarded.orders()["plans"][0]["plan_id"].clone();
    let checked = held::checked(
        unguarded.dir.path(),
        &unguarded.account,
        &json!({"plan_id": id, "human_confirmed": true}),
    );
    assert!(checked.is_ok());
    assert_eq!(shown(&unguarded).0, 0);
}

/// What the provider is asked for, when the screen asks for no day, is the day of now in Japan (the provider reads `day` as a day in
/// Japan), once a reading; and the day the screen asks for is passed as it is.
#[test]
fn the_provider_is_asked_for_the_orders_of_the_day_in_japan_once_a_reading() {
    let desk = stopped_at(ms_of(&json!("2026-11-26T18:00:00Z")).as_i64().unwrap());
    desk.orders();
    let asked_of = |desk: &Desk| -> Vec<Value> {
        desk.fake
            .calls
            .borrow()
            .iter()
            .filter(|(method, params)| method == "orders.list" && params["day"].is_string())
            .map(|(_, params)| params["day"].clone())
            .collect()
    };
    // 3:00 on the 27th in Japan is the evening of the 26th in UTC.
    // (and the day before it, so that an order of 23:50 is still listed after midnight)
    assert_eq!(asked_of(&desk), [json!("2026-11-27"), json!("2026-11-26")]);
    let _ = body(orders(
        desk.dir.path(),
        &desk.account,
        &desk.fake,
        Some("2026-11-26"),
        desk.fake.now.get(),
    ));
    assert_eq!(
        asked_of(&desk),
        [
            json!("2026-11-27"),
            json!("2026-11-26"),
            json!("2026-11-26")
        ]
    );
}

/// An order of the outside that was open before midnight in Japan is still listed after it when no day is asked for.
#[test]
fn an_outside_order_of_before_midnight_is_still_listed_after_it() {
    let desk = Desk::new();
    // The fake lists orders whatever the day; a provider that lists by day has it under the day before: the answer is the union, once.
    desk.fake.orders.borrow_mut().push(json!({
        "client_id": "outside-1", "state": "PENDING", "side": "BUY", "quantity": "10",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "order_type": {"kind": "LIMIT"},
    }));
    let seen = desk.orders();
    let outside = seen["outside"].as_array().unwrap();
    assert_eq!(
        outside
            .iter()
            .filter(|o| o["client_id"] == "outside-1")
            .count(),
        1,
        "{seen}"
    );
}

/// Orders made at the broker's own screen have no `client_id`: two of them are two (the two days' lists are put together by
/// `broker_order_id` then), and both are listed, once each.
#[test]
fn outside_orders_with_no_client_id_are_each_listed_once() {
    let desk = Desk::new();
    for id in [77001, 77002] {
        desk.fake.orders.borrow_mut().push(json!({
            "client_id": Value::Null, "broker_order_id": id, "state": "PENDING", "side": "BUY", "quantity": "10",
            "instrument": {"market": "FX", "symbol": "USD_JPY"}, "order_type": {"kind": "LIMIT"},
        }));
    }
    let seen = desk.orders();
    let mut ids: Vec<i64> = seen["outside"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["broker_order_id"].as_i64())
        .collect();
    ids.sort();
    assert_eq!(ids, [77001, 77002], "{seen}");
}

/// A plan that is not over is shown however long ago it was pressed: a new limit that rests at the broker (it is taken off from
/// that line of the screen), until it rests no more. One that is over, with only its stop resting, is not.
#[test]
fn a_new_order_that_rests_is_shown_until_it_rests_no_more() {
    let desk = Desk::new();
    desk.fake.rest_entries.set(1);
    let (_, plan) = desk.arm(ifdoco("1"));
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "RUNNING", "{pressed}");
    desk.later(10_000);
    assert!(!desk.tick());
    let (_, filled) = desk.arm(buy(Some("20")));
    assert_eq!(desk.press(&filled).1["state"], "DONE");
    assert_eq!(shown(&desk).0, 2);
    desk.later(3 * LATELY_MS);
    let seen = desk.orders();
    assert_eq!(seen["plans"].as_array().unwrap().len(), 1);
    assert_eq!(seen["plans"][0]["plan_id"], plan["plan_id"]);
    assert_eq!(seen["plans"][0]["steps"][0]["left_resting"], true);
    // Taken off at the broker: read at the next look, and not over an old day any more.
    for order in desk.fake.orders.borrow_mut().iter_mut() {
        if order["client_id"] == plan["steps"][0]["client_id"] {
            order["state"] = json!("CANCELLED");
        }
    }
    assert_eq!(shown(&desk).0, 0);
}

/// What an AI's tool of the screen does to send an order: the plan, its checks, the press in the person's place.
fn ai_sends(desk: &Desk, action: &str) -> (u16, Value) {
    // A plan is made at the clock of the tests (the drafts are shared by them, and one made at a later time takes the others' away).
    let now = desk.fake.now.replace(T0);
    let sent = ai_sends_now(desk, action);
    desk.fake.now.set(now);
    sent
}

fn ai_sends_now(desk: &Desk, action: &str) -> (u16, Value) {
    let mut intent = buy(Some("20"));
    intent["action"] = json!(action);
    let (status, plan) = desk.arm(intent);
    if status != 200 {
        return (status, plan);
    }
    let failed: Vec<&Value> = plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["ok"] != true)
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    desk.post(by_ai(&plan, desk.fake.now.get()))
}

fn ai_desk() -> Desk {
    let mut desk = Desk::new();
    desk.account.ai_trading = true;
    desk.account.budget = Some("100000".to_owned());
    desk
}

fn entries(desk: &Desk) -> usize {
    desk.fake
        .placed()
        .iter()
        .filter(|o| o["position_effect"] == "OPEN")
        .count()
}

/// An order of an AI that filled and whose stop was refused: the plan is stopped. The same order sent again by an AI as a new plan
/// is held (`FX_AI_HELD`, `UNPROTECTED`) until the person has looked; the person's own press is not held. The same plan sent again
/// sends nothing.
#[test]
fn an_ai_that_sends_again_after_a_filled_order_stopped_is_held_until_the_person_has_looked() {
    let desk = ai_desk();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_code.borrow_mut() = Some("ORDER_NOT_ALLOWED".to_owned());
    let (status, first) = ai_sends(&desk, "open");
    assert_eq!(status, 200, "{first}");
    assert_eq!(first["state"], "STOPPED", "{first}");
    assert_eq!(first["stopped"]["code"], "PROTECT_NOT_ATTACHED");
    assert_eq!(first["steps"][0]["state"], "FILLED");
    assert_eq!(entries(&desk), 1);
    // The same plan again: what became of it, and nothing is sent.
    let (status, known) = desk.post(by_ai(&first, desk.fake.now.get()));
    assert_eq!((status, &known["state"]), (200, &json!("STOPPED")));
    assert_eq!(entries(&desk), 1);
    desk.later(5_000);
    // A new plan of the same order (the tool sees the position and adds to it): held, and nothing is sent.
    let (status, second) = ai_sends(&desk, "add");
    assert_eq!(
        (status, &second["error"]["code"]),
        (409, &json!("FX_AI_HELD")),
        "{second}"
    );
    assert_eq!(second["error"]["words_code"], "AI_HELD");
    assert_eq!(second["error"]["words_values"]["why"], "UNPROTECTED");
    assert_eq!(second["error"]["words_values"]["plan_id"], first["plan_id"]);
    assert_eq!(entries(&desk), 1);
    assert_eq!(desk.fake.positions.borrow().len(), 1);
    // The screen lists the plan as one that holds, and the person's own press is not held.
    let listed = desk.orders();
    assert_eq!(listed["plans"][0]["holds_ai"], true, "{listed}");
    let (_, own) = desk.arm(buy(Some("20")));
    let (status, pressed) = desk.press(&own);
    assert_eq!(status, 200, "{pressed}");
    assert_eq!(entries(&desk), 2);
}

/// An order of an AI with no answer: while it is looked for, a new plan is refused (`FX_ORDER_REFUSED`, its check `busy`). Once it is given up
/// (`ORDER_UNKNOWN`), a new plan of the same order goes.
#[test]
fn an_ai_that_sends_again_an_order_with_no_answer_is_refused_only_while_it_is_looked_for() {
    let desk = ai_desk();
    desk.fake.hide_record.set(true);
    let (status, first) = ai_sends(&desk, "open");
    assert_eq!(
        (status, &first["state"]),
        (200, &json!("RUNNING")),
        "{first}"
    );
    assert_eq!(first["steps"][0]["state"], "UNKNOWN", "{first}");
    desk.later(2_000);
    let (status, busy) = ai_sends(&desk, "add");
    assert_eq!(
        (status, &busy["error"]["code"]),
        (409, &json!("FX_ORDER_REFUSED")),
        "{busy}"
    );
    assert_eq!(entries(&desk), 1);
    desk.later(UNKNOWN_FOR_MS);
    assert!(!desk.tick());
    assert_eq!(
        desk.orders()["plans"][0]["stopped"]["code"],
        "ORDER_UNKNOWN"
    );
    // Given up is not settled: a new order of an AI is held until the person has looked (`FX_AI_HELD`), and nothing is sent.
    let (status, second) = ai_sends(&desk, "add");
    assert_eq!(
        (status, &second["error"]["code"]),
        (409, &json!("FX_AI_HELD")),
        "{second}"
    );
    assert_eq!(second["error"]["words_values"]["why"], "UNKNOWN");
    assert_eq!(entries(&desk), 1);
}

/// The person has looked: only that plan is let go of, a request with `by` or without `human_confirmed` is refused, and after a
/// restart (the memory of it gone) the plan holds again.
#[test]
fn the_person_lets_go_of_one_held_plan_and_it_holds_again_after_a_restart() {
    let desk = ai_desk();
    desk.fake.hide_record.set(true);
    ai_sends(&desk, "open");
    desk.later(5_000);
    assert!(desk.tick());
    desk.later(UNKNOWN_FOR_MS);
    assert!(!desk.tick());
    let id = desk.orders()["plans"][0]["plan_id"].clone();
    let checked = |body: Value| held::checked(desk.dir.path(), &desk.account, &body);
    let code = |answer: Answer| match answer {
        Ok(r) => (r.status, Value::Null),
        Err(r) => (
            r.status,
            serde_json::from_slice::<Value>(&r.body).unwrap()["error"]["code"].clone(),
        ),
    };
    // Not an AI's, and not without the person's word, and not a plan that holds nothing.
    assert_eq!(
        code(checked(json!({"plan_id": id, "by": "webmcp:some-ai.1"}))),
        (403, json!("HUMAN_ONLY"))
    );
    assert_eq!(
        code(checked(json!({"plan_id": id}))),
        (400, json!("HUMAN_CONFIRMATION_REQUIRED"))
    );
    assert_eq!(
        code(checked(
            json!({"plan_id": "nothing", "human_confirmed": true})
        )),
        (404, json!("FX_HELD_PLAN_NOT_FOUND"))
    );
    assert_eq!(ai_sends(&desk, "add").0, 409);
    assert_eq!(
        code(checked(json!({"plan_id": id, "human_confirmed": true}))),
        (200, Value::Null)
    );
    // Let go of: the plan is no longer listed as holding, and the AI's new order goes.
    assert!(desk.orders()["plans"][0]["holds_ai"].is_null());
    let (status, sent) = ai_sends(&desk, "add");
    assert_eq!(status, 200, "{sent}");
    assert_eq!(entries(&desk), 2);
    // The Service started again: what was said is gone, the ledger is the same.
    held::forget_checked();
    assert_eq!(ai_sends(&desk, "add").0, 409);
    assert_eq!(entries(&desk), 2);
}

/// What stops holding on its own: the position is not at the broker any more (read when an AI asks), a stop that rests on it or
/// a close that filled (the ledger), and the record of the unknown order found as refused. A new order that filled in part, one sent
/// without a stop, and a plan that stopped after its guards were put are not held at all.
#[test]
fn a_hold_is_let_go_when_the_broker_or_the_ledger_shows_nothing_is_left() {
    // The position is gone at the broker.
    let desk = ai_desk();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_code.borrow_mut() = Some("ORDER_NOT_ALLOWED".to_owned());
    ai_sends(&desk, "open");
    assert_eq!(ai_sends(&desk, "add").0, 409);
    // An empty list is not "no position" (it is empty just after a connection too): the hold stays.
    desk.fake.positions.borrow_mut().clear();
    assert_eq!(ai_sends(&desk, "open").0, 409);
    assert_eq!(desk.orders()["plans"][0]["holds_ai"], true);
    // A list that is read and has other positions but not this one: gone.
    desk.fake.holds("p77", "EUR_JPY", "BUY", "100", "160.000");
    let (status, sent) = ai_sends(&desk, "open");
    assert_eq!(status, 200, "{sent}");
    assert!(desk.orders()["plans"][0]["holds_ai"].is_null());
    // A stop put on the position by the person's own plan: the ledger shows it, and the broker is not asked.
    let desk = ai_desk();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_code.borrow_mut() = Some("ORDER_NOT_ALLOWED".to_owned());
    ai_sends(&desk, "open");
    assert_eq!(ai_sends(&desk, "add").0, 409);
    let position = desk.fake.positions.borrow()[0]["position_id"].clone();
    let (_, guard) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": position, "stop_pips": "20"}),
    );
    desk.press(&guard);
    assert_eq!(ai_sends(&desk, "add").0, 200);
    // Not held at all: a plan the ledger says nothing unprotected of.
    let plan = |steps: Value, stopped: bool| PlanState {
        plan: json!({"plan_id": "p1", "pair": "USD_JPY"}),
        steps: steps.as_array().unwrap().clone(),
        stopped: stopped.then(|| json!({"code": "PLAN_TIMED_OUT"})),
    };
    let open = |state: &str| json!({"n": 1, "kind": "MARKET", "position_effect": "OPEN", "state": state, "position": "p1"});
    let guard = |state: &str| json!({"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": state, "position": "p1"});
    let held = |steps: Value| {
        let one = plan(steps, true);
        held::why(std::slice::from_ref(&one), &one)
    };
    assert_eq!(
        held(json!([open("FILLED"), guard("REJECTED")])),
        Some("UNPROTECTED")
    );
    assert_eq!(
        held(json!([open("FILLED"), guard("PLANNED")])),
        Some("UNPROTECTED")
    );
    assert_eq!(held(json!([open("FILLED"), guard("PENDING")])), None);
    // A new order that filled in part, with the stop asked for and not on, holds too; one sent without a stop does not.
    assert_eq!(
        held(json!([open("PARTIALLY_FILLED"), guard("PLANNED")])),
        Some("UNPROTECTED")
    );
    assert_eq!(held(json!([open("PARTIALLY_FILLED")])), None);
    assert_eq!(held(json!([open("FILLED")])), None);
    assert_eq!(held(json!([open("REJECTED")])), None);
    assert_eq!(
        held(
            json!([open("FILLED"), {"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": "SENT"}])
        ),
        Some("UNKNOWN")
    );
    assert_eq!(
        held(json!([{"n": 1, "kind": "CANCEL", "state": "SENT"}])),
        None
    );
    // A plan that did not stop (it goes on by itself) is not held.
    let running = plan(json!([open("FILLED"), guard("PLANNED")]), false);
    assert_eq!(held::why(std::slice::from_ref(&running), &running), None);
}

/// The plan that stopped is looked for whatever its day: one stopped at 3:00 in Japan (the evening before in UTC) holds an AI's new
/// order the next day and the days after, and is listed with the mark then.
#[test]
fn a_plan_stopped_at_three_in_japan_holds_an_ais_new_order_on_the_days_after() {
    // 2027-01-01 18:00 UTC = 2027-01-02 03:00 in Japan (the plan is pressed at the usual time and written again at that one).
    let desk = stopped_at(1_798_826_400_000);
    let ledger = Ledger::new(desk.dir.path(), "a9");
    for hours in [0, 1, 7, 9, 30, 24 * 20] {
        desk.later(hours * 3_600_000);
        let (plans, _) = fold(&ledger.lines().ok().unwrap());
        let Err(response) = held::not_held(&desk.account, &ledger, &desk.fake, &plans, "USD_JPY")
        else {
            panic!("{hours}: not held")
        };
        let (status, held) = body(Err(response));
        assert_eq!(
            (status, &held["error"]["code"]),
            (409, &json!("FX_AI_HELD")),
            "{hours} {held}"
        );
        // Listed with the mark though it is not of the last day.
        let listed = desk.orders();
        assert_eq!(listed["plans"][0]["holds_ai"], true, "{hours} {listed}");
    }
}

/// The record of the order of an unknown result is found at the broker as refused: nothing is left, and the hold is let go of.
#[test]
fn an_order_found_refused_at_the_broker_lets_go_of_the_hold_and_one_found_filled_does_not() {
    for (state, held) in [("REJECTED", false), ("FILLED", true)] {
        let desk = ai_desk();
        desk.fake.hide_record.set(true);
        ai_sends(&desk, "open");
        desk.later(5_000);
        assert!(desk.tick(), "{state}");
        desk.later(UNKNOWN_FOR_MS);
        assert!(!desk.tick());
        assert_eq!(ai_sends(&desk, "add").0, 409);
        {
            let mut orders = desk.fake.orders.borrow_mut();
            orders[0]["x-hidden"] = Value::Null;
            orders[0]["state"] = json!(state);
            orders[0]["filled_quantity"] = json!(if held { "100" } else { "0" });
        }
        let (status, answer) = ai_sends(&desk, "open");
        assert_eq!(status == 409, held, "{state} {answer}");
    }
}

/// A ledger that cannot be read holds an AI's new order back (nothing is decided from it): the dry run and the press both refuse,
/// and nothing is sent.
#[test]
fn an_ai_new_order_is_refused_while_the_ledger_cannot_be_read() {
    let desk = ai_desk();
    // The ledger has a month (an order was sent), and a plan is armed.
    assert_eq!(ai_sends(&desk, "open").0, 200);
    let (_, plan) = desk.arm(buy(Some("20")));
    let mut intent = buy(Some("20"));
    intent["dry_run"] = json!(true);
    intent["by"] = json!("webmcp:some-ai.1");
    let _aside = unread::unreadable(&Ledger::new(desk.dir.path(), "a9"));
    let (status, answer) = desk.post(intent.clone());
    assert!(status >= 400, "{answer}");
    let (status, answer) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert!(status >= 400, "{answer}");
    assert_eq!(entries(&desk), 1);
}

/// The ways an AI can place a manual order at the Service, and what each says of itself: the one door (`POST /api/fx/orders`) takes a
/// press that says it is the person's (`human_confirmed`) or an AI's of a tool of the screen (`by`), and refuses one that says neither;
/// both at once is refused too. Nothing is sent by a press that does not say who it is from.
#[test]
fn a_press_that_says_neither_who_it_is_from_nor_both_is_refused() {
    let desk = ai_desk();
    let (_, plan) = desk.arm(buy(Some("20")));
    let now = desk.fake.now.get();
    let neither = json!({"plan_id": plan["plan_id"], "pressed_at": now - 20});
    let both = json!({"plan_id": plan["plan_id"], "pressed_at": now - 20, "by": "webmcp:some-ai.1", "human_confirmed": true});
    assert_eq!(desk.post(neither).0, 400);
    assert_eq!(desk.post(both).0, 400);
    assert_eq!(entries(&desk), 0);
}

/// A new order that filled, whose stop has no known result: when the stop is found refused at the broker it is not `UNKNOWN` any
/// more, and the position it was to guard is `UNPROTECTED`: the hold stays (it was let go of for the one reason only).
#[test]
fn a_stop_found_refused_lets_go_of_the_unknown_and_not_of_the_position_left_bare() {
    let desk = ai_desk();
    desk.fake.drop_place_number.set(2);
    assert_eq!(ai_sends(&desk, "open").0, 200);
    for _ in 0..4 {
        desk.later(PROTECT_GAP_MS);
        desk.tick();
    }
    desk.later(UNKNOWN_FOR_MS);
    desk.tick();
    assert_eq!(
        desk.orders()["plans"][0]["stopped"]["code"],
        "ORDER_UNKNOWN"
    );
    let stop = desk.fake.placed()[1]["client_id"].clone();
    assert_eq!(ai_sends(&desk, "add").0, 409);
    // The broker has a record of the stop: refused, nothing filled.
    desk.fake.orders.borrow_mut().push(json!({
        "client_id": stop, "state": "REJECTED", "filled_quantity": "0",
        "instrument": {"market": "FX", "symbol": "USD_JPY"},
    }));
    let (status, held) = ai_sends(&desk, "add");
    assert_eq!(
        (
            status,
            &held["error"]["code"],
            &held["error"]["words_values"]["why"]
        ),
        (409, &json!("FX_AI_HELD"), &json!("UNPROTECTED")),
        "{held}"
    );
    assert_eq!(entries(&desk), 1);
}

/// What the broker's record does not say is not read as nothing filled: no filled quantity, or one said to be not known.
#[test]
fn a_record_with_no_known_filled_quantity_does_not_let_go_of_the_hold() {
    for record in [
        json!({"state": "REJECTED"}),
        json!({"state": "REJECTED", "filled_quantity": "0", "x-filled_quantity_unknown": true}),
        json!({"state": "CANCELLED", "filled_quantity": "not a number"}),
    ] {
        let desk = ai_desk();
        desk.fake.hide_record.set(true);
        ai_sends(&desk, "open");
        desk.later(5_000);
        assert!(desk.tick());
        desk.later(UNKNOWN_FOR_MS);
        assert!(!desk.tick());
        {
            let mut orders = desk.fake.orders.borrow_mut();
            orders[0]["x-hidden"] = Value::Null;
            for (key, value) in record.as_object().unwrap() {
                orders[0][key.as_str()] = value.clone();
            }
            if record["filled_quantity"].is_null() {
                orders[0].as_object_mut().unwrap().remove("filled_quantity");
            }
        }
        assert_eq!(ai_sends(&desk, "add").0, 409, "{record}");
        assert_eq!(entries(&desk), 1);
    }
}

/// What an AI sends that is not a new order is not held: a stop, a close.
#[test]
fn an_ai_stop_and_an_ai_close_are_not_held() {
    let desk = ai_desk();
    desk.fake.refuse_guards.set(1);
    *desk.fake.refuse_code.borrow_mut() = Some("ORDER_NOT_ALLOWED".to_owned());
    ai_sends(&desk, "open");
    assert_eq!(ai_sends(&desk, "add").0, 409);
    let position = desk.fake.positions.borrow()[0]["position_id"].clone();
    let (status, plan) = desk.arm(
        json!({"pair": "USD_JPY", "action": "protect", "position": position, "stop_pips": "20"}),
    );
    assert_eq!(status, 200, "{plan}");
    let (status, sent) = desk.post(by_ai(&plan, desk.fake.now.get()));
    assert_eq!(status, 200, "{sent}");
}

/// A new order that filled in part and stopped, with the stop asked for and not on, holds an AI's new order; and the broker's list
/// of positions does not let go of it (what is left of the order may fill), only the person or the ledger does.
#[test]
fn a_new_order_that_filled_in_part_with_no_stop_holds_and_the_broker_does_not_let_it_go() {
    let desk = ai_desk();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let plan = |state: &str| PlanState {
        plan: json!({"plan_id": "p1", "pair": "USD_JPY"}),
        steps: vec![
            json!({"n": 1, "kind": "MARKET", "position_effect": "OPEN", "state": state, "position": "p1"}),
            json!({"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": "PLANNED", "position": "p1"}),
        ],
        stopped: Some(json!({"code": "PLAN_TIMED_OUT"})),
    };
    // A list of positions that is read and has another one, and not this one.
    desk.fake.positions.borrow_mut().clear();
    desk.fake.holds("p77", "EUR_JPY", "BUY", "100", "160.000");
    let partly = [plan("PARTIALLY_FILLED")];
    assert_eq!(held::whys(&partly, &partly[0]), ["UNPROTECTED"]);
    let Err(refused) = held::not_held(&desk.account, &ledger, &desk.fake, &partly, "USD_JPY")
    else {
        panic!("let go of")
    };
    assert_eq!(body(Err(refused)).0, 409);
    // The same order filled all: the position is not on the list, and it is let go of.
    let all = [plan("FILLED")];
    assert!(held::not_held(&desk.account, &ledger, &desk.fake, &all, "USD_JPY").is_ok());
}

/// A new order that filled, whose position is not known (the provider's fills were not read, so the stop was never made), holds an
/// AI's new order too, and no list of the broker's positions lets go of it.
#[test]
fn a_new_order_that_filled_with_no_known_position_and_no_stop_holds_whatever_the_broker_lists() {
    let desk = ai_desk();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let plan = |guard: &str| PlanState {
        plan: json!({"plan_id": "p1", "pair": "USD_JPY"}),
        steps: vec![
            json!({"n": 1, "kind": "MARKET", "position_effect": "OPEN", "state": "FILLED"}),
            json!({"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": guard}),
        ],
        stopped: Some(json!({"code": "PLAN_TIMED_OUT"})),
    };
    desk.fake.positions.borrow_mut().clear();
    desk.fake.holds("p77", "EUR_JPY", "BUY", "100", "160.000");
    let bare = [plan("PLANNED")];
    assert_eq!(held::whys(&bare, &bare[0]), ["UNPROTECTED"]);
    let Err(refused) = held::not_held(&desk.account, &ledger, &desk.fake, &bare, "USD_JPY") else {
        panic!("let go of")
    };
    assert_eq!(body(Err(refused)).0, 409);
    // With a stop of its own on, nothing is held.
    let stopped = [plan("PENDING")];
    assert!(held::whys(&stopped, &stopped[0]).is_empty());
}

/// What lets go of an AI's new orders is a stop (`STOP` or `OCO`) that rests on all of the position, or a close that filled all of it. A
/// take-profit alone (a `LIMIT`), a stop for part of the position and a close of a part of it do not.
#[test]
fn only_a_stop_on_all_of_the_position_or_a_whole_close_lets_go_of_the_hold() {
    let held = |steps: Value| {
        let one = PlanState {
            plan: json!({"plan_id": "p1", "pair": "USD_JPY"}),
            steps: steps.as_array().unwrap().clone(),
            stopped: Some(json!({"code": "PLAN_TIMED_OUT"})),
        };
        // The stop asked for was refused: the position is bare, unless something else guards it.
        held::why(std::slice::from_ref(&one), &one)
    };
    let base = |extra: Value| {
        let mut steps = vec![
            json!({"n": 1, "kind": "MARKET", "position_effect": "OPEN", "state": "FILLED", "position": "p1", "filled": "90", "size": "90"}),
            json!({"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": "REJECTED", "position": "p1", "size": "90"}),
        ];
        steps.push(extra);
        json!(steps)
    };
    let close = |kind: &str, state: &str, size: &str| json!({"n": 3, "kind": kind, "position_effect": "CLOSE", "state": state, "position": "p1", "size": size, "filled": size});
    // A take-profit alone, a stop for a part, a close of a third: the position is still bare.
    assert_eq!(
        held(base(close("LIMIT", "PENDING", "90"))),
        Some("UNPROTECTED")
    );
    assert_eq!(
        held(base(close("STOP", "PENDING", "30"))),
        Some("UNPROTECTED")
    );
    assert_eq!(
        held(base(close("MARKET", "FILLED", "30"))),
        Some("UNPROTECTED")
    );
    // A stop or an OCO on all of it, and a close of all of it, let go.
    assert_eq!(held(base(close("STOP", "PENDING", "90"))), None);
    assert_eq!(held(base(close("OCO", "PENDING", "90"))), None);
    assert_eq!(held(base(close("MARKET", "FILLED", "90"))), None);
}

/// A new order the provider still reads as standing (it may have filled in part and read as none filled), whose plan stopped with its
/// stop not put, holds an AI's new order: the position it may have opened has no stop. The broker's list does not let go of it.
#[test]
fn a_new_order_still_read_as_standing_when_its_plan_stopped_holds_an_ais_new_order() {
    let desk = ai_desk();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let plan = |state: &str| PlanState {
        plan: json!({"plan_id": "p1", "pair": "USD_JPY"}),
        steps: vec![
            json!({"n": 1, "kind": "MARKET", "position_effect": "OPEN", "state": state}),
            json!({"n": 2, "kind": "STOP", "position_effect": "CLOSE", "of": 1, "state": "PLANNED"}),
        ],
        stopped: Some(json!({"code": "PLAN_TIMED_OUT"})),
    };
    desk.fake.positions.borrow_mut().clear();
    desk.fake.holds("p77", "EUR_JPY", "BUY", "100", "160.000");
    let standing = [plan("PENDING")];
    assert_eq!(held::whys(&standing, &standing[0]), ["UNPROTECTED"]);
    let Err(refused) = held::not_held(&desk.account, &ledger, &desk.fake, &standing, "USD_JPY")
    else {
        panic!("let go of")
    };
    assert_eq!(body(Err(refused)).0, 409);
    // One that was refused or cancelled never had a position.
    for state in ["REJECTED", "CANCELLED", "EXPIRED"] {
        let gone = [plan(state)];
        assert!(held::whys(&gone, &gone[0]).is_empty(), "{state}");
    }
}

/// The stop taken off is answered as cancelled and rests at the broker all the same, and the close is refused: a second stop is not put
/// on the position. It is waited for (the broker is read at each look) and put, at its own size, when the first is gone; when it is
/// still there at the end of the time, nothing is put and the plan says the stop is still there.
#[test]
fn a_stop_said_to_be_cancelled_that_still_rests_is_not_put_twice() {
    let stops = |desk: &Desk| {
        desk.fake
            .placed()
            .iter()
            .filter(|o| o["order_type"]["kind"] == "STOP")
            .count()
    };
    let put_plan = |desk: &Desk| {
        fold(&desk.ledger())
            .0
            .into_iter()
            .find(|p| p.plan["at_send"]["why"] == "CLOSE_REFUSED")
            .expect("the plan that puts the stop again")
    };
    for gone in [true, false] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        let before = stops(&desk);
        desk.fake.cancel_keeps.set(true);
        desk.fake.refuse_markets.set(1);
        desk.press(&plan);
        assert_eq!(
            stops(&desk),
            before,
            "the first stop still rests: none is put"
        );
        assert_eq!(put_plan(&desk).state(), "RUNNING");
        // Not sent yet: the plan of the close says it waits (it does not say the stop was put again).
        let waiting = fold(&desk.ledger()).0;
        let closing = waiting
            .iter()
            .find(|p| p.plan["action"] == "close")
            .unwrap();
        let words = super::notice_of(Some(&waiting), closing).expect("a notice");
        assert!(words.contains("消えるのを待っています"), "{words}");
        assert!(!words.contains("付け直しました"), "{words}");
        for _ in 0..3 {
            desk.later(3_000);
            desk.tick();
        }
        assert_eq!(stops(&desk), before, "waited for");
        if gone {
            // The broker's list has caught up.
            for order in desk.fake.orders.borrow_mut().iter_mut() {
                if order["order_type"]["kind"] == "STOP" {
                    order["state"] = json!("CANCELLED");
                }
            }
            desk.later(3_000);
            desk.tick();
            assert_eq!(stops(&desk), before + 1, "put once it is gone");
            let put = desk
                .fake
                .placed()
                .into_iter()
                .rfind(|o| o["order_type"]["kind"] == "STOP")
                .unwrap();
            assert_eq!(put["close"]["positions"][0]["quantity"], "100");
        } else {
            desk.later(PLAN_MOST_MS);
            desk.tick();
            assert_eq!(stops(&desk), before, "never put beside the one that rests");
            let plan = put_plan(&desk);
            let stopped = plan.stopped.clone().expect("stopped");
            assert_eq!(stopped["code"], "CLOSE_REFUSED_GUARD_REMAINS", "{stopped}");
            assert!(
                stopped["message"]
                    .as_str()
                    .unwrap()
                    .contains("前の損切りが残っている見込み")
            );
            let after = fold(&desk.ledger()).0;
            let closing = after.iter().find(|p| p.plan["action"] == "close").unwrap();
            let words = super::notice_of(Some(&after), closing).expect("a notice");
            assert!(
                words.contains("前の損切り・利確が残っている見込み"),
                "{words}"
            );
            assert!(!words.contains("損切りのない状態"), "{words}");
        }
    }
}

/// A stop taken off, then a close the broker refused: the position has no stop, and an AI's new order is held though the plan is
/// over (not stopped); the person's word lets go of it.
#[test]
fn a_close_refused_after_the_stop_was_taken_off_holds_an_ais_new_order() {
    let desk = ai_desk();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    // The stop put on again (once) is refused too: the position has none.
    desk.fake.refuse_guards.set(9);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    let (status, held) = ai_sends(&desk, "open");
    assert_eq!(
        (
            status,
            &held["error"]["code"],
            &held["error"]["words_values"]["why"]
        ),
        (409, &json!("FX_AI_HELD"), &json!("UNPROTECTED")),
        "{held}"
    );
    let seen = desk.orders();
    let ours = seen["plans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["plan_id"] == pressed["plan_id"])
        .unwrap();
    assert_eq!(ours["holds_ai"], true, "{ours}");
    let checked = held::checked(
        desk.dir.path(),
        &desk.account,
        &json!({"plan_id": pressed["plan_id"], "human_confirmed": true}),
    );
    assert!(checked.is_ok());
    assert_eq!(ai_sends(&desk, "open").0, 200);
}

impl Desk {
    /// The plans as the ledger has them (`ledger_only=1`).
    fn in_ledger(&self) -> (u16, Value) {
        body(orders_in_ledger(
            self.dir.path(),
            &self.account,
            None,
            self.fake.now.get(),
        ))
    }

    fn month_file(&self) -> PathBuf {
        Ledger::new(self.dir.path(), &self.account.account_id)
            .dir
            .join(format!("{}.ndjson", month_of(self.fake.now.get())))
    }
}

/// The screen reads the plans again and again while one goes on: the provider is not asked, the work on the orders is not waited
/// for (the stop the worker is to put on never waits for this read), nothing is written, and the plans are those of the whole list.
#[test]
fn the_plans_of_the_ledger_are_read_without_the_provider_or_the_work() {
    // Filled, the position never read: on its way at first, and stopped after two minutes with nobody pressing.
    let desk = Desk::new();
    desk.fake.fills_fail.set(true);
    desk.fake.hide_record.set(true);
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let on_its_way = desk.in_ledger().1;
    assert_eq!(on_its_way["plans"][0]["state"], "RUNNING", "{on_its_way}");
    for _ in 0..8 {
        desk.later(20_000);
        desk.tick();
    }
    let calls = desk.fake.calls.borrow().len();
    let file = std::fs::read(desk.month_file()).unwrap();
    // Held here: a read that took it would not come back.
    let work = lock(&WORK);
    let (status, seen) = desk.in_ledger();
    drop(work);
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["ledger_only"], true);
    assert_eq!(seen["plans"][0]["state"], "STOPPED", "{seen}");
    assert_eq!(seen["plans"][0]["holds_ai"], true, "{seen}");
    // What was not read is not said to be empty.
    assert!(seen.get("fills").is_none() && seen.get("outside").is_none());
    assert_eq!(desk.fake.calls.borrow().len(), calls);
    assert_eq!(std::fs::read(desk.month_file()).unwrap(), file);
    assert_eq!(seen["plans"], desk.orders()["plans"]);
}

/// A line half written while the plans are read is not there yet, and is not taken for one a stop cut off: what an order is decided
/// by is as it was, and the next read has the line.
#[test]
fn a_line_half_written_is_only_not_there_yet() {
    use std::io::Write;
    for kept in [true, false] {
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        let whole = std::fs::read(desk.month_file()).unwrap();
        let last = whole[..whole.len() - 1]
            .iter()
            .rposition(|&b| b == b'\n')
            .unwrap()
            + 1;
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        // The ledger as it was before its last line, read (and kept), or not read yet.
        let _ = std::fs::remove_dir_all(desk.dir.path().join("ledger-made"));
        std::fs::write(desk.month_file(), &whole[..last]).unwrap();
        forgotten(&ledger.dir);
        if kept {
            assert!(ledger.lines().is_ok());
        }
        let before = ledger.glance().ok().unwrap().len();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(desk.month_file())
            .unwrap();
        let half = last + (whole.len() - last) / 2;
        file.write_all(&whole[last..half]).unwrap();
        assert_eq!(desk.in_ledger().0, 200);
        assert_eq!(ledger.glance().ok().unwrap().len(), before);
        assert!(!ledger.has_cut(), "kept: {kept}");
        file.write_all(&whole[half..]).unwrap();
        assert_eq!(ledger.glance().ok().unwrap().len(), before + 1);
        assert!(!ledger.has_cut(), "kept: {kept}");
    }
}

/// A ledger with a damaged line, and one that is gone, are not answered as a list without it; what the worker has noted of the
/// ledger stays as it was.
#[test]
fn a_ledger_that_cannot_be_read_is_not_an_empty_list() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let whole = std::fs::read_to_string(desk.month_file()).unwrap();
    std::fs::write(desk.month_file(), whole.replacen("{", "#", 1)).unwrap();
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let (status, seen) = desk.in_ledger();
    assert_eq!(status, 503, "{seen}");
    assert_eq!(seen["error"]["words_code"], "LEDGER_DAMAGED", "{seen}");
    assert!(lock(&DAMAGED).get(&ledger.dir).is_none());
    std::fs::remove_file(desk.month_file()).unwrap();
    let (status, seen) = desk.in_ledger();
    assert_eq!(
        (status, &seen["error"]["code"]),
        (503, &json!("FX_LEDGER_MISSING")),
        "{seen}"
    );
}

/// The order was given and the ledger can no longer be written: the whole list is refused (it writes), and the plan is still read.
#[test]
fn the_plan_is_read_while_the_ledger_cannot_be_written() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.fake.fail_writes_after_place.set(Some((0, 99)));
    let (status, pressed) = desk.press(&plan);
    assert_eq!(status, 500, "{pressed}");
    assert!(desk.orders()["plans"].is_null());
    let (status, seen) = desk.in_ledger();
    FAIL_WRITES.with(|f| f.set((0, 0)));
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["plans"][0]["plan_id"], plan["plan_id"], "{seen}");
    assert_eq!(seen["plans"][0]["state"], "RUNNING", "{seen}");
}

/// The list of the provider's orders that cannot be read is not "no order outside": the answer says it was not read.
#[test]
fn a_list_of_orders_not_read_is_said_not_read_and_an_empty_one_is_not() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    let seen = desk.orders();
    assert!(seen["outside_unread"].is_null(), "{seen}");
    assert_eq!(seen["outside"].as_array().map(Vec::len), Some(0), "{seen}");
    desk.fake.list_fails.set(true);
    let seen = desk.orders();
    assert_eq!(seen["outside_unread"], "NOT_READ", "{seen}");
    assert_eq!(seen["outside"].as_array().map(Vec::len), Some(0), "{seen}");
    assert_eq!(seen["plans"][0]["plan_id"], plan["plan_id"], "{seen}");
    desk.fake.list_fails.set(false);
    assert!(desk.orders()["outside_unread"].is_null());
}

/// A press answered as not sent whose stop cannot be written either: the screen is told it is stopped (nothing of it will be sent), not
/// that it is on its way; and the same once the stop is written.
#[test]
fn a_plan_given_up_is_told_as_stopped_before_its_stop_is_written() {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    super::FAIL_WRITES.with(|f| f.set((1, 99)));
    let (_, answer) = desk.press(&plan);
    let (status, before) = desk.in_ledger();
    super::FAIL_WRITES.with(|f| f.set((0, 0)));
    assert_eq!(answer["error"]["words_code"], "ORDER_NOT_SENT", "{answer}");
    assert_eq!(status, 200, "{before}");
    assert!(
        desk.ledger().iter().all(|line| line["kind"] != "note"),
        "nothing but the plan is written"
    );
    desk.later(5_000);
    desk.tick();
    assert!(desk.ledger().iter().any(|line| line["kind"] == "note"));
    let after = desk.in_ledger().1;
    for seen in [&before, &after] {
        let plan = &seen["plans"][0];
        assert_eq!(plan["state"], "STOPPED", "{seen}");
        assert_eq!(plan["stopped"]["code"], "PLAN_NOT_SENT", "{seen}");
        assert_eq!(plan["stopped"]["message"], GIVEN_UP_WORDS, "{seen}");
        assert_eq!(plan["words_code"], "ORDER_NOT_SENT", "{seen}");
    }
    assert!(desk.fake.placed().is_empty());
}

fn listed_fill(id: &str, client: Value, position: &str) -> Value {
    json!({"fill_id": id, "client_id": client, "side": "BUY", "quantity": "100", "price": "150.001",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "at": "2026-11-18T09:46:39Z",
        "position_id": position, "position_effect": "OPEN"})
}

fn fills_list_calls(desk: &Desk) -> usize {
    desk.fake
        .calls
        .borrow()
        .iter()
        .filter(|(method, _)| method == "fills.list")
        .count()
}

/// A fill on the second page of the provider's fills is noted too, and the answer says all were read.
#[test]
fn a_fill_on_the_next_page_of_the_providers_fills_is_noted() {
    let desk = Desk::new();
    desk.fake
        .fills
        .borrow_mut()
        .push(listed_fill("first", Value::Null, "p7"));
    desk.fake
        .fills_page2
        .replace(Some(vec![listed_fill("second", Value::Null, "p8")]));
    let list = desk.orders();
    assert_eq!(list["fills"].as_array().unwrap().len(), 2, "{list}");
    assert!(list["fills_unread"].is_null(), "{list}");
    assert_eq!(fills_list_calls(&desk), 2);
}

/// The same fill twice in one answer is one line of the ledger.
#[test]
fn a_fill_twice_in_one_answer_is_noted_once() {
    let desk = Desk::new();
    desk.fake.fills.replace(vec![
        listed_fill("x", Value::Null, "p7"),
        listed_fill("x", Value::Null, "p7"),
    ]);
    assert_eq!(desk.orders()["fills"].as_array().unwrap().len(), 1);
    assert_eq!(
        desk.ledger().iter().filter(|l| l["fill_id"] == "x").count(),
        1
    );
    assert_eq!(desk.orders()["fills"].as_array().unwrap().len(), 1);
    assert_eq!(
        desk.ledger().iter().filter(|l| l["fill_id"] == "x").count(),
        1
    );
}

/// A read that did not happen is not "no fills", and a list cut off is said so: the provider's mark, a cursor left after the most
/// pages, or as many fills of a pair as it lists.
#[test]
fn fills_not_read_or_cut_off_are_said_so() {
    let desk = Desk::new();
    assert!(desk.orders()["fills_unread"].is_null());
    desk.fake.fills_fail.set(true);
    assert_eq!(desk.orders()["fills_unread"], "NOT_READ");
    desk.fake.fills_fail.set(false);
    assert!(desk.orders()["fills_unread"].is_null());
    // The provider says it cut the list.
    *desk.fake.fills_more.borrow_mut() = json!({"x-possibly_truncated": true});
    assert_eq!(desk.orders()["fills_unread"], "CUT_OFF");
    *desk.fake.fills_more.borrow_mut() = json!({});
    // As many of a pair as it lists: the next is not seen.
    let desk = Desk::new();
    desk.fake.fills.replace(
        (0..behind::FILLS_PER_PAIR)
            .map(|n| listed_fill(&format!("f{n}"), Value::Null, "p7"))
            .collect(),
    );
    assert_eq!(desk.orders()["fills_unread"], "CUT_OFF");
    // A cursor that does not end: read to the most pages, then said cut off.
    let desk = Desk::new();
    desk.fake
        .fills
        .borrow_mut()
        .push(listed_fill("a", Value::Null, "p7"));
    desk.fake
        .fills_page2
        .replace(Some(vec![listed_fill("b", Value::Null, "p8")]));
    *desk.fake.fills_more.borrow_mut() = json!({});
    desk.fake.always_next.set(true);
    assert_eq!(desk.orders()["fills_unread"], "CUT_OFF");
    assert_eq!(fills_list_calls(&desk), behind::FILLS_PAGES);
}

/// The stop's position and price are looked for on the next pages when the first does not have the fill, and nothing more is
/// asked for when it does (the stop is not put later than before).
#[test]
fn the_position_of_a_fill_is_looked_for_on_the_next_page_only_when_the_first_has_not_got_it() {
    let desk = Desk::new();
    let step = json!({"client_id": "qmine", "avg_price": "150.001", "fills": []});
    desk.fake
        .fills
        .borrow_mut()
        .push(listed_fill("a", json!("qother"), "p1"));
    desk.fake
        .fills_page2
        .replace(Some(vec![listed_fill("b", json!("qmine"), "p9")]));
    let found = filled_of(&desk.fake, &desk.account, &step);
    assert_eq!(found.map(|(position, _)| position), Some("p9".to_owned()));
    assert_eq!(fills_list_calls(&desk), 2);
    // On the first page: one read, as before, though a next page is there.
    let desk = Desk::new();
    desk.fake
        .fills
        .borrow_mut()
        .push(listed_fill("a", json!("qmine"), "p9"));
    desk.fake
        .fills_page2
        .replace(Some(vec![listed_fill("b", json!("qother"), "p1")]));
    assert!(filled_of(&desk.fake, &desk.account, &step).is_some());
    assert_eq!(fills_list_calls(&desk), 1);
    // A provider with no next page: one read, as before. A read that fails: nothing found (the step waits).
    let desk = Desk::new();
    desk.fake
        .fills
        .borrow_mut()
        .push(listed_fill("a", json!("qother"), "p1"));
    assert!(filled_of(&desk.fake, &desk.account, &step).is_none());
    assert_eq!(fills_list_calls(&desk), 1);
    desk.fake.fills_fail.set(true);
    assert!(filled_of(&desk.fake, &desk.account, &step).is_none());
}

/// The first row of the positions of [`Desk::held`] (it says so when the list is an error).
fn first_row(desk: &Desk) -> Value {
    let held = desk.held();
    assert!(held["error"].is_null(), "{held}");
    held["positions"][0].clone()
}

/// Whether the row says the position is covered, and whether the Service knows whether it has a stop (the screen says "not known"
/// when it is not covered and the stop is not known).
fn said_of(row: &Value) -> (bool, bool) {
    (row["protect"]["covered"] == true, row["stop_known"] == true)
}

/// A close whose cancel of the stop went through at the broker, and whose result the ledger cannot take (the disk fails after the
/// broker took the cancel). The record of the stop cannot be read (the list fails, or the record is not in it), so the ledger still
/// has the stop as waiting while the broker has none. The row says neither that the position is covered nor that it is known to have
/// a stop (`stop_known: false`: the broker's open orders are read for it), right after, when the ledger can be written, and after the
/// plan ended: no close goes after a cancel that is not known, and the person is told so. The stop is read as gone when the record can be
/// read again. A restart, with the plan stopped as one no line says was sent, says the same.
#[test]
fn a_stop_whose_cancel_went_through_and_was_not_written_is_not_said_to_cover_the_position() {
    for (list_fails, hides, restart) in [
        (true, false, false),
        (false, true, false),
        (true, false, true),
    ] {
        let label = format!("list_fails={list_fails} hides={hides} restart={restart}");
        let desk = Desk::new();
        let (_, plan) = desk.arm(buy(Some("20")));
        desk.press(&plan);
        desk.later(1_000);
        let (_, plan) = desk
            .arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
        // The stop is there and waits, as the ledger says.
        assert_eq!(said_of(&first_row(&desk)), (true, true), "{label}");
        desk.fake.fail_writes_after_cancel.set(Some((0, 99)));
        let (status, pressed) = desk.press(&plan);
        assert_eq!(status, 500, "{label}: {pressed}");
        assert_eq!(pressed["error"]["code"], "FX_ORDER_SENT_UNRECORDED");
        // The broker has no stop now: one cancelled, and nothing that waits.
        assert!(
            desk.fake
                .orders
                .borrow()
                .iter()
                .all(|o| o["order_type"]["kind"] != "STOP" || o["state"] == "CANCELLED"),
            "{label}"
        );
        if hides {
            for order in desk.fake.orders.borrow_mut().iter_mut() {
                if order["order_type"]["kind"] == "STOP" {
                    order["x-hidden"] = json!(true);
                }
            }
        }
        desk.fake.list_fails.set(list_fails);
        // The ledger cannot be written: the rows come from what the ledger has, and the stop is not counted as covering.
        assert_eq!(said_of(&first_row(&desk)), (false, false), "{label}");
        super::FAIL_WRITES.with(|f| f.set((0, 0)));
        assert_eq!(said_of(&first_row(&desk)), (false, false), "{label}");
        let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
        if restart {
            lock(&NOT_WRITTEN_SINCE).remove(&ledger.dir);
            forgotten(&ledger.dir);
            forget_not_sent(&ledger);
        }
        for _ in 0..3 {
            desk.later(5_000);
            desk.tick();
        }
        desk.later(PLAN_MOST_MS);
        desk.tick();
        assert_eq!(
            closes_placed(&desk),
            0,
            "{label}: no close after a cancel not known"
        );
        let stopped = fold(&desk.ledger())
            .0
            .pop()
            .unwrap()
            .stopped
            .expect("stopped");
        assert!(
            ["CANCEL_UNCONFIRMED", "PLAN_RESTARTED"].contains(&stopped["code"].as_str().unwrap()),
            "{label}: {stopped}"
        );
        assert_eq!(said_of(&first_row(&desk)), (false, false), "{label}");
        if hides {
            // Its record is never read: the broker's open orders are, and none of them closes the position.
            assert_eq!(first_row(&desk)["closing_orders_at_broker"], 0, "{label}");
        } else {
            // Read again: the stop is gone, and the row says so (no stop, known).
            desk.fake.list_fails.set(false);
            let row = first_row(&desk);
            assert_eq!(said_of(&row), (false, true), "{label}: {row}");
            assert!(row["protect"].is_null(), "{label}: {row}");
        }
    }
}

/// The cancel was taken and its answer lost, and the list cannot be read: the same (the ledger's stop is not counted as covering).
/// A cancel the broker refused, with the stop read as still waiting, is not doubted: the row stays covered and the broker's open
/// orders are not read for it.
#[test]
fn a_cancel_not_known_doubts_its_stop_and_a_cancel_refused_does_not() {
    for taken in [true, false] {
        let desk = Desk::new();
        let plan = closing_all(&desk);
        *desk.fake.cancel_as.borrow_mut() = Some((
            taken,
            if taken {
                Err(qrp_provider::session::CallError::Timeout)
            } else {
                wire_error("CANCEL_NOT_ALLOWED", false)
            },
        ));
        // A look at the record that fails (a taken cancel is not known); for a refused one the list is read.
        desk.fake.list_fails.set(taken);
        let (_, pressed) = desk.press(&plan);
        assert_eq!(closes_placed(&desk), 0, "taken={taken}: {pressed}");
        desk.later(PLAN_MOST_MS);
        desk.tick();
        let row = first_row(&desk);
        if taken {
            assert_eq!(said_of(&row), (false, false), "{row}");
        } else {
            assert_eq!(said_of(&row), (true, true), "{row}");
            assert!(row["closing_orders_at_broker"].is_null(), "{row}");
        }
    }
}

/// A Service started again with the ledger still not writable: the plan whose cancel went through is found with nothing sent (its
/// cancel is `PLANNED` and no line says it was sent), the look cannot stop it (`SKIPPED` cannot be written), and the stop is said
/// to be not known from the first read, not only once the plan is stopped. Where the record of the stop cannot be read it stays so
/// for as long as the ledger cannot be written.
#[test]
fn a_plan_found_after_a_restart_with_its_cancel_not_written_doubts_its_stop_while_the_ledger_cannot_be_written()
 {
    let desk = Desk::new();
    let (_, plan) = desk.arm(buy(Some("20")));
    desk.press(&plan);
    desk.later(1_000);
    let (_, plan) =
        desk.arm(json!({"pair": "USD_JPY", "action": "close", "position": "p0", "size": "100"}));
    desk.fake.fail_writes_after_cancel.set(Some((0, 99)));
    assert_eq!(desk.press(&plan).0, 500);
    desk.fake.list_fails.set(true);
    // The Service is started again: what it held in memory is gone, and the ledger still cannot be written.
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    lock(&NOT_WRITTEN_SINCE).remove(&ledger.dir);
    forgotten(&ledger.dir);
    forget_not_sent(&ledger);
    assert_eq!(said_of(&first_row(&desk)), (false, false));
    for _ in 0..3 {
        desk.later(5_000);
        assert!(
            desk.tick_fails(),
            "the plan cannot be stopped in the ledger"
        );
        assert_eq!(said_of(&first_row(&desk)), (false, false));
    }
    assert_eq!(closes_placed(&desk), 0);
    // The ledger takes lines again: the plan is stopped, and the row still does not say that the position is covered.
    super::FAIL_WRITES.with(|f| f.set((0, 0)));
    desk.later(5_000);
    desk.tick();
    let stopped = fold(&desk.ledger())
        .0
        .pop()
        .unwrap()
        .stopped
        .expect("stopped");
    assert_eq!(stopped["code"], "PLAN_RESTARTED", "{stopped}");
    assert_eq!(said_of(&first_row(&desk)), (false, false));
}

/// A plan that is going on in this process with a cancel it has not come to, and a plan written here and not pressed yet, do not
/// doubt the stop they are to take off (the row says covered, and the broker's open orders are not read); the same plan found after
/// a restart (by either ledger, a hand-made plan or a Strategy's) does.
#[test]
fn a_cancel_a_plan_has_not_come_to_does_not_doubt_the_stop_unless_the_plan_was_found_after_a_restart()
 {
    let desk = Desk::new();
    let (_, open) = desk.arm(buy(Some("20")));
    desk.press(&open);
    desk.later(1_000);
    let ledger = Ledger::new(desk.dir.path(), &desk.account.account_id);
    let auto_ledger = super::auto::ledger(desk.dir.path(), &desk.account.account_id);
    let stop = fold(&desk.ledger()).0[0].steps[1]["client_id"].clone();
    let now = desk.fake.now.get();
    let cancel_plan = |id: &str, auto: Value, sent: bool| {
        let mut first = json!({"n": 1, "kind": "CANCEL", "cancel": stop, "position": "p0",
            "when": "NOW", "state": "PLANNED"});
        if sent {
            first = json!({"n": 1, "kind": "MARKET", "state": "FILLED", "sent_at": now});
        }
        let cancel = json!({"n": 2, "kind": "CANCEL", "cancel": stop, "position": "p0",
            "when": "NOW", "state": "PLANNED"});
        json!({"kind": "plan", "plan_id": id, "account": desk.account.account_id, "pair": "USD_JPY",
            "action": "close", "pressed_at": now, "confirmed_at": now, "steps": [first, cancel],
            "auto": auto, "at": now})
    };
    let doubts = |led: &Ledger| {
        let plans = fold(&led.lines().ok().unwrap()).0;
        super::cancels_of(&[(&plans, led)], &stop)
    };
    // A manual plan written here, nothing sent: not doubted. Found after a restart: doubted.
    plan_line(&ledger, now, &cancel_plan("m1", Value::Null, false))
        .ok()
        .expect("written");
    assert_eq!(doubts(&ledger), super::Cancelled::No);
    assert_eq!(said_of(&first_row(&desk)), (true, true));
    lock(&KEEP).fresh.remove("m1");
    assert_eq!(doubts(&ledger), super::Cancelled::Maybe);
    // A plan that sent something in this process and has not come to its cancel: not doubted.
    plan_line(&ledger, now, &cancel_plan("m2", Value::Null, true))
        .ok()
        .expect("written");
    lock(&KEEP).fresh.remove("m2");
    let plans = fold(&desk.ledger()).0;
    let m2 = plans.iter().find(|p| p.id() == "m2").unwrap();
    assert!(!super::found_unstarted(&ledger, m2));
    // A Strategy's plan: the same.
    plan_line(
        &auto_ledger,
        now,
        &cancel_plan("a1", json!({"strategy": "s1"}), false),
    )
    .ok()
    .expect("written");
    assert_eq!(doubts(&auto_ledger), super::Cancelled::No);
    lock(&KEEP).fresh.remove("a1");
    assert_eq!(doubts(&auto_ledger), super::Cancelled::Maybe);
}
