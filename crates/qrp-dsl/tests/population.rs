//! Population qualification on Data Planes built through ingestion.

mod common;

use common::{World, day};
use qrp_dsl::{QualificationReason as R, Settings, qualify_day};

#[test]
fn one_day_covers_each_reachable_reason_and_the_budget_boundary() {
    let mut w = World::new("2023-12-25", "2024-01-12");
    let s = day("2024-01-04");
    let before = day("2023-12-28");
    for (code, close) in [
        ("13010", 1000.0),
        ("72030", 1000.1),
        ("67580", 50.0),
        ("99840", 50.0),
        ("13015", 50.0),
    ] {
        w.bar(code, s, Some(close), Some(1.0), Some(1.0));
    }
    w.bar("13010", before, Some(10.0), Some(1.0), Some(1.0));
    w.bar("80020", s, None, None, None);
    for code in ["13010", "72030", "13015", "80010", "80020"] {
        w.master_row(code, s, Some("0050"), "011");
    }
    w.master_row("13010", before, Some("0050"), "011");
    // Only a row from the day before: S has no classification row of its own.
    w.master_row("67580", day("2024-01-03"), Some("3650"), "011");
    w.master_row("99840", s, Some("5250"), "012");
    let (_root, view) = w.open();
    let settings = Settings {
        target_gross_budget_jpy: 100_000,
        minimum_purchasable_lots: 1,
    };

    let decided = qualify_day(&view, s, Some(&settings));
    let by_id = |id: &str| decided.iter().find(|q| q.instrument_id == id).unwrap();
    let expected = [
        ("JP_1301", R::Qualified, Some(true), Some("100000.0")),
        (
            "JP_7203",
            R::InsufficientGrossBudget,
            Some(false),
            Some("100010.0"),
        ),
        ("JP_6758", R::ClassificationCoverageUnavailable, None, None),
        ("JP_9984", R::UnsupportedClassificationUnitRule, None, None),
        ("JP_13015", R::UnsupportedClassificationUnitRule, None, None),
        ("JP_8001", R::PriceCoverageUnavailable, None, None),
        ("JP_8002", R::PriceCoverageUnavailable, None, None),
    ];
    assert_eq!(decided.len(), expected.len());
    for (id, reason, eligible, required) in expected {
        let q = by_id(id);
        assert_eq!(
            (q.reason, q.eligible, q.required_gross_jpy.as_deref()),
            (reason, eligible, required),
            "{q:?}"
        );
    }

    let qualified = by_id("JP_1301");
    assert_eq!(qualified.reason.code(), "QUALIFIED");
    assert_eq!(qualified.price, Some(1000.0));
    assert_eq!(qualified.price_observation, Some(s));
    assert_eq!(qualified.code.as_deref(), Some("13010"));
    assert_eq!(qualified.product_category.as_deref(), Some("011"));
    assert_eq!(qualified.classification_date, Some(s));
    assert_eq!(qualified.unit, Some(100));
    let unknown = by_id("JP_6758");
    assert_eq!(
        (
            unknown.code.as_deref(),
            unknown.classification_date,
            unknown.unit
        ),
        (None, None, None)
    );
    assert_eq!(by_id("JP_8002").price, None);

    // The unit rule applies from 2018-10-01 on, so a day of 2023 qualifies (the boundary
    // itself is tested in population.rs).
    let early = qualify_day(&view, before, Some(&settings));
    let early = early.iter().find(|q| q.instrument_id == "JP_1301").unwrap();
    assert_eq!(early.reason, R::Qualified);

    // More lots move the boundary: 1000.0 × 100 × 2 exceeds the budget.
    let two_lots = Settings {
        minimum_purchasable_lots: 2,
        ..settings
    };
    let q = qualify_day(&view, s, Some(&two_lots));
    let q = q.iter().find(|q| q.instrument_id == "JP_1301").unwrap();
    assert_eq!(
        (q.reason, q.required_gross_jpy.as_deref()),
        (R::InsufficientGrossBudget, Some("200000.0"))
    );
}

