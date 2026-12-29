//! What a computation read of the series providers declared (`import alt`, docs/spec/dsl.md §3),
//! for the record of the computation: a QQL result and its history line carry it as
//! `data_series` (旧番号 1502 G5), and a journal line of an operation or a Trading carries it too
//! (旧番号 1820), so that a value that was rewritten later can be told from the one the computation
//! was made with. One entry per series the declarations read.
//!
//! The view number of a run does not give the data back (a view that nothing reads is
//! collected), so each entry says what the relation held in that view: how many rows, the
//! latest time one was received and its receipt number, and a fingerprint of the files that
//! hold them (written once, never changed; a relation is only added to). The limit on the age
//! of the row the line allows (`max_age`) is there, with how many days of the sessions up to the
//! last price (instrument-days for a series read for each instrument) it left without a value
//! (`stale_days`; none with no limit), so that a series that was late or stopped is not read as
//! one that was kept up. A series read by `by jp_code` also says how its entities were taken
//! for instruments, so that none is left out without a word. Nothing is stored for it: it is
//! read from the view the computation used, and declarations that read no such series have no
//! `data_series` (their record is as it was).

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use qrp_data::{Date, View};

use crate::AltSource;

/// The `data_series` of a computation over `view` of the Strategies whose declarations (or any
/// text that holds `import alt` lines: a query's strings) are `texts`; `None` when they read no
/// series a provider declared. A series read twice is one entry.
pub fn data_series_of(view: &View, texts: &[&str]) -> Option<Value> {
    let mut reads: Vec<AltSource> = Vec::new();
    for text in texts {
        for read in crate::alt_imports(text) {
            if !reads.contains(&read) {
                reads.push(read);
            }
        }
    }
    (!reads.is_empty()).then(|| Value::Array(reads.iter().map(|read| entry(view, read)).collect()))
}

/// `YYYY-MM-DDTHH:MM:SSZ` of seconds since the epoch.
fn utc_timestamp(secs: i64) -> String {
    let day = Date(secs.div_euclid(86_400) as i32);
    let rest = secs.rem_euclid(86_400);
    format!(
        "{day}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

fn entry(view: &View, read: &AltSource) -> Value {
    let how = if read.by_jp_code {
        json!({"by": "jp_code"})
    } else {
        json!({"key": read.entity()})
    };
    let mut entry = json!({"relation": read.relation, "read": how, "max_age": read.max_age.text()});
    let Some(declared) = view.declared(&read.relation) else {
        entry["held"] = json!(false);
        return entry;
    };
    let receipt = declared.receipt();
    let mut hash = Sha256::new();
    for (file, rows) in &receipt.files {
        hash.update(format!("{file}\t{rows}\n"));
    }
    entry["held"] = json!(true);
    entry["rows"] = json!(receipt.rows);
    entry["last_fetched_at"] = json!(
        receipt
            .last_fetched_at
            .map(|micros| utc_timestamp(micros.div_euclid(1_000_000)))
    );
    entry["last_batch"] = json!(receipt.last_batch);
    entry["files"] = json!(receipt.files.len());
    entry["fingerprint"] = json!(format!("{:x}", hash.finalize()));
    // What the rows say of their times, counted from the columns they have (nothing is stored
    // for it, and no value a run reads depends on it): the rows a decision may read before this
    // machine received them (the past, read from its publication: data.md 4.23), the rows that
    // state a publication time (the provider's own statement), and the days of this run that
    // read a row received after the day's decision.
    let (mut early, mut stated) = (0u64, 0u64);
    for chunk in declared.all() {
        for i in 0..chunk.len() {
            early += u64::from(
                chunk
                    .usable_from(i)
                    .is_some_and(|from| from < chunk.fetched_at(i)),
            );
            stated += u64::from(chunk.published_at(i).is_some());
        }
    }
    entry["rows_readable_before_received"] = json!(early);
    entry["rows_with_published_at"] = json!(stated);
    if let Some(days) = crate::alt_late_days(view, read) {
        entry["days_read_from_rows_received_later"] = json!(days);
    }
    // The days the limit on the age of the row left without a value (`MISSING_FRESH_ROW`); none of the
    // days of a series with no limit.
    if let Some(days) = crate::alt_stale_days(view, read) {
        entry["stale_days"] = json!(days);
    }
    if read.by_jp_code
        && let Some(keys) = crate::alt_keys(view, &read.relation)
    {
        entry["keys"] = json!({
            "entities": keys.entities,
            "unmappable": keys.unmappable,
            "ambiguous": keys.ambiguous,
            "mapped": keys.mapped,
        });
    }
    entry
}
