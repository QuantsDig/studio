//! `import alt` (docs/spec/dsl.md, 旧番号 1502 stage 2): a series a provider declared, read in a
//! Strategy as one value per day for the whole market. At the decision of an observation day
//! (18:00 JST) the value is the field of the row of the latest period among the rows that may
//! be read by then; of one period, the row that became readable last. What the relation
//! tells late (a correction of an older period, a period told after a newer one) changes no
//! day before it was readable, and a held row is read by no day. Made-up values only.

mod common;

use common::*;
use qrp_data::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};
use qrp_dsl::{Mode, Program, Targets};

const MINUTE: i64 = 60_000_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const KEY: &str = "XA-PORT";

fn declaration(entity: &str, availability: Availability) -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "fishing.catch.d1".to_owned(),
        schema_version: 1,
        entity: entity.to_owned(),
        period: PeriodKind::Date,
        fields: vec![
            DeclaredField {
                name: "catch_t".to_owned(),
                kind: FieldKind::Decimal,
                unit: Some("t".to_owned()),
            },
            DeclaredField {
                name: "boats".to_owned(),
                kind: FieldKind::Integer,
                unit: None,
            },
            DeclaredField {
                name: "note".to_owned(),
                kind: FieldKind::Text,
                unit: None,
            },
        ],
        availability,
        sealed: false,
    }
}

/// `"03-02 17:30"` JST as microseconds since the epoch (UTC), in 2026.
fn jst(text: &str) -> i64 {
    let (date, clock) = text.split_once(' ').unwrap();
    let (hour, minute) = clock.split_once(':').unwrap();
    i64::from(day(&format!("2026-{date}")).0) * DAY
        + hour.parse::<i64>().unwrap() * HOUR
        + minute.parse::<i64>().unwrap() * MINUTE
        - 9 * HOUR
}

/// A row of `entity`: the period, tonnes (`None`: not stated), boats, and the instant it is
/// readable from (`None`: held).
fn row(entity: &str, period: &str, tonnes: Option<f64>, usable: Option<&str>) -> DeclaredRow {
    DeclaredRow {
        entity: entity.to_owned(),
        period: i64::from(day(&format!("2026-{period}")).0),
        period_end: None,
        published_at: usable.map(jst),
        fetched_at: usable.map_or(jst("03-01 00:00"), jst),
        batch: 1,
        usable_from: usable.map(jst),
        fields: vec![
            tonnes.map(FieldValue::Decimal),
            Some(FieldValue::Integer(3)),
            Some(FieldValue::Text("calm".to_owned())),
        ],
    }
}

/// The story: told in the order the rows are listed (one receipt each).
fn story(entity: &str) -> Vec<DeclaredRow> {
    vec![
        row(entity, "02-27", Some(80.0), Some("02-27 17:00")),
        row(entity, "03-02", Some(100.0), Some("03-02 17:30")),
        // Told two days late.
        row(entity, "03-03", Some(120.0), Some("03-04 17:30")),
        // A correction of an older period, after a newer one is known: changes nothing today.
        row(entity, "03-02", Some(108.0), Some("03-05 17:30")),
        // Two rows of one period readable at one instant: the later receipt.
        row(entity, "03-05", Some(60.0), Some("03-05 17:30")),
        row(entity, "03-05", Some(65.0), Some("03-05 17:30")),
        // A period told after a newer one: not the latest.
        row(entity, "03-04", Some(95.0), Some("03-06 17:30")),
        // The newer period corrected, a week on.
        row(entity, "03-05", Some(110.0), Some("03-10 17:30")),
        // A latest period that does not state the field: unknown, not the one before.
        row(entity, "03-11", None, Some("03-11 17:30")),
        // A held row: read by no day.
        row(entity, "03-12", Some(999.0), None),
    ]
}

const PROGRAM: &str = "import primary jquants.equity.daily as c\nimport alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f\nif(c.close > 0, f.catch_t, 0)";

/// [`PROGRAM`] with the limit of the age of the row it reads written as `max_age`.
fn limited(max_age: &str) -> String {
    PROGRAM.replace("max_age none", &format!("max_age {max_age}"))
}

fn world(declaration: Declaration, rows: Vec<DeclaredRow>) -> (tempfile::TempDir, qrp_data::View) {
    let mut w = World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    w.closes("72030", &vec![Some(1000.0); sessions]);
    w.classify("72030", Some("3700"));
    w.declared(declaration, rows);
    w.open()
}

fn strategy(source: &str) -> Program {
    Program::compile(source, Mode::Strategy, &[]).unwrap_or_else(|d| panic!("{source}: {d:?}"))
}

