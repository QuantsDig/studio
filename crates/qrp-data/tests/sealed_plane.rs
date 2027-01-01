//! Sealed segments (docs/spec/data.md §4.14): with a key store, the relations of a paid source
//! are written encrypted, read back as the same rows, and refused on a copy of the data root
//! that has no key.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use qrp_data::sealed::{FileKeys, scoped};
use qrp_data::{
    BarColumns, DataPlane, Date, Declaration, DeclaredField, DeclaredRow, Error, FieldKind,
    FieldValue, PeriodKind, Publication, View,
};
use serde_json::{Value, json};

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

fn row(date: &str, code: &str, close: f64) -> Value {
    json!({
        "Date": date, "Code": code, "O": close, "H": close + 1.0, "L": close - 1.0, "C": close,
        "UL": "0", "LL": "0", "Vo": 1000.0, "Va": null,
        "AdjFactor": 1.0, "AdjO": null, "AdjH": null, "AdjL": null, "AdjC": null, "AdjVo": null,
    })
}

fn publish(plane: &DataPlane, rows: Vec<Value>) {
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_daily_bars(json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
}

/// Two months of two instruments, then a day received again with another value and a new day.
fn fill(plane: &DataPlane) {
    publish(
        plane,
        vec![
            row("2024-01-04", "13010", 100.0),
            row("2024-01-05", "13010", 101.0),
            row("2024-01-04", "72030", 2000.0),
            row("2024-02-01", "13010", 110.0),
        ],
    );
    publish(
        plane,
        vec![
            row("2024-01-05", "13010", 101.5),
            row("2024-02-02", "72030", 2100.0),
        ],
    );
}

fn closes(view: &View) -> Vec<(String, Date, f64, f64)> {
    let ids = ["JP_1301", "JP_7203"];
    let selection = view.daily_market(&ids, day("2024-01-01"), day("2024-12-31"));
    let mut out = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        for chunk in selection.chunks(i) {
            let bars = BarColumns::new(&chunk);
            for k in 0..chunk.len() {
                out.push((
                    (*id).to_owned(),
                    Date(bars.session_dates[k]),
                    bars.close[k],
                    bars.high[k],
                ));
            }
        }
    }
    out
}

