//! The saved practice (docs/spec/practice.md §7): its record, the questions, the decisions,
//! the stand-aside, the end, and nothing after the day the person is at.

mod common;

use common::*;
use qrp_data::Date;
use qrp_strategy::practice_store::{
    Answer, DefinitionCopy, PickRecord, PracticeDefinition, PracticeStore, Progress, Shape, Stamp,
    ask, ask_runs, decide, expect, expect_runs, finish, question_context, resume, stand_aside,
};
use qrp_strategy::{Definition, SettingsRecord};
use serde_json::Map;

const C: &str = "13030";

fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-01-31");
    for (code, first) in [(A, 3000.0), (B, 2000.0), (C, 1000.0)] {
        for k in 0..w.sessions.len() {
            let volume = if k == 0 { first } else { 1000.0 };
            w.row(code, k, 99.5, 100.0, Some(volume), Some(1.0));
        }
        w.classify(code);
    }
    w
}

fn strategy() -> Definition {
    definition("linear_score(s.volume, 0, 3000)", "s.close < 0", 0.2)
}

fn stamp() -> Stamp {
    Stamp {
        decided_at: "2024-02-01T00:00:00Z".into(),
        build_id: "test".into(),
        view: 1,
    }
}

fn create(data_root: &std::path::Path, from: Date, to: Date) -> PracticeDefinition {
    PracticeStore::new(data_root)
        .create(|id| PracticeDefinition {
            practice_id: id.to_owned(),
            strategy_id: "s1".into(),
            name: "x".into(),
            strategy_saved_at: "2024-01-01T00:00:00Z".into(),
            definition_digest: DefinitionCopy::from(&strategy()).digest(),
            definition: DefinitionCopy::from(&strategy()),
            parameters: Map::new(),
            from: from.to_string(),
            to: to.to_string(),
            initial_cash: "100000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SettingsRecord {
                target_gross_budget_jpy: 10_000_000,
                minimum_purchasable_lots: 1,
                withholding_tax: false,
                budget_follows_cash: false,
                max_positions: Some(2),
                add_buy: None,
                reserve_ratio: None,
                position_budget: None,
                account_spec: None,
            },
            blind: false,
            repeat: false,
            created_at: "2024-02-01T00:00:00Z".into(),
        })
        .unwrap()
}

fn question(
    view: &qrp_data::View,
    root: &std::path::Path,
    id: &str,
) -> qrp_strategy::practice::Question {
    match ask(view, root, id).unwrap().0 {
        Progress::Question(q) => q,
        Progress::Complete { .. } => panic!("a question"),
    }
}

fn buy_all_but(q: &qrp_strategy::practice::Question, pass: &[&str]) -> Answer {
    Answer {
        choices: q
            .candidates
            .iter()
            .map(|c| {
                let pick = if pass.contains(&c.instrument_id.as_str()) {
                    PickRecord::Pass
                } else {
                    PickRecord::Buy
                };
                (c.instrument_id.clone(), pick, None)
            })
            .collect(),
    }
}