fn read(view: &qrp_data::View, source: &str) -> Result<Out, qrp_dsl::EvalError> {
    let outs = run_with(
        view,
        &strategy(source),
        day("2026-02-26"),
        day("2026-03-12"),
        Targets::Instruments(vec!["JP_7203".to_owned()]),
    )?;
    Ok(outs.into_iter().next().unwrap())
}

/// With `max_age none` (written out on purpose) the latest period readable is read however old
/// it is: a late row is not seen, and what it follows goes on being read.
#[test]
fn the_value_of_a_day_is_the_latest_period_readable_at_its_decision() {
    let (_root, view) = world(declaration("custom", Availability::Instant), story(KEY));
    let out = read(&view, PROGRAM).unwrap();
    // Sessions 02-26 Thu to 03-12 Thu (weekdays). The decision is at 18:00 JST of the day:
    // a row readable from 17:30 of that day is read by it.
    assert_values(
        &out,
        &[
            Err("MISSING_ROW"),   // 02-26: nothing readable yet
            Ok(80.0),             // 02-27
            Ok(100.0),            // 03-02
            Ok(100.0),            // 03-03: 03-03's level is told on 03-04
            Ok(120.0),            // 03-04
            Ok(65.0),             // 03-05: the correction of 03-02 changes nothing; 60 then 65
            Ok(65.0),             // 03-06: 03-04 told late is not the latest period
            Ok(65.0),             // 03-09
            Ok(110.0),            // 03-10: 03-05 corrected
            Err("MISSING_VALUE"), // 03-11: the latest period does not state it
            Err("MISSING_VALUE"), // 03-12: the held row is read by nobody
        ],
    );
}

#[test]
fn a_series_readable_from_the_day_after_is_read_a_day_later() {
    let (_root, view) = world(declaration("custom", Availability::NextDay), story(KEY));
    let out = read(&view, PROGRAM).unwrap();
    assert_values(
        &out,
        &[
            Err("MISSING_ROW"),   // 02-26
            Err("MISSING_ROW"),   // 02-27: the row of 02-27 is read from the day after
            Ok(80.0),             // 03-02 (the next session)
            Ok(100.0),            // 03-03
            Ok(100.0),            // 03-04: the row told on 03-04 is read from 03-05
            Ok(120.0),            // 03-05
            Ok(65.0),             // 03-06
            Ok(65.0),             // 03-09
            Ok(65.0),             // 03-10: the correction told on 03-10 is read from 03-11
            Ok(110.0),            // 03-11
            Err("MISSING_VALUE"), // 03-12
        ],
    );
}

#[test]
fn an_integer_field_and_the_whole_market_entity_are_read_too() {
    // No `key`: the whole market's entity, `*`.
    let (_root, view) = world(declaration("market", Availability::Instant), story("*"));
    let out = read(
        &view,
        "import primary jquants.equity.daily as c\nimport alt mock.fishing.catch.d1.v1 max_age none as f\nif(c.close > 0, f.boats * 2, 0)",
    )
    .unwrap();
    // The rows tell 3 boats; the first day has no row.
    assert_eq!(out.reasons[0], Some("MISSING_ROW"));
    assert!(out.values[1..].iter().all(|v| *v == Some(6.0)), "{out:?}");
}

#[test]
fn what_the_data_plane_does_not_hold_stops_the_evaluation_with_the_reason() {
    let (_root, view) = world(declaration("custom", Availability::Instant), story(KEY));
    let code = |source: &str| read(&view, source).unwrap_err().code;
    let head = "import primary jquants.equity.daily as c\n";
    assert_eq!(
        code(&format!(
            "{head}import alt mock.nothing.v1 key XA-PORT max_age none as f\nif(c.close > 0, f.catch_t, 0)"
        )),
        "DSL_ALT_RELATION_MISSING"
    );
    assert_eq!(
        code(&format!(
            "{head}import alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f\nif(c.close > 0, f.tonnes, 0)"
        )),
        "DSL_UNKNOWN_ASSET_FIELD"
    );
    assert_eq!(
        code(&format!(
            "{head}import alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f\nif(c.close > 0, f.note, 0)"
        )),
        "DSL_ALT_FIELD_NOT_NUMBER"
    );
    // A key that has no row is every day missing, not an error.
    let none = read(
        &view,
        &format!("{head}import alt mock.fishing.catch.d1.v1 key OTHER max_age none as f\nif(c.close > 0, f.catch_t, 0)"),
    )
    .unwrap();
    assert!(none.reasons.iter().all(|r| *r == Some("MISSING_ROW")));
    // A series of instruments is not read yet.
    let (_other, instruments) = world(
        declaration("instrument", Availability::Instant),
        story("7203"),
    );
    assert_eq!(
        read(
            &instruments,
            &format!("{head}import alt mock.fishing.catch.d1.v1 key 7203 max_age none as f\nif(c.close > 0, f.catch_t, 0)")
        )
        .unwrap_err()
        .code,
        "DSL_ALT_INSTRUMENT_SERIES"
    );
}