fn files(root: &Path, relation: &str) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root.join("data-plane/files")).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&format!("-{relation}-"))
        {
            found.push(fs::read(path).unwrap());
        }
    }
    found
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn a_sealed_data_plane_reads_the_same_rows_and_a_copy_without_the_key_is_refused() {
    // The key store is the process's: one of these at a time, each from none.
    let scope = scoped(None);
    // Without a key store: plain files, as before.
    let plain_root = tempfile::tempdir().unwrap();
    let plain = DataPlane::new(plain_root.path());
    fill(&plain);
    let expected = closes(&plain.open_view().unwrap());
    assert_eq!(expected.len(), 5);
    assert!(
        files(plain_root.path(), "daily_market")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );
    assert!(!plain_root.path().join("data-plane/key-id").exists());

    // With one: the paid relations are sealed, the others are not.
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    // Asked for before the first publish: that publish writes them sealed.
    assert_eq!(plane.seal(true).unwrap(), Publication::Unchanged);
    assert!(plane.sealed());
    fill(&plane);
    assert_eq!(plane.open_view().unwrap().format(), 14);
    for relation in ["daily_market", "daily_adjustment"] {
        let sealed = files(root.path(), relation);
        assert!(!sealed.is_empty(), "{relation}");
        assert!(
            sealed.iter().all(|bytes| bytes.starts_with(b"QRPSEAL1")),
            "{relation}"
        );
    }
    let needle = 2000.0f64.to_le_bytes();
    assert!(
        files(plain_root.path(), "daily_market")
            .iter()
            .any(|bytes| bytes.windows(8).any(|w| w == needle))
    );
    assert!(
        !files(root.path(), "daily_market")
            .iter()
            .any(|bytes| bytes.windows(8).any(|w| w == needle))
    );
    let id = fs::read_to_string(root.path().join("data-plane/key-id")).unwrap();
    assert!(keys.path().join(id.trim()).exists());
    assert_eq!(fs::read_dir(keys.path()).unwrap().count(), 1);
    // The same rows, the re-received day replaced.
    assert_eq!(closes(&plane.open_view().unwrap()), expected);
    // The plain Data Plane is still read by a process with a key store.
    assert_eq!(closes(&plain.open_view().unwrap()), expected);

    // The data root copied to a machine whose key store does not hold its key.
    let elsewhere = tempfile::tempdir().unwrap();
    copy_dir(root.path(), elsewhere.path());
    assert_eq!(
        closes(&DataPlane::new(elsewhere.path()).open_view().unwrap()),
        expected,
        "a copy on the same machine reads with the same key"
    );
    let other_keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(other_keys.path())));
    assert!(matches!(
        DataPlane::new(elsewhere.path()).open_view(),
        Err(Error::KeyMissing)
    ));
    // And with a key of that name that is not the one: refused as well.
    fs::write(other_keys.path().join(id.trim()), [1u8; 32]).unwrap();
    assert!(matches!(
        DataPlane::new(elsewhere.path()).open_view(),
        Err(Error::KeyMismatch)
    ));

    // Fetched again there: the Data Plane that cannot be opened is moved aside, whole, and
    // a new one is written with a key of that machine.
    let copied = DataPlane::new(elsewhere.path());
    assert!(matches!(
        copied.ingest().and_then(|_| copied.seal(true)),
        Err(Error::KeyMismatch | Error::KeyMissing)
    ));
    let before = files(elsewhere.path(), "daily_market");
    let aside = copied
        .set_aside_unreadable("20240301T000000Z")
        .unwrap()
        .unwrap();
    assert_eq!(
        aside,
        elsewhere
            .path()
            .join("data-plane.unreadable-20240301T000000Z")
    );
    assert!(!elsewhere.path().join("data-plane").exists());
    assert!(aside.join("key-id").exists());
    assert_eq!(
        fs::read_dir(aside.join("files")).unwrap().count() > 0,
        !before.is_empty()
    );
    assert_eq!(copied.open_view().unwrap().number(), 0);
    assert_eq!(copied.seal(true).unwrap(), Publication::Unchanged);
    fill(&copied);
    assert_eq!(closes(&copied.open_view().unwrap()).len(), 5);
    assert!(
        files(elsewhere.path(), "daily_market")
            .iter()
            .all(|bytes| bytes.starts_with(b"QRPSEAL1"))
    );
    // One that opens is left where it is, and so is the one set aside.
    assert_eq!(
        copied.set_aside_unreadable("20240301T000000Z").unwrap(),
        None
    );
    assert!(aside.join("key-id").exists());
    // The plain one, and one not there at all, too.
    assert_eq!(plain.set_aside_unreadable("x").unwrap(), None);
    let nothing = tempfile::tempdir().unwrap();
    assert_eq!(
        DataPlane::new(nothing.path())
            .set_aside_unreadable("x")
            .unwrap(),
        None
    );
}

#[test]
fn a_plain_data_plane_stays_plain_until_it_is_sealed_and_can_be_made_plain_again() {
    // The key store is the process's: one of these at a time, each from none.
    let scope = scoped(None);
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    // Written before this process had a key store: a plain Data Plane.
    fill(&plane);
    let expected = closes(&plane.open_view().unwrap());
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    // A later publish keeps it plain: nothing is sealed without being asked.
    publish(&plane, vec![row("2024-02-05", "13010", 111.0)]);
    assert!(!plane.sealed());
    assert_eq!(plane.open_view().unwrap().format(), 13);
    assert!(
        files(root.path(), "daily_market")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );
    let mut expected_all = expected.clone();
    expected_all.insert(3, ("JP_1301".to_owned(), day("2024-02-05"), 111.0, 112.0));
    assert_eq!(closes(&plane.open_view().unwrap()), expected_all);

    // Sealed: every segment of the paid relations is written again, the rows unchanged.
    let before = plane.open_view().unwrap().number();
    assert!(matches!(
        plane.seal(true).unwrap(),
        Publication::Published {
            rewritten_from: None,
            ..
        }
    ));
    assert!(plane.sealed());
    let view = plane.open_view().unwrap();
    assert_eq!((view.number(), view.format()), (before + 1, 14));
    assert_eq!(view.rewritten_since(before), Some(None));
    assert_eq!(closes(&view), expected_all);
    drop(view);
    assert_eq!(plane.seal(true).unwrap(), Publication::Unchanged);
    // What is published from now on is sealed, and what it leaves behind is collected.
    publish(&plane, vec![row("2024-02-06", "13010", 112.0)]);
    assert!(
        files(root.path(), "daily_market")
            .iter()
            .all(|bytes| bytes.starts_with(b"QRPSEAL1"))
    );
    assert_eq!(closes(&plane.open_view().unwrap()).len(), 7);

    // Plain again.
    assert!(matches!(
        plane.seal(false).unwrap(),
        Publication::Published { .. }
    ));
    assert!(!plane.sealed());
    assert_eq!(plane.open_view().unwrap().format(), 13);
    publish(&plane, vec![row("2024-02-07", "13010", 113.0)]);
    assert!(
        files(root.path(), "daily_market")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );
    assert_eq!(closes(&plane.open_view().unwrap()).len(), 8);
    assert_eq!(plane.seal(false).unwrap(), Publication::Unchanged);
}