#[test]
fn a_practice_is_asked_decided_and_finished() {
    let w = world();
    let s = w.sessions.clone();
    let (root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let practice = create(data.path(), s[0], s[4]);
    let id = practice.practice_id.clone();
    assert_eq!(id, "p1");
    // Day 0: the three candidates; A is bought, B and C passed over.
    let q = question(&view, data.path(), &id);
    assert_eq!(q.decision, s[0]);
    assert_eq!(q.candidates.len(), 3);
    decide(
        &view,
        data.path(),
        &id,
        s[0],
        &buy_all_but(&q, &["JP_1302", "JP_1303"]),
        &stamp(),
    )
    .unwrap();
    // A day is decided once, and only the day asked about.
    assert_eq!(
        decide(
            &view,
            data.path(),
            &id,
            s[0],
            &buy_all_but(&q, &[]),
            &stamp()
        )
        .unwrap_err()
        .code,
        "PRACTICE_DAY_MISMATCH"
    );
    // Day 1 asks about B and C again (A is held).
    let q = question(&view, data.path(), &id);
    assert_eq!(q.decision, s[1]);
    assert_eq!(q.holdings, 1);
    let ids: Vec<&str> = q
        .candidates
        .iter()
        .map(|c| c.instrument_id.as_str())
        .collect();
    assert_eq!(ids, ["JP_1302", "JP_1303"]);
    // Nothing is finished while a day up to the end is undecided.
    assert_eq!(
        finish(&view, data.path(), &id, s[4], "2024-02-02T00:00:00Z")
            .unwrap_err()
            .code,
        "PRACTICE_UNDECIDED_DAY"
    );
    // Stopping at day 0 (decided) gives the result of that day; the record says when.
    let summary = finish(&view, data.path(), &id, s[0], "2024-02-02T00:00:00Z").unwrap();
    assert_eq!(summary.decisions.outcomes["HUMAN_PASSED"], 2);
    let stored = PracticeStore::new(data.path()).get(&id).unwrap();
    assert_eq!(stored.finished.unwrap().end_day, s[0].to_string());
    assert!(
        PracticeStore::new(data.path())
            .area(&id)
            .join("summary.json")
            .exists()
    );
    // A finished practice takes no more.
    assert_eq!(
        ask(&view, data.path(), &id).unwrap_err().code,
        "PRACTICE_FINISHED"
    );
    drop(root);
}

#[test]
fn answers_are_the_first_candidates_and_stop_only_when_the_slots_are_full() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[4]).practice_id;
    let q = question(&view, data.path(), &id);
    assert_eq!(q.candidates.len(), 3);
    assert_eq!(q.free_slots, Some(2));
    let answer = |picks: &[(usize, PickRecord)]| Answer {
        choices: picks
            .iter()
            .map(|&(k, pick)| (q.candidates[k].instrument_id.clone(), pick, None))
            .collect(),
    };
    let refused = |answer: &Answer| {
        let code = decide(&view, data.path(), &id, s[0], answer, &stamp())
            .unwrap_err()
            .code;
        // Nothing is recorded by a refusal.
        assert!(
            PracticeStore::new(data.path())
                .records(&id)
                .unwrap()
                .is_empty()
        );
        code
    };
    let (buy, pass) = (PickRecord::Buy, PickRecord::Pass);
    // A gap (the third without the second), an instrument that is not a candidate, an
    // instrument twice, and no answer at all are refused.
    let mut extra = buy_all_but(&q, &[]);
    extra
        .choices
        .push(("JP_9999".into(), PickRecord::Buy, None));
    let mut twice = buy_all_but(&q, &[]);
    twice.choices.push(twice.choices[0].clone());
    for bad in [answer(&[(0, buy), (2, buy)]), extra, twice, answer(&[])] {
        assert_eq!(refused(&bad), "PRACTICE_CHOICES_INVALID");
    }
    // One buy leaves a slot free, and a pass fills none: the rest must be answered too.
    for short in [answer(&[(0, buy)]), answer(&[(0, pass), (1, buy)])] {
        assert_eq!(refused(&short), "PRACTICE_CHOICES_INVALID");
    }
    // What the engine's allocation would do with the buys, before anything is recorded.
    let picks = |a: &Answer| -> Vec<(String, PickRecord)> {
        a.choices.iter().map(|(i, p, _)| (i.clone(), *p)).collect()
    };
    let one = expect(&view, data.path(), &id, s[0], &picks(&answer(&[(0, buy)]))).unwrap();
    assert_eq!((one.ordered, one.filled), (1, false));
    let two = expect(
        &view,
        data.path(),
        &id,
        s[0],
        &picks(&answer(&[(0, pass), (1, buy), (2, buy)])),
    )
    .unwrap();
    assert_eq!((two.ordered, two.filled), (2, true));
    // Passing over the first, buying the next two fills the slots and leaves nothing unasked;
    // buying the first two fills them and leaves the third unasked.
    let early = answer(&[(0, buy), (1, buy)]);
    let e = expect(&view, data.path(), &id, s[0], &picks(&early)).unwrap();
    assert!(e.filled);
    assert_eq!(e.buys.len(), 2);
    assert_eq!(e.buys[0].rank, 1);
    // 300 shares each: 30% of 100,000 at 100 yen.
    assert_eq!(e.buys[0].order.as_ref().unwrap().quantity, Some(300));
    decide(&view, data.path(), &id, s[0], &early, &stamp()).unwrap();
    let records = PracticeStore::new(data.path()).records(&id).unwrap();
    assert_eq!(records[0].unshown().len(), 1);
    assert_eq!(records[0].unshown()[0].instrument_id, "JP_1303");
    // The unasked one is not a pass in the result either.
    let summary = finish(&view, data.path(), &id, s[0], "2024-02-02T00:00:00Z").unwrap();
    assert_eq!(summary.decisions.outcomes["HUMAN_UNASKED"], 1);
    assert!(!summary.decisions.outcomes.contains_key("HUMAN_PASSED"));
}