#[test]
fn the_import_line_is_checked() {
    let head = "import primary jquants.equity.daily as c\n";
    let code = |source: &str| Program::compile(source, Mode::Strategy, &[]).unwrap_err()[0].code;
    assert_eq!(
        code(&format!("{head}import alt a.b.v1 as\nc.close")),
        "DSL_MALFORMED_IMPORT"
    );
    assert_eq!(
        code(&format!("{head}import alt a.b.v1 key as f\nc.close")),
        "DSL_MALFORMED_IMPORT"
    );
    assert_eq!(
        code(&format!("{head}import alt a/b as f\nc.close")),
        "DSL_MALFORMED_IMPORT"
    );
    assert_eq!(
        code("import primary alt a.b.v1 max_age none as f\nf.x"),
        "DSL_ALT_NOT_PRIMARY"
    );
    assert_eq!(
        code(&format!("{head}import alt a.b.v1 max_age none as f\nf")),
        "DSL_BARE_RECORD_ASSET"
    );
    assert_eq!(
        code(&format!(
            "{head}import alt a.b.v1 max_age none as f\nimport alt a.b.v1 max_age none as f\nc.close"
        )),
        "DSL_DUPLICATE_IMPORT_ALIAS"
    );
    // An unused alias is refused as any import is.
    assert!(
        Program::compile(
            &format!("{head}import alt a.b.v1 max_age none as f\nc.close"),
            Mode::Strategy,
            &[]
        )
        .is_err()
    );
    // A Feature declares its data with `input`: `import` stays refused there.
    assert_eq!(
        Program::compile(
            "import alt a.b.v1 max_age none as f\nf.x",
            Mode::Feature,
            &[]
        )
        .unwrap_err()[0]
            .code,
        "DSL_FEATURE_IMPORT_NOT_ALLOWED"
    );
}

#[test]
fn the_text_of_a_program_names_the_series_it_reads() {
    // The relation and the key are in the canonical form (so in the digest): two programs
    // that read other series are other programs.
    let a = strategy(PROGRAM);
    let b = strategy(&PROGRAM.replace("XA-PORT", "XB-PORT"));
    let c = strategy(&PROGRAM.replace("catch.d1.v1 key XA-PORT", "catch.d1.v1"));
    assert_ne!(a.digest(), b.digest());
    assert_ne!(a.digest(), c.digest());
    assert!(
        a.canonical()
            .contains("import alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f")
    );
}

/// The derived store keeps the states of prefix functions (docs/spec/data.md §4.8) and
/// resumes from them when no day of the data they read was rewritten after. A publish of a
/// declared series records no rewritten day, and a row it receives later can be readable
/// from a day long gone (a past period read by its period), so a state stored over the
/// series would be one the row changes: an expression that reads one keeps no state
/// (`Plan::stored`) and is computed from its first day, with the same values with the store
/// as without.
///
/// (Found with this test: a state stored at the end of February was used by the evaluation
/// after a row of February 27 was received in March, and the value was the old maximum.)
#[test]
fn an_expression_over_a_declared_series_is_the_same_with_the_derived_store_and_without_it() {
    use qrp_data::DataPlane;
    use qrp_dsl::derived::{Item, Options, update};
    use qrp_dsl::{Request, evaluate};

    const NOW: Options = Options {
        now: 1_800_000_000,
        free_bytes: u64::MAX,
        min_free_bytes: 0,
    };
    let source = "import primary jquants.equity.daily as c\nimport alt mock.fishing.catch.d1.v1 key XA-PORT max_age none as f\nif(c.close > 0, cumulative_max(f.catch_t, start=\"2026-02-26T00:00:00+00:00\"), 0)";
    let program = strategy(source);
    let (root, _) = world(declaration("custom", Availability::Instant), story(KEY));
    let derived = root.path().join("derived");
    let open = |store: bool| {
        let mut view = DataPlane::new(root.path()).open_view().unwrap();
        view.set_derived_root(store.then(|| derived.clone()));
        view
    };
    let last = day("2026-03-10");
    let resumed = std::cell::Cell::new(false);
    let read = |view: &qrp_data::View| -> Vec<Option<f64>> {
        let request = Request {
            from: last,
            to: last,
            targets: Targets::Instruments(vec!["JP_7203".to_owned()]),
            primary_admission: true,
        };
        let mut values = Vec::new();
        let e = evaluate(&program, view, &request, |lane| {
            values.extend(
                lane.values
                    .iter()
                    .zip(lane.reasons)
                    .map(|(v, r)| r.is_none().then_some(*v)),
            );
        })
        .unwrap();
        resumed.set(e.resumed_after.is_some());
        values
    };
    // The batch builds the states while the series is as the story tells it.
    let before = open(true);
    let items = [Item {
        name: "alt".to_owned(),
        programs: vec![&program],
    }];
    let report = update(&before, &items, &NOW).unwrap();
    // The store keeps no state of it (see above).
    assert!(
        report.items.iter().all(|i| i.outcome != "BUILT"),
        "{:?}",
        report.items
    );
    assert_eq!(read(&before), read(&open(false)));
    // A row of an earlier period, read from a day long gone, is received after.
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let mut late = row(KEY, "02-27", Some(500.0), Some("02-27 17:30"));
    late.fetched_at = jst("03-12 17:30");
    late.batch = 2;
    ingest
        .add_declared(&declaration("custom", Availability::Instant), vec![late])
        .unwrap();
    ingest.publish().unwrap();
    // The view number moves with a publish of a declared series: what the Service holds of a
    // run it made (`qql.rs` `live_key`: the run, the code, the view number) is not given back
    // once a row was added.
    assert!(open(false).number() > before.number());
    let with = read(&open(true));
    // Nothing of it is resumed from, and the late row (read from 02-27) is in the maximum.
    assert!(!resumed.get());
    let without = read(&open(false));
    assert_eq!(with, without);
    // The late row is what makes the maximum 500 on the last day.
    assert_eq!(without, vec![Some(500.0)]);
}

