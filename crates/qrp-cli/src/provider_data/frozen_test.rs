//! The made-up daily catch of 旧番号 1502 (`examples/provider-series`) as it was frozen on 2026-12-26
//! (`crates/qrp-provider/tests/frozen/2026-12-26/series`, the files and their sha256 are fixed by
//! `qrp-provider/tests/frozen_providers.rs`), taken in through the host the way `story_test.rs` takes
//! the live example in, and the rows that come to be stored, with every time they carry, written out
//! and fixed by a digest.
//!
//! What this keeps still is what the author of such a provider relies on without writing a line of it:
//! the values, the time each was published, the time it was received (`fetched_at`), the time from
//! which it may be read (`usable_from`) and the number of the intake (`batch`). If a change of the
//! host, of the collector between the host and a provider, or of the format of what is stored makes
//! one of them different for the same provider and the same intakes, this fails, and the change
//! has to say so on purpose (a change of a default is a change a provider's author did not ask for).
//! The expected lines are those of the table of the story (
//! `story.json` of the frozen folder, the last column of each row), written by hand, not worked
//! out from the code. The digest is of those lines. Synthetic values only.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::DataPlane;
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Progress;
use super::story_test::{ENTITY, instant_text, intake_with, jst};
use crate::python_tools;

/// The frozen provider, its declaration cut down to `max` (what a person changes), started with
/// `now` as the time of its source.
fn start(max: &'static str) -> impl Fn(i64) -> Session {
    move |now| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../qrp-provider/tests/frozen/2026-12-26/series");
        let mut text: Value =
            serde_json::from_slice(&std::fs::read(dir.join("provider.json")).unwrap()).unwrap();
        text["protocol"]["max"] = json!(max);
        text["command"] = json!(python_tools::command_with_env(
            &[("STORY_NOW", &instant_text(now))],
            &[dir.join("provider.py").to_str().unwrap()]
        ));
        let manifest = Manifest::parse(text.to_string().as_bytes(), &dir)
            .unwrap()
            .manifest;
        Session::open(
            &manifest,
            &BTreeMap::new(),
            &Options {
                stage: 1,
                ..Options::default()
            },
        )
        .map_err(|failure| failure.error)
        .unwrap()
    }
}

/// What the relation shows at `as_of`, one line a row:
/// `batch period value published_at fetched_at usable_from`.
fn lines(plane: &DataPlane, as_of: &str) -> Vec<String> {
    let view = plane.open_view().unwrap();
    let query = json!({"kind": "series_rows", "relation": "story.catch.d1.v1",
        "entity": ENTITY, "as_of": as_of, "limit": 5000});
    let answer = qrp_qql::series::run(&view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let text = |key: &str| row[key].as_str().unwrap().to_owned();
            format!(
                "{} {} {} {} {} {}",
                row["batch"],
                text("period"),
                row["values"]["catch_t"],
                text("published_at"),
                text("fetched_at"),
                text("usable_from")
            )
        })
        .collect()
}

fn digest(lines: &[String]) -> String {
    let text = lines.join("\n") + "\n";
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The first intake reaches the end of what the source has said (03-02 09:00 JST); the next
/// ones are one a day at 17:30 JST up to 03-10, as `story_test` has them.
fn taken(max: &'static str) -> (tempfile::TempDir, DataPlane) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    let opener = start(max);
    intake_with(&opener, &plane, &mut progress, jst("03-02 09:00"));
    for date in [
        "03-02", "03-03", "03-04", "03-05", "03-06", "03-07", "03-08", "03-09", "03-10",
    ] {
        intake_with(
            &opener,
            &plane,
            &mut progress,
            jst(&format!("{date} 17:30")),
        );
    }
    (root, plane)
}

/// 03-05 18:00 JST (= 09:00 UTC): r3 100 is corrected to 108 by r5, 03-05 is 65 (r7 after r6), 03-04
/// is not yet received (r8 comes on 03-06) and the row of the past with no publication (r2) is not
/// shown. The last column of each row of the table, as UTC.
const AT_THE_FIFTH: [&str; 4] = [
    "1 2026-02-27 80.0 2026-02-27T08:00:00Z 2026-03-02T00:00:00Z 2026-02-27T08:00:00Z",
    "4 2026-03-02 108.0 2026-03-05T07:00:00Z 2026-03-05T08:30:00Z 2026-03-05T08:30:00Z",
    "3 2026-03-03 120.0 2026-03-04T01:00:00Z 2026-03-04T08:30:00Z 2026-03-04T08:30:00Z",
    "4 2026-03-05 65.0 2026-03-05T08:00:00Z 2026-03-05T08:30:00Z 2026-03-05T08:30:00Z",
];

/// After the whole story (03-10 17:30 JST, then any later time): the latest statement of each day.
/// r8 (03-04) is received on 03-06 and states a publication two days before, so its
/// `usable_from` is the receipt, not the publication; r10 corrects 03-05 to 110 on 03-10.
const AT_THE_END: [&str; 5] = [
    "1 2026-02-27 80.0 2026-02-27T08:00:00Z 2026-03-02T00:00:00Z 2026-02-27T08:00:00Z",
    "4 2026-03-02 108.0 2026-03-05T07:00:00Z 2026-03-05T08:30:00Z 2026-03-05T08:30:00Z",
    "3 2026-03-03 120.0 2026-03-04T01:00:00Z 2026-03-04T08:30:00Z 2026-03-04T08:30:00Z",
    "5 2026-03-04 95.0 2026-03-06T00:00:00Z 2026-03-06T08:30:00Z 2026-03-06T08:30:00Z",
    "6 2026-03-05 110.0 2026-03-10T07:00:00Z 2026-03-10T08:30:00Z 2026-03-10T08:30:00Z",
];

/// The digest of the lines above, joined by newlines (one at the end). Change it only with the
/// lines, on purpose.
const DIGEST_AT_THE_FIFTH: &str =
    "fccb6c37577729a46da6d59712b77b71391893e0fb447ce2dbd1006df3c544f2";
const DIGEST_AT_THE_END: &str = "43ad2669db9395dd464e3416428d9bbf05877d49527996061d0181d8e6db76fe";

#[test]
fn the_frozen_series_provider_leaves_the_same_values_and_times_whatever_range_it_declares() {
    for max in ["0.1", "0.2"] {
        let (_root, plane) = taken(max);
        let fifth = lines(&plane, "2026-03-05T09:00:00Z");
        let end = lines(&plane, "2026-12-31T00:00:00Z");
        assert_eq!(
            fifth, AT_THE_FIFTH,
            "at 03-05 18:00 JST, declared up to {max}"
        );
        assert_eq!(end, AT_THE_END, "at the end, declared up to {max}");
        assert_eq!(digest(&fifth), DIGEST_AT_THE_FIFTH, "{max}");
        assert_eq!(digest(&end), DIGEST_AT_THE_END, "{max}");
    }
}
