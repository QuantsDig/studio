//! The new orders an AI sends are held back while a plan of the ledger stopped with something the person has not looked at.
//!
//! A plan of the orders pressed by hand stops with an order whose result is not known (`UNKNOWN`: the order may be at the broker), or
//! after a new order that filled, with the stop it was to have put not put (`UNPROTECTED`: the position has none). The person at the
//! screen sees that and decides. An AI that sends the same order again in a new plan cannot see it: a second order is the
//! harm. So, for the pair of such a plan, an AI's new order (`by` in the press, the tool of the screen) is refused before anything
//! is sent (`FX_AI_HELD`, 409) until the person says they have looked (`POST /api/fx/orders/checked`, for that plan only) or the
//! plan is not that any more. The person's own press, and what an AI sends that is not new (a close, a stop, a take-profit, a cancel),
//! are not held.
//!
//! Nothing is written. What holds is read from the lines of the ledger each time (so it holds after a restart); what lets go is
//! the ledger again (the position was closed, or a stop was put, by a later plan), the broker (the position is no longer
//! there, or the record of every unknown order is a refusal or a cancel, read when an AI asks; the screen's own reading of the
//! plans reads nothing more), or the person's word, which is kept in memory until the Service stops (the hold comes back then).
//!
//! It is the caller's own word that says it is an AI (`by`): a press that does not say so is the person's, and is not held.

use super::*;

/// Plans (by ledger and plan id) the person has looked at, since the Service started. Memory only.
static CHECKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Plans (by ledger and plan id) the broker was read to be clear of since the Service started: the position is not there, or
/// the orders of an unknown result were refused or cancelled. Memory only, so that the screen does not show them again.
static CLEAR: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn key(ledger: &Ledger, plan: &PlanState) -> String {
    format!("{}|{}", ledger.dir.display(), plan.id())
}

/// What the ledger knows of the whole of `position`: what the new orders that opened it filled (by their fills, or their own
/// position). `None` when no order of the ledger says (a position opened elsewhere).
fn whole_of(plans: &[PlanState], position: &str) -> Option<Decimal> {
    let mut total = Decimal::ZERO;
    let mut known = false;
    for s in plans
        .iter()
        .flat_map(|p| &p.steps)
        .filter(|s| s["position_effect"] == "OPEN")
    {
        let fills = s["fills"].as_array().into_iter().flatten();
        let of_fills: Vec<Decimal> = fills
            .filter(|f| f["position_id"] == position)
            .filter_map(|f| dec(&f["quantity"]))
            .collect();
        if !of_fills.is_empty() {
            total += of_fills.iter().sum::<Decimal>();
            known = true;
        } else if s["position"] == position
            && let Some(filled) = dec(&s["filled"])
        {
            total += filled;
            known = true;
        }
    }
    known.then_some(total)
}

/// Whether something of the ledger guards `position`: a stop (a step with a stop value: `STOP` or `OCO`) that rests on all of it, or
/// a close (a market close, a stop or a take-profit that was reached) that filled all of it. A take-profit alone, a stop for part of
/// it and a close of part of it guard nothing: the rest of the position has no stop. (When the ledger does not know how much the
/// position is, what is asked for is a stop that rests or a close that filled.)
fn guarded(plans: &[PlanState], position: &str) -> bool {
    let whole = whole_of(plans, position);
    let all = |size: Option<Decimal>| match (size, whole) {
        (Some(size), Some(whole)) => size >= whole,
        (Some(_), None) => true,
        // A step with no size (an old line): it is taken as it was, for all of the position.
        (None, _) => true,
    };
    plans.iter().any(|p| {
        // A close of a part is followed by a stop for the rest in its own plan; it is that stop that guards.
        let part = p.steps.iter().any(|s| s["when"] == "AFTER");
        p.steps.iter().any(|g| {
            g["position_effect"] == "CLOSE"
                && g["position"] == position
                && match g["kind"].as_str() {
                    Some("MARKET") => {
                        g["state"] == "FILLED"
                            && !part
                            && all(dec(&g["filled"]).or_else(|| dec(&g["size"])))
                    }
                    Some("STOP" | "OCO") => {
                        matches!(
                            g["state"].as_str(),
                            Some("PENDING" | "PARTIALLY_FILLED" | "FILLED")
                        ) && all(dec(&g["size"]))
                    }
                    Some("LIMIT") => g["state"] == "FILLED" && all(dec(&g["size"])),
                    _ => false,
                }
        })
    })
}