/// The kinds of the import lines a text declares are read as the parser reads a declaration.
#[test]
fn the_kinds_of_the_import_lines_of_a_text_are_read_as_the_parser_reads_them() {
    let text = "import primary jquants.equity.daily as c\r\n  import\talt  x.y.v1 as f\nimport\u{3000}alt x.y.v1 as g\n# import alt z\nentry(c.close > 0) import alt q\nimportant alt\nimport";
    assert_eq!(
        qrp_dsl::import_kinds(text),
        ["primary", "alt", "alt"],
        "{text:?}"
    );
}

/// `import alt … by jp_code`: a series of instruments is read for each instrument by the code
/// its entity is named with (`7203` or `72030` for `JP_7203`), as the value of that instrument.
/// An instrument that has rows under both of its names is not read, a name that is not the
/// code of an instrument is read by none, and the evaluation says how many (made-up values).
#[test]
fn a_series_of_instruments_is_read_for_each_instrument_by_its_code() {
    use qrp_dsl::{Request, evaluate};
    let mut w = World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    for code in ["72030", "67580", "99840", "45020"] {
        w.closes(code, &vec![Some(1000.0); sessions]);
        w.classify(code, Some("3700"));
    }
    let rows = vec![
        // JP_7203 under the 4-character name, JP_6758 under the 5-character one.
        row("7203", "03-02", Some(10.0), Some("03-02 17:30")),
        row("7203", "03-03", Some(11.0), Some("03-03 17:30")),
        row("67580", "03-02", Some(20.0), Some("03-02 17:30")),
        // JP_9984 under both: not read.
        row("9984", "03-02", Some(30.0), Some("03-02 17:30")),
        row("99840", "03-02", Some(31.0), Some("03-02 17:30")),
        // Names of no instrument of the view: a preferred share's, a stray, a code with no bars.
        row("72031", "03-02", Some(40.0), Some("03-02 17:30")),
        row("ZZ", "03-02", Some(41.0), Some("03-02 17:30")),
        row("1234", "03-02", Some(42.0), Some("03-02 17:30")),
    ];
    w.declared(declaration("instrument", Availability::Instant), rows);
    let (_root, view) = w.open();
    let program = strategy(
        "import primary jquants.equity.daily as c\nimport alt mock.fishing.catch.d1.v1 by jp_code max_age none as v\nif(c.close > 0, v.catch_t, 0)",
    );
    let evaluated = |ids: &[&str]| {
        let request = Request {
            from: day("2026-03-03"),
            to: day("2026-03-04"),
            targets: Targets::Instruments(ids.iter().map(|id| (*id).to_owned()).collect()),
            primary_admission: true,
        };
        let mut seen: Vec<(Vec<f64>, Vec<Option<qrp_dsl::Reason>>)> = Vec::new();
        let e = evaluate(&program, &view, &request, |lane| {
            seen.push((lane.values.to_vec(), lane.reasons.to_vec()));
        })
        .unwrap();
        (seen, e)
    };
    let (seen, e) = evaluated(&["JP_7203", "JP_6758", "JP_9984", "JP_4502"]);
    // Per target, the two days 03-03 and 03-04 (a row of 03-02 read from 03-02 17:30; the
    // row of 03-03 from 03-03 17:30, so the day 03-03 reads it and 03-04 too).
    let flat: Vec<(f64, Option<qrp_dsl::Reason>)> = seen
        .iter()
        .flat_map(|(v, r)| v.iter().copied().zip(r.iter().copied()))
        .collect();
    assert_eq!(flat.len(), 8, "{flat:?}");
    assert_eq!(
        flat.iter().map(|(v, _)| *v).take(2).collect::<Vec<_>>(),
        [11.0, 11.0]
    );
    assert_eq!(
        flat.iter()
            .skip(2)
            .take(2)
            .map(|(v, _)| *v)
            .collect::<Vec<_>>(),
        [20.0, 20.0]
    );
    // JP_9984 (both names) and JP_4502 (no rows) have no value, with the reason.
    for (_, reason) in &flat[4..] {
        assert_eq!(*reason, Some(qrp_dsl::Reason::MissingRow));
    }
    assert_eq!(e.alt_keys.len(), 1);
    let keys = &e.alt_keys[0];
    assert_eq!(keys.relation, "mock.fishing.catch.d1.v1");
    // 7203, 67580, 9984, 99840, 72031, ZZ, 1234: seven names; 72031 and ZZ are not codes.
    assert_eq!(
        (keys.entities, keys.unmappable, keys.ambiguous, keys.mapped),
        (7, 2, 1, 2)
    );
}