/// The candidate matrix of 300 instruments (enough for runs of instruments on the job's
/// free rooms), run as a job of a scheduler with `rooms` rooms or outside any job.
#[test]
fn candidate_matrix_on_free_rooms_gives_what_one_day_at_a_time_gives() {
    use qrp_data::Relations;
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    use qrp_dsl::{Universe, candidate_matrix};
    let mut w = World::new("2023-12-18", "2024-02-09");
    let n = w.sessions.len();
    let codes: Vec<String> = (0..300).map(|i| format!("{:04}0", 1301 + i)).collect();
    for (i, code) in codes.iter().enumerate() {
        // Some days without a close; prices around the budget's edge (2000 for 1 lot).
        let closes: Vec<Option<f64>> = (0..n)
            .map(|t| (i % 5 != 4 || t % 7 != 3).then(|| 1990.0 + ((t * 3 + i * 7) % 23) as f64))
            .collect();
        w.closes(code, &closes);
        // Some instruments are classified late; one in seven has an unsupported unit rule.
        for d in w.sessions.clone().into_iter().skip(i % 9) {
            let s33 = if i % 7 == 6 { "5250" } else { "0050" };
            let category = if i % 11 == 10 { "012" } else { "011" };
            w.master_row(code, d, Some(s33), category);
        }
    }
    let sessions: Vec<i32> = w.sessions.iter().map(|d| d.0).collect();
    let dates = w.sessions.clone();
    let (_root, view) = w.open();
    let settings = Settings {
        target_gross_budget_jpy: 200_000,
        minimum_purchasable_lots: 1,
    };
    let ids: Vec<&str> = view.instrument_ids().collect();
    assert_eq!(ids.len(), codes.len());
    // The Strategy's targets: not in the view's order, some twice.
    let rows: Vec<usize> = (0..ids.len()).rev().chain([1, 3]).collect();
    let target_ids: Vec<&str> = rows.iter().map(|&r| ids[r]).collect();
    let window = view.window(dates[0], dates[n - 1], Relations::ALL).unwrap();
    let universe = Universe::build(&window, &ids, sessions.clone(), qrp_dsl::Restriction::ALL);
    let part = &sessions[2..n - 1];
    let matrix = || {
        let market = window.daily_market(
            &target_ids,
            qrp_data::Date(part[0]),
            qrp_data::Date(part[part.len() - 1]),
        );
        candidate_matrix(
            &universe,
            &rows,
            part,
            &market,
            &settings,
            &qrp_dsl::Units::usual(),
            &qrp_data::DelistingGate::none(),
        )
        .unwrap()
    };
    assert!(
        rows.len() >= 256,
        "enough targets for runs of instruments on free rooms"
    );
    let alone = matrix();
    // The same reasons as qualifying one day at a time.
    let mut expected = vec![R::Qualified; alone.len()];
    for (t, &d) in part.iter().enumerate() {
        let decided = qualify_day(&view, qrp_data::Date(d), Some(&settings));
        for (i, &r) in rows.iter().enumerate() {
            let q = decided.iter().find(|q| q.instrument_id == ids[r]).unwrap();
            expected[i * part.len() + t] = q.reason;
        }
    }
    assert_eq!(alone, expected);
    for reason in [
        R::Qualified,
        R::InsufficientGrossBudget,
        R::PriceCoverageUnavailable,
        R::ClassificationCoverageUnavailable,
        R::UnsupportedClassificationUnitRule,
    ] {
        assert!(alone.contains(&reason), "{reason:?}");
    }
    for rooms in [1, 2, 4, 8] {
        let laned = Scheduler::new(rooms)
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| matrix())
            .unwrap();
        assert_eq!(laned, alone, "{rooms} rooms");
    }
}
