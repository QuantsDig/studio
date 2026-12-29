//! `delisting_notices` and `delisting_fetches`: what a fetch of the JPX pages stages, and the
//! rows a view reads back.

use qrp_data::{
    ANNOUNCED_DATE, ANNOUNCED_UNKNOWN, DataPlane, Date, Delisted, DelistingColumns, Designation,
    Publication, SOURCE_DELISTED, SOURCE_DELISTED_ARCHIVE, SOURCE_SUPERVISION, STATUS_ACTIVE,
    Supervision, View,
};
use serde_json::json;

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

fn next(date: Date) -> Date {
    Date(date.0 + 1)
}

fn plane() -> (tempfile::TempDir, DataPlane) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<_> = ["Z0010", "Z0020", "Z0110"]
        .iter()
        .map(|code| {
            json!({
                "Date": "2026-10-01", "Code": code, "O": 100.0, "H": 110.0, "L": 90.0, "C": 105.0,
                "UL": "0", "LL": "0", "Vo": 1000.0, "Va": null, "AdjFactor": 1.0,
                "AdjO": null, "AdjH": null, "AdjL": null, "AdjC": null, "AdjVo": null,
            })
        })
        .collect();
    ingest
        .add_daily_bars(json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    (root, plane)
}

fn listed(date: &str, code: &str, reason: &str) -> Delisted {
    Delisted {
        date: day(date),
        name: "x".into(),
        code: code.into(),
        market: "プライム".into(),
        reason: reason.into(),
    }
}

fn decided(date: &str, code: &str) -> Supervision {
    Supervision {
        date: day(date),
        name: "x".into(),
        code: code.into(),
        market: "プライム".into(),
        released: None,
        designation: Designation::DelistingDecided,
        note: String::new(),
    }
}

/// `(usable_from, delisting_date, announced_on, precision, source, status, reason)` of every
/// row of `id`.
#[allow(clippy::type_complexity)]
fn notices(
    view: &View,
    id: &str,
) -> Vec<(Date, Option<Date>, Option<Date>, u8, u8, u8, Option<String>)> {
    let mut out = Vec::new();
    for chunks in view
        .delisting_notices(&[id], Date(i32::MIN), Date(i32::MAX))
        .to_vecs()
    {
        for chunk in &chunks {
            let c = DelistingColumns::new(chunk);
            for i in 0..chunk.len() {
                out.push((
                    Date(c.usable_from[i]),
                    c.delisting_date(i).map(Date),
                    c.announced_on(i).map(Date),
                    c.announced_precision[i],
                    c.source[i],
                    c.status[i],
                    c.reason.get(i).map(str::to_owned),
                ));
            }
        }
    }
    out
}

#[test]
fn a_decision_is_usable_from_the_session_after_its_day_with_the_delisting_it_gives() {
    let (_root, plane) = plane();
    let mut ingest = plane.ingest().unwrap();
    let ignored = ingest
        .add_delisting(
            day("2026-10-30"),
            Some(&[
                listed("2026-11-27", "Z001", "他社による買収"),
                listed("2026-12-01", "9999", "x"),
            ]),
            Some(&[decided("2026-10-29", "Z001"), decided("2026-10-29", "9999")]),
            &next,
        )
        .unwrap();
    // 9999 is not in the Data Plane: its decision row and its list row.
    assert_eq!(ignored, 2);
    assert!(matches!(
        ingest.publish().unwrap(),
        Publication::Published {
            rewritten_from: None,
            ..
        }
    ));
    let view = plane.open_view().unwrap();
    assert_eq!(
        notices(&view, "JP_Z001"),
        vec![(
            day("2026-10-30"),
            Some(day("2026-11-27")),
            Some(day("2026-10-29")),
            ANNOUNCED_DATE,
            SOURCE_SUPERVISION,
            STATUS_ACTIVE,
            Some("他社による買収".into())
        )]
    );
    // The list row the decision covers is not stated a second time.
    assert_eq!(notices(&view, "JP_Z002"), vec![]);
    assert_eq!(
        view.delisting_fetches(day("2026-10-01"), day("2026-12-31")),
        vec![(day("2026-10-30"), Some(2), Some(2))]
    );
}

#[test]
fn a_delisting_still_to_come_is_first_seen_once_however_often_it_is_fetched() {
    let (_root, plane) = plane();
    let rows = [listed("2027-04-01", "Z011", "架空基準への不適合")];
    for fetched in ["2026-10-30", "2026-10-31", "2026-11-02"] {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_delisting(day(fetched), Some(&rows), None, &next)
            .unwrap();
        ingest.publish().unwrap();
    }
    let view = plane.open_view().unwrap();
    assert_eq!(
        notices(&view, "JP_Z011"),
        vec![(
            day("2026-10-31"),
            Some(day("2027-04-01")),
            None,
            ANNOUNCED_UNKNOWN,
            SOURCE_DELISTED,
            STATUS_ACTIVE,
            Some("架空基準への不適合".into())
        )]
    );
    // Every day fetched is recorded, rows or no rows.
    assert_eq!(
        view.delisting_fetches(day("2026-10-01"), day("2026-12-31"))
            .len(),
        3
    );
}