/// `by jp_code` on a series that is not of instruments stops the evaluation with the reason,
/// as an import of a series of instruments without it does; the parse of the line is checked.
#[test]
fn the_two_ways_to_read_a_series_are_told_apart_by_its_entity_kind() {
    let (_root, view) = world(declaration("custom", Availability::Instant), story(KEY));
    let error = read(
        &view,
        "import primary jquants.equity.daily as c\nimport alt mock.fishing.catch.d1.v1 by jp_code max_age none as f\nif(c.close > 0, f.catch_t, 0)",
    )
    .unwrap_err();
    assert_eq!(error.code, "DSL_ALT_INSTRUMENT_SERIES");
    for bad in [
        "import alt mock.d.v1 by as f",
        "import alt mock.d.v1 by code as f",
        "import alt mock.d.v1 by jp_code key X as f",
        "import alt mock.d.v1 key X by jp_code as f",
    ] {
        let source = format!("import primary jquants.equity.daily as c\n{bad}\nc.close");
        let refused = Program::compile(&source, Mode::Strategy, &[]).unwrap_err();
        assert_eq!(refused[0].code, "DSL_MALFORMED_IMPORT", "{bad}");
    }
    let text = strategy(
        "import primary jquants.equity.daily as c\nimport alt mock.d.v1 by jp_code max_age none as v\nif(c.close > 0, v.x, 0)",
    )
    .canonical().to_owned();
    assert!(
        text.contains("import alt mock.d.v1 by jp_code max_age none as v"),
        "{text}"
    );
}

/// A row told late (03-03's level is told on 03-04) is the older period's, read by 03-03: with a
/// limit of the day itself that is `MISSING_FRESH_ROW`, not the value of the day before and not a
/// missing row; with a day of room it is read again, and a weekend is more than that.
#[test]
fn a_row_told_late_is_stale_where_the_limit_says_so() {
    let (_root, view) = world(declaration("custom", Availability::Instant), story(KEY));
    let out = read(&view, &limited("0d")).unwrap();
    assert_values(
        &out,
        &[
            Err("MISSING_ROW"), // 02-26: nothing readable yet (not stale: nothing to be old)
            Ok(80.0),           // 02-27
            Ok(100.0),          // 03-02
            Err("MISSING_FRESH_ROW"), // 03-03: the row of 03-02 is a day old; 03-03's is told on 03-04
            Err("MISSING_FRESH_ROW"), // 03-04: the row of 03-03 is a day old
            Ok(65.0),                 // 03-05
            Err("MISSING_FRESH_ROW"), // 03-06: 03-04 told late is not the latest; 03-05's is a day old
            Err("MISSING_FRESH_ROW"), // 03-09
            Err("MISSING_FRESH_ROW"), // 03-10: 03-05 corrected is five days old
            Err("MISSING_VALUE"),     // 03-11: the latest period does not state it
            Err("MISSING_FRESH_ROW"), // 03-12: and it is a day old (what it states is not asked)
        ],
    );
    let out = read(&view, &limited("1d")).unwrap();
    assert_values(
        &out,
        &[
            Err("MISSING_ROW"),
            Ok(80.0),
            Ok(100.0),
            Ok(100.0), // 03-03: a day old, read
            Ok(120.0),
            Ok(65.0),
            Ok(65.0),                 // 03-06: a day old, read
            Err("MISSING_FRESH_ROW"), // 03-09: Friday's 03-05 is four days old over the weekend
            Err("MISSING_FRESH_ROW"),
            Err("MISSING_VALUE"),
            Err("MISSING_VALUE"), // 03-12: a day old, read: the row does not state it
        ],
    );
}