#[test]
fn a_buy_the_allocation_cannot_make_does_not_fill_a_slot() {
    // B costs 60,000 yen a lot, over the even share (50,000) of the 100,000 yen for two BUYs:
    // the allocation passes it over, so buying A and B fills one of the two slots, not two.
    let mut w = World::new("2024-01-01", "2024-01-31");
    for (code, first, price) in [(A, 3000.0, 100.0), (B, 2000.0, 600.0), (C, 1000.0, 100.0)] {
        for k in 0..w.sessions.len() {
            let volume = if k == 0 { first } else { 1000.0 };
            w.row(code, k, price - 0.5, price, Some(volume), Some(1.0));
        }
        w.classify(code);
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[4]).practice_id;
    let q = question(&view, data.path(), &id);
    let ids: Vec<String> = q
        .candidates
        .iter()
        .map(|c| c.instrument_id.clone())
        .collect();
    assert_eq!(ids, ["JP_1301", "JP_1302", "JP_1303"]);
    let buy = |n: usize| -> Vec<(String, PickRecord)> {
        ids[..n]
            .iter()
            .map(|i| (i.clone(), PickRecord::Buy))
            .collect()
    };
    let two = expect(&view, data.path(), &id, s[0], &buy(2)).unwrap();
    assert_eq!((two.ordered, two.filled), (1, false));
    assert!(two.buys[0].order.is_some());
    assert!(two.buys[1].order.is_none());
    assert_eq!(
        two.buys[1].outcome.as_deref(),
        Some("ALLOCATION_SHARE_INSUFFICIENT")
    );
    // The early stop is refused there, and allowed once a third buy fills the second slot.
    let answer = |n: usize| Answer {
        choices: buy(n).into_iter().map(|(i, p)| (i, p, None)).collect(),
    };
    assert_eq!(
        decide(&view, data.path(), &id, s[0], &answer(2), &stamp())
            .unwrap_err()
            .code,
        "PRACTICE_CHOICES_INVALID"
    );
    let all = expect(&view, data.path(), &id, s[0], &buy(3)).unwrap();
    assert_eq!((all.ordered, all.filled), (2, true));
    // All three answered: nothing is unasked.
    decide(&view, data.path(), &id, s[0], &answer(3), &stamp()).unwrap();
    let records = PracticeStore::new(data.path()).records(&id).unwrap();
    assert!(records[0].unshown().is_empty());
}

#[test]
fn an_estimate_is_run_once_for_the_same_choices() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[4]).practice_id;
    let q = question(&view, data.path(), &id);
    let picks: Vec<(String, PickRecord)> = q
        .candidates
        .iter()
        .take(2)
        .map(|c| (c.instrument_id.clone(), PickRecord::Buy))
        .collect();
    assert_eq!(expect_runs(data.path(), &id), 0);
    let first = expect(&view, data.path(), &id, s[0], &picks).unwrap();
    // The same choices (here, in the decision that follows) take the kept estimate.
    assert_eq!(
        expect(&view, data.path(), &id, s[0], &picks).unwrap(),
        first
    );
    let answer = Answer {
        choices: picks.iter().map(|(i, p)| (i.clone(), *p, None)).collect(),
    };
    decide(&view, data.path(), &id, s[0], &answer, &stamp()).unwrap();
    assert_eq!(expect_runs(data.path(), &id), 1);
    // A day that is not the one asked about is refused.
    assert_eq!(
        expect(&view, data.path(), &id, s[3], &picks)
            .unwrap_err()
            .code,
        "PRACTICE_DAY_MISMATCH"
    );
}

#[test]
fn standing_aside_skips_the_days_and_resuming_asks_again() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[9]).practice_id;
    // Two sessions aside from day 0: the next question is day 2.
    stand_aside(
        &view,
        data.path(),
        &id,
        s[0],
        Some(2),
        Some("地合い".into()),
        &stamp(),
    )
    .unwrap();
    assert_eq!(question(&view, data.path(), &id).decision, s[2]);
    // Until resumed: nothing is left to ask, and resuming on day 5 asks again from there.
    let q = question(&view, data.path(), &id);
    stand_aside(&view, data.path(), &id, s[2], None, None, &stamp()).unwrap();
    assert!(matches!(
        ask(&view, data.path(), &id).unwrap().0,
        Progress::Complete { .. }
    ));
    assert_eq!(q.decision, s[2]);
    resume(&view, data.path(), &id, s[5], &stamp()).unwrap();
    assert_eq!(question(&view, data.path(), &id).decision, s[5]);
    // Resuming where nobody stood aside is refused.
    assert_eq!(
        resume(&view, data.path(), &id, s[7], &stamp())
            .unwrap_err()
            .code,
        "PRACTICE_NOT_STANDING_ASIDE"
    );
    let aside = PracticeStore::new(data.path()).records(&id).unwrap();
    assert_eq!(aside.len(), 3);
}

