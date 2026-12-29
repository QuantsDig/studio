//! The made-up EDINET of `examples/provider-edinet` (large-holding reports, a stub server on 127.0.0.1)
//! taken in through the host (`data.read`, `fetch`, the declared relations read back by the query a
//! person asks, `series_rows`), over the days of a story. What is checked is what each instant shows:
//!
//! - a row of a day the provider saw only afterwards is not shown at any instant (it carries no
//!   publication time; the first intake is the past, and such a row is held, data.md §4.23),
//! - a row seen on its own day is shown from its publication (the past) or from its receipt (ordinary),
//! - the day-by-day coverage relation tells a day that had nothing from a day whose rows were all
//!   emptied (expired or withdrawn), which the company rows cannot (both have no row),
//! - the key given to the provider is not in anything the host shows of the intake.
//!
//! Synthetic values only; nothing here reaches the real EDINET. The stub server answers the two paths
//! the provider asks (`/api/v2/documents.json`, `/api/v2/documents/{id}`).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

use qrp_data::{DataPlane, View};
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::story_test::{Counts, instant_text, jst};
use super::{Progress, Request, fetch, resolve};
use crate::python_tools;

const PROVIDER: &str = "edinet";
const KEY: &str = "SYNTHKEY-0123456789abcdef";
const FILINGS: &str = "filings_index.d1";
const COVERAGE: &str = "list_coverage.d1";
const ARCHIVE: &str = "archive_raw.d1";

type Lists = Arc<Mutex<BTreeMap<String, Vec<Value>>>>;

fn item(doc: &str, kind: &str, subject: &str, submitted: &str, parent: Option<&str>) -> Value {
    json!({"docID": doc, "docTypeCode": kind, "subjectEdinetCode": subject, "issuerEdinetCode": subject,
        "submitDateTime": format!("2026-{submitted}"), "parentDocID": parent,
        "withdrawalStatus": "0", "filerName": "synthetic filer", "xbrlFlag": "1"})
}

/// A row emptied by the daily update (an expired or withdrawn document).
fn emptied(doc: &str) -> Value {
    json!({"docID": doc, "docTypeCode": null, "subjectEdinetCode": null, "submitDateTime": null,
        "withdrawalStatus": "0", "parentDocID": null})
}

/// The stub EDINET: the list of each day is read from `lists` at each request.
fn serve(lists: Lists) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let lists = Arc::clone(&lists);
            std::thread::spawn(move || answer(stream, &lists));
        }
    });
    port
}