/// A series that stops (its last period is 02-27) is read for the days the limit allows and is
/// `MISSING_FRESH_ROW` after, a weekend counted in calendar days (Friday to Monday is 3). `_age` is the
/// number of days, whatever the limit is.
#[test]
fn a_series_that_stops_is_stale_after_the_limit_and_a_weekend_counts_in_calendar_days() {
    let rows = || {
        vec![
            row(KEY, "02-26", Some(1.0), Some("02-26 17:30")),
            row(KEY, "02-27", Some(2.0), Some("02-27 17:30")),
        ]
    };
    let stale = "MISSING_FRESH_ROW";
    let (_root, view) = world(declaration("custom", Availability::Instant), rows());
    let out = read(&view, &limited("3d")).unwrap();
    assert_values(
        &out,
        &[
            Ok(1.0),
            Ok(2.0),
            Ok(2.0), // 03-02: Friday's row, three days old
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
        ],
    );
    // Two days of room is not enough for a weekend.
    let out = read(&view, &limited("2d")).unwrap();
    assert_values(
        &out,
        &[
            Ok(1.0),
            Ok(2.0),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
            Err(stale),
        ],
    );
    // The age is told whatever the limit: with `none` too, and with a limit it passed.
    let ages = PROGRAM.replace("f.catch_t", "f._age");
    for text in [ages.clone(), ages.replace("max_age none", "max_age 2d")] {
        let out = read(&view, &text).unwrap();
        assert_values(
            &out,
            &[
                Ok(0.0),
                Ok(0.0),
                Ok(3.0),
                Ok(4.0),
                Ok(5.0),
                Ok(6.0),
                Ok(7.0),
                Ok(10.0),
                Ok(11.0),
                Ok(12.0),
                Ok(13.0),
            ],
        );
    }
    // With no limit the last row is read to the end.
    let out = read(&view, &limited("none")).unwrap();
    assert_values(
        &out,
        &[
            Ok(1.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
        ],
    );
}

/// The limit is on the line and nowhere else: a line with none is refused with what to write,
/// a limit that is not days is not read, and the limit is in the text (so in the digest).
#[test]
fn the_limit_of_the_age_must_be_written_and_is_part_of_the_text() {
    let head = "import primary jquants.equity.daily as c\n";
    let errors = |source: &str| Program::compile(source, Mode::Strategy, &[]).unwrap_err();
    let missing = errors(&format!(
        "{head}import alt mock.fishing.catch.d1.v1 key XA-PORT as f\nif(c.close > 0, f.catch_t, 0)"
    ));
    assert_eq!(missing[0].code, "DSL_ALT_MAX_AGE_REQUIRED");
    assert!(
        missing[0].message.contains("max_age 3d") && missing[0].message.contains("max_age none"),
        "{}",
        missing[0].message
    );
    for bad in [
        "max_age 3",
        "max_age d",
        "max_age -1d",
        "max_age 1.5d",
        "max_age 3 d",
        "max_age 36501d",
        "max_age",
        "max_age NONE",
    ] {
        let source = format!(
            "{head}import alt mock.fishing.catch.d1.v1 key XA-PORT {bad} as f\nif(c.close > 0, f.catch_t, 0)"
        );
        assert_eq!(errors(&source)[0].code, "DSL_MALFORMED_IMPORT", "{bad}");
    }
    // After the entity, before `as`; in the other places it is not read.
    for bad in [
        "import alt mock.d.v1 max_age 3d key X as f",
        "import alt mock.d.v1 max_age 3d by jp_code as f",
    ] {
        assert_eq!(
            errors(&format!("{head}{bad}\nif(c.close > 0, f.x, 0)"))[0].code,
            "DSL_MALFORMED_IMPORT",
            "{bad}"
        );
    }
    let three = strategy(&limited("3d"));
    let none = strategy(PROGRAM);
    assert_ne!(three.digest(), none.digest());
    assert_ne!(three.digest(), strategy(&limited("4d")).digest());
    assert!(three.canonical().contains("key XA-PORT max_age 3d as f"));
    assert!(
        strategy(&PROGRAM.replace("key XA-PORT max_age none", "by jp_code max_age 0d"))
            .canonical()
            .contains("by jp_code max_age 0d as f")
    );
}

/// A series of times (minute bars) is not read by a Strategy of days: it would be the last of
/// the day's bars, kept for every day after, whatever time a person meant.
#[test]
fn a_series_of_times_is_refused_in_a_strategy_of_days() {
    let mut declared = declaration("custom", Availability::Instant);
    declared.period = PeriodKind::Time;
    let bar = |at: &str, value: f64| {
        let start = jst(at);
        DeclaredRow {
            entity: KEY.to_owned(),
            period: start,
            period_end: None,
            published_at: Some(start + MINUTE),
            fetched_at: start + MINUTE,
            batch: 1,
            usable_from: Some(start + MINUTE),
            fields: vec![
                Some(FieldValue::Decimal(value)),
                Some(FieldValue::Integer(3)),
                Some(FieldValue::Text("x".to_owned())),
            ],
        }
    };
    let rows = vec![bar("03-02 10:00", 100.0), bar("03-02 15:00", 130.0)];
    let (_root, view) = world(declared, rows);
    let error = read(&view, PROGRAM).unwrap_err();
    assert_eq!(error.code, "DSL_ALT_PERIOD_TIME");
}

/// What a record of a run says of the days the limit left without a value: the sessions up to the
/// last price, from the first row on; for a series of instruments, the instrument-days of those
/// that are read; none where the line sets no limit.
#[test]
fn the_days_a_limit_left_without_a_value_are_counted_for_the_record() {
    use qrp_dsl::{AltSource, MaxAge, alt_stale_days};
    let source = |key: Option<&str>, by_jp_code: bool, max_age: MaxAge| AltSource {
        relation: "mock.fishing.catch.d1.v1".to_owned(),
        key: key.map(str::to_owned),
        by_jp_code,
        max_age,
    };
    // The market series that stops on 02-27 (see above): 03-03 to 03-12 are eight sessions,
    // more than three calendar days after it.
    let rows = vec![
        row(KEY, "02-26", Some(1.0), Some("02-26 17:30")),
        row(KEY, "02-27", Some(2.0), Some("02-27 17:30")),
    ];
    let (_root, view) = world(declaration("custom", Availability::Instant), rows);
    let key = Some(KEY);
    assert_eq!(
        alt_stale_days(&view, &source(key, false, MaxAge::Days(3))),
        Some(8)
    );
    assert_eq!(
        alt_stale_days(&view, &source(key, false, MaxAge::Days(2))),
        Some(9)
    );
    assert_eq!(
        alt_stale_days(&view, &source(key, false, MaxAge::Days(100))),
        Some(0)
    );
    assert_eq!(
        alt_stale_days(&view, &source(key, false, MaxAge::None)),
        None
    );

    // Instruments: 7203 (rows 03-02, 03-03) and 6758 (a row 03-02), a day of room.
    let mut w = World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    for code in ["72030", "67580", "99840", "45020"] {
        w.closes(code, &vec![Some(1000.0); sessions]);
        w.classify(code, Some("3700"));
    }
    w.declared(
        declaration("instrument", Availability::Instant),
        vec![
            row("7203", "03-02", Some(10.0), Some("03-02 17:30")),
            row("7203", "03-03", Some(11.0), Some("03-03 17:30")),
            row("67580", "03-02", Some(20.0), Some("03-02 17:30")),
            // Under both names: read by none, so none of its days is counted.
            row("9984", "03-02", Some(30.0), Some("03-02 17:30")),
            row("99840", "03-02", Some(31.0), Some("03-02 17:30")),
        ],
    );
    let (_root, view) = w.open();
    // 7203: 03-05 to 03-12 is six sessions older than a day; 6758: 03-04 to 03-12 is seven.
    assert_eq!(
        alt_stale_days(&view, &source(None, true, MaxAge::Days(1))),
        Some(13)
    );
}

/// The days that read a row this machine received after the decision of the day are counted for
/// the record (a row of the past is read from its publication, data.md 4.23). What a day reads
/// is the same with or without the count; a day left without a value by the limit is not one of
/// them, and the unit is the instrument-day for a series read for each instrument.
#[test]
fn the_days_that_read_a_row_received_later_are_counted_for_the_record() {
    use qrp_dsl::{AltSource, MaxAge, alt_late_days};
    let source = |key: Option<&str>, by_jp_code: bool, max_age: MaxAge| AltSource {
        relation: "mock.fishing.catch.d1.v1".to_owned(),
        key: key.map(str::to_owned),
        by_jp_code,
        max_age,
    };
    // 02-26 and 02-27 told on 03-04 09:00 (the past: read from their publication), 03-05 told on
    // its day at 17:30 as an ordinary intake does.
    let told = |entity: &str| {
        let mut rows = vec![
            row(entity, "02-26", Some(1.0), Some("02-26 17:30")),
            row(entity, "02-27", Some(2.0), Some("02-27 17:30")),
            row(entity, "03-05", Some(3.0), Some("03-05 17:30")),
        ];
        for past in &mut rows[..2] {
            past.fetched_at = jst("03-04 09:00");
        }
        rows
    };
    let (_root, view) = world(declaration("custom", Availability::Instant), told(KEY));
    // No limit: 02-26, 02-27, 03-02 and 03-03 read the rows told on 03-04 (02-27's from 03-02 on);
    // 03-04 reads them after they were told, and 03-05 on read its own.
    assert_eq!(
        alt_late_days(&view, &source(Some(KEY), false, MaxAge::None)),
        Some(4)
    );
    // The same days read the same values with the count as without it.
    let out = read(&view, &limited("none")).unwrap();
    assert_values(
        &out,
        &[
            Ok(1.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(2.0),
            Ok(3.0),
            Ok(3.0),
            Ok(3.0),
            Ok(3.0),
            Ok(3.0),
            Ok(3.0),
        ],
    );
    // A day of the limit: 03-02 and 03-03 have no value (the row of 02-27 is older than a day),
    // and a day without a value is not one that read a row received later.
    assert_eq!(
        alt_late_days(&view, &source(Some(KEY), false, MaxAge::Days(1))),
        Some(2)
    );

    // Instruments: the count is of instrument-days, over the instruments the series is read for.
    let mut w = World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    for code in ["72030", "67580"] {
        w.closes(code, &vec![Some(1000.0); sessions]);
        w.classify(code, Some("3700"));
    }
    let mut rows = told("7203");
    rows.extend(told("67580"));
    w.declared(declaration("instrument", Availability::Instant), rows);
    let (_root, view) = w.open();
    assert_eq!(
        alt_late_days(&view, &source(None, true, MaxAge::None)),
        Some(8)
    );
}

/// The age of the row can be read through a window, so that a window that holds a day of an old
/// row can be told from one that does not.
#[test]
fn the_age_of_the_row_can_be_read_through_a_window() {
    let rows = vec![
        row(KEY, "02-26", Some(1.0), Some("02-26 17:30")),
        row(KEY, "02-27", Some(2.0), Some("02-27 17:30")),
    ];
    let (_root, view) = world(declaration("custom", Availability::Instant), rows);
    let text = PROGRAM.replace("f.catch_t", "rolling_max(f._age, 2)");
    // From 02-27: a window of two days needs the day before.
    let outs = run_with(
        &view,
        &strategy(&text),
        day("2026-02-27"),
        day("2026-03-12"),
        Targets::Instruments(vec!["JP_7203".to_owned()]),
    )
    .unwrap();
    // The ages are 0, 0, 3, 4, 5, ... so the largest of a window of two days is the later day's
    // age from 03-02 on.
    assert_values(
        &outs[0],
        &[
            Ok(0.0),
            Ok(3.0),
            Ok(4.0),
            Ok(5.0),
            Ok(6.0),
            Ok(7.0),
            Ok(10.0),
            Ok(11.0),
            Ok(12.0),
            Ok(13.0),
        ],
    );
}

/// A provider name may carry `-` (the manifest and the declaration accept it), but the relation
/// word of `import alt` is letters, digits, `_` and `.` only: a series of such a provider is read
/// by QQL and cannot be written in a Strategy. The guide tells a provider author to use `_`
/// (docs/provider-guide); if the notation ever takes a `-`, this test and the guide change together.
#[test]
fn a_hyphen_in_the_provider_name_cannot_be_written_in_import_alt() {
    let source = |relation: &str| {
        format!(
            "import primary jquants.equity.daily as c\nimport alt {relation} key XA-PORT max_age none as f\nif(c.close > 0, f.catch_t, 0)"
        )
    };
    assert!(Program::compile(&source("my_daily.mydaily.close.v1"), Mode::Strategy, &[]).is_ok());
    let refused = Program::compile(&source("my-daily.mydaily.close.v1"), Mode::Strategy, &[])
        .expect_err("a `-` in the relation is not an import");
    assert_eq!(refused[0].code, "DSL_MALFORMED_IMPORT");
}