/// The relations of a paid plan added with format 9 (`margin_interest`, `short_ratio`) are
/// sealed with the others, and a sealed view of the layout before (8) is upgraded to the
/// sealed layout of now (14); a view without `fins` rows has no file written again.
#[test]
fn the_margin_and_short_selling_relations_are_sealed_and_a_sealed_view_is_upgraded() {
    // The key store is the process's: one of these at a time, each from none.
    let scope = scoped(None);
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    assert_eq!(plane.seal(true).unwrap(), Publication::Unchanged);
    fill(&plane);
    let mut ingest = plane.ingest().unwrap();
    let margin = json!({"data": [{"Date": "2024-01-05", "Code": "13010", "IssType": "2",
        "ShrtVol": 1000.0, "LongVol": 25000.0}]});
    let ratio = json!({"data": [{"Date": "2024-01-05", "S33": "0050",
        "SellExShortVa": 5.0e9, "ShrtWithResVa": 2.0e9, "ShrtNoResVa": 1.0e9}]});
    ingest
        .add_margin_interest(margin.to_string().as_bytes())
        .unwrap();
    ingest
        .add_short_ratio(ratio.to_string().as_bytes())
        .unwrap();
    let shorts = json!({"data": [{"DiscDate": "2024-08-01", "CalcDate": "2024-07-31",
        "Code": "13010", "SSName": "Example Capital", "ShrtPosToSO": 0.0053}]});
    let alerts = json!({"data": [{"PubDate": "2024-02-08", "AppDate": "2024-02-07",
        "Code": "13010", "ShrtOut": 11.0, "TSEMrgnRegCls": "001"}]});
    let bars = json!({"data": [{"Date": "2024-01-05", "Code": "0028", "C": 1200.5}]});
    ingest
        .add_short_sale_report(shorts.to_string().as_bytes())
        .unwrap();
    ingest
        .add_margin_alert(alerts.to_string().as_bytes())
        .unwrap();
    ingest.add_index_bars(bars.to_string().as_bytes()).unwrap();
    ingest.publish().unwrap();
    for relation in [
        "margin_interest",
        "short_ratio",
        "short_positions",
        "margin_alert",
        "index_bars",
    ] {
        let sealed = files(root.path(), relation);
        assert!(!sealed.is_empty(), "{relation}");
        assert!(
            sealed.iter().all(|bytes| bytes.starts_with(b"QRPSEAL1")),
            "{relation}"
        );
    }
    let read = |view: &View| {
        let selection = view.margin_interest(&["JP_1301"], day("2024-01-01"), day("2024-12-31"));
        let long: Vec<Option<f64>> = selection
            .chunks(0)
            .flat_map(|chunk| {
                let columns = qrp_data::MarginColumns::new(&chunk);
                (0..chunk.len())
                    .map(|i| columns.numbers[1].get(i))
                    .collect::<Vec<_>>()
            })
            .collect();
        let sold: Vec<Option<f64>> = view
            .short_ratio(day("2024-01-01"), day("2024-12-31"))
            .iter()
            .flat_map(|chunk| {
                let columns = qrp_data::ShortRatioColumns::new(chunk);
                (0..chunk.len())
                    .map(|i| columns.values[0].get(i))
                    .collect::<Vec<_>>()
            })
            .collect();
        let (from, to) = (day("2024-01-01"), day("2024-12-31"));
        let reported: Vec<Option<String>> = view
            .short_positions(&["JP_1301"], from, to)
            .chunks(0)
            .flat_map(|chunk| {
                let columns = qrp_data::ShortPositionColumns::new(&chunk);
                (0..chunk.len())
                    .map(|i| columns.row(i).reporter)
                    .collect::<Vec<_>>()
            })
            .collect();
        let alerted: Vec<Option<String>> = view
            .margin_alert(&["JP_1301"], from, to)
            .chunks(0)
            .flat_map(|chunk| {
                let columns = qrp_data::MarginAlertColumns::new(&chunk);
                (0..chunk.len())
                    .map(|i| columns.row(i).regulation)
                    .collect::<Vec<_>>()
            })
            .collect();
        let index: Vec<(u32, Option<f64>)> = view
            .index_bars(from, to)
            .iter()
            .flat_map(|chunk| {
                let columns = qrp_data::IndexBarColumns::new(chunk);
                (0..chunk.len())
                    .map(|i| (columns.index[i], columns.prices[3].get(i)))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(reported, [Some("Example Capital".to_owned())]);
        assert_eq!(alerted, [Some("001".to_owned())]);
        assert_eq!(index, [(0x28, Some(1200.5))]);
        (long, sold, closes(view))
    };
    let view = plane.open_view().unwrap();
    assert_eq!(view.format(), 14);
    let expected = read(&view);
    assert_eq!(
        (&expected.0[..], &expected.1[..]),
        (&[Some(25000.0)][..], &[Some(5.0e9)][..])
    );
    let number = view.number();
    drop(view);

    // As a build before wrote it: the sealed layout of format 7.
    let manifest = root.path().join(format!("data-plane/views/{number}.json"));
    let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    json["format"] = json!(8);
    fs::write(&manifest, json.to_string()).unwrap();
    assert!(matches!(plane.open_view(), Err(Error::Outdated)));
    fn unreachable(_: Date) -> Result<Option<Vec<u8>>, Error> {
        panic!("a sealed view of format 8 asks no source")
    }
    assert!(matches!(
        plane
            .upgrade(unreachable, unreachable, unreachable)
            .unwrap(),
        qrp_data::Upgrade::Upgraded {
            margin: None,
            fins: None,
            ..
        }
    ));
    let view = plane.open_view().unwrap();
    assert_eq!((view.number(), view.format()), (number + 1, 14));
    assert_eq!(read(&view), expected);
}

/// A relation a provider declared with sealed files (docs/spec/data.md §4.23) is written
/// sealed, reads as the same rows, and follows the Data Plane's sealing when it is turned
/// off and on; one declared plain stays plain.
#[test]
fn a_declared_relation_is_sealed_when_its_declaration_says_so() {
    // The key store is the process's: one of these at a time, each from none.
    let scope = scoped(None);
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.seal(true).unwrap();
    let declaration = |dataset: &str, sealed: bool| Declaration {
        provider: "mock".to_owned(),
        dataset: dataset.to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "level".to_owned(),
            kind: FieldKind::Decimal,
            unit: None,
        }],
        availability: Default::default(),
        sealed,
    };
    let rows = || -> Vec<DeclaredRow> {
        (0..40)
            .map(|i| DeclaredRow {
                entity: format!("key{}", i % 4),
                period: 20_000 + i,
                period_end: None,
                published_at: None,
                fetched_at: (20_001 + i) * 86_400_000_000,
                batch: 1,
                usable_from: Some((20_002 + i) * 86_400_000_000),
                fields: vec![Some(FieldValue::Decimal(1234.5 + i as f64))],
            })
            .collect()
    };
    let (kept, open) = (declaration("kept", true), declaration("open", false));
    let mut ingest = plane.ingest().unwrap();
    ingest.add_declared(&kept, rows()).unwrap();
    ingest.add_declared(&open, rows()).unwrap();
    ingest.publish().unwrap();

    let levels = |name: &str| -> Vec<(i64, Option<f64>)> {
        let view = plane.open_view().unwrap();
        let mut out = Vec::new();
        for chunk in view.declared(name).unwrap().entity("key1") {
            let level = chunk.decimals(0);
            out.extend((0..chunk.len()).map(|i| (chunk.period(i), level.get(i))));
        }
        out
    };
    // The files of the relation's segments in the published view (turning the sealing on
    // or off leaves the replaced files for the next ingest to remove).
    let segments = |dataset: &str| -> Vec<Vec<u8>> {
        let plane_dir = root.path().join("data-plane");
        let current = fs::read_to_string(plane_dir.join("CURRENT")).unwrap();
        let manifest: Value = serde_json::from_slice(
            &fs::read(plane_dir.join(format!("views/{}.json", current.trim()))).unwrap(),
        )
        .unwrap();
        manifest["relations"][format!("mock.{dataset}.v1")]
            .as_array()
            .unwrap()
            .iter()
            .map(|meta| {
                fs::read(plane_dir.join("files").join(meta["file"].as_str().unwrap())).unwrap()
            })
            .collect()
    };
    let expected: Vec<(i64, Option<f64>)> = (0..40)
        .filter(|i| i % 4 == 1)
        .map(|i| (20_000 + i, Some(1234.5 + i as f64)))
        .collect();
    assert_eq!(levels("mock.kept.v1"), expected);
    assert_eq!(levels("mock.open.v1"), expected);
    assert!(segments("kept").len() >= 2);
    assert!(
        segments("kept")
            .iter()
            .all(|bytes| bytes.starts_with(b"QRPSEAL1"))
    );
    assert!(
        segments("open")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );

    // Turned off, the sealed relation is plain and takes no more rows; on again, it is
    // sealed again with the same rows.
    plane.seal(false).unwrap();
    assert!(
        segments("kept")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );
    assert_eq!(levels("mock.kept.v1"), expected);
    let mut ingest = plane.ingest().unwrap();
    assert!(matches!(
        ingest.add_declared(&kept, rows()),
        Err(Error::Rejected(qrp_data::Rejection::DeclaredSealingOff))
    ));
    drop(ingest);
    plane.seal(true).unwrap();
    assert!(
        segments("kept")
            .iter()
            .all(|bytes| bytes.starts_with(b"QRPSEAL1"))
    );
    assert!(
        segments("open")
            .iter()
            .all(|bytes| bytes.starts_with(b"ARROW1"))
    );
    assert_eq!(levels("mock.kept.v1"), expected);
}