/// The positions a plan left with no stop though one was asked for (an empty name: a new order that filled, and the position it
/// opened is not known), and whether the broker's list of positions cannot tell that they are clear: one is of a new order that
/// filled only in part (the rest may rest at the broker or fill later), or of a position that is not known. A new order that the
/// provider reads as not filled yet (`PENDING`, when it filled in part and still stands: its record may say no quantity filled) is
/// one that may have filled in part, when the plan stopped with its stop not put:
/// - a new order that filled (or filled in part) and stopped, with a stop (a close of its own) asked for that nothing puts on or
///   closes;
/// - the position of a stop or a take-profit the plan took off, when the close that was to follow it is refused, of no known result,
///   expired or not sent, and nothing else rests on the position (the plan is stopped or over).
///
/// A new order that was sent without a stop is neither.
pub(crate) fn unprotected(plans: &[PlanState], plan: &PlanState) -> (Vec<String>, bool) {
    let mut positions = Vec::new();
    let mut partly = false;
    // A new order that filled into more than one position, or of which not all is read, with a stop asked for: the positions that no
    // stop is on (the plan is over or stopped alike: the stop was put on the first one only).
    for s in plan
        .steps
        .iter()
        .filter(|s| s["position_effect"] == "OPEN" && matches!(s["state"].as_str(), Some("FILLED")))
    {
        let (opened, whole) = crate::fx_orders::opened_positions(s);
        let asked = plan
            .steps
            .iter()
            .any(|g| g["of"] == s["n"] && g["position_effect"] == "CLOSE");
        if !asked || opened.len() <= 1 {
            continue;
        }
        positions.extend(opened.into_iter().filter(|p| !guarded(plans, p)));
        if !whole {
            partly = true;
            positions.push(String::new());
        }
    }
    if plan.stopped.is_some() {
        for s in plan.steps.iter().filter(|s| {
            s["position_effect"] == "OPEN"
                && (matches!(
                    s["state"].as_str(),
                    Some("FILLED" | "PARTIALLY_FILLED" | "PENDING")
                ) || crate::fx_orders::part_filled_open(s))
        }) {
            let asked = plan
                .steps
                .iter()
                .any(|g| g["of"] == s["n"] && g["position_effect"] == "CLOSE");
            match s["position"].as_str() {
                Some(position) if asked && !guarded(plans, position) => {
                    partly |= s["state"] != "FILLED";
                    positions.push(position.to_owned());
                }
                // The position it opened is not known (the provider's fills were not read, or did not have it): the stop that was to
                // go on it could not be made, and which position has none is not known either. Only its own stops are looked at, and
                // the broker's list of positions cannot say it is clear.
                None if asked
                    && !plan.steps.iter().any(|g| {
                        g["of"] == s["n"]
                            && g["position_effect"] == "CLOSE"
                            && matches!(
                                g["state"].as_str(),
                                Some("PENDING" | "PARTIALLY_FILLED" | "FILLED")
                            )
                    }) =>
                {
                    partly = true;
                    positions.push(String::new());
                }
                _ => {}
            }
        }
    }
    if (plan.stopped.is_some() || plan.state() == "DONE")
        && protect_not_put(Some(plans), plan).is_some()
        && let Some(position) = plan
            .steps
            .iter()
            .filter(|s| s["kind"] == "CANCEL" && s["state"] == "CANCELLED")
            .find_map(|s| s["position"].as_str())
    {
        positions.push(position.to_owned());
    }
    positions.sort();
    positions.dedup();
    (positions, partly)
}