#[test]
fn the_record_is_kept_and_deleting_only_marks_it() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let first = create(data.path(), s[0], s[4]);
    let store = PracticeStore::new(data.path());
    assert_eq!(first.definition_digest, first.definition.digest());
    assert_eq!(first.definition.definition(), strategy());
    // A cut-off last line is not a record and the next append drops it.
    let q = question(&view, data.path(), &first.practice_id);
    decide(
        &view,
        data.path(),
        &first.practice_id,
        s[0],
        &buy_all_but(&q, &[]),
        &stamp(),
    )
    .unwrap();
    let path = data.path().join("practices/p1/decisions.ndjson");
    let mut text = std::fs::read(&path).unwrap();
    text.extend_from_slice(b"{\"kind\":\"deci");
    std::fs::write(&path, text).unwrap();
    assert_eq!(store.records("p1").unwrap().len(), 1);
    // Deleting hides it, keeps the files, and the number is not reused.
    store.delete("p1", "2024-02-03T00:00:00Z").unwrap();
    assert!(store.list().unwrap().is_empty());
    assert_eq!(store.get("p1").unwrap_err().code, "PRACTICE_NOT_FOUND");
    assert!(path.exists());
    assert_eq!(create(data.path(), s[0], s[4]).practice_id, "p2");
    // The same Strategy over the same days is a repeat.
    assert!(store.overlaps("s1", s[2], s[3]).unwrap());
    assert!(!store.overlaps("s2", s[2], s[3]).unwrap());
}

#[test]
fn nothing_after_the_day_asked_about_is_in_the_question() {
    // The Data Plane goes on to the end of January; the question of day 0 holds nothing of
    // the days after it, and a practice that ends at day 0 never runs a later day.
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[10]).practice_id;
    let q = question(&view, data.path(), &id);
    let text = format!("{q:?}");
    for later in &s[1..] {
        assert!(!text.contains(&later.to_string()), "{later}");
    }
    decide(
        &view,
        data.path(),
        &id,
        s[0],
        &buy_all_but(&q, &[]),
        &stamp(),
    )
    .unwrap();
    let summary = finish(&view, data.path(), &id, s[0], "2024-02-02T00:00:00Z").unwrap();
    assert!(summary.decision_end.starts_with(&s[0].to_string()));
}

#[test]
fn an_ask_is_run_once_until_a_record_or_the_view_changes() {
    let w = world();
    let s = w.sessions.clone();
    let (root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[4]).practice_id;
    let runs = || ask_runs(data.path(), &id);
    assert_eq!(runs(), 0);
    let q = question(&view, data.path(), &id);
    // Asking again, and the check of the day inside a decision, take the kept answer.
    assert_eq!(question(&view, data.path(), &id), q);
    assert_eq!(runs(), 1);
    // A wrong day is refused from the kept answer too.
    assert_eq!(
        decide(
            &view,
            data.path(),
            &id,
            s[3],
            &buy_all_but(&q, &[]),
            &stamp()
        )
        .unwrap_err()
        .code,
        "PRACTICE_DAY_MISMATCH"
    );
    assert_eq!(runs(), 1);
    // Buying only the first leaves a slot, so the next day is asked too (a day with every slot
    // taken is not).
    let rest: Vec<&str> = q
        .candidates
        .iter()
        .skip(1)
        .map(|c| c.instrument_id.as_str())
        .collect();
    decide(
        &view,
        data.path(),
        &id,
        s[0],
        &buy_all_but(&q, &rest),
        &stamp(),
    )
    .unwrap();
    assert_eq!(runs(), 1);
    // The record changed the question: the next ask runs, and is then kept.
    let next = question(&view, data.path(), &id);
    assert_ne!(next.decision, q.decision);
    assert_eq!(question(&view, data.path(), &id), next);
    assert_eq!(runs(), 2);
    drop(root);
}

