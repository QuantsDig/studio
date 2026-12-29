//! `equity_bar` fields of the `fins` row in effect (docs/spec/dsl.md): the 決算短信 a day's
//! judgment can use (案A: a disclosure at or after the close, 15:30 or 15:00 before
//! 2024-11-05, or without a time, from the next session).

mod common;

use common::*;
use serde_json::json;

#[test]
fn fins_fields_read_the_row_in_effect_each_session() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); s.len()]);
    w.classify("72030", Some("3700"));
    // The full-year results at 14:30 on Thursday 04-25: in effect from that day, with the
    // forecast for the next year; a revision on Saturday 04-27 (no time): from Monday 04-29;
    // a revision at 15:30 on Tuesday 05-07: from Wednesday 05-08. The year before's results
    // came before the first session (in effect from it).
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2023-05-10", "DiscTime": "13:55",
        "DiscNo": "1", "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
        "CurFYEn": "2023-03-31", "NxtFYEn": "2024-03-31", "Sales": "1000", "OP": "100",
        "NP": "50", "EPS": "5", "NxFOP": "110", "NxFNp": "40"}),
    );
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-04-25", "DiscTime": "14:30",
        "DiscNo": "2", "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
        "CurFYEn": "2024-03-31", "NxtFYEn": "2025-03-31", "Sales": "1200", "OP": "121",
        "NP": "60", "EPS": "6", "NxFOP": "130", "NxFNp": "70"}),
    );
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-04-27", "DiscTime": "",
        "DiscNo": "3", "DocType": "EarnForecastRevision", "CurFYEn": "2025-03-31",
        "FOP": "143", "FNP": "77"}),
    );
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-05-07", "DiscTime": "15:30",
        "DiscNo": "4", "DocType": "EarnForecastRevision", "CurFYEn": "2025-03-31",
        "FOP": "143", "FNP": ""}),
    );
    // An instrument without any disclosure: unknown, not "none".
    w.closes("67580", &vec![Some(500.0); s.len()]);
    w.classify("67580", Some("3650"));
    let (_root, view) = w.open();
    let (from, to) = (s[0], *s.last().unwrap());
    let run = |source: &str| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            from,
            to,
            &["JP_7203", "JP_6758"],
        )
    };
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let (thu, mon, wed) = (
        index("2024-04-25"),
        index("2024-04-29"),
        index("2024-05-08"),
    );
    let per_day = |before: Result<f64, &'static str>,
                   changes: &[(usize, Result<f64, &'static str>)]| {
        let mut values = vec![before; s.len()];
        for &(at, value) in changes {
            values[at..].fill(value);
        }
        values
    };

    let disclosed = run("c.disclosed");
    let mut expected = vec![Ok(0.0); s.len()];
    expected[0] = Ok(1.0);
    for at in [thu, mon, wed] {
        expected[at] = Ok(1.0);
    }
    assert_values(&disclosed[0], &expected);
    assert_values(&disclosed[1], &vec![Err("MISSING_ROW"); s.len()]);

    // Results: replaced at Thursday's session, carried through the revisions.
    assert_values(&run("c.np")[0], &per_day(Ok(50.0), &[(thu, Ok(60.0))]));
    assert_values(
        &run("c.np_yoy")[0],
        &per_day(Err("MISSING_VALUE"), &[(thu, Ok(0.2))]),
    );
    // Full-year profit over the last forecast for that year (40): +50%.
    assert_values(
        &run("c.np_vs_forecast")[0],
        &per_day(Err("MISSING_VALUE"), &[(thu, Ok(0.5))]),
    );
    // The forecast: the next year's from Thursday, revised up 10% on Monday; Wednesday's
    // revision states no profit.
    assert_values(
        &run("c.f_np")[0],
        &per_day(
            Ok(40.0),
            &[
                (thu, Ok(70.0)),
                (mon, Ok(77.0)),
                (wed, Err("MISSING_VALUE")),
            ],
        ),
    );
    assert_values(
        &run("c.f_op_rev")[0],
        &per_day(Err("MISSING_VALUE"), &[(mon, Ok(0.1)), (wed, Ok(0.0))]),
    );
    // A price over the EPS (yen per share): a ratio.
    assert_values(
        &run("c.close / c.eps")[0],
        &per_day(Ok(200.0), &[(thu, Ok(1000.0 / 6.0))]),
    );
}