#[test]
fn a_past_delisting_is_usable_from_its_own_day_and_its_decision_day_is_not_known() {
    let (_root, plane) = plane();
    let mut ingest = plane.ingest().unwrap();
    let ignored = ingest
        .add_delisting_archive(
            day("2026-10-30"),
            &[
                listed("2025-12-29", "Z001", "完全子会社化"),
                listed("2017-03-01", "9998", "x"),
            ],
            &next,
        )
        .unwrap();
    assert_eq!(ignored, 1);
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    assert_eq!(
        notices(&view, "JP_Z001"),
        vec![(
            day("2025-12-29"),
            Some(day("2025-12-29")),
            None,
            ANNOUNCED_UNKNOWN,
            SOURCE_DELISTED_ARCHIVE,
            STATUS_ACTIVE,
            Some("完全子会社化".into())
        )]
    );
    // No fetch is recorded for an archive page.
    assert!(
        view.delisting_fetches(day("2020-01-01"), day("2030-01-01"))
            .is_empty()
    );
}

#[test]
fn the_same_fetch_again_changes_nothing_and_a_rejected_page_is_a_fetch_without_rows() {
    let (_root, plane) = plane();
    let list = [listed("2026-11-27", "Z001", "x")];
    let history = [decided("2026-10-29", "Z001")];
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_delisting(day("2026-10-30"), Some(&list), Some(&history), &next)
        .unwrap();
    ingest.publish().unwrap();
    let mut again = plane.ingest().unwrap();
    again
        .add_delisting(day("2026-10-30"), Some(&list), Some(&history), &next)
        .unwrap();
    assert_eq!(again.publish().unwrap(), Publication::Unchanged);
    // The history page was rejected on the next day: its row count is null.
    let mut next_day = plane.ingest().unwrap();
    next_day
        .add_delisting(day("2026-10-31"), Some(&list), None, &next)
        .unwrap();
    next_day.publish().unwrap();
    let view = plane.open_view().unwrap();
    assert_eq!(
        view.delisting_fetches(day("2026-10-01"), day("2026-12-31")),
        vec![
            (day("2026-10-30"), Some(1), Some(1)),
            (day("2026-10-31"), Some(1), None)
        ]
    );
    assert_eq!(notices(&view, "JP_Z001").len(), 1);
}