/// A world whose adjusted close is 100 (102 on session 70) while the raw price halves on
/// session 51 with a 0.5 factor, and whose prices after session 70 are `later` times the
/// adjusted ones. The instrument `B` is listed only from session 50.
fn shaped_world(later: f64) -> World {
    let mut w = World::new("2024-01-01", "2024-04-30");
    for k in 0..w.sessions.len() {
        let adjusted = match k {
            70 => 102.0,
            71.. => 100.0 * later,
            _ => 100.0,
        };
        let (raw, factor) = if k >= 51 {
            (adjusted * 0.5, if k == 51 { 0.5 } else { 1.0 })
        } else {
            (adjusted, 1.0)
        };
        // The open is 1% under the close, so the low is under the close too.
        w.row(A, k, raw * 0.99, raw, Some(1000.0), Some(factor));
        if k >= 50 {
            w.row(B, k, raw * 0.99, raw, Some(1000.0), Some(factor));
        }
    }
    w
}

fn shapes_at_70(later: f64) -> std::collections::BTreeMap<String, Option<Shape>> {
    let ids = ["JP_1301".to_owned(), "JP_1302".to_owned()];
    let w = shaped_world(later);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    question_context(&view, s[0], s[70], &ids).shapes
}

#[test]
fn a_shape_is_read_from_adjusted_prices_up_to_the_day_only() {
    let shapes = shapes_at_70(1.0);
    // 102 over 100 a day, five and twenty sessions back; the ten-day low is 99, so W = 3.03%
    // and a 2% move is 0.66 W: a day's level 2, the week's level 1 (width W times root 5),
    // the month's level 0 (W times root 20). The raw price fell by half 19 sessions back.
    let a = shapes["JP_1301"].as_ref().unwrap();
    assert_eq!(a.levels, [[0, 0, 2], [0, 0, 1], [0, 0, 0]]);
    assert!((a.stop_width - (102.0 / 99.0 - 1.0)).abs() < 1e-9);
    assert!((a.returns[2][2] - 0.02).abs() < 1e-9);
    // B has 21 sessions of history: unknown.
    assert!(shapes["JP_1302"].is_none());
    // Nothing after the day is read: the same shapes with the later prices tenfold.
    assert_eq!(shapes_at_70(10.0), shapes);
}