#[test]
fn position_fields_read_the_latest_statement_and_compose_into_ratios() {
    // 2024-05-13 (Mon) .. 2024-06-14 (Fri), weekdays only.
    let mut w = World::new("2024-05-13", "2024-06-14");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(400.0); s.len()]);
    w.classify("72030", Some("3700"));
    w.closes("67580", &vec![Some(400.0); s.len()]);
    w.classify("67580", Some("3650"));
    // The full-year results on Tuesday 05-14 at 14:00 (in effect that day): profit 90 over
    // equity 900 (ROE 10%), total assets 1,800, 200 yen per share of book value, a dividend
    // of 8 and a forecast of 10 for the next year, and cash flows of 120 from operating, -50
    // from investing and -40 from financing activities with 300 of cash at the year's end.
    // The 1Q report on Monday 06-03 at 10:00 states none of the position (and a profit of
    // 30): it stays, and so do the full year's cash flows, whatever a quarter states.
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-05-14", "DiscTime": "14:00",
        "DiscNo": "1", "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
        "CurFYEn": "2024-03-31", "NxtFYEn": "2025-03-31", "Sales": "3000", "OP": "200",
        "NP": "90", "EPS": "9", "ShEq": "900", "TA": "1800", "BPS": "200", "DivAnn": "8",
        "NxFDivAnn": "10", "NxFNp": "100", "CFO": "120", "CFI": "-50", "CFF": "-40",
        "CashEq": "300"}),
    );
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-06-03", "DiscTime": "10:00",
        "DiscNo": "2", "DocType": "1QFinancialStatements_Consolidated_JP", "CurPerType": "1Q",
        "CurFYEn": "2025-03-31", "Sales": "800", "OP": "70", "NP": "30", "EPS": "3",
        "ShEq": "", "TA": "", "BPS": "", "DivAnn": "", "CFO": "5", "CFI": "", "CFF": "",
        "CashEq": ""}),
    );
    let (_root, view) = w.open();
    let (from, to) = (s[0], *s.last().unwrap());
    let run = |source: &str| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            from,
            to,
            &["JP_7203", "JP_6758"],
        )
    };
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let (tue, mon) = (index("2024-05-14"), index("2024-06-03"));
    // Before the first row there is none: unknown, not zero.
    let after = |value: f64| {
        let mut values = vec![Err("MISSING_ROW"); tue];
        values.extend(vec![Ok(value); s.len() - tue]);
        values
    };
    assert_values(&run("c.eq")[0], &after(900.0));
    assert_values(&run("c.roe")[0], &after(0.1));
    // The quarter's results replace the cumulative profit; the position stays.
    let mut np = vec![Err("MISSING_ROW"); tue];
    np.extend(vec![Ok(90.0); mon - tue]);
    np.extend(vec![Ok(30.0); s.len() - mon]);
    assert_values(&run("c.np")[0], &np);
    // Which quarter the latest results are of: the full year (4), then the 1Q (1).
    let mut period = vec![Err("MISSING_ROW"); tue];
    period.extend(vec![Ok(4.0); mon - tue]);
    period.extend(vec![Ok(1.0); s.len() - mon]);
    assert_values(&run("c.last_period")[0], &period);
    assert_values(&run("c.last_period")[1], &vec![Err("MISSING_ROW"); s.len()]);
    // An evaluation that starts after the full-year row finds its quarter in the carried state.
    let late = common::run(
        &view,
        "input primary c: equity_bar\nc.last_period",
        s[tue + 3],
        to,
        &["JP_7203"],
    );
    assert_values(&late[0], &period[tue + 3..]);
    // Ratios compose: equity ratio 50%, price over book value 2, dividend yield 2.5%.
    assert_values(&run("c.eq / c.ta")[0], &after(0.5));
    assert_values(&run("c.close / c.bps")[0], &after(2.0));
    assert_values(&run("c.f_div / c.close")[0], &after(0.025));
    assert_values(&run("c.div / c.close")[0], &after(0.02));
    // The cash flows of the full year, through the quarter after it: operating cash flow
    // over total assets, the free cash flow (operating plus investing), the rest.
    assert_values(&run("c.cfo")[0], &after(120.0));
    assert_values(&run("c.cfo + c.cfi")[0], &after(70.0));
    assert_values(&run("c.cff")[0], &after(-40.0));
    assert_values(&run("c.cash_eq / c.ta")[0], &after(300.0 / 1800.0));
    assert_values(&run("c.cfo")[1], &vec![Err("MISSING_ROW"); s.len()]);
    // An instrument without a disclosure: unknown.
    assert_values(&run("c.roe")[1], &vec![Err("MISSING_ROW"); s.len()]);
}

