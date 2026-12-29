//! `equity_bar` fields of `short_ratio` (docs/spec/dsl.md, docs/spec/data.md §4.17): the yen
//! sold in the instrument's sector of the 33 on the last day told before the session.

mod common;

use common::*;
use serde_json::json;

#[test]
fn sector_short_fields_read_the_instruments_sector_on_the_last_day_before_each_session() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let s = w.sessions.clone();
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    // 7203 is of sector 3700 up to 05-01 and of 3650 from 05-02.
    let moved = index("2024-05-02");
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    for (t, d) in s.iter().enumerate() {
        let sector = if t < moved { "3700" } else { "3650" };
        w.master_row("72030", *d, Some(sector), "011");
    }
    // An instrument whose classification names no sector.
    w.closes("67580", &vec![Some(500.0); s.len()]);
    w.classify("67580", None);
    // Tuesday 04-23 tells both sectors; Tuesday 04-30 tells 3700 only, without one value.
    w.short_ratio(
        json!({"Date": "2024-04-23", "S33": "3700", "SellExShortVa": 100.0,
        "ShrtWithResVa": 30.0, "ShrtNoResVa": 10.0}),
    );
    w.short_ratio(
        json!({"Date": "2024-04-23", "S33": "3650", "SellExShortVa": 200.0,
        "ShrtWithResVa": 20.0, "ShrtNoResVa": 0.0}),
    );
    w.short_ratio(
        json!({"Date": "2024-04-30", "S33": "3700", "SellExShortVa": 110.0,
        "ShrtWithResVa": 40.0, "ShrtNoResVa": null}),
    );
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
    // A day's figures are read from the next session: 04-23's from 04-24, 04-30's from 05-01.
    let (first, second) = (index("2024-04-24"), index("2024-05-01"));
    type Day = Result<f64, &'static str>;
    let per_day = |a: Day, b: Day, c: Day| {
        let mut values = vec![Err("MISSING_ROW"); s.len()];
        values[first..second].fill(a);
        values[second..moved].fill(b);
        values[moved..].fill(c);
        values
    };

    let mut code = vec![Ok(3700.0); s.len()];
    code[moved..].fill(Ok(3650.0));
    assert_values(&run_from("c.sector_code", 0)[0], &code);
    assert_values(
        &run_from("c.sector_code", 0)[1],
        &vec![Err("MISSING_VALUE"); s.len()],
    );

    // From 05-02 the instrument is of 3650, which the last day told (04-30) has no row of:
    // unknown, not 04-23's row of that sector.
    let restricted = run_from("c.sector_short_restricted", 0);
    assert_values(
        &restricted[0],
        &per_day(Ok(30.0), Ok(40.0), Err("MISSING_ROW")),
    );
    assert_values(&restricted[1], &vec![Err("MISSING_VALUE"); s.len()]);
    assert_values(
        &run_from("c.sector_sell_ex_short", 0)[0],
        &per_day(Ok(100.0), Ok(110.0), Err("MISSING_ROW")),
    );
    // A value the row does not tell is a missing value.
    assert_values(
        &run_from("c.sector_short_other", 0)[0],
        &per_day(Ok(10.0), Err("MISSING_VALUE"), Err("MISSING_ROW")),
    );
    // The share of the yen sold that was sold short.
    assert_values(
        &run_from(
            "(c.sector_short_restricted + c.sector_short_other) / (c.sector_sell_ex_short + c.sector_short_restricted + c.sector_short_other)",
            0,
        )[0],
        &per_day(Ok(40.0 / 140.0), Err("MISSING_VALUE"), Err("MISSING_ROW")),
    );
    // The calendar days since the day read.
    let mut age = vec![Err("MISSING_ROW"); s.len()];
    for (t, session) in s.iter().enumerate().take(moved).skip(first) {
        let of = if t < second {
            day("2024-04-23")
        } else {
            day("2024-04-30")
        };
        age[t] = Ok(f64::from(session.0 - of.0));
    }
    assert_values(&run_from("c.sector_short_age", 0)[0], &age);

    // Evaluated from a later session, the same values.
    for from in [1, first, second, moved, s.len() - 1] {
        let expected = per_day(Ok(30.0), Ok(40.0), Err("MISSING_ROW"));
        assert_values(
            &run_from("c.sector_short_restricted", from)[0],
            &expected[from..],
        );
    }
}
