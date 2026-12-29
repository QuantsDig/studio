//! Times a relation a provider declared (docs/spec/data.md §4.23) on synthetic rows: a
//! backfill, one day's batch, and a read of every entity's rows in the order they became
//! readable. `cargo run --release -p qrp-data --example declared_bench -- [entities] [days]
//! [sealed]`; with `sealed`, the files are written sealed with a key kept in a temporary
//! directory. The values are made up here; nothing is read from a data root in use.

use std::sync::Arc;
use std::time::Instant;

use qrp_data::sealed::{FileKeys, install};
use qrp_data::{
    DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};

const DAY_MICROS: i64 = 86_400_000_000;
const FIRST_DAY: i64 = 19_000;

fn rows(entities: usize, days: std::ops::Range<i64>, batch: u64) -> Vec<DeclaredRow> {
    let mut out = Vec::with_capacity(entities * days.clone().count());
    for day in days {
        for entity in 0..entities {
            let level = (entity as f64).mul_add(0.25, day as f64);
            out.push(DeclaredRow {
                entity: format!("{:04}", 1000 + entity),
                period: day,
                period_end: None,
                published_at: Some((day + 1) * DAY_MICROS + 6 * 3_600_000_000),
                fetched_at: (day + 1) * DAY_MICROS + 7 * 3_600_000_000,
                batch,
                usable_from: Some((day + 2) * DAY_MICROS),
                fields: vec![
                    Some(FieldValue::Decimal(level)),
                    Some(FieldValue::Decimal(level * 2.0)),
                    Some(FieldValue::Integer(day)),
                ],
            });
        }
    }
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let entities: usize = args
        .next()
        .map_or(4_400, |text| text.parse().expect("entities"));
    let days: i64 = args.next().map_or(250, |text| text.parse().expect("days"));
    let sealed = args.next().is_some_and(|text| text == "sealed");
    let root = tempfile::tempdir().expect("temporary directory");
    let keys = tempfile::tempdir().expect("temporary directory");
    let plane = DataPlane::new(root.path());
    if sealed {
        install(Arc::new(FileKeys::new(keys.path())));
        plane.seal(true).expect("seal");
    }
    let field = |name: &str, kind| DeclaredField {
        name: name.to_owned(),
        kind,
        unit: None,
    };
    let declaration = Declaration {
        provider: "bench".to_owned(),
        dataset: "series.d1".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
        period: PeriodKind::Date,
        fields: vec![
            field("level", FieldKind::Decimal),
            field("twice", FieldKind::Decimal),
            field("count", FieldKind::Integer),
        ],
        availability: Default::default(),
        sealed,
    };

    let publish = |label: &str, rows: Vec<DeclaredRow>| {
        let count = rows.len();
        let started = Instant::now();
        let mut ingest = plane.ingest().expect("ingest");
        let staged = ingest.add_declared(&declaration, rows).expect("stage");
        ingest.publish().expect("publish");
        println!(
            "{label}: {count} rows given, {} added, {} ms",
            staged.added,
            started.elapsed().as_millis()
        );
    };
    // A backfill arrives in pages (here 20 days of every entity), one publish each.
    let started = Instant::now();
    let mut from = FIRST_DAY;
    while from < FIRST_DAY + days {
        let to = (from + 20).min(FIRST_DAY + days);
        let mut ingest = plane.ingest().expect("ingest");
        ingest
            .add_declared(&declaration, rows(entities, from..to, 1))
            .expect("stage");
        ingest.publish().expect("publish");
        from = to;
    }
    println!(
        "backfill: {} rows in pages of 20 days, {} ms",
        entities as i64 * days,
        started.elapsed().as_millis()
    );
    publish(
        "one day",
        rows(entities, FIRST_DAY + days..FIRST_DAY + days + 1, 2),
    );
    publish(
        "the same day again",
        rows(entities, FIRST_DAY + days..FIRST_DAY + days + 1, 3),
    );

    for pass in ["first", "second"] {
        let started = Instant::now();
        let view = plane.open_view().expect("view");
        let declared = view.declared(&declaration.relation()).expect("relation");
        let (mut read, mut sum) = (0usize, 0.0f64);
        for entity in 0..entities {
            let name = format!("{:04}", 1000 + entity);
            for chunk in declared.entity(&name) {
                let level = chunk.decimals(0);
                for i in 0..chunk.len() {
                    if chunk.usable_from(i).is_some() {
                        sum += level.get(i).unwrap_or_default();
                        read += 1;
                    }
                }
            }
        }
        println!(
            "read ({pass} view): {read} rows of {entities} entities, {} ms (sum {sum:.1})",
            started.elapsed().as_millis()
        );
    }
    println!(
        "stored: {} bytes, sealed: {sealed}, peak RSS: {} MB",
        plane.stored_bytes().expect("stored bytes"),
        qrp_data::peak_rss::peak_rss_bytes().expect("peak RSS") / (1 << 20)
    );
}