/// What a plan left that nobody has looked at, from the ledger alone: `UNKNOWN` (a stopped plan's step that places an order has no
/// known result) and `UNPROTECTED` (a position with no stop though one was asked for: [`unprotected`]). Both can hold at once: an
/// order of no known result that is found refused at the broker (it is not `UNKNOWN` any more) leaves the new order it was the stop
/// of without one.
pub(crate) fn whys(plans: &[PlanState], plan: &PlanState) -> Vec<&'static str> {
    let mut found = Vec::new();
    if plan.stopped.is_some()
        && plan.steps.iter().any(|s| {
            s["kind"] != "CANCEL" && matches!(s["state"].as_str(), Some("SENT" | "UNKNOWN"))
        })
    {
        found.push("UNKNOWN");
    }
    if !unprotected(plans, plan).0.is_empty() {
        found.push("UNPROTECTED");
    }
    found
}

/// (test) The first of [`whys`].
#[cfg(test)]
pub(crate) fn why(plans: &[PlanState], plan: &PlanState) -> Option<&'static str> {
    whys(plans, plan).first().copied()
}

/// What stays on the screen until the person has said they looked: what holds an AI's new orders back ([`whys`]). Of the ledger
/// alone, whatever the day.
pub(crate) fn lingers(plans: &[PlanState], plan: &PlanState) -> bool {
    !whys(plans, plan).is_empty()
}

/// The plans of the ledger that hold an AI's new orders now, as far as the ledger and what was said or read before tell: plan id
/// and pair, and why.
pub(super) fn holds(ledger: &Ledger, plans: &[PlanState]) -> Vec<(String, String, &'static str)> {
    let checked = lock(&CHECKED);
    let clear = lock(&CLEAR);
    plans
        .iter()
        .filter(|p| !checked.contains(&key(ledger, p)))
        .flat_map(|p| whys(plans, p).into_iter().map(move |why| (p, why)))
        .filter(|(p, why)| !clear.contains(&format!("{}|{why}", key(ledger, p))))
        .map(|(p, why)| {
            (
                p.id().to_owned(),
                p.plan["pair"].as_str().unwrap_or_default().to_owned(),
                why,
            )
        })
        .collect()
}

/// Whether the broker shows a held plan to be clear: its position is not there (`UNPROTECTED`), or every order of an unknown result is
/// found as refused, cancelled or expired (`UNKNOWN`). What cannot be read is not clear.
fn clear_at_broker(
    account: &BoundAccount,
    venue: &dyn Venue,
    plans: &[PlanState],
    plan: &PlanState,
    why: &str,
    held: &mut Option<Result<Vec<Position>, ()>>,
) -> bool {
    if why == "UNKNOWN" {
        return plan
            .steps
            .iter()
            .filter(|s| {
                s["kind"] != "CANCEL" && matches!(s["state"].as_str(), Some("SENT" | "UNKNOWN"))
            })
            .all(|s| {
                looked_up(venue, account, &s["client_id"]).is_some_and(|record| {
                    // Refused, cancelled or expired with nothing filled, as the record says it: a record with no filled quantity,
                    // or one that says the quantity is not known, is not read as none.
                    matches!(
                        record["state"].as_str(),
                        Some("REJECTED" | "CANCELLED" | "EXPIRED")
                    ) && record["x-filled_quantity_unknown"] != true
                        && record["filled_quantity"]
                            .as_str()
                            .and_then(|filled| dec(&json!(filled)))
                            .is_some_and(|filled| filled.is_zero())
                })
            });
    }
    let (at_risk, partly) = unprotected(plans, plan);
    // What filled in part may rest, or fill, at the broker: the list of positions does not tell that it is clear.
    if partly {
        return false;
    }
    let held = held.get_or_insert_with(|| positions(venue, account).map_err(|_| ()));
    let Ok(held) = held else {
        return false;
    };
    // An empty list is not "no position": just after a connection it is empty too, and the two are not told apart (the person's word
    // or the ledger lets go of it).
    !held.is_empty()
        && !at_risk.is_empty()
        && at_risk
            .iter()
            .all(|position| !held.iter().any(|p| p.id == *position))
}