fn answer(mut stream: TcpStream, lists: &Lists) {
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    let target = text.split_whitespace().nth(1).unwrap_or("").to_owned();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query: BTreeMap<&str, &str> = query.split('&').filter_map(|p| p.split_once('=')).collect();
    let (kind, body) = if query.get("Subscription-Key") != Some(&KEY) {
        (
            "application/json",
            json!({"statusCode": 401, "message": "denied"})
                .to_string()
                .into_bytes(),
        )
    } else if path == "/api/v2/documents.json" {
        let results = lists
            .lock()
            .unwrap()
            .get(*query.get("date").unwrap_or(&""))
            .cloned()
            .unwrap_or_default();
        (
            "application/json",
            json!({"metadata": {"status": "200", "message": "OK"}, "results": results})
                .to_string()
                .into_bytes(),
        )
    } else if let Some(doc) = path.strip_prefix("/api/v2/documents/") {
        (
            "application/octet-stream",
            format!("PK-synthetic-{doc}").into_bytes(),
        )
    } else {
        ("text/plain", Vec::new())
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

/// The provider, started with `now` as its clock, and the key saved as a secret.
fn open(port: u16, raw: &Path, now: i64) -> Session {
    let provider =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-edinet/provider.py");
    let url = format!("http://127.0.0.1:{port}");
    let vars = [
        ("EDINET_BASE_URL", url.as_str()),
        ("EDINET_RAW_DIR", raw.to_str().unwrap()),
        ("EDINET_TEST_NOW", &instant_text(now)),
        ("EDINET_TEST_HISTORY_FROM", "2026-03-02"),
        ("EDINET_TEST_GAP_S", "0"),
        ("EDINET_TEST_WAITS", "0,0,0"),
    ];
    let text = json!({"name": PROVIDER, "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.2"},
        "params": [{"name": "subscription_key", "kind": "secret", "label": "key"}],
        "command": python_tools::command_with_env(&vars, &[provider.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    let values = BTreeMap::from([("subscription_key".to_owned(), KEY.to_owned())]);
    Session::open(
        &manifest,
        &values,
        &Options {
            stage: 1,
            ..Options::default()
        },
    )
    .map_err(|failure| failure.error)
    .unwrap()
}

fn resolved(session: &Session, dataset: &str) -> super::Resolved {
    let request = json!({"id": dataset});
    resolve(
        PROVIDER,
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap()
}

struct Story {
    lists: Lists,
    port: u16,
    raw: tempfile::TempDir,
    plane_root: tempfile::TempDir,
    progress: BTreeMap<&'static str, Progress>,
    /// Everything the host answered about the intakes (the key must not be in it).
    told: Vec<String>,
}

impl Story {
    fn new() -> Story {
        let lists: Lists = Arc::default();
        let port = serve(Arc::clone(&lists));
        Story {
            lists,
            port,
            raw: tempfile::tempdir().unwrap(),
            plane_root: tempfile::tempdir().unwrap(),
            progress: BTreeMap::new(),
            told: Vec::new(),
        }
    }

    fn plane(&self) -> DataPlane {
        DataPlane::new(self.plane_root.path())
    }

    fn set(&self, day: &str, rows: Vec<Value>) {
        self.lists
            .lock()
            .unwrap()
            .insert(format!("2026-{day}"), rows);
    }

    /// One intake at `at` of both datasets.
    fn intake(&mut self, at: i64) -> BTreeMap<&'static str, Counts> {
        let session = open(self.port, self.raw.path(), at);
        let mut counts = BTreeMap::new();
        for dataset in [FILINGS, COVERAGE] {
            let resolved = resolved(&session, dataset);
            let plane = self.plane();
            let mut progress = self.progress.remove(dataset).unwrap_or_default();
            let mut taken = Counts::default();
            loop {
                let batch = fetch(&session, &plane, &resolved, &progress, at)
                    .ok()
                    .unwrap();
                self.told.push(batch.answer.to_string());
                let count = |key: &str| batch.answer[key].as_u64().unwrap();
                taken.rows += count("rows");
                taken.same += count("same");
                taken.held += count("held");
                progress = batch.progress.unwrap();
                if batch.answer["done"] == json!(true) {
                    break;
                }
            }
            self.progress.insert(dataset, progress);
            counts.insert(dataset, taken);
        }
        counts
    }

    fn relation(&self, dataset: &str) -> String {
        resolved(
            &open(self.port, self.raw.path(), jst("03-03 18:00")),
            dataset,
        )
        .declaration
        .relation()
    }

    /// What the relation shows of `entity` at `at`: period to the counts of that period.
    fn shown(
        &self,
        view: &View,
        dataset: &str,
        entity: &str,
        at: i64,
    ) -> BTreeMap<String, BTreeMap<String, i64>> {
        let query = json!({"kind": "series_rows", "relation": self.relation(dataset),
            "entity": entity, "as_of": instant_text(at), "limit": 5000});
        let answer =
            qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let values = row["values"].as_object().unwrap();
                let numbers = values
                    .iter()
                    .filter_map(|(k, v)| {
                        v.as_i64()
                            .or_else(|| v.as_f64().map(|f| f as i64))
                            .map(|n| (k.clone(), n))
                    })
                    .collect();
                (row["period"].as_str().unwrap().to_owned(), numbers)
            })
            .collect()
    }
}

fn periods(shown: &BTreeMap<String, BTreeMap<String, i64>>) -> Vec<&str> {
    shown.keys().map(String::as_str).collect()
}

#[test]
fn what_the_provider_saw_only_afterwards_is_shown_at_no_instant_and_a_coverage_row_tells_the_days()
{
    let mut story = Story::new();
    // The days before the first intake: seen only afterwards (03-02) and seen on the day (03-03).
    story.set(
        "03-02",
        vec![
            item("S0000001", "350", "E00001", "03-02 10:00", None),
            item("S0000002", "350", "E00002", "03-02 14:00", None),
        ],
    );
    story.set(
        "03-03",
        vec![item("S0000003", "350", "E00001", "03-03 09:30", None)],
    );

    // 1. The first intake reaches the end of what the source has: the past (its rows are read from
    //    their publication, and a row with none is held).
    let first = story.intake(jst("03-03 18:00"));
    assert_eq!(first[FILINGS].rows, 3);
    assert_eq!(
        first[FILINGS].held, 2,
        "the rows of the day seen afterwards carry no publication"
    );
    assert_eq!(first[COVERAGE].rows, 2);
    assert_eq!(
        first[COVERAGE].held, 0,
        "a coverage row is stamped with when the list was seen"
    );

    // 2. Ordinary intakes. 03-04: a report and a correction, both seen on the day. 03-05: the day's
    //    list holds only emptied rows (expired or withdrawn). 03-06 (the day of the intake) is empty.
    story.set(
        "03-04",
        vec![
            item("S0000004", "350", "E00001", "03-04 11:00", None),
            item("S0000005", "360", "E00002", "03-04 16:00", Some("S0000002")),
        ],
    );
    let second = story.intake(jst("03-04 18:00"));
    assert_eq!((second[FILINGS].rows, second[FILINGS].held), (2, 0));
    story.set("03-05", vec![emptied("S9000001"), emptied("S9000002")]);
    story.set("03-06", vec![]);
    let third = story.intake(jst("03-06 09:00"));
    assert_eq!(
        third[FILINGS].rows, 0,
        "no company row for a day of emptied rows or of nothing"
    );
    assert_eq!(third[COVERAGE].rows, 2, "03-05 and 03-06 are new");
    assert_eq!(
        third[COVERAGE].same, 1,
        "03-04 is read again (the next intake starts from the day before the last) and says the same"
    );

    let plane = story.plane();
    let view = plane.open_view().unwrap();
    let filings = |entity: &str, at: &str| story.shown(&view, FILINGS, entity, jst(at));
    let coverage = |at: &str| story.shown(&view, COVERAGE, "*", jst(at));

    // The rows of 03-02 (seen on 03-03 18:00) are shown at no instant, then or later.
    for at in [
        "03-02 23:00",
        "03-03 12:00",
        "03-03 18:30",
        "03-04 12:00",
        "03-05 12:00",
        "03-10 12:00",
    ] {
        assert!(
            !periods(&filings("E00001", at)).contains(&"2026-03-02"),
            "E00001 at {at}"
        );
        assert!(
            !periods(&filings("E00002", at)).contains(&"2026-03-02"),
            "E00002 at {at}"
        );
    }
    // Seen on its own day: 03-03 is read from its publication (the past), 03-04 from its receipt.
    assert!(periods(&filings("E00001", "03-04 00:30")).contains(&"2026-03-03"));
    assert!(
        !periods(&filings("E00001", "03-04 12:00")).contains(&"2026-03-04"),
        "published 11:00, received 18:00"
    );
    assert!(periods(&filings("E00001", "03-06 12:00")).contains(&"2026-03-04"));
    assert_eq!(
        filings("E00002", "03-06 12:00")
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["2026-03-04".to_owned()]
    );

    // The coverage tells the days even where there is no company row, from when the list was seen.
    assert!(
        coverage("03-03 12:00").is_empty(),
        "before the first intake nothing of the lists is shown"
    );
    let later = coverage("03-10 12:00");
    let counts = |day: &str| {
        let row = &later[day];
        (row["n_items"], row["n_targets"], row["n_unreadable"])
    };
    assert_eq!(counts("2026-03-02"), (2, 2, 0));
    assert_eq!(counts("2026-03-04"), (2, 2, 0));
    assert_eq!(
        counts("2026-03-05"),
        (2, 0, 2),
        "a day whose rows were all emptied: no company row, but not 'nothing'"
    );
    assert_eq!(counts("2026-03-06"), (0, 0, 0), "a day with nothing");

    // The key is not in anything the host said of the intakes, nor in the provider's own records.
    for told in &story.told {
        assert!(!told.contains(KEY));
    }
    for name in ["index.jsonl", "attempts.jsonl"] {
        let text = std::fs::read_to_string(story.raw.path().join(name)).unwrap();
        assert!(
            !text.is_empty() && !text.contains(KEY) && !text.contains("127.0.0.1"),
            "{name}"
        );
    }
}

/// The third dataset, `archive_raw.d1`, only keeps the raw files (stage 0): read through the host by
/// hand (a period given) it saves no progress, publishes nothing to the Data Plane, and so leaves what
/// the two series datasets will do afterwards as it was (the first intake is still the past).
#[test]
fn the_raw_archive_dataset_keeps_files_and_changes_nothing_of_the_series_or_the_progress() {
    let mut story = Story::new();
    story.set(
        "03-02",
        vec![
            item("S0000001", "350", "E00001", "03-02 10:00", None),
            item("S0000002", "350", "E00002", "03-02 14:00", None),
        ],
    );
    story.set(
        "03-03",
        vec![item("S0000003", "350", "E00001", "03-03 09:30", None)],
    );
    let at = jst("03-03 18:00");
    let session = open(story.port, story.raw.path(), at);
    let request = json!({"id": ARCHIVE, "period_from": "2026-03-02", "period_to": "2026-03-04"});
    let resolved = resolve(
        PROVIDER,
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
    assert!(
        resolved.by_hand(),
        "a period given by hand: the saved progress does not move"
    );
    let plane = story.plane();
    let mut cursor = None;
    let mut batches = 0;
    loop {
        let progress = Progress {
            cursor: cursor.clone(),
            ..Progress::default()
        };
        let batch = fetch(&session, &plane, &resolved, &progress, at)
            .ok()
            .unwrap();
        story.told.push(batch.answer.to_string());
        batches += 1;
        assert!(batch.progress.is_none(), "nothing is saved as progress");
        assert_eq!(batch.answer["rows"], json!(0));
        match batch.answer["next_cursor"].as_str() {
            Some(next) if batches < 20 => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    // The raw files are kept: the lists of the two days and the three documents.
    let docs = std::fs::read_dir(story.raw.path().join("docs"))
        .unwrap()
        .count();
    let lists = std::fs::read_dir(story.raw.path().join("lists"))
        .unwrap()
        .count();
    assert_eq!((docs, lists), (3, 2));
    // Nothing is in the Data Plane: no relation of the archive, none of the two series.
    if let Ok(view) = plane.open_view() {
        for dataset in [ARCHIVE, FILINGS, COVERAGE] {
            let relation = story.relation(dataset);
            assert!(
                view.declared(&relation)
                    .is_none_or(|stored| stored.rows() == 0),
                "{dataset} has rows after the archive"
            );
        }
    }
    // The series intake that follows is still the first one (the past): the archive did not move it.
    let first = story.intake(at);
    assert_eq!(first[FILINGS].rows, 3);
    assert_eq!(first[FILINGS].held, 2);
    assert_eq!(first[COVERAGE].rows, 2);
    // The key is in nothing the host said, nor in the provider's records (the archive state included).
    for told in &story.told {
        assert!(!told.contains(KEY));
    }
    for name in ["index.jsonl", "attempts.jsonl", "archive-state.json"] {
        let text = std::fs::read_to_string(story.raw.path().join(name)).unwrap();
        assert!(!text.contains(KEY) && !text.contains("127.0.0.1"), "{name}");
    }
}
