//! `equity_bar` fields of the `margin_interest` row published last before the session
//! (docs/spec/dsl.md, docs/spec/data.md §4.17): a row is read from the session after the
//! day it was published.

mod common;

use common::*;
use serde_json::json;

#[test]
fn margin_fields_read_the_row_published_last_before_each_session() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    w.classify("72030", Some("3700"));
    // The balance of Friday 04-19, published on Tuesday 04-23: read from Wednesday 04-24.
    w.margin(
        json!({"Code": "72030", "Date": "2024-04-19", "PubDate": "2024-04-23",
        "IssType": "2", "ShrtVol": 1000.0, "LongVol": 3000.0, "LongVal": "6000000"}),
    );
    // The balance of Friday 04-26 without a day of publication: kept as published on the
    // second session after it by the exchange's rule calendar (04-29 is a holiday: 05-01),
    // so read from Thursday 05-02. It tells no yen.
    w.margin(
        json!({"Code": "72030", "Date": "2024-04-26", "IssType": "2",
        "ShrtVol": "800", "LongVol": "4000", "LongVal": ""}),
    );
    // An instrument without any row: unknown.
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
    let (first, second) = (index("2024-04-24"), index("2024-05-02"));
    let per_day = |a: Result<f64, &'static str>, b: Result<f64, &'static str>| {
        let mut values = vec![Err("MISSING_ROW"); s.len()];
        values[first..second].fill(a);
        values[second..].fill(b);
        values
    };

    let long = run_from("c.margin_long", 0);
    assert_values(&long[0], &per_day(Ok(3000.0), Ok(4000.0)));
    assert_values(&long[1], &vec![Err("MISSING_ROW"); s.len()]);
    assert_values(
        &run_from("c.margin_short", 0)[0],
        &per_day(Ok(1000.0), Ok(800.0)),
    );
    // A number the row does not tell is a missing value, not the row before's.
    assert_values(
        &run_from("c.margin_long_value", 0)[0],
        &per_day(Ok(6_000_000.0), Err("MISSING_VALUE")),
    );
    assert_values(
        &run_from("c.margin_short_negotiable", 0)[0],
        &per_day(Err("MISSING_VALUE"), Err("MISSING_VALUE")),
    );
    // Shares over shares, and over the day's volume, are plain numbers.
    assert_values(
        &run_from("c.margin_long / c.margin_short", 0)[0],
        &per_day(Ok(3.0), Ok(5.0)),
    );
    run_from("c.margin_long / c.volume", 0);
    run_from("c.margin_long_value / c.turnover", 0);
    // The calendar days since the day the balance is of.
    let mut age = vec![Err("MISSING_ROW"); s.len()];
    for (t, session) in s.iter().enumerate().skip(first) {
        let of = if t < second {
            day("2024-04-19")
        } else {
            day("2024-04-26")
        };
        age[t] = Ok(f64::from(session.0 - of.0));
    }
    assert_values(&run_from("c.margin_age", 0)[0], &age);

    // Evaluated from a later session, the row published before it is the one read: from
    // the day a row is published itself (05-01) that is still the row before.
    for from in [first, index("2024-05-01"), second, s.len() - 1] {
        let expected = per_day(Ok(3000.0), Ok(4000.0));
        assert_values(&run_from("c.margin_long", from)[0], &expected[from..]);
    }
    assert_values(
        &run_from("c.margin_long", 1)[0],
        &per_day(Ok(3000.0), Ok(4000.0))[1..],
    );
}
