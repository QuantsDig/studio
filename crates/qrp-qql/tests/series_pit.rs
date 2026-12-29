//! What a declared relation shows at an instant (data.md §4.23): the rows readable by then,
//! and of each period the one that became readable last. Rows told again, corrected, told
//! late, told for the past and held are received in made-up orders, and the view at every
//! instant is compared with the rule applied to everything that was received. A row left
//! out because it "says the same" must never change what an instant shows.
//!
//! Synthetic values only.

use std::collections::BTreeMap;

use qrp_data::{
    Availability, DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind, View,
};
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000_000;
const DAY: i64 = 24 * HOUR;
/// The receipts start here (2024-01-01 UTC) and come every seven hours.
const START: i64 = 19_723 * DAY;
const ENTITIES: [&str; 2] = ["A", "B"];
/// With the past too, the first receipts are the past's (until the source's history has
/// been read to its end) and the ordinary ones follow, as a dataset is taken in.
const PAST: u64 = 12;

fn declaration() -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "told.again.d1".to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "level".to_owned(),
            kind: FieldKind::Decimal,
            unit: None,
        }],
        availability: Availability::Instant,
        sealed: false,
    }
}

/// Small steps of a fixed sequence (no dependency on a generator crate).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// From when a row may be read (provider_data.rs, data.md §4.23): an ordinary receipt is
/// read from the later of the publication and the receipt; a receipt of the past from the
/// publication the source states, and without one the row is held.
fn usable_from(ordinary: bool, published_at: Option<i64>, fetched_at: i64) -> Option<i64> {
    if ordinary {
        Some(published_at.map_or(fetched_at, |published| published.max(fetched_at)))
    } else {
        published_at
    }
}

/// The receipts of one made-up source, in the order they came: few periods and few levels,
/// so that a level is often told again, with publications before, after and without a time.
///
/// The past is not read again after the ordinary receipts began: a row of the past that
/// lands between a stored row and a later receipt which told the same again (and so was
/// not added) would hide that later receipt (data.md §4.23, the stated limit of "rows that
/// say the same are not added").
fn receipts(seed: u64, past_too: bool) -> Vec<Vec<DeclaredRow>> {
    let mut dice = Dice(seed);
    (0..40u64)
        .map(|n| {
            let batch = n + 1;
            let fetched_at = START + n as i64 * 7 * HOUR;
            let ordinary = !past_too || n >= PAST;
            (0..1 + dice.roll(4))
                .map(|_| {
                    let published_at = match dice.roll(10) {
                        0 | 1 => None,
                        // Dated ahead of the receipt.
                        2 | 3 => Some(fetched_at + (1 + dice.roll(30) as i64) * HOUR),
                        // Long before it.
                        4 => Some(fetched_at - (1 + dice.roll(20) as i64) * DAY),
                        _ => Some(fetched_at - (1 + dice.roll(30) as i64) * HOUR),
                    };
                    DeclaredRow {
                        entity: ENTITIES[dice.roll(2) as usize].to_owned(),
                        period: 19_700 + dice.roll(4) as i64,
                        period_end: None,
                        published_at,
                        fetched_at,
                        batch,
                        usable_from: usable_from(ordinary, published_at, fetched_at),
                        fields: vec![Some(FieldValue::Decimal(1.0 + dice.roll(3) as f64))],
                    }
                })
                .collect()
        })
        .collect()
}

fn level(row: &DeclaredRow) -> f64 {
    match row.fields[0] {
        Some(FieldValue::Decimal(level)) => level,
        _ => unreachable!("every made-up row states a level"),
    }
}

/// The rule itself over everything received: of each period, the level of the row that
/// became readable last by `at` (of two readable from the same instant, the later receipt).
fn by_the_rule(received: &[DeclaredRow], entity: &str, at: i64) -> BTreeMap<i64, f64> {
    let mut latest: BTreeMap<i64, (i64, usize, f64)> = BTreeMap::new();
    for (order, row) in received.iter().enumerate() {
        let Some(usable) = row.usable_from.filter(|usable| *usable <= at) else {
            continue;
        };
        if row.entity != entity {
            continue;
        }
        let told = (usable, order, level(row));
        let kept = latest.entry(row.period).or_insert(told);
        if (told.0, told.1) >= (kept.0, kept.1) {
            *kept = told;
        }
    }
    latest
        .into_iter()
        .map(|(period, (_, _, level))| (period, level))
        .collect()
}

fn instant_text(at: i64) -> String {
    let (day, rest) = (at.div_euclid(DAY), at.rem_euclid(DAY));
    format!("{}T{:02}:00:00Z", qrp_data::Date(day as i32), rest / HOUR)
}