#[test]
fn a_volume_is_adjusted_to_shares_and_a_missing_one_is_not_zero() {
    // The raw volume is 1000 a day; the factor 0.5 on session 51 halves the adjusted volume
    // from then on (`adj_volume` = volume times the cumulative factor), as it doubles the price.
    // Session 5 has no volume, and B is listed only from session 50: neither is a 0.
    let mut w = World::new("2024-01-01", "2024-04-30");
    for k in 0..w.sessions.len() {
        let factor = if k == 51 { 0.5 } else { 1.0 };
        let volume = (k != 5).then_some(1000.0);
        w.row(A, k, 99.5, 100.0, volume, Some(factor));
        if k >= 50 {
            w.row(B, k, 99.5, 100.0, Some(1000.0), Some(factor));
        }
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let ids = ["JP_1301".to_owned(), "JP_1302".to_owned()];
    let context = question_context(&view, s[0], s[70], &ids);
    assert_eq!(context.days.len(), 71);
    let a = &context.volumes["JP_1301"];
    assert_eq!(a.len(), 71);
    assert_eq!(a[4], Some(1000.0));
    assert_eq!(a[5], None);
    assert_eq!(a[50], Some(1000.0));
    assert_eq!(a[51], Some(500.0));
    assert_eq!(a[70], Some(500.0));
    let b = &context.volumes["JP_1302"];
    assert!(b[..50].iter().all(Option::is_none));
    assert_eq!(b[50], Some(1000.0));
    // The days end at the day asked about, so no later volume is there.
    assert_eq!(context.days.last(), Some(&s[70]));
}

#[test]
fn a_short_answer_expands_to_the_first_candidates_with_the_passes_made_explicit() {
    use qrp_strategy::practice_store::expand_answer;
    use std::collections::BTreeMap;
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let data = tempfile::tempdir().unwrap();
    let id = create(data.path(), s[0], s[4]).practice_id;
    let q = question(&view, data.path(), &id);
    let ids: Vec<String> = q
        .candidates
        .iter()
        .map(|c| c.instrument_id.clone())
        .collect();
    assert_eq!(ids.len(), 3);
    let reasons = BTreeMap::from([(ids[1].clone(), "割高".to_owned())]);
    let expand = |answered: usize, buys: &[String], reasons: &BTreeMap<String, String>| {
        expand_answer(&view, data.path(), &id, s[0], answered, buys, reasons)
    };
    // The first two answered, the first bought: the second is a pass (with its reason), the third is not asked.
    let answer = expand(2, &ids[..1], &reasons).unwrap();
    assert_eq!(
        answer.choices,
        vec![
            (ids[0].clone(), PickRecord::Buy, None),
            (ids[1].clone(), PickRecord::Pass, Some("割高".to_owned())),
        ]
    );
    // A buy or a reason outside the answered, a buy named twice, or more than the candidates is refused.
    let none = BTreeMap::new();
    for bad in [
        expand(1, &ids[1..2], &none),
        expand(
            2,
            &ids[..1],
            &BTreeMap::from([(ids[2].clone(), "x".to_owned())]),
        ),
        expand(2, &[ids[0].clone(), ids[0].clone()], &none),
        expand(4, &[], &none),
        expand(1, &["JP_9999".to_owned()], &none),
    ] {
        assert_eq!(bad.unwrap_err().code, "PRACTICE_CHOICES_INVALID");
    }
    // Nothing answered expands to nothing, which `decide` refuses.
    let empty = expand(0, &[], &none).unwrap();
    assert!(empty.choices.is_empty());
    assert_eq!(
        decide(&view, data.path(), &id, s[0], &empty, &stamp())
            .unwrap_err()
            .code,
        "PRACTICE_CHOICES_INVALID"
    );
}

#[test]
fn a_practice_made_before_the_limit_left_the_strategy_keeps_the_limit_of_its_copy() {
    let mut practice = {
        let data = tempfile::tempdir().unwrap();
        create(data.path(), Date(19_000), Date(19_010))
    };
    // A copy as it was written then: the limit and the cap in the definition, none in the
    // settings. The bytes (and so the digest) are those it was written with.
    let written = serde_json::to_string(&practice.definition).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&written).unwrap();
    value["max_positions"] = 5.into();
    value["max_position_ratio"] = 0.3.into();
    practice.definition = serde_json::from_value(value.clone()).unwrap();
    practice.settings.max_positions = None;
    assert_eq!(serde_json::to_value(&practice.definition).unwrap(), value);
    assert_ne!(
        practice.definition.digest(),
        DefinitionCopy::from(&strategy()).digest()
    );
    assert_eq!(practice.holding().max_positions, Some(5));
    // The settings' own limit wins, and a holding rule holds no limit (as it ran).
    practice.settings.max_positions = Some(3);
    assert_eq!(practice.holding().max_positions, Some(3));
    practice.settings.max_positions = None;
    practice.settings.reserve_ratio = Some(0.1);
    assert_eq!(practice.holding().max_positions, None);
    // A new practice writes neither key.
    let fresh = DefinitionCopy::from(&strategy());
    let text = serde_json::to_string(&fresh).unwrap();
    assert!(!text.contains("max_position"), "{text}");
}

/// The copy of a Strategy whose charts read no parameter of their own is the bytes it was (no
/// `chart_reads` key, so its digest does not move); one that has them writes the list, reads it
/// back, and means the same definition (旧Issue 2185).
#[test]
fn the_copy_writes_chart_reads_only_when_there_are_some() {
    let plain = DefinitionCopy::from(&strategy());
    assert!(
        !serde_json::to_string(&plain)
            .unwrap()
            .contains("chart_reads")
    );
    // A copy written before the field existed reads with none.
    let old: DefinitionCopy =
        serde_json::from_str(&serde_json::to_string(&plain).unwrap()).unwrap();
    assert!(old.definition().chart_reads.is_empty());
    assert_eq!(old.digest(), plain.digest());

    let mut charted = strategy();
    charted.chart_reads = vec!["rsi_bars".to_owned()];
    let copy = DefinitionCopy::from(&charted);
    let written = serde_json::to_string(&copy).unwrap();
    assert!(
        written.contains("\"chart_reads\":[\"rsi_bars\"]"),
        "{written}"
    );
    assert_ne!(copy.digest(), plain.digest());
    let back: DefinitionCopy = serde_json::from_str(&written).unwrap();
    assert_eq!(back, copy);
    assert_eq!(back.definition().chart_reads, vec!["rsi_bars".to_owned()]);
}