/// Equity and total assets are one pair, taken from the latest statement that states either (旧Issue 2288, the words
/// of the Help): a statement that states neither leaves the pair as it was, but one that states the total assets
/// and not the equity leaves the equity unknown (it does not keep the earlier statement's), and the other way round.
#[test]
fn equity_and_total_assets_come_from_one_statement_as_a_pair() {
    let mut w = World::new("2024-04-22", "2024-08-30");
    let s = w.sessions.clone();
    w.closes("72030", &vec![Some(400.0); s.len()]);
    w.classify("72030", Some("3700"));
    let statement = |no: &str, date: &str, kind: &str, period: &str, eq: &str, ta: &str| {
        json!({"Code": "72030", "DiscDate": date, "DiscTime": "14:00", "DiscNo": no,
            "DocType": kind, "CurPerType": period, "CurFYEn": "2025-03-31", "NxtFYEn": "2026-03-31",
            "Sales": "800", "OP": "70", "NP": "30", "EPS": "3", "ShEq": eq, "TA": ta, "BPS": "",
            "DivAnn": "", "CFO": "", "CFI": "", "CFF": "", "CashEq": ""})
    };
    // 04-23: both stated. 05-14: only the total assets. 06-03: neither. 07-01: only the equity.
    w.disclosure(statement(
        "1",
        "2024-04-23",
        "FYFinancialStatements_Consolidated_JP",
        "FY",
        "900",
        "1800",
    ));
    w.disclosure(statement(
        "2",
        "2024-05-14",
        "1QFinancialStatements_Consolidated_JP",
        "1Q",
        "",
        "1900",
    ));
    w.disclosure(statement(
        "3",
        "2024-06-03",
        "1QFinancialStatements_Consolidated_JP",
        "1Q",
        "",
        "",
    ));
    w.disclosure(statement(
        "4",
        "2024-07-01",
        "2QFinancialStatements_Consolidated_JP",
        "2Q",
        "950",
        "",
    ));
    let (_root, view) = w.open();
    let (from, to) = (s[0], *s.last().unwrap());
    let run = |source: &str| {
        common::run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            from,
            to,
            &["JP_7203"],
        )
    };
    let at = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let (first, second, third, fourth) = (
        at("2024-04-23"),
        at("2024-05-14"),
        at("2024-06-03"),
        at("2024-07-01"),
    );
    let (eq, ta) = (&run("c.eq")[0], &run("c.ta")[0]);
    // Both stated: both.
    assert_eq!(
        (eq.values[first], ta.values[first]),
        (Some(900.0), Some(1800.0))
    );
    // Only the total assets stated: the equity of the statement before is not kept, it is unknown.
    assert_eq!(
        (eq.values[second], eq.reasons[second]),
        (None, Some("MISSING_VALUE"))
    );
    assert_eq!(ta.values[second], Some(1900.0));
    // Neither stated: the pair stays as it was (the unknown equity and the 1,900).
    assert_eq!(
        (eq.values[third], eq.reasons[third]),
        (None, Some("MISSING_VALUE"))
    );
    assert_eq!(ta.values[third], Some(1900.0));
    // Only the equity stated: the total assets are unknown.
    assert_eq!(eq.values[fourth], Some(950.0));
    assert_eq!(
        (ta.values[fourth], ta.reasons[fourth]),
        (None, Some("MISSING_VALUE"))
    );
    // The ratio of the two is unknown wherever one of them is.
    let ratio = &run("c.eq / c.ta")[0];
    assert_eq!(ratio.values[first], Some(0.5));
    for t in [second, third, fourth] {
        assert_eq!(ratio.values[t], None, "day {t}");
    }
}