/// What the stored relation shows of `entity` at `at`, through the query a person asks.
fn shown(view: &View, entity: &str, at: i64) -> BTreeMap<i64, f64> {
    let query = json!({"kind": "series_rows", "relation": declaration().relation(),
        "entity": entity, "as_of": instant_text(at), "limit": 5000});
    let answer = qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row: &Value| {
            let day = qrp_data::Date::parse(row["period"].as_str().unwrap()).unwrap();
            (i64::from(day.0), row["values"]["level"].as_f64().unwrap())
        })
        .collect()
}

/// A Data Plane that took in `groups`, one publication for each.
fn stored(groups: &[Vec<DeclaredRow>]) -> (tempfile::TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    for rows in groups {
        let mut ingest = plane.ingest().unwrap();
        ingest.add_declared(&declaration(), rows.clone()).unwrap();
        ingest.publish().unwrap();
    }
    let view = plane.open_view().unwrap();
    (root, view)
}

/// Every instant something was received or became readable, and the hour before each.
fn instants(received: &[DeclaredRow]) -> Vec<i64> {
    let mut all: Vec<i64> = received
        .iter()
        .flat_map(|row| [Some(row.fetched_at), row.usable_from])
        .flatten()
        .flat_map(|at| [at - HOUR, at])
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

#[test]
fn an_instant_shows_what_the_rule_gives_of_everything_received_however_it_arrived() {
    for seed in 1..=40u64 {
        for past_too in [false, true] {
            let groups = receipts(seed, past_too);
            let received: Vec<DeclaredRow> = groups.concat();
            // Receipt by receipt, as the days pass; and everything handed over at once.
            let (_kept, daily) = stored(&groups);
            let (_kept_too, at_once) = stored(std::slice::from_ref(&received));
            for at in instants(&received) {
                for entity in ENTITIES {
                    let rule = by_the_rule(&received, entity, at);
                    let said = format!(
                        "seed {seed}, past {past_too}, {entity} at {}",
                        instant_text(at)
                    );
                    assert_eq!(shown(&daily, entity, at), rule, "{said}");
                    assert_eq!(shown(&at_once, entity, at), rule, "{said}, at once");
                }
            }
        }
    }
}

/// What was shown at an instant stays what is shown of that instant, whatever is received
/// afterwards in the ordinary way: a correction is read from when it was here, and a row
/// is never read before it was received.
#[test]
fn what_an_instant_showed_is_not_changed_by_what_is_received_after_it() {
    for seed in 1..=40u64 {
        let groups = receipts(seed, false);
        let received: Vec<DeclaredRow> = groups.concat();
        let (_kept, whole) = stored(&groups);
        // The rule never reads an ordinary row before its receipt.
        for row in &received {
            assert!(
                row.usable_from
                    .is_some_and(|usable| usable >= row.fetched_at)
            );
        }
        for cut in [5, 13, 27] {
            let (_kept_then, then) = stored(&groups[..cut]);
            let last = groups[cut - 1][0].fetched_at;
            for at in instants(&received).into_iter().filter(|at| *at <= last) {
                for entity in ENTITIES {
                    assert_eq!(
                        shown(&whole, entity, at),
                        shown(&then, entity, at),
                        "seed {seed}, {entity} at {} after {cut} receipts",
                        instant_text(at)
                    );
                }
            }
        }
    }
}

/// A preliminary level and its correction: between the two the preliminary one is shown,
/// and it is still what that time shows after the correction is here. A row of the past
/// without a time of publication is shown at no instant, and the same level told in the
/// ordinary way afterwards is read from its receipt.
#[test]
fn a_correction_and_a_held_row_are_read_from_their_own_times() {
    let row =
        |period: i64, published: Option<i64>, fetched: i64, ordinary: bool, level: f64, batch| {
            DeclaredRow {
                entity: "A".to_owned(),
                period,
                period_end: None,
                published_at: published,
                fetched_at: fetched,
                batch,
                usable_from: usable_from(ordinary, published, fetched),
                fields: vec![Some(FieldValue::Decimal(level))],
            }
        };
    let day = |n: i64| START + n * DAY;
    let groups = vec![
        // Held: the past, with no publication stated.
        vec![row(19_701, None, day(0), false, 7.0, 1)],
        // The preliminary level, then its correction two days later.
        vec![row(19_700, Some(day(1) - HOUR), day(1), true, 1.0, 2)],
        vec![row(19_700, Some(day(3) - HOUR), day(3), true, 2.0, 3)],
        // The held level told again in the ordinary way.
        vec![row(19_701, None, day(4), true, 7.0, 4)],
    ];
    let (_kept, view) = stored(&groups);
    let at = |n: i64| shown(&view, "A", day(n));
    assert_eq!(at(0), BTreeMap::new());
    assert_eq!(at(1), BTreeMap::from([(19_700, 1.0)]));
    assert_eq!(at(2), BTreeMap::from([(19_700, 1.0)]));
    assert_eq!(at(3), BTreeMap::from([(19_700, 2.0)]));
    assert_eq!(at(4), BTreeMap::from([(19_700, 2.0), (19_701, 7.0)]));
}
