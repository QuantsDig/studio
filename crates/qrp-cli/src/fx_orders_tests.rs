//! The orders pressed for by hand, against a broker that lives in memory. Every rate here is
//! made up; no order leaves the test.

use std::cell::{Cell, RefCell};

use super::*;

const T0: i64 = 1_795_000_000_000;

fn none(_: Value) {}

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
    /// The market order fills this far from the rate, against the one who orders.
    slip: Cell<Decimal>,
    /// The widest hours of the spread, as the history would measure them.
    wide: Cell<Option<Wide>>,
    /// The next new limits rest whatever the rate, and the next market orders are refused.
    rest_entries: Cell<u32>,
    refuse_markets: Cell<u32>,
    /// The next cancels of the legs of a filled order are taken and not finished at once.
    slow_cancels: Cell<u32>,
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
            drop_order: Cell::new(false),
            drop_place_number: Cell::new(0),
            list_hides_filled: Cell::new(false),
            positions_fail: Cell::new(false),
            stale_positions: RefCell::new(None),
            stale_for: Cell::new(None),
            fail_after_stale: Cell::new(false),
            list_fails: Cell::new(false),
            slip: Cell::new(Decimal::ZERO),
            wide: Cell::new(None),
            rest_entries: Cell::new(0),
            refuse_markets: Cell::new(0),
            slow_cancels: Cell::new(0),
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
                record["x-fills"] = json!([self.fills.borrow().last()]);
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
            record["state"] = json!("PENDING");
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
            "fills.list" => Called::Ok(json!({"fills": *self.fills.borrow()})),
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
    fn new() -> Desk {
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
        let whole = read_whole(&ledger.months().unwrap()).unwrap();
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
    // Lines added behind what was read, and a line that is not JSON among them.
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
            file.write_all(b"not a line\n").unwrap();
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
    assert!(ledger.append(T0, json!({"kind": "plan", "n": 1})).is_ok());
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
        numbers(&read_whole(&ledger.months().unwrap()).unwrap()),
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
    // Refused by the company: the step shows the refusal as it is and the plan is not "stopped" (no message of its
    // own, as before); only a close that is not known or timed out says the words.
    let desk = Desk::new();
    let plan = closing_all(&desk);
    desk.fake.refuse_markets.set(1);
    let (_, pressed) = desk.press(&plan);
    assert_eq!(pressed["steps"][1]["state"], "REJECTED", "{pressed}");
    assert!(pressed["stopped"].is_null(), "{pressed}");
    // The plan is over (its state is not changed), and the words about the stop are in `notice`, on the answer to
    // the press and on the day's orders.
    assert_eq!(pressed["state"], "DONE", "{pressed}");
    let words = "外した損切り・利確は付け直していません";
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

/// A half close that is refused has its stop put again on the rest by the plan itself, so there is no notice.
#[test]
fn a_refused_half_close_has_no_notice_since_the_stop_is_put_again() {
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
    assert_eq!(pressed["steps"][2]["state"], "PENDING", "{pressed}");
    assert!(pressed["notice"].is_null(), "{pressed}");
}

// ---------------------------------------------------------------------------------------
// The words about the stop not put again are not kept once the position is closed, and are kept while it may be left.

fn refused_whole_close(desk: &Desk) -> Value {
    let plan = closing_all(desk);
    desk.fake.refuse_markets.set(1);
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
    // `stop` with the ledger gone (known to have been there): the note is written, and the words are those of the unread ledger.
    let dir = tempfile::tempdir().unwrap();
    let ledger = Ledger::at(dir.path().join("ledger"), "q");
    assert!(ledger.append(T0, json!({"kind": "note", "n": 1})).is_ok());
    assert_eq!(ledger.lines().ok().unwrap().len(), 1);
    std::fs::remove_dir_all(&ledger.dir).unwrap();
    let mut plan = plan;
    assert!(
        stop(
            &ledger,
            &mut plan,
            T0,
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
    assert_eq!(
        ledger.lines().ok().unwrap().len(),
        1,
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