/// Refuses an AI's new order for `pair` while a plan of the ledger holds it (`FX_AI_HELD`, 409, nothing sent).
pub(super) fn not_held(
    account: &BoundAccount,
    ledger: &Ledger,
    venue: &dyn Venue,
    plans: &[PlanState],
    pair: &str,
) -> Result<(), Response> {
    let mut at_broker = None;
    for (id, held_pair, why) in holds(ledger, plans) {
        if held_pair != pair {
            continue;
        }
        let Some(plan) = plans.iter().find(|p| p.id() == id) else {
            continue;
        };
        if clear_at_broker(account, venue, plans, plan, why, &mut at_broker) {
            lock(&CLEAR).insert(format!("{}|{why}", key(ledger, plan)));
            continue;
        }
        let message = if why == "UNKNOWN" {
            "この通貨ペアには、結果が分からないまま止まった注文があります（取引先に届いているかもしれません）。取引先の画面で注文と建玉を確かめて、本人が QuantsDig の画面で「確かめた」を押すまで、AI からの新規の注文は送れません。送り直さないでください。この注文は送っていません。QuantsDig を起動し直すと、もう一度確かめる必要があります"
        } else {
            "この通貨ペアには、約定したのに損切りが付かないまま止まった注文があります（建玉に損切りが無いかもしれません）。取引先の画面で建玉と注文を確かめて、本人が QuantsDig の画面で「確かめた」を押すまで、AI からの新規の注文は送れません。送り直さないでください。この注文は送っていません。QuantsDig を起動し直すと、もう一度確かめる必要があります"
        };
        return Err(Response::json(
            409,
            &json!({"error": {
                "code": "FX_AI_HELD",
                "message": message,
                "words_code": "AI_HELD",
                "words_values": {"plan_id": id, "pair": pair, "why": why},
            }}),
        ));
    }
    Ok(())
}

/// `POST /api/fx/orders/checked` `{account, plan_id, human_confirmed: true}`: the person has looked at the broker's screen for that
/// plan. Only that plan is let go of, and only until the Service stops. Not for an AI (`by` is refused), and not for a plan that holds
/// nothing.
pub(super) fn checked(data_root: &Path, account: &BoundAccount, body: &Value) -> Answer {
    if sender(body)?.is_some() {
        return Err(refuse(
            403,
            "HUMAN_ONLY",
            "これは本人が画面で押す操作です。AI からは呼べません",
        ));
    }
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(refuse(
            400,
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です（本人が取引先の画面で確かめてから押します）",
        ));
    }
    let id = body["plan_id"]
        .as_str()
        .ok_or_else(|| invalid("plan_id が要ります"))?;
    let ledger = Ledger::new(data_root, &account.account_id);
    // The plans of the ledger of the orders sent for signals too: the screen lists them as it lists these.
    let (mut plans, _) = fold(&ledger.lines()?);
    plans.extend(auto::plans_beside(&ledger)?);
    let plan = plans
        .iter()
        .find(|p| p.id() == id)
        .filter(|p| lingers(&plans, p))
        .ok_or_else(|| {
            refuse(
                404,
                "FX_HELD_PLAN_NOT_FOUND",
                "その注文は、AI の新規を止めている注文ではありません",
            )
        })?;
    lock(&CHECKED).insert(key(&ledger, plan));
    Ok(Response::json(
        200,
        &json!({"plan_id": id, "checked": true, "kept": "UNTIL_STOPPED"}),
    ))
}

/// (test) The Service started again: what the person said is gone.
#[cfg(test)]
pub(super) fn forget_checked() {
    lock(&CHECKED).clear();
    lock(&CLEAR).clear();
}

/// Whether the person has said they looked at the plan (`POST /api/fx/orders/checked`), since the Service started. `ledger_dir` is the
/// folder of the ledger of the orders pressed by hand (where the person's word is kept for the plans of both ledgers).
pub(crate) fn is_checked(ledger_dir: &Path, plan: &PlanState) -> bool {
    lock(&CHECKED).contains(&format!("{}|{}", ledger_dir.display(), plan.id()))
}