#[test]
fn earnings_in_counts_the_days_to_the_nearest_date_known_that_day() {
    // 2024-04-22 (Mon) .. 2024-05-17 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-17");
    let s = w.sessions.clone();
    for (code, s33) in [("72030", "3700"), ("67580", "3650"), ("99840", "3700")] {
        w.closes(code, &vec![Some(1000.0); s.len()]);
        w.classify(code, Some(s33));
    }
    let row = |code: &str, published: &str, quarter: &str, scheduled: &str| {
        json!({"Code": code, "PubDate": published, "SchDate": scheduled, "FQName": quarter,
            "FYE": "0331"})
    };
    // 7203: the full-year results announced for 05-10 (published on Wednesday 04-24), put off
    // to 05-14 (published on Tuesday 04-30); the 1Q results announced for 05-20, published
    // on Saturday 05-04 (known from Monday 05-06).
    w.schedule(row("72030", "2024-04-24", "FY", "2024-05-10"));
    w.schedule(row("72030", "2024-04-30", "FY", "2024-05-14"));
    w.schedule(row("72030", "2024-05-04", "1Q", "2024-05-20"));
    // 6758: announced for 05-10 on 04-24, then undecided on 05-01 (unknown from then on).
    w.schedule(row("67580", "2024-04-24", "FY", "2024-05-10"));
    w.schedule(row("67580", "2024-05-01", "FY", ""));
    // 7203's results disclosed at 15:30 on 05-08 (in effect from 05-09): the only day with
    // `disclosed`, whatever the schedules did. 9984 has no schedule at all.
    w.disclosure(
        json!({"Code": "72030", "DiscDate": "2024-05-08", "DiscTime": "15:30",
        "DiscNo": "1", "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
        "CurFYEn": "2024-03-31", "Sales": "1200", "OP": "121", "NP": "60", "EPS": "6"}),
    );
    let (_root, view) = w.open();
    let (from, to) = (s[0], *s.last().unwrap());
    let run = |source: &str| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            from,
            to,
            &["JP_7203", "JP_6758", "JP_9984"],
        )
    };
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let days_to = |target: &str, at: usize| f64::from(day(target).0 - s[at].0);
    let earnings = run("c.earnings_in");

    // 7203: from the row of 04-24; before it, no row (unknown, not "none").
    let first = index("2024-04-24");
    let seven: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            // The date known that day: 05-10 until the postponement published on 04-30.
            a if a < index("2024-04-30") => Ok(days_to("2024-05-10", a)),
            // Then 05-14; from 05-06 the 1Q date (05-20) is known too, but the nearest wins,
            // and after 05-14 only 05-20 is left.
            a if a <= index("2024-05-14") => Ok(days_to("2024-05-14", a)),
            a => Ok(days_to("2024-05-20", a)),
        })
        .collect();
    assert_values(&earnings[0], &seven);
    // Today's date counts as 0.
    assert_eq!(seven[index("2024-05-14")], Ok(0.0));

    // The same date in trading days of the exchange's rule calendar (docs/spec/time.md §6):
    // 04-30 to 05-14 has 05-03 (憲法記念日) and 05-06 (振替休日) closed; today's date is 0.
    let in_sessions = run("c.earnings_in_sessions");
    for (date, expected) in [
        ("2024-04-30", 8.0),
        ("2024-05-07", 5.0),
        ("2024-05-14", 0.0),
    ] {
        assert_eq!(in_sessions[0].values[index(date)], Some(expected), "{date}");
    }
    // Where `earnings_in` is unknown, so is this (6758 withdrew its date on 05-01).
    assert_eq!(in_sessions[1].values[index("2024-05-02")], None);

    // 6758: 05-10 until it is withdrawn on 05-01; from then on nothing is announced.
    let sony: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            a if a < index("2024-05-01") => Ok(days_to("2024-05-10", a)),
            _ => Err("MISSING_VALUE"),
        })
        .collect();
    assert_values(&earnings[1], &sony);

    // 9984: no schedule and no disclosure: no row.
    assert_values(&earnings[2], &vec![Err("MISSING_ROW"); s.len()]);

    // The quarters' own dates and which quarter is next. 7203: the full year (05-10, then
    // 05-14 from 04-30) and the 1Q (05-20, known from 05-06).
    let (full_year, first_quarter, next) = (
        run("c.earnings_in_fy"),
        run("c.earnings_in_1q"),
        run("c.next_period"),
    );
    let fy: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            a if a < index("2024-04-30") => Ok(days_to("2024-05-10", a)),
            a if a <= index("2024-05-14") => Ok(days_to("2024-05-14", a)),
            // Past: not "none", unknown.
            _ => Err("MISSING_VALUE"),
        })
        .collect();
    assert_values(&full_year[0], &fy);
    let q1: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            a if a < index("2024-05-06") => Err("MISSING_VALUE"),
            a => Ok(days_to("2024-05-20", a)),
        })
        .collect();
    assert_values(&first_quarter[0], &q1);
    // The nearest date is the full year's until it passes, then the 1Q's.
    let which: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            a if a <= index("2024-05-14") => Ok(4.0),
            _ => Ok(1.0),
        })
        .collect();
    assert_values(&next[0], &which);
    // 6758 withdrew its only date; 9984 has no row.
    assert_values(
        &next[1],
        &(0..s.len())
            .map(|at| match at {
                a if a < first => Err("MISSING_ROW"),
                a if a < index("2024-05-01") => Ok(4.0),
                _ => Err("MISSING_VALUE"),
            })
            .collect::<Vec<_>>(),
    );
    assert_values(&next[2], &vec![Err("MISSING_ROW"); s.len()]);

    // 9984: no schedule and no disclosure: no row.
    assert_values(&earnings[2], &vec![Err("MISSING_ROW"); s.len()]);

    // The schedules make rows of their own, but `disclosed` is for the disclosures.
    let disclosed = run("c.disclosed");
    let expected: Vec<Result<f64, &'static str>> = (0..s.len())
        .map(|at| match at {
            a if a < first => Err("MISSING_ROW"),
            a if a == index("2024-05-09") => Ok(1.0),
            _ => Ok(0.0),
        })
        .collect();
    assert_values(&disclosed[0], &expected);

    // A condition on it: not within 7 days before the date, unknown dates are unknown.
    let near = run("c.earnings_in <= 7");
    let on = |at: usize| near[0].values[at];
    assert_eq!(on(index("2024-05-07")), Some(1.0));
    assert_eq!(on(index("2024-04-30")), Some(0.0));
}

