//! `equity_bar` fields of the `margin_alert` row published last before the session
//! (docs/spec/dsl.md, docs/spec/data.md §4.19): a row is read from the session after the
//! day it was published, and stays read after the exchange stops publishing.

mod common;

use common::*;
use serde_json::json;

#[test]
fn alert_fields_read_the_row_published_last_before_each_session() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    w.classify("72030", Some("3700"));
    // The balance of Monday 04-22, published on Tuesday 04-23: read from Wednesday 04-24.
    w.alert(
        json!({"Code": "72030", "AppDate": "2024-04-22", "PubDate": "2024-04-23",
        "PubReason": {"Restricted": "0", "DailyPublication": "1", "Monitoring": 0},
        "ShrtOut": 1000.0, "ShrtOutChg": "-", "ShrtOutRatio": "0.5",
        "LongOut": 3000.0, "LongOutChg": -200.0, "LongOutRatio": 1.5, "SLRatio": "300",
        "TSEMrgnRegCls": "002"}),
    );
    // The balance of Tuesday 04-23 published on 04-24, and the same day's corrected on
    // 04-25: read from 04-25 and from 04-26.
    w.alert(
        json!({"Code": "72030", "AppDate": "2024-04-23", "PubDate": "2024-04-24",
        "PubReason": {"Restricted": "1", "DailyPublication": "1"},
        "ShrtOut": 1100.0, "LongOut": 3300.0, "TSEMrgnRegCls": "003"}),
    );
    w.alert(
        json!({"Code": "72030", "AppDate": "2024-04-23", "PubDate": "2024-04-25",
        "PubReason": {"Restricted": "1", "DailyPublication": "1"},
        "ShrtOut": 1100.0, "LongOut": 3500.0}),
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
    let (first, second, third) = (
        index("2024-04-24"),
        index("2024-04-25"),
        index("2024-04-26"),
    );
    type Day = Result<f64, &'static str>;
    let per_day = |a: Day, b: Day, c: Day| {
        let mut values = vec![Err("MISSING_ROW"); s.len()];
        values[first..second].fill(a);
        values[second..third].fill(b);
        values[third..].fill(c);
        values
    };

    let long = run_from("c.alert_long", 0);
    assert_values(&long[0], &per_day(Ok(3000.0), Ok(3300.0), Ok(3500.0)));
    assert_values(&long[1], &vec![Err("MISSING_ROW"); s.len()]);
    // A number the row does not tell ("-", or no key) is a missing value.
    assert_values(
        &run_from("c.alert_short_change", 0)[0],
        &per_day(
            Err("MISSING_VALUE"),
            Err("MISSING_VALUE"),
            Err("MISSING_VALUE"),
        ),
    );
    assert_values(
        &run_from("c.alert_long_change", 0)[0],
        &per_day(Ok(-200.0), Err("MISSING_VALUE"), Err("MISSING_VALUE")),
    );
    assert_values(
        &run_from(
            "c.alert_short_long_ratio + c.alert_long_ratio + c.alert_short_ratio",
            0,
        )[0],
        &per_day(Ok(302.0), Err("MISSING_VALUE"), Err("MISSING_VALUE")),
    );
    // The reasons are conditions; the regulation class is a number, missing when not told.
    assert_values(
        &run_from(
            "if(c.alert_restricted, 1, 0) + if(c.alert_daily_publication, 10, 0)",
            0,
        )[0],
        &per_day(Ok(10.0), Ok(11.0), Ok(11.0)),
    );
    assert_values(
        &run_from("c.alert_regulation", 0)[0],
        &per_day(Ok(2.0), Ok(3.0), Err("MISSING_VALUE")),
    );
    // The calendar days since the day the balance is of: the row stays read after the
    // last one published, and its age grows.
    let mut age = vec![Err("MISSING_ROW"); s.len()];
    for (t, session) in s.iter().enumerate().skip(first) {
        let of = if t < second {
            day("2024-04-22")
        } else {
            day("2024-04-23")
        };
        age[t] = Ok(f64::from(session.0 - of.0));
    }
    assert_values(&run_from("c.alert_age", 0)[0], &age);
    // Shares over the day's volume are a plain number.
    run_from("c.alert_long / c.volume", 0);

    // Evaluated from a later session, the row published before it is the one read.
    let expected = per_day(Ok(3000.0), Ok(3300.0), Ok(3500.0));
    for from in [1, first, second, third, s.len() - 1] {
        assert_values(&run_from("c.alert_long", from)[0], &expected[from..]);
    }
}