#[test]
fn the_gate_uses_a_notice_from_its_usable_day_and_not_before() {
    use qrp_data::DelistingGate;
    let (_root, plane) = plane();
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_delisting(
            day("2026-10-30"),
            Some(&[
                listed("2026-11-27", "Z001", "他社による買収"),
                listed("2026-10-05", "Z011", "完全子会社化"),
            ]),
            Some(&[decided("2026-10-29", "Z001")]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let ids = ["JP_Z001", "JP_Z002", "JP_Z011"];
    let gate = DelistingGate::new(&view, &ids);
    assert!(gate.any());
    // Z001: decided 10-29, usable from the session after; a day before it, nothing is known
    // (later knowledge does not reach back).
    assert!(!gate.usable(0, day("2026-10-29").0));
    assert!(gate.usable(0, day("2026-10-30").0));
    assert!(gate.usable(0, day("2027-01-04").0));
    let notice = gate.usable_notice(0, day("2026-11-02").0).unwrap();
    assert_eq!(notice.delisting_date, Some(day("2026-11-27").0));
    assert_eq!(notice.announced_on, Some(day("2026-10-29").0));
    // Z002 has no notice.
    assert!(!gate.has(1) && !gate.usable(1, day("2027-01-04").0));
    // Z011: on the list only, a past delisting: usable from its own day, no decision day.
    assert!(!gate.usable(2, day("2026-10-04").0));
    assert!(gate.usable(2, day("2026-10-05").0));
    assert_eq!(gate.notices(2)[0].announced_on, None);
    // A request with no notice finds none.
    assert!(!DelistingGate::new(&view, &["JP_Z002"]).any());
}

fn watched(date: &str, code: &str, released: Option<&str>, kind: Designation) -> Supervision {
    Supervision {
        date: day(date),
        name: "x".into(),
        code: code.into(),
        market: "プライム".into(),
        released: released.map(day),
        designation: kind,
        note: String::new(),
    }
}

/// `(usable_from, event_date, event)` of every `supervision_events` row of `id`.
fn events(view: &View, id: &str) -> Vec<(Date, Date, u8)> {
    qrp_data::SupervisionGate::new(view, &[id])
        .events(0)
        .iter()
        .map(|e| (Date(e.usable_from), Date(e.event_date), e.event))
        .collect()
}

#[test]
fn a_supervision_designation_and_its_release_are_events_usable_from_the_next_session() {
    let (_root, plane) = plane();
    let mut ingest = plane.ingest().unwrap();
    let history = [
        watched(
            "2026-10-05",
            "Z001",
            Some("2026-10-20"),
            Designation::SupervisionConfirming,
        ),
        watched(
            "2026-10-07",
            "Z002",
            None,
            Designation::SupervisionReviewing,
        ),
        // A decision is the notices', not an event.
        decided("2026-10-08", "Z011"),
        // An instrument the Data Plane does not know is left out.
        watched(
            "2026-10-09",
            "9999",
            None,
            Designation::SupervisionConfirming,
        ),
    ];
    ingest
        .add_delisting(day("2026-10-21"), Some(&[]), Some(&history), &next)
        .unwrap();
    assert!(matches!(
        ingest.publish().unwrap(),
        Publication::Published { .. }
    ));
    let view = plane.open_view().unwrap();
    assert_eq!(
        events(&view, "JP_Z001"),
        vec![
            (
                day("2026-10-06"),
                day("2026-10-05"),
                qrp_data::EVENT_CONFIRMING
            ),
            (
                day("2026-10-21"),
                day("2026-10-20"),
                qrp_data::EVENT_RELEASED
            ),
        ]
    );
    assert_eq!(
        events(&view, "JP_Z002"),
        vec![(
            day("2026-10-08"),
            day("2026-10-07"),
            qrp_data::EVENT_REVIEWING
        )]
    );
    assert!(events(&view, "JP_Z011").is_empty());
    // The gate: supervised from the session after the designation, until the session after
    // the release; never before, whatever is known later.
    let gate = qrp_data::SupervisionGate::new(&view, &["JP_Z001", "JP_Z002", "JP_Z011"]);
    let supervised = |lane: usize, text: &str| gate.supervised(lane, day(text).0);
    assert!(!supervised(0, "2026-10-05"));
    assert!(supervised(0, "2026-10-06"));
    assert!(supervised(0, "2026-10-20"));
    assert!(!supervised(0, "2026-10-21"));
    assert!(
        !supervised(1, "2026-10-07") && supervised(1, "2026-10-08") && supervised(1, "2027-01-01")
    );
    assert!(!supervised(2, "2026-10-08"));
    // Without the relation or an event, nothing is supervised.
    assert!(!qrp_data::SupervisionGate::none().supervised(0, day("2026-10-06").0));
}

#[test]
fn the_same_page_again_adds_no_event_and_a_release_that_comes_later_is_added() {
    let (_root, plane) = plane();
    let page = |released: Option<&str>| {
        [watched(
            "2026-10-05",
            "Z001",
            released,
            Designation::SupervisionConfirming,
        )]
    };
    let fetch = |history: &[Supervision]| {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_delisting(day("2026-10-21"), Some(&[]), Some(history), &next)
            .unwrap();
        ingest.publish().unwrap()
    };
    assert!(matches!(fetch(&page(None)), Publication::Published { .. }));
    // The delisting_fetches row of another day would publish; the same events do not repeat.
    let view = plane.open_view().unwrap();
    assert_eq!(events(&view, "JP_Z001").len(), 1);
    drop(view);
    assert!(matches!(
        fetch(&page(Some("2026-10-20"))),
        Publication::Published { .. }
    ));
    let view = plane.open_view().unwrap();
    assert_eq!(
        events(&view, "JP_Z001").len(),
        2,
        "the designation is not stated again"
    );
}

#[test]
fn a_designation_stays_in_force_when_the_release_of_the_one_before_is_usable_with_it() {
    let (_root, plane) = plane();
    let mut ingest = plane.ingest().unwrap();
    // A 確認中 released on the day it becomes 審査中.
    let history = [
        watched(
            "2026-10-05",
            "Z001",
            Some("2026-10-12"),
            Designation::SupervisionConfirming,
        ),
        watched(
            "2026-10-12",
            "Z001",
            None,
            Designation::SupervisionReviewing,
        ),
    ];
    ingest
        .add_delisting(day("2026-10-21"), Some(&[]), Some(&history), &next)
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let gate = qrp_data::SupervisionGate::new(&view, &["JP_Z001"]);
    for text in ["2026-10-06", "2026-10-13", "2026-11-30"] {
        assert!(gate.supervised(0, day(text).0), "{text}");
    }
}

#[test]
fn the_maintenance_adds_the_past_events_once() {
    let (_root, plane) = plane();
    let history = [watched(
        "2026-03-02",
        "Z001",
        Some("2026-03-30"),
        Designation::SupervisionReviewing,
    )];
    let mut ingest = plane.ingest().unwrap();
    assert_eq!(ingest.add_supervision_history(&history, &next), 2);
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    assert_eq!(events(&view, "JP_Z001").len(), 2);
    // No fetch is recorded by the maintenance.
    assert!(
        view.delisting_fetches(Date(i32::MIN), Date(i32::MAX))
            .is_empty()
    );
    drop(view);
    let mut again = plane.ingest().unwrap();
    assert_eq!(again.add_supervision_history(&history, &next), 0);
    assert!(matches!(again.publish().unwrap(), Publication::Unchanged));
}
