//! `equity_bar` fields of the `short_positions` reports published before the session
//! (docs/spec/dsl.md, docs/spec/data.md §4.19): per reporter the report published last
//! counts, and only while it tells 0.5% or more.

mod common;

use common::*;
use serde_json::json;

#[test]
fn short_position_fields_add_up_each_reporters_report_published_last() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    w.classify("72030", Some("3700"));
    let report = |published: &str, of: &str, reporter: &str, fund: &str, ratio: f64, shares| {
        json!({"Code": "72030", "DiscDate": published, "CalcDate": of, "SSName": reporter,
            "FundName": fund, "ShrtPosToSO": ratio, "ShrtPosShares": shares})
    };
    // A's 0.78%, published on 04-23: read from 04-24.
    w.short_position(report(
        "2024-04-23",
        "2024-04-19",
        "A",
        "",
        0.0078125,
        json!(6000.0),
    ));
    // B's 1.56% (shares not told) and A's rise to 1.17%, published on 04-25: from 04-26.
    w.short_position(report(
        "2024-04-25",
        "2024-04-23",
        "B",
        "",
        0.015625,
        json!(null),
    ));
    w.short_position(report(
        "2024-04-25",
        "2024-04-23",
        "A",
        "",
        0.01171875,
        json!(8000.0),
    ));
    // The same reporter's other fund is another reporter: 0.59% published on 05-01.
    w.short_position(report(
        "2024-05-01",
        "2024-04-26",
        "B",
        "F2",
        0.005859375,
        json!("5000"),
    ));
    // B falls below 0.5% (published on 05-02: no public position from 05-03), and a
    // report below 0.5% of a reporter never seen (C) adds none.
    w.short_position(report(
        "2024-05-02",
        "2024-04-30",
        "B",
        "",
        0.00390625,
        json!(4900.0),
    ));
    w.short_position(report(
        "2024-05-02",
        "2024-04-30",
        "C",
        "",
        0.001953125,
        json!(1000.0),
    ));
    // An instrument without any report: unknown.
    w.closes("67580", &vec![Some(500.0); s.len()]);
    w.classify("67580", Some("3650"));
    let (_root, view) = w.open();
    let ids = ["JP_7203", "JP_6758"];
    let run_from = |source: &str, from: usize| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            s[from],
            *s.last().unwrap(),
            &ids,
        )
    };
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let steps = [
        index("2024-04-24"),
        index("2024-04-26"),
        index("2024-05-02"),
        index("2024-05-03"),
        s.len(),
    ];
    type Day = Result<f64, &'static str>;
    let per_step = |values: [Day; 4]| {
        let mut days = vec![Err("MISSING_ROW"); s.len()];
        for (k, value) in values.into_iter().enumerate() {
            days[steps[k]..steps[k + 1]].fill(value);
        }
        days
    };

    let holders = per_step([Ok(1.0), Ok(2.0), Ok(3.0), Ok(2.0)]);
    let counted = run_from("c.short_pos_holders", 0);
    assert_values(&counted[0], &holders);
    assert_values(&counted[1], &vec![Err("MISSING_ROW"); s.len()]);
    // The ratios add up (the values here are exact in binary).
    assert_values(
        &run_from("c.short_pos_ratio", 0)[0],
        &per_step([
            Ok(0.0078125),
            Ok(0.02734375),
            Ok(0.033203125),
            Ok(0.017578125),
        ]),
    );
    // The shares are unknown while a reporter counted tells none.
    assert_values(
        &run_from("c.short_pos_shares", 0)[0],
        &per_step([
            Ok(6000.0),
            Err("MISSING_VALUE"),
            Err("MISSING_VALUE"),
            Ok(13000.0),
        ]),
    );
    // The calendar days since the latest report was published.
    let published = ["2024-04-23", "2024-04-25", "2024-05-01", "2024-05-02"].map(day);
    let mut age = vec![Err("MISSING_ROW"); s.len()];
    for (k, of) in published.iter().enumerate() {
        for t in steps[k]..steps[k + 1] {
            age[t] = Ok(f64::from(s[t].0 - of.0));
        }
    }
    assert_values(&run_from("c.short_pos_age", 0)[0], &age);
    run_from("c.short_pos_shares / c.volume", 0);

    // Evaluated from a later session, the reports published before it are counted.
    for from in [1, steps[0], steps[1], steps[2], steps[3], s.len() - 1] {
        assert_values(&run_from("c.short_pos_holders", from)[0], &holders[from..]);
    }
}
