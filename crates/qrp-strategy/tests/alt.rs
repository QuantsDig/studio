//! A Strategy that reads a series a provider declared (`import alt`, 旧番号 1502 stage 2): the
//! Entry looks at the made-up catch of a port, and the day it first buys follows the day
//! the catch could be read (from the decision of the day it was told, or from the day
//! after). Made-up values only.

mod common;

use common::*;
use qrp_data::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;

fn declaration(availability: Availability) -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "fishing.catch.d1".to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "catch_t".to_owned(),
            kind: FieldKind::Decimal,
            unit: Some("t".to_owned()),
        }],
        availability,
        sealed: false,
    }
}

/// A row of the port: the period and tonnes, readable from 17:30 JST of `usable`.
fn row(period: &str, tonnes: f64, usable: &str) -> DeclaredRow {
    let at = i64::from(day(usable).0) * DAY + 8 * HOUR + 30 * 60_000_000;
    DeclaredRow {
        entity: "XA-PORT".to_owned(),
        period: i64::from(day(period).0),
        period_end: None,
        published_at: Some(at),
        fetched_at: at,
        batch: 1,
        usable_from: Some(at),
        fields: vec![Some(FieldValue::Decimal(tonnes))],
    }
}

fn first_buy(availability: Availability) -> String {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify_in(A, "0111");
    // The catch is low, then high from 06-12 (told on 06-13).
    w.declared(
        declaration(availability),
        vec![
            row("2024-06-10", 40.0, "2024-06-10"),
            row("2024-06-11", 45.0, "2024-06-11"),
            row("2024-06-12", 120.0, "2024-06-13"),
        ],
    );
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut d = definition(
        "if(s.close > 0, digital_score(f.catch_t, 100, 100000), 0)",
        "s.close < 0",
        0.5,
    );
    d.declarations =
        format!("{IMPORT}\nimport alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f");
    let run = run(&view, &d, &request(s[0], s[s.len() - 1], "10000000"));
    let fills = run.read().fills().unwrap();
    assert!(!fills.is_empty());
    fills[0].fill_time.clone()
}

#[test]
fn the_day_a_strategy_first_buys_follows_the_day_the_series_could_be_read() {
    // Told on Thursday 06-13 at 17:30: read by that day's decision (18:00), bought at the
    // next open (06-14); read from the day after, bought a session later (06-17).
    let instant = first_buy(Availability::Instant);
    let next_day = first_buy(Availability::NextDay);
    assert!(instant.starts_with("2024-06-14"), "{instant}");
    assert!(next_day.starts_with("2024-06-17"), "{next_day}");
}

/// The script form (what the editor writes) takes the line, and the analysis checks the
/// roles with it; a line that is not one is refused with the same code as the DSL's.
#[test]
fn a_script_with_an_alt_import_checks() {
    let script = |import: &str| {
        format!(
            "import primary jquants.equity.daily as s\n{import}\nentry(f.catch_t >= 100 & s.close > 0)\nexit(s.close < 0)\n"
        )
    };
    let check = |script: &str| {
        let lowered = qrp_strategy::script::lower(script).unwrap();
        let expanded = lowered
            .definition()
            .expand(&qrp_dsl::expand::NoFeatures)
            .unwrap();
        qrp_strategy::Strategy::check(&expanded.definition, &[]).diagnostics
    };
    let found = check(&script(
        "import alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f",
    ));
    assert!(found.is_empty(), "{found:?}");
    let refused = check(&script("import alt mock.fishing.catch.d1.v1 key as f"));
    assert!(
        refused
            .iter()
            .any(|d| d.diagnostic.code == "DSL_MALFORMED_IMPORT"),
        "{refused:?}"
    );
}

/// A series of instruments (`by jp_code`) decides for each instrument: of two instruments with
/// the same bars, only the one whose own entity reads high is bought, and the one that has
/// rows under both of its names is bought not at all (made-up values).
#[test]
fn a_series_of_instruments_decides_for_each_instrument() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    let c = "13030";
    for code in [A, B, c] {
        for k in 0..w.sessions.len() {
            w.bar(code, k, 10.0, 10.0);
        }
        w.classify_in(code, "0111");
    }
    let mut declaration = declaration(Availability::Instant);
    declaration.entity = "instrument".to_owned();
    let named = |entity: &str, tonnes: f64| DeclaredRow {
        entity: entity.to_owned(),
        ..row("2024-06-10", tonnes, "2024-06-10")
    };
    w.declared(
        declaration,
        vec![
            // 1301 high under its 5-character name, 1302 low, 1303 high under both names.
            named("13010", 150.0),
            named("1302", 10.0),
            named("1303", 150.0),
            named("13030", 150.0),
        ],
    );
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut d = definition(
        "if(s.close > 0, digital_score(f.catch_t, 100, 100000), 0)",
        "s.close < 0",
        0.5,
    );
    d.declarations =
        format!("{IMPORT}\nimport alt mock.fishing.catch.d1.v1 by jp_code max_age none as f");
    let run = run(&view, &d, &request(s[0], s[s.len() - 1], "10000000"));
    let fills = run.read().fills().unwrap();
    let bought: std::collections::BTreeSet<String> = fills
        .iter()
        .map(|fill| fill.instrument_id.clone())
        .collect();
    assert_eq!(
        bought.into_iter().collect::<Vec<_>>(),
        ["JP_1301"],
        "{fills:?}"
    );
}