/// A view that is open keeps what it reads while the Data Plane is changed under it: the files it has not read yet are still
/// there when it reads them (the reader lock of the view keeps garbage collection from them, though no file is held open), and
/// the rows are those it was opened with. Once it is let go, a later change removes them.
#[test]
fn an_open_view_reads_the_same_rows_after_the_plane_is_changed_and_cleaned() {
    let scope = scoped(None);
    let plain_root = tempfile::tempdir().unwrap();
    let plain = DataPlane::new(plain_root.path());
    fill(&plain);
    let expected = closes(&plain.open_view().unwrap());
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.seal(true).unwrap();
    fill(&plane);
    let names = || -> std::collections::BTreeSet<String> {
        fs::read_dir(root.path().join("data-plane/files"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    // Opened, and not read: nothing of it is decrypted yet.
    let view = plane.open_view().unwrap();
    let opened = names();
    // The files that are sealed (the others may be kept by the views that follow, as the instrument list is).
    let sealed: Vec<String> = opened
        .iter()
        .filter(|name| {
            fs::read(root.path().join("data-plane/files").join(name))
                .is_ok_and(|bytes| bytes.starts_with(b"QRPSEAL1"))
        })
        .cloned()
        .collect();
    assert!(sealed.len() >= 4, "{sealed:?}");
    // The plane is changed under it: every segment written again plain, and a day more (each publish cleans up).
    plane.seal(false).unwrap();
    publish(&plane, vec![row("2024-03-01", "13010", 120.0)]);
    publish(&plane, vec![row("2024-03-04", "13010", 121.0)]);
    let now = names();
    assert!(
        opened.is_subset(&now),
        "the files of the open view are still there: {:?}",
        opened.difference(&now).collect::<Vec<_>>()
    );
    assert_eq!(
        closes(&view),
        expected,
        "read after the change, the same rows"
    );
    // Let go, and the next change cleans them up.
    drop(view);
    publish(&plane, vec![row("2024-03-05", "13010", 122.0)]);
    let later = names();
    assert!(
        sealed.iter().all(|name| !later.contains(name)),
        "the files nobody holds are removed"
    );
}

/// A process with no file left to open does not read a column of nothing: the read is an error (a panic with the file's name, as a
/// mapped file's lost pages are), and once files are free again the same rows are read. The limit is set in a child process, so
/// that the other tests keep theirs.
#[cfg(target_os = "linux")]
#[test]
fn a_process_out_of_open_files_fails_the_read_and_reads_again_when_files_are_free() {
    if std::env::var_os("QRP_OUT_OF_FILES_CHILD").is_none() {
        let exe = std::env::current_exe().unwrap();
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg("ulimit -n 256; exec \"$0\" --exact a_process_out_of_open_files_fails_the_read_and_reads_again_when_files_are_free --test-threads=1")
            .arg(exe)
            .env("QRP_OUT_OF_FILES_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success(), "the child failed");
        return;
    }
    let scope = scoped(None);
    let plain_root = tempfile::tempdir().unwrap();
    let plain = DataPlane::new(plain_root.path());
    fill(&plain);
    let expected = closes(&plain.open_view().unwrap());
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.seal(true).unwrap();
    fill(&plane);
    let view = plane.open_view().unwrap();
    // Every file the process may open is taken.
    let mut taken = Vec::new();
    while let Ok(file) = fs::File::open("/dev/null") {
        taken.push(file);
    }
    assert!(taken.len() > 10);
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| closes(&view)));
    let message = match read {
        Ok(rows) => panic!("the read went on with {} rows, without a file", rows.len()),
        Err(payload) => payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default(),
    };
    assert!(message.contains("cannot be opened again"), "{message}");
    // Free again: the same rows.
    drop(taken);
    assert_eq!(closes(&view), expected);
}

/// A read that failed (a file missing, as when it was taken away by hand) leaves the view and the process as they were: the same
/// view reads the same rows once the file is back, with no start again. No lock is poisoned, no column of the failed read is kept
/// (the read of it is begun again), and a view opened afterwards reads the same too.
#[test]
fn a_failed_read_leaves_the_view_able_to_read_once_the_file_is_back() {
    let scope = scoped(None);
    let plain_root = tempfile::tempdir().unwrap();
    let plain = DataPlane::new(plain_root.path());
    fill(&plain);
    let expected = closes(&plain.open_view().unwrap());
    let keys = tempfile::tempdir().unwrap();
    scope.install(Arc::new(FileKeys::new(keys.path())));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.seal(true).unwrap();
    fill(&plane);
    let view = plane.open_view().unwrap();
    let files = root.path().join("data-plane/files");
    let aside = root.path().join("aside");
    fs::create_dir_all(&aside).unwrap();
    let market: Vec<_> = fs::read_dir(&files)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|name| name.to_string_lossy().contains("-daily_market-"))
        .collect();
    assert!(!market.is_empty());
    for name in &market {
        fs::rename(files.join(name), aside.join(name)).unwrap();
    }
    // Twice: the second failure is the same one, not a lock left poisoned by the first.
    for _ in 0..2 {
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| closes(&view)));
        let message = failed
            .err()
            .and_then(|payload| payload.downcast_ref::<String>().cloned())
            .expect("the read is an error, not rows of nothing");
        assert!(message.contains("cannot be opened again"), "{message}");
    }
    for name in &market {
        fs::rename(aside.join(name), files.join(name)).unwrap();
    }
    assert_eq!(closes(&view), expected, "the same view, the file back");
    assert_eq!(closes(&plane.open_view().unwrap()), expected);
}