/// What the statement of the latest results says of itself (docs/spec/data.md §4.10): its
/// accounting standard and whether it is consolidated (from `DocType`), and how many
/// statements of the same period and year followed the first (the later `DiscNo`).
#[test]
fn statement_fields_say_the_standard_the_consolidation_and_the_restatements() {
    // 2024-04-22 (Mon) .. 2024-05-17 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-17");
    let s = w.sessions.clone();
    for (code, s33) in [("72030", "3700"), ("67580", "3650"), ("99840", "5250")] {
        w.closes(code, &vec![Some(1000.0); s.len()]);
        w.classify(code, Some(s33));
    }
    let statement = |code: &str, date: &str, no: &str, doc: &str, period: &str, end: &str| {
        json!({"Code": code, "DiscDate": date, "DiscTime": "14:30", "DiscNo": no,
               "DocType": doc, "CurPerType": period, "CurFYEn": end, "Sales": "1", "OP": "1",
               "NP": "1", "EPS": "1"})
    };
    // 7203: the full year on 04-25 (JP, consolidated), a restatement on 04-30 and another on
    // 05-07, then the first quarter of the next year on 05-14 (which begins again at 0).
    for (date, no) in [
        ("2024-04-25", "20240425000001"),
        ("2024-04-30", "20240430000002"),
        ("2024-05-07", "20240507000003"),
    ] {
        w.disclosure(statement(
            "72030",
            date,
            no,
            "FYFinancialStatements_Consolidated_JP",
            "FY",
            "2024-03-31",
        ));
    }
    w.disclosure(statement(
        "72030",
        "2024-05-14",
        "20240514000004",
        "1QFinancialStatements_Consolidated_JP",
        "1Q",
        "2025-03-31",
    ));
    // 6758: IFRS, not consolidated. 9984: a forecast revision only, no statement.
    w.disclosure(statement(
        "67580",
        "2024-04-26",
        "20240426000005",
        "FYFinancialStatements_NonConsolidated_IFRS",
        "FY",
        "2024-03-31",
    ));
    w.disclosure(
        json!({"Code": "99840", "DiscDate": "2024-04-26", "DiscTime": "14:30",
        "DiscNo": "20240426000006", "DocType": "EarnForecastRevision", "CurFYEn": "2025-03-31",
        "FOP": "1", "FNP": "1"}),
    );
    let (_root, view) = w.open();
    let (from, to) = (s[0], *s.last().unwrap());
    let run = |source: &str| {
        run(
            &view,
            &format!("input primary c: equity_bar\n{source}"),
            from,
            to,
            &["JP_7203", "JP_6758", "JP_9984"],
        )
    };
    let index = |date: &str| s.iter().position(|d| *d == day(date)).unwrap();
    let from_day = |before: Result<f64, &'static str>, changes: &[(&str, f64)]| {
        let mut values = vec![before; s.len()];
        for &(date, value) in changes {
            values[index(date)..].fill(Ok(value));
        }
        values
    };

    let standard = run("c.accounting_standard");
    assert_values(
        &standard[0],
        &from_day(Err("MISSING_ROW"), &[("2024-04-25", 1.0)]),
    );
    assert_values(
        &standard[1],
        &from_day(Err("MISSING_ROW"), &[("2024-04-26", 4.0)]),
    );
    // A row from a forecast revision alone tells no statement: unknown, not a guess.
    assert_values(
        &standard[2],
        &from_day(Err("MISSING_ROW"), &[("2024-04-26", f64::NAN)])
            .into_iter()
            .enumerate()
            .map(|(at, v)| {
                if at >= index("2024-04-26") {
                    Err("MISSING_VALUE")
                } else {
                    v
                }
            })
            .collect::<Vec<_>>(),
    );
    let consolidated = run("c.consolidated");
    assert_values(
        &consolidated[0],
        &from_day(Err("MISSING_ROW"), &[("2024-04-25", 1.0)]),
    );
    assert_values(
        &consolidated[1],
        &from_day(Err("MISSING_ROW"), &[("2024-04-26", 0.0)]),
    );
    // The restatements: 0 at the first, 1 and 2 at the next two of the same year, and the
    // quarter of the next year begins again at 0.
    let restated = run("c.restated");
    assert_values(
        &restated[0],
        &from_day(
            Err("MISSING_ROW"),
            &[
                ("2024-04-25", 0.0),
                ("2024-04-30", 1.0),
                ("2024-05-07", 2.0),
                ("2024-05-14", 0.0),
            ],
        ),
    );
    assert_values(
        &restated[1],
        &from_day(Err("MISSING_ROW"), &[("2024-04-26", 0.0)]),
    );
    // A condition over them reads like any field.
    let restated_once = run("c.restated >= 1");
    assert_eq!(restated_once[0].values[index("2024-04-29")], Some(0.0));
    assert_eq!(restated_once[0].values[index("2024-04-30")], Some(1.0));
}
