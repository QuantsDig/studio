use std::fs;
use std::path::Path;

use arrow_array::Array;
use arrow_array::cast::AsArray;
use arrow_array::types::{Date32Type, Float64Type, Int32Type, UInt8Type};
use qrp_data::{
    BarColumns, COMPACTION_THRESHOLD, Chunk, CumulativeFactors, DailyMarketCoverage, DataPlane,
    Date, Error, FactorColumns, Publication, Rejection, TopixColumns, ValuationColumns, View,
};
use serde_json::{Value, json};

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// One `equities/bars/daily` row: `ohlc` of `None` writes all four prices as null.
fn row(date: &str, code: &str, ohlc: Option<[f64; 4]>, factor: Option<f64>) -> Value {
    let [o, h, l, c] = ohlc.map_or([Value::Null, Value::Null, Value::Null, Value::Null], |p| {
        p.map(|x| json!(x))
    });
    json!({
        "Date": date, "Code": code, "O": o, "H": h, "L": l, "C": c,
        "UL": "0", "LL": "0", "Vo": ohlc.map(|_| 1000.0), "Va": null,
        "AdjFactor": factor, "AdjO": null, "AdjH": null, "AdjL": null, "AdjC": null, "AdjVo": null,
    })
}

fn body(rows: Vec<Value>) -> Vec<u8> {
    json!({ "data": rows }).to_string().into_bytes()
}

fn publish_daily(plane: &DataPlane, rows: Vec<Value>) -> Publication {
    let mut ingest = plane.ingest().unwrap();
    ingest.add_daily_bars(&body(rows)).unwrap();
    ingest.publish().unwrap()
}

fn closes(view: &View, id: &str, from: &str, to: &str) -> Vec<(Date, f64)> {
    view.daily_market(&[id], day(from), day(to))
        .to_vecs()
        .remove(0)
        .iter()
        .flat_map(|chunk| {
            let bars = BarColumns::new(chunk);
            bars.session_dates
                .iter()
                .zip(bars.close)
                .map(|(d, c)| (Date(*d), *c))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn dates(chunks: &[Chunk<'_>], column: usize) -> Vec<Date> {
    chunks
        .iter()
        .flat_map(|chunk| {
            chunk
                .to_batch()
                .column(column)
                .as_primitive::<Date32Type>()
                .values()
                .iter()
                .map(|d| Date(*d))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn change_log(root: &Path) -> Vec<Value> {
    let path = DataPlane::new(root).change_log_path();
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

const P: [f64; 4] = [100.0, 110.0, 90.0, 105.0];

#[test]
fn empty_data_plane_is_an_empty_view() {
    let root = tempfile::tempdir().unwrap();
    let view = DataPlane::new(root.path()).open_view().unwrap();
    assert_eq!(view.number(), 0);
    assert_eq!(view.instrument_ids().count(), 0);
    assert!(
        view.daily_market(&["JP_1301"], day("2024-01-01"), day("2024-12-31"))
            .to_vecs()[0]
            .is_empty()
    );
}

#[test]
fn daily_bars_are_split_into_prices_null_ohlc_and_factors() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let publication = publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            row("2024-01-04", "72030", None, Some(0.5)),
            row("2024-01-04", "67580", Some(P), None),
        ],
    );
    assert_eq!(
        publication,
        Publication::Published {
            view: 1,
            rewritten_from: None
        }
    );
    let view = plane.open_view().unwrap();
    assert_eq!(view.number(), 1);
    let (from, to) = (day("2024-01-01"), day("2024-01-31"));
    let ids = ["JP_1301", "JP_7203", "JP_6758", "JP_9999"];

    let market = view.daily_market(&ids, from, to).to_vecs();
    assert_eq!(market[0].len(), 1);
    let bars = BarColumns::new(&market[0][0]);
    assert_eq!(bars.session_dates, &[day("2024-01-04").0]);
    assert_eq!(
        (bars.open[0], bars.high[0], bars.low[0], bars.close[0]),
        (100.0, 110.0, 90.0, 105.0)
    );
    assert_eq!(bars.volume.get(0), Some(1000.0));
    assert!(market[1].is_empty(), "all-NULL OHLC is not a price row");
    assert_eq!(market[2].iter().map(Chunk::len).sum::<usize>(), 1);
    assert!(market[3].is_empty(), "unknown instrument");

    let null_ohlc = view.source_null_ohlc(&ids, from, to).to_vecs();
    assert!(null_ohlc[0].is_empty());
    assert_eq!(dates(&null_ohlc[1], 1), vec![day("2024-01-04")]);
    assert!(null_ohlc[2].is_empty());

    let factors = view.daily_adjustment(&ids, from, to).to_vecs();
    let factor = |i: usize| FactorColumns::new(&factors[i][0]).adjustment_factor.get(0);
    assert_eq!(factor(0), Some(1.0));
    assert_eq!(
        factor(1),
        Some(0.5),
        "factor of an all-NULL OHLC day is kept"
    );
    assert_eq!(factor(2), None, "NULL AdjFactor stays NULL");

    assert_eq!(
        change_log(root.path()),
        vec![json!({
            "view": 1,
            "kind": "adjustment_factor_null",
            "relation": "daily_adjustment",
            "key": {"instrument_id": "JP_6758", "session_date": "2024-01-04"},
        })]
    );
}

#[test]
fn identical_re_receipt_records_nothing() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let rows = || {
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            row("2024-01-04", "72030", None, None),
        ]
    };
    publish_daily(&plane, rows());
    let log = change_log(root.path());
    assert_eq!(log.len(), 1);
    assert_eq!(publish_daily(&plane, rows()), Publication::Unchanged);
    assert_eq!(plane.open_view().unwrap().number(), 1);
    assert_eq!(change_log(root.path()), log);
}

#[test]
fn re_receipt_with_different_values_replaces_and_logs_the_old_row() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            row("2024-01-04", "72030", Some(P), Some(1.0)),
        ],
    );
    publish_daily(&plane, vec![row("2024-01-05", "13010", Some(P), Some(1.0))]);
    let before = plane.open_view().unwrap();

    let publication = publish_daily(
        &plane,
        vec![
            row(
                "2024-01-04",
                "13010",
                Some([100.0, 110.0, 90.0, 106.0]),
                Some(0.5),
            ),
            row("2024-01-04", "72030", Some(P), Some(1.0)),
        ],
    );
    assert_eq!(
        publication,
        Publication::Published {
            view: 3,
            rewritten_from: Some(day("2024-01-04"))
        }
    );
    let after = plane.open_view().unwrap();
    assert_eq!(
        closes(&after, "JP_1301", "2024-01-01", "2024-01-31"),
        vec![(day("2024-01-04"), 106.0), (day("2024-01-05"), 105.0)]
    );
    // A request that opened the previous view finishes on it.
    assert_eq!(
        closes(&before, "JP_1301", "2024-01-01", "2024-01-31"),
        vec![(day("2024-01-04"), 105.0), (day("2024-01-05"), 105.0)]
    );

    let log = change_log(root.path());
    assert_eq!(
        log[0],
        json!({
            "view": 3,
            "kind": "replaced",
            "relation": "daily_market",
            "key": {"instrument_id": "JP_1301", "session_date": "2024-01-04"},
            "old": {"open": 100.0, "high": 110.0, "low": 90.0, "close": 105.0, "volume": 1000.0, "turnover": null},
            "new": {"open": 100.0, "high": 110.0, "low": 90.0, "close": 106.0, "volume": 1000.0, "turnover": null},
            "changed": ["close"],
        })
    );
    assert_eq!(
        log[1],
        json!({
            "view": 3,
            "kind": "replaced",
            "relation": "daily_adjustment",
            "key": {"instrument_id": "JP_1301", "session_date": "2024-01-04"},
            "old": {"adjustment_factor": 1.0},
            "new": {"adjustment_factor": 0.5},
            "changed": ["adjustment_factor"],
        })
    );
    assert_eq!(log.len(), 2, "the identical JP_7203 row records nothing");
}

#[test]
fn adjustment_factor_null_and_value_differences_are_replacements() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), None)]);
    let log = change_log(root.path());
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["kind"], "replaced");
    assert_eq!(log[0]["new"], json!({"adjustment_factor": null}));
    assert_eq!(log[1]["kind"], "adjustment_factor_null");
}

#[test]
fn priced_row_received_again_as_null_ohlc_moves_to_source_null_ohlc() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            row("2024-01-04", "72030", Some(P), Some(1.0)),
        ],
    );
    publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", None, Some(1.0)),
            row("2024-01-04", "72030", Some(P), Some(1.0)),
        ],
    );
    let view = plane.open_view().unwrap();
    let (from, to) = (day("2024-01-04"), day("2024-01-04"));
    assert!(view.daily_market(&["JP_1301"], from, to).to_vecs()[0].is_empty());
    assert_eq!(
        dates(
            &view.source_null_ohlc(&["JP_1301"], from, to).to_vecs()[0],
            1
        ),
        vec![from]
    );
    let log = change_log(root.path());
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["relation"], "daily_market");
    assert_eq!(log[0]["new"], Value::Null);

    // And back: the price row returns and the source-null row is removed.
    publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            row("2024-01-04", "72030", Some(P), Some(1.0)),
        ],
    );
    let view = plane.open_view().unwrap();
    assert_eq!(
        closes(&view, "JP_1301", "2024-01-04", "2024-01-04").len(),
        1
    );
    assert!(view.source_null_ohlc(&["JP_1301"], from, to).to_vecs()[0].is_empty());
    let log = change_log(root.path());
    assert_eq!(log[1]["relation"], "source_null_ohlc");
    assert_eq!(log[1]["old"], json!({}));
}

#[test]
fn rejected_response_stages_nothing() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let mut invalid = row("2024-01-04", "72030", Some(P), Some(1.0));
    invalid["C"] = json!(true);
    let error = ingest
        .add_daily_bars(&body(vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            invalid,
        ]))
        .unwrap_err();
    assert!(matches!(
        error,
        Error::Rejected(Rejection::JquantsInvalidPrice)
    ));
    assert_eq!(error.to_string(), "JQUANTS_INVALID_PRICE");
    let error = ingest
        .add_daily_bars(&body(vec![row("2024-01-05", "13010", None, Some(1.0))]))
        .unwrap_err();
    assert_eq!(error.to_string(), "JQUANTS_DAILY_NOT_AVAILABLE");
    // Another day of the same ingest is still published.
    ingest
        .add_daily_bars(&body(vec![row("2024-01-08", "67580", Some(P), Some(1.0))]))
        .unwrap();
    assert_eq!(
        ingest.publish().unwrap(),
        Publication::Published {
            view: 1,
            rewritten_from: None
        }
    );
    let view = plane.open_view().unwrap();
    assert_eq!(view.instrument_ids().collect::<Vec<_>>(), vec!["JP_6758"]);
}

#[test]
fn daily_segments_are_merged_when_they_accumulate() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = day("2024-01-01");
    let days = 2 * COMPACTION_THRESHOLD + 3;
    for i in 0..days as i32 {
        let date = Date(first.0 + i).to_string();
        publish_daily(
            &plane,
            vec![
                row(
                    &date,
                    "13010",
                    Some([1.0, 1.0, 1.0, f64::from(i)]),
                    Some(1.0),
                ),
                row(&date, "72030", Some(P), Some(1.0)),
            ],
        );
    }
    let view = plane.open_view().unwrap();
    let chunks = &view
        .daily_market(&["JP_1301"], first, Date(first.0 + 1000))
        .to_vecs()[0];
    assert!(chunks.len() <= COMPACTION_THRESHOLD, "{}", chunks.len());
    let closes = closes(&view, "JP_1301", "2024-01-01", "2026-01-01");
    assert_eq!(closes.len(), days);
    for (i, (date, close)) in closes.iter().enumerate() {
        assert_eq!((date.0, *close), (first.0 + i as i32, i as f64));
    }
    // Unreferenced files and manifests are removed.
    let dir = root.path().join("data-plane");
    assert_eq!(fs::read_dir(dir.join("views")).unwrap().count(), 1);
    let files = fs::read_dir(dir.join("files")).unwrap().count();
    assert!(files <= 4 * COMPACTION_THRESHOLD + 1, "{files}");
}

#[test]
fn earlier_days_are_inserted_in_date_order() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    for date in ["2024-01-10", "2024-01-12", "2024-01-05", "2024-01-11"] {
        publish_daily(&plane, vec![row(date, "13010", Some(P), Some(1.0))]);
    }
    let view = plane.open_view().unwrap();
    let got: Vec<Date> = closes(&view, "JP_1301", "2024-01-01", "2024-01-31")
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    assert_eq!(
        got,
        ["2024-01-05", "2024-01-10", "2024-01-11", "2024-01-12"].map(day)
    );
    assert_eq!(
        closes(&view, "JP_1301", "2024-01-06", "2024-01-11").len(),
        2,
        "range is inclusive on both ends"
    );
}

#[test]
fn uncommitted_change_log_tail_is_dropped() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), None)]);
    let committed = fs::read(plane.change_log_path()).unwrap();
    // A publish that crashed after appending to the log but before CURRENT was replaced.
    let mut log = committed.clone();
    log.extend_from_slice(b"{\"view\":2,\"kind\":\"replaced\"}\n");
    fs::write(plane.change_log_path(), &log).unwrap();
    drop(plane.ingest().unwrap());
    assert_eq!(fs::read(plane.change_log_path()).unwrap(), committed);
}

#[test]
fn calendar_master_and_usdjpy_are_published_and_read() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let calendar = br#"{"data":[{"Date":"2024-01-03","HolDiv":"0"},{"Date":"2024-01-04","HolDiv":"1"},{"Date":"2024-01-05","HolDiv":"1"}]}"#;
    assert_eq!(
        ingest
            .add_calendar(calendar, day("2024-01-03"), day("2024-01-06"))
            .unwrap_err()
            .to_string(),
        "JQUANTS_CALENDAR_PARTIAL"
    );
    ingest
        .add_calendar(calendar, day("2024-01-03"), day("2024-01-05"))
        .unwrap();
    let master = r#"{"data":[
        {"Date":"2024-01-04","Code":"13010","CoName":"極洋","S33":"0050","S33Nm":"水産・農林業","Mkt":"0111","ProdCat":null},
        {"Date":"2024-01-04","Code":"72030","CoName":"トヨタ自動車","S33":"3700","S33Nm":"輸送用機器","Mkt":"0111","ProdCat":null,"ScaleCat":"TOPIX Core30","Mrgn":"2","MrgnNm":"貸借"}]}"#;
    ingest.add_master(master.as_bytes()).unwrap();
    let boj = br#"{"STATUS":200,"NEXTPOSITION":null,"RESULTSET":[{"SERIES_CODE":"FXERD04","VALUES":{"SURVEY_DATES":[20231229,20240104,20240105,20240108],"VALUES":[141.0,144.5,null,145.0]}}]}"#;
    ingest
        .add_boj_usdjpy(boj, day("2024-01-01"), day("2024-01-31"))
        .unwrap();
    assert_eq!(
        ingest.publish().unwrap(),
        Publication::Published {
            view: 1,
            rewritten_from: None
        }
    );

    let view = plane.open_view().unwrap();
    let (from, to) = (day("2024-01-01"), day("2024-01-31"));
    // No day has bars yet: no day of the calendar is observed.
    assert!(view.calendar(from, to).is_empty());
    // The calendar is read from the first day with bars on (data.md §4.4).
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    let view = plane.open_view().unwrap();
    let calendar = view.calendar(from, to);
    let calendar_batch = calendar[0].to_batch();
    assert_eq!(dates(&calendar, 0), ["2024-01-04", "2024-01-05"].map(day));
    assert_eq!(
        calendar_batch
            .column(1)
            .as_primitive::<UInt8Type>()
            .values(),
        &[1, 1]
    );
    assert_eq!(
        dates(&view.calendar(day("2024-01-04"), day("2024-01-04")), 0).len(),
        1
    );

    let fx = view.fx_usdjpy(from, to);
    let fx_batch = fx[0].to_batch();
    let values = fx_batch.column(1).as_primitive::<Float64Type>();
    assert_eq!(values.value(0), 144.5);
    assert!(values.is_null(1), "the provider's null is stored as null");
    assert_eq!(values.value(2), 145.0);

    let classification = view.classification(&["JP_7203"], from, to).to_vecs();
    let batch = &classification[0][0].to_batch();
    let text = |column: &str| {
        let dictionary = batch
            .column_by_name(column)
            .unwrap()
            .as_dictionary::<Int32Type>();
        let values = dictionary.values().as_string::<i32>();
        dictionary
            .is_valid(0)
            .then(|| values.value(dictionary.keys().value(0) as usize).to_owned())
    };
    assert_eq!(dates(&classification[0], 1), vec![day("2024-01-04")]);
    assert_eq!(text("code").as_deref(), Some("72030"));
    assert_eq!(text("name").as_deref(), Some("トヨタ自動車"));
    assert_eq!(text("sector33_name").as_deref(), Some("輸送用機器"));
    assert_eq!(text("product_category"), None);
    assert_eq!(text("scale_category").as_deref(), Some("TOPIX Core30"));
    assert_eq!(text("margin_code").as_deref(), Some("2"));

    // A classification received again with a different value is replaced and logged.
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_master(master.replace("3700", "3750").as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let log = change_log(root.path());
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["relation"], "classification");
    assert_eq!(
        log[0]["key"],
        json!({"instrument_id": "JP_7203", "effective_from": "2024-01-04"})
    );
    assert_eq!(log[0]["changed"], json!(["sector33_code"]));
}

#[test]
fn split_adjustment_uses_factors_up_to_each_day() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    for (date, ohlc, factor) in [
        (
            "2024-01-04",
            Some([1000.0, 1000.0, 1000.0, 1000.0]),
            Some(1.0),
        ),
        // 1:2 split effective on a day without prices: the factor still applies.
        ("2024-01-05", None, Some(0.5)),
        ("2024-01-08", Some([500.0, 520.0, 480.0, 510.0]), None),
        ("2024-01-09", Some([510.0, 510.0, 510.0, 510.0]), Some(1.0)),
        // A later split must not affect earlier days.
        (
            "2024-01-10",
            Some([170.0, 170.0, 170.0, 170.0]),
            Some(1.0 / 3.0),
        ),
    ] {
        let mut rows = vec![row(date, "13010", ohlc, factor)];
        rows.push(row(date, "72030", Some(P), Some(1.0)));
        ingest.add_daily_bars(&body(rows)).unwrap();
    }
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let prices = &view
        .daily_market(&["JP_1301"], day("2024-01-08"), day("2024-01-09"))
        .to_vecs()[0];
    let factors = &view
        .daily_adjustment(&["JP_1301"], Date(i32::MIN), day("2024-01-09"))
        .to_vecs()[0];
    let cumulative = CumulativeFactors::new(prices, factors);
    assert_eq!(cumulative.values, vec![0.5, 0.5]);
    assert_eq!(cumulative.assumed_one, vec![day("2024-01-08")]);
    let bars = BarColumns::new(&prices[0]);
    assert_eq!(cumulative.adjust_price(0, bars.close[0]), 1020.0);
    assert_eq!(
        cumulative.adjust_volume(0, bars.volume.get(0).unwrap()),
        500.0
    );

    let all = &view
        .daily_market(&["JP_1301"], day("2024-01-01"), day("2024-01-31"))
        .to_vecs()[0];
    let all_factors = &view
        .daily_adjustment(&["JP_1301"], Date(i32::MIN), day("2024-01-31"))
        .to_vecs()[0];
    let cumulative = CumulativeFactors::new(all, all_factors);
    assert_eq!(cumulative.values, vec![1.0, 0.5, 0.5, 0.5 / 3.0]);
    let adjusted_close: Vec<f64> = BarColumns::new(&all[0])
        .close
        .iter()
        .enumerate()
        .map(|(i, c)| cumulative.adjust_price(i, *c))
        .collect();
    assert_eq!(adjusted_close[0], 1000.0);
    assert_eq!(adjusted_close[3], 170.0 / (0.5 / 3.0));
}

#[test]
fn missing_factor_rows_count_as_one_and_are_reported() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(0.5))]);
    let view = plane.open_view().unwrap();
    let prices = &view
        .daily_market(&["JP_1301"], day("2024-01-04"), day("2024-01-04"))
        .to_vecs()[0];
    let cumulative = CumulativeFactors::new(prices, &[]);
    assert_eq!(cumulative.values, vec![1.0]);
    assert_eq!(cumulative.assumed_one, vec![day("2024-01-04")]);
}

#[test]
fn coverage_counts_priced_instruments_and_the_session_range() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let view = plane.open_view().unwrap();
    assert_eq!(view.daily_market_coverage(), None);
    assert_eq!(view.fx_usdjpy_range(), None);
    publish_daily(
        &plane,
        vec![
            row("2024-01-04", "13010", Some(P), Some(1.0)),
            // Only a null-OHLC row: not a priced instrument.
            row("2024-01-04", "72030", None, Some(1.0)),
        ],
    );
    publish_daily(&plane, vec![row("2024-01-09", "67580", Some(P), Some(1.0))]);
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_boj_usdjpy(
            br#"{"RESULTSET": [{"SERIES_CODE": "FXERD04", "VALUES": {"SURVEY_DATES": [20240102, 20240104, 20240105], "VALUES": [141.0, null, 142.0]}}]}"#,
            day("2024-01-01"),
            day("2024-01-31"),
        )
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    assert_eq!(
        view.daily_market_coverage(),
        Some(DailyMarketCoverage {
            first: day("2024-01-04"),
            last: day("2024-01-09"),
            instruments: 2,
        })
    );
    assert_eq!(
        view.fx_usdjpy_range(),
        Some((day("2024-01-02"), day("2024-01-05")))
    );
}

#[test]
fn turnover_is_stored_with_the_daily_bar() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut priced = row("2024-01-04", "13010", Some(P), Some(1.0));
    priced["Va"] = json!(105_000.0);
    publish_daily(
        &plane,
        vec![priced, row("2024-01-04", "72030", Some(P), Some(1.0))],
    );
    let view = plane.open_view().unwrap();
    let (from, to) = (day("2024-01-01"), day("2024-01-31"));
    let market = view
        .daily_market(&["JP_1301", "JP_7203"], from, to)
        .to_vecs();
    assert_eq!(
        BarColumns::new(&market[0][0]).turnover.get(0),
        Some(105_000.0)
    );
    assert_eq!(BarColumns::new(&market[1][0]).turnover.get(0), None);

    let mut ingest = plane.ingest().unwrap();
    let mut negative = row("2024-01-05", "13010", Some(P), Some(1.0));
    negative["Va"] = json!(-1.0);
    assert!(matches!(
        ingest.add_daily_bars(&body(vec![negative])),
        Err(Error::Rejected(Rejection::JquantsInvalidTurnover))
    ));
}

#[test]
fn valuation_market_cap_is_published_and_read() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let valuation = br#"{"data":[
        {"Date":"2024-01-04","Code":"72030","EPS":250.1,"PER":10.2,"PBR":1.1,"MktCap":45000000.0},
        {"Date":"2024-01-05","Code":"72030","MktCap":"45100000"},
        {"Date":"2024-01-04","Code":"13060","MktCap":null},
        {"Date":"2024-01-05","Code":"13060","MktCap":""}]}"#;
    ingest.add_valuation(valuation).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let chunks = view
        .daily_valuation(
            &["JP_7203", "JP_1306"],
            day("2024-01-01"),
            day("2024-01-31"),
        )
        .to_vecs();
    let toyota = ValuationColumns::new(&chunks[0][0]);
    assert_eq!(
        toyota.session_dates,
        &[day("2024-01-04").0, day("2024-01-05").0]
    );
    assert_eq!(toyota.market_cap.get(0), Some(45_000_000.0));
    assert_eq!(toyota.market_cap.get(1), Some(45_100_000.0));
    let etf = ValuationColumns::new(&chunks[1][0]);
    assert_eq!((etf.market_cap.get(0), etf.market_cap.get(1)), (None, None));

    let mut ingest = plane.ingest().unwrap();
    for bad in [
        r#"{"data":[{"Date":"2024-01-04","Code":"72030","MktCap":-1}]}"#,
        r#"{"data":[{"Date":"2024-01-04","Code":"72030","MktCap":"abc"}]}"#,
        r#"{"data":[{"Date":"2024-01-04","Code":"72030","MktCap":true}]}"#,
    ] {
        assert!(
            matches!(
                ingest.add_valuation(bad.as_bytes()),
                Err(Error::Rejected(Rejection::JquantsInvalidMarketCap))
            ),
            "{bad}"
        );
    }
    let duplicate = r#"{"data":[{"Date":"2024-01-04","Code":"72030","MktCap":1},{"Date":"2024-01-04","Code":"72030","MktCap":2}]}"#;
    assert!(matches!(
        ingest.add_valuation(duplicate.as_bytes()),
        Err(Error::Rejected(Rejection::JquantsInvalidResponse))
    ));
}

#[test]
fn topix_is_published_and_read() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let topix = br#"{"data":[
        {"Date":"2024-01-05","O":2390.0,"H":2400.5,"L":2380.0,"C":2395.1},
        {"Date":"2024-01-04","O":null,"H":null,"L":null,"C":2370.0}]}"#;
    ingest.add_topix(topix).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let chunks = view.index_topix(day("2024-01-01"), day("2024-01-31"));
    let columns = TopixColumns::new(&chunks[0]);
    assert_eq!(
        columns.session_dates,
        &[day("2024-01-04").0, day("2024-01-05").0]
    );
    assert_eq!(columns.open.get(0), None);
    assert_eq!(columns.close.get(0), Some(2370.0));
    assert_eq!(columns.high.get(1), Some(2400.5));

    let mut ingest = plane.ingest().unwrap();
    let bad = br#"{"data":[{"Date":"2024-01-04","O":0,"H":1,"L":1,"C":1}]}"#;
    assert!(matches!(
        ingest.add_topix(bad),
        Err(Error::Rejected(Rejection::JquantsInvalidPrice))
    ));
}

/// The margin balances are keyed by the day they were published (told, or the second
/// session after the day of the balance), the short-selling amounts by day and sector; a
/// re-receipt of the same rows publishes nothing.
#[test]
fn margin_interest_and_short_ratio_are_published_and_read() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    // A weekly row (Friday 2024-01-05, no day of publication: Tuesday 01-09 by the rule
    // calendar, Monday 01-08 being a holiday… the second session after is 01-10) and a daily
    // row with its day told. Numbers come as numbers, strings or not at all.
    let margin = json!({"data": [
        {"Date": "2024-01-05", "Code": "13010", "IssType": "2",
         "ShrtVol": 1000.0, "LongVol": "25000", "ShrtNegVol": 0.0, "LongNegVol": 5000.0,
         "ShrtStdVol": 1000.0, "LongStdVol": 20000.0},
        {"Date": "2026-09-25", "PubDate": "2026-09-28", "Code": "13010", "IssType": "2",
         "ShrtVol": 1200.0, "LongVol": 24000.0, "ShrtNegVol": 0.0, "LongNegVol": 4000.0,
         "ShrtStdVol": 1200.0, "LongStdVol": 20000.0, "ShrtVal": 3600000.0, "LongVal": "",
         "ShrtNegVal": null},
    ]})
    .to_string();
    let ratio = json!({"data": [
        {"Date": "2024-01-05", "S33": "0050", "SellExShortVa": 5.0e9, "ShrtWithResVa": 2.0e9,
         "ShrtNoResVa": 1.0e9},
        {"Date": "2024-01-05", "S33": "3050", "SellExShortVa": 7.0e9, "ShrtWithResVa": null,
         "ShrtNoResVa": 0.0},
        {"Date": "2024-01-04", "S33": "0050", "SellExShortVa": 4.0e9, "ShrtWithResVa": 1.0e9,
         "ShrtNoResVa": 1.0e9},
    ]})
    .to_string();
    let publish = || {
        let mut ingest = plane.ingest().unwrap();
        assert_eq!(ingest.add_margin_interest(margin.as_bytes()).unwrap(), 2);
        assert_eq!(ingest.add_short_ratio(ratio.as_bytes()).unwrap(), 3);
        ingest.publish().unwrap()
    };
    assert!(matches!(publish(), Publication::Published { .. }));
    assert_eq!(publish(), Publication::Unchanged);

    let view = plane.open_view().unwrap();
    let selection = view.margin_interest(&["JP_1301"], day("2000-01-01"), day("2099-12-31"));
    let rows: Vec<(Date, qrp_data::MarginRow)> = selection
        .chunks(0)
        .flat_map(|chunk| {
            let columns = qrp_data::MarginColumns::new(&chunk);
            (0..chunk.len())
                .map(|i| (Date(columns.published[i]), columns.row(i)))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(rows.len(), 2);
    // 2024-01-08 is a holiday (成人の日): the second session after Friday 01-05 is 01-10.
    assert_eq!(rows[0].0, day("2024-01-10"));
    assert_eq!(
        (rows[0].1.date, rows[0].1.told),
        (day("2024-01-05").0, false)
    );
    assert_eq!(rows[0].1.numbers[..2], [Some(1000.0), Some(25000.0)]);
    assert_eq!(rows[0].1.numbers[6..], [None; 6]);
    assert_eq!(rows[1].0, day("2026-09-28"));
    assert!(rows[1].1.told);
    assert_eq!(rows[1].1.numbers[6..9], [Some(3600000.0), None, None]);

    let chunks = view.short_ratio(day("2024-01-05"), day("2024-01-05"));
    let found: Vec<(u32, [Option<f64>; 3])> = chunks
        .iter()
        .flat_map(|chunk| {
            let columns = qrp_data::ShortRatioColumns::new(chunk);
            (0..chunk.len())
                .map(|i| {
                    (
                        columns.sector33[i],
                        std::array::from_fn(|k| columns.values[k].get(i)),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        found,
        [
            (50, [Some(5.0e9), Some(2.0e9), Some(1.0e9)]),
            (3050, [Some(7.0e9), None, Some(0.0)]),
        ]
    );
    let coverage = view.relation_coverage();
    let rows_of = |name: &str| coverage.iter().find(|c| c.relation == name).unwrap().rows;
    assert_eq!((rows_of("margin_interest"), rows_of("short_ratio")), (2, 3));

    // A body that does not hold: a day of publication before the balance's, a sector that
    // is not digits, the same key twice. Nothing is staged.
    let mut ingest = plane.ingest().unwrap();
    for bad in [
        json!({"data": [{"Date": "2026-09-25", "PubDate": "2026-09-24", "Code": "13010"}]}),
        json!({"data": [{"Date": "2026-09-25", "Code": "13010"}, {"Date": "2026-09-25", "Code": "13010"}]}),
    ] {
        assert!(
            ingest
                .add_margin_interest(bad.to_string().as_bytes())
                .is_err()
        );
    }
    let bad = json!({"data": [{"Date": "2024-01-05", "S33": "水産"}]});
    assert!(ingest.add_short_ratio(bad.to_string().as_bytes()).is_err());
    assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
}

/// The reports of short positions are keyed by the day published, who reports and the day
/// of the position (a report told twice is one row), the balances of the instruments under
/// daily publication by the day published and the day of the balance (a correction is a
/// second row of the same day of the balance), the index bars by day and index.
#[test]
fn short_positions_margin_alerts_and_index_bars_are_published_and_read() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let report = |fund: &str, ratio: f64| {
        json!({"DiscDate": "2024-08-01", "CalcDate": "2024-07-31", "Code": "13010",
            "SSName": "Example Capital", "SSAddr": "", "DICName": "", "DICAddr": "",
            "FundName": fund, "ShrtPosToSO": ratio, "ShrtPosShares": 140000.0,
            "ShrtPosUnits": "1400", "PrevRptDate": "", "PrevRptRatio": null, "Notes": ""})
    };
    // The first report comes twice, as the source tells some.
    let shorts = json!({"data": [report("", 0.0053), report("", 0.0053), report("Fund A", 0.0061),
        {"DiscDate": "2024-08-05", "CalcDate": "2024-08-02", "Code": "13010",
         "SSName": "Example Capital", "FundName": "", "ShrtPosToSO": 0.0048,
         "ShrtPosShares": 120000.0, "ShrtPosUnits": 1200.0, "PrevRptDate": "2024-07-31",
         "PrevRptRatio": 0.0053, "Notes": "note"}]})
    .to_string();
    let alert = |published: &str, short: f64, reasons: Value| {
        json!({"PubDate": published, "Code": "13010", "AppDate": "2024-02-07",
            "PubReason": reasons, "ShrtOut": short, "ShrtOutChg": "-", "ShrtOutRatio": "*",
            "LongOut": 676.0, "LongOutChg": -20.0, "LongOutRatio": 0.5, "SLRatio": 1.6,
            "ShrtNegOut": 0.0, "ShrtNegOutChg": "-", "ShrtStdOut": short,
            "ShrtStdOutChg": "-", "LongNegOut": 76.0, "LongNegOutChg": 0.0,
            "LongStdOut": "600", "LongStdOutChg": -20.0, "TSEMrgnRegCls": "001"})
    };
    // The same day of the balance told on two days: the later one is the correction. The
    // reasons come as texts on one page of the source and as numbers on another.
    let alerts = json!({"data": [
        alert("2024-02-08", 11.0, json!({"Restricted": "0", "DailyPublication": "1",
            "Monitoring": "0", "RestrictedByJSF": "0", "PrecautionByJSF": "1",
            "UnclearOrSecOnAlert": "0"})),
        alert("2024-02-09", 12.0, json!({"Restricted": 1, "DailyPublication": 0})),
    ]})
    .to_string();
    let bars = json!({"data": [
        {"Date": "2023-12-01", "Code": "0028", "O": 1199.18, "H": "1202.58", "L": 1195.01,
         "C": 1200.17},
        {"Date": "2023-12-01", "Code": "002A", "O": null, "H": null, "L": null, "C": 1500.5},
        {"Date": "2023-12-04", "Code": "0000", "O": 2370.0, "H": 2380.0, "L": 2360.0,
         "C": 2375.0},
    ]})
    .to_string();
    let publish = || {
        let mut ingest = plane.ingest().unwrap();
        assert_eq!(ingest.add_short_sale_report(shorts.as_bytes()).unwrap(), 4);
        assert_eq!(ingest.add_margin_alert(alerts.as_bytes()).unwrap(), 2);
        assert_eq!(ingest.add_index_bars(bars.as_bytes()).unwrap(), 3);
        ingest.publish().unwrap()
    };
    // None of the three rewrites a day that a result was computed from: nothing reads them
    // yet.
    assert!(matches!(
        publish(),
        Publication::Published {
            rewritten_from: None,
            ..
        }
    ));
    assert_eq!(publish(), Publication::Unchanged);

    let view = plane.open_view().unwrap();
    let (from, to) = (day("2000-01-01"), day("2099-12-31"));
    let selection = view.short_positions(&["JP_1301"], from, to);
    let reports: Vec<(Date, u64, Date, qrp_data::ShortPositionRow)> = selection
        .chunks(0)
        .flat_map(|chunk| {
            let columns = qrp_data::ShortPositionColumns::new(&chunk);
            (0..chunk.len())
                .map(|i| {
                    (
                        Date(columns.published[i]),
                        columns.reporter_key[i],
                        Date(columns.calculated[i]),
                        columns.row(i),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(reports.len(), 3);
    let plain = qrp_data::short_reporter("Example Capital", "", "");
    let fund = qrp_data::short_reporter("Example Capital", "", "Fund A");
    assert_ne!(plain, fund);
    let of = |published: &str, reporter: u64| {
        reports
            .iter()
            .find(|r| r.0 == day(published) && r.1 == reporter)
            .unwrap()
    };
    let first = of("2024-08-01", plain);
    assert_eq!(first.2, day("2024-07-31"));
    assert_eq!(
        (first.3.ratio, first.3.shares, first.3.units),
        (Some(0.0053), Some(140000.0), Some(1400.0))
    );
    assert_eq!((first.3.previous, first.3.previous_ratio), (None, None));
    assert_eq!(first.3.reporter.as_deref(), Some("Example Capital"));
    assert_eq!(
        (&first.3.principal, &first.3.fund, &first.3.notes),
        (&None, &None, &None)
    );
    assert_eq!(of("2024-08-01", fund).3.fund.as_deref(), Some("Fund A"));
    let later = of("2024-08-05", plain);
    assert_eq!(later.3.previous, Some(day("2024-07-31").0));
    assert_eq!(later.3.previous_ratio, Some(0.0053));
    assert_eq!(later.3.notes.as_deref(), Some("note"));

    let selection = view.margin_alert(&["JP_1301"], from, to);
    let told: Vec<(Date, Date, qrp_data::MarginAlertRow)> = selection
        .chunks(0)
        .flat_map(|chunk| {
            let columns = qrp_data::MarginAlertColumns::new(&chunk);
            (0..chunk.len())
                .map(|i| {
                    (
                        Date(columns.published[i]),
                        Date(columns.date[i]),
                        columns.row(i),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(told.len(), 2);
    assert_eq!(
        (told[0].0, told[0].1, told[1].0, told[1].1),
        (
            day("2024-02-08"),
            day("2024-02-07"),
            day("2024-02-09"),
            day("2024-02-07")
        )
    );
    let bit = |name: &str| {
        1u8 << qrp_data::MARGIN_ALERT_REASONS
            .iter()
            .position(|n| *n == name)
            .unwrap()
    };
    assert_eq!(
        told[0].2.reasons,
        bit("DailyPublication") | bit("PrecautionByJSF")
    );
    assert_eq!(told[1].2.reasons, bit("Restricted"));
    assert_eq!(told[0].2.regulation.as_deref(), Some("001"));
    let number = |row: &qrp_data::MarginAlertRow, name: &str| {
        row.numbers[qrp_data::MARGIN_ALERT_NUMBERS
            .iter()
            .position(|n| *n == name)
            .unwrap()]
    };
    assert_eq!(number(&told[0].2, "short"), Some(11.0));
    assert_eq!(number(&told[1].2, "short"), Some(12.0));
    assert_eq!(number(&told[0].2, "short_change"), None);
    assert_eq!(number(&told[0].2, "short_ratio"), None);
    assert_eq!(number(&told[0].2, "long_change"), Some(-20.0));
    assert_eq!(number(&told[0].2, "long_standardized"), Some(600.0));

    let found: Vec<(Date, u32, [Option<f64>; 4])> = view
        .index_bars(from, to)
        .iter()
        .flat_map(|chunk| {
            let columns = qrp_data::IndexBarColumns::new(chunk);
            (0..chunk.len())
                .map(|i| {
                    (
                        Date(columns.dates[i]),
                        columns.index[i],
                        std::array::from_fn(|k| columns.prices[k].get(i)),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                day("2023-12-01"),
                0x28,
                [Some(1199.18), Some(1202.58), Some(1195.01), Some(1200.17)]
            ),
            (day("2023-12-01"), 0x2A, [None, None, None, Some(1500.5)]),
            (
                day("2023-12-04"),
                0,
                [Some(2370.0), Some(2380.0), Some(2360.0), Some(2375.0)]
            ),
        ]
    );
    assert_eq!(qrp_data::index_code("002A"), Some(42));
    assert_eq!(qrp_data::index_code("B507"), Some(0xB507));
    for other in ["002a", "28", "00280", "00G0", "+028"] {
        assert_eq!(qrp_data::index_code(other), None, "{other}");
    }
    let coverage = view.relation_coverage();
    let rows_of = |name: &str| coverage.iter().find(|c| c.relation == name).unwrap().rows;
    assert_eq!(
        (
            rows_of("short_positions"),
            rows_of("margin_alert"),
            rows_of("index_bars")
        ),
        (3, 2, 3)
    );

    // Bodies that do not hold. Nothing is staged.
    let mut ingest = plane.ingest().unwrap();
    for bad in [
        // The position's day after the day published; a negative ratio.
        json!({"data": [{"DiscDate": "2024-08-01", "CalcDate": "2024-08-02", "Code": "13010"}]}),
        json!({"data": [{"DiscDate": "2024-08-01", "CalcDate": "2024-07-31", "Code": "13010",
            "ShrtPosToSO": -0.1}]}),
    ] {
        assert!(
            ingest
                .add_short_sale_report(bad.to_string().as_bytes())
                .is_err()
        );
    }
    for bad in [
        // The same key twice; a text that is neither a number nor `-` or `*`; a reason that
        // is neither 0 nor 1; a negative balance.
        json!({"data": [alert("2024-02-08", 1.0, Value::Null), alert("2024-02-08", 2.0, Value::Null)]}),
        json!({"data": [{"PubDate": "2024-02-08", "AppDate": "2024-02-07", "Code": "13010",
            "ShrtOutChg": "n/a"}]}),
        json!({"data": [alert("2024-02-08", 1.0, json!({"Restricted": "2"}))]}),
        json!({"data": [alert("2024-02-08", -1.0, Value::Null)]}),
    ] {
        assert!(ingest.add_margin_alert(bad.to_string().as_bytes()).is_err());
    }
    for bad in [
        json!({"data": [{"Date": "2023-12-01", "Code": "28", "C": 1.0}]}),
        json!({"data": [{"Date": "2023-12-01", "Code": "0028", "C": 0.0}]}),
        json!({"data": [{"Date": "2023-12-01", "Code": "0028", "C": 1.0},
            {"Date": "2023-12-01", "Code": "0028", "C": 2.0}]}),
    ] {
        assert!(ingest.add_index_bars(bad.to_string().as_bytes()).is_err());
    }
    assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
}

/// A view that names a relation this build does not know (one a newer build of the same
/// format added) is opened, and a publish carries the relation's segments into the next
/// view and keeps their files.
#[test]
fn a_relation_this_build_does_not_know_is_kept_across_a_publish() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    let dir = root.path().join("data-plane");
    let manifest = dir.join("views/1.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let segment = json!([{"file": "later.arrow", "rows": 1, "min_date": "2024-01-04",
        "max_date": "2024-01-04"}]);
    json["relations"]["a_later_relation"] = segment.clone();
    fs::write(&manifest, json.to_string()).unwrap();
    fs::write(dir.join("files/later.arrow"), b"not read by this build").unwrap();

    let view = plane.open_view().unwrap();
    assert_eq!(
        closes(&view, "JP_1301", "2024-01-01", "2024-01-31").len(),
        1
    );
    drop(view);
    assert!(matches!(
        publish_daily(&plane, vec![row("2024-01-05", "13010", Some(P), Some(1.0))]),
        Publication::Published { .. }
    ));
    let next: Value = serde_json::from_slice(&fs::read(dir.join("views/2.json")).unwrap()).unwrap();
    assert_eq!(next["relations"]["a_later_relation"], segment);
    assert!(dir.join("files/later.arrow").exists());
    let view = plane.open_view().unwrap();
    assert_eq!(
        closes(&view, "JP_1301", "2024-01-01", "2024-01-31").len(),
        2
    );
}

#[test]
fn a_view_of_an_older_format_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    let manifest = root.path().join("data-plane/views/1.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(json["format"], 13);
    json.as_object_mut().unwrap().remove("format");
    fs::write(&manifest, json.to_string()).unwrap();
    assert!(matches!(plane.open_view(), Err(Error::Outdated)));
    assert_eq!(
        plane.open_view().err().unwrap().to_string(),
        "DATA_PLANE_FORMAT_OUTDATED"
    );
}

/// A view of a format this build does not know, newer (a later build wrote it) or older than the
/// oldest it upgrades (1), is refused to read and to upgrade, as `DATA_PLANE_FORMAT_OUTDATED`, and
/// is left as it is: a build never rewrites what it does not understand.
#[test]
fn a_view_of_a_format_this_build_does_not_know_is_refused_and_left_as_it_is() {
    for format in [1, 15, 99] {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
        let manifest = root.path().join("data-plane/views/1.json");
        let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        json["format"] = json!(format);
        fs::write(&manifest, json.to_string()).unwrap();
        let written = fs::read(&manifest).unwrap();
        let views = fs::read_dir(root.path().join("data-plane/views"))
            .unwrap()
            .count();

        assert!(
            matches!(plane.open_view(), Err(Error::Outdated)),
            "format {format}"
        );
        fn unreachable(_: Date) -> Result<Option<Vec<u8>>, Error> {
            panic!("a view of a format this build does not know asks no source")
        }
        assert!(
            matches!(
                plane.upgrade(unreachable, unreachable, unreachable),
                Err(Error::Outdated)
            ),
            "format {format}"
        );
        assert_eq!(fs::read(&manifest).unwrap(), written, "format {format}");
        assert_eq!(
            fs::read_dir(root.path().join("data-plane/views"))
                .unwrap()
                .count(),
            views,
            "format {format}"
        );
    }
}

#[test]
fn merging_every_segment_keeps_text_columns_and_a_re_received_day() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = day("2024-01-01");
    let master = |date: &str, s33: &str| {
        format!(
            r#"{{"data":[{{"Date":"{date}","Code":"72030","CoName":"トヨタ自動車","S33":"{s33}","S33Nm":"x{s33}","Mkt":"0111","ProdCat":"011","ScaleCat":"TOPIX Core30"}},{{"Date":"{date}","Code":"13010","CoName":"極洋","S33":"0050","S33Nm":"水産","Mkt":"0111","ProdCat":null,"ScaleCat":"-"}}]}}"#
        )
    };
    let days = COMPACTION_THRESHOLD as i32 + 5;
    for i in 0..days {
        let date = Date(first.0 + i).to_string();
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_master(master(&date, &format!("{:04}", 3700 + i)).as_bytes())
            .unwrap();
        // The second day comes again with a different value while every segment is merged.
        if i == COMPACTION_THRESHOLD as i32 {
            ingest
                .add_master(master(&Date(first.0 + 1).to_string(), "9999").as_bytes())
                .unwrap();
        }
        ingest.publish().unwrap();
    }
    let view = plane.open_view().unwrap();
    let to = Date(first.0 + 1000);
    let chunks = &view
        .classification(&["JP_7203", "JP_1301"], first, to)
        .to_vecs();
    assert!(chunks[0].len() <= 6, "{}", chunks[0].len());
    let rows = |chunks: &[Chunk<'_>]| -> Vec<(i32, Option<String>, Option<String>)> {
        chunks
            .iter()
            .flat_map(|chunk| {
                let columns = qrp_data::ClassificationColumns::new(chunk);
                (0..chunk.len())
                    .map(|i| {
                        (
                            columns.effective_from[i],
                            columns.sector33_code.get(i).map(str::to_owned),
                            columns.scale_category.get(i).map(str::to_owned),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let toyota = rows(&chunks[0]);
    assert_eq!(toyota.len(), days as usize);
    for (i, (date, s33, scale)) in toyota.iter().enumerate() {
        let expected = if i == 1 {
            "9999".to_owned()
        } else {
            format!("{:04}", 3700 + i)
        };
        assert_eq!(*date, first.0 + i as i32);
        assert_eq!(s33.as_deref(), Some(expected.as_str()), "day {i}");
        assert_eq!(scale.as_deref(), Some("TOPIX Core30"));
    }
    let kyokuyo = rows(&chunks[1]);
    assert_eq!(kyokuyo.len(), days as usize);
    assert!(
        kyokuyo
            .iter()
            .all(|(_, s33, scale)| s33.as_deref() == Some("0050") && scale.as_deref() == Some("-"))
    );
}

#[test]
fn an_open_view_keeps_its_files_until_it_is_closed() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    let old = plane.open_view().unwrap();
    // A re-receipt with another close replaces the segment file.
    publish_daily(
        &plane,
        vec![row(
            "2024-01-04",
            "13010",
            Some([1.0, 1.0, 1.0, 7.0]),
            Some(1.0),
        )],
    );
    let dir = root.path().join("data-plane");
    assert_eq!(fs::read_dir(dir.join("views")).unwrap().count(), 2);
    // The old view reads its own rows, through its mapping and through a window that maps
    // its files again.
    assert_eq!(
        closes(&old, "JP_1301", "2024-01-01", "2024-01-31")[0].1,
        105.0
    );
    let window = old
        .window(
            day("2024-01-01"),
            day("2024-01-31"),
            qrp_data::Relations::ALL,
        )
        .unwrap();
    let selection = window.daily_market(&["JP_1301"], day("2024-01-01"), day("2024-01-31"));
    let close = BarColumns::new(&selection.chunks(0).next().unwrap()).close[0];
    assert_eq!(close, 105.0);
    drop(window);
    let new = plane.open_view().unwrap();
    assert_eq!(
        closes(&new, "JP_1301", "2024-01-01", "2024-01-31")[0].1,
        7.0
    );
    // Closed, the old view's manifest and files go at the next publish.
    let files_before = fs::read_dir(dir.join("files")).unwrap().count();
    drop(old);
    publish_daily(&plane, vec![row("2024-01-05", "13010", Some(P), Some(1.0))]);
    assert_eq!(
        fs::read_dir(dir.join("views")).unwrap().count(),
        2,
        "the new view is open"
    );
    drop(new);
    publish_daily(&plane, vec![row("2024-01-08", "13010", Some(P), Some(1.0))]);
    assert_eq!(fs::read_dir(dir.join("views")).unwrap().count(), 1);
    let files_after = fs::read_dir(dir.join("files")).unwrap().count();
    assert!(
        files_after <= files_before,
        "{files_before} -> {files_after}"
    );
}

#[test]
fn a_window_maps_the_months_it_covers() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let rows = [
        "2024-01-31",
        "2024-02-01",
        "2024-02-29",
        "2024-03-01",
        "2024-04-01",
    ]
    .iter()
    .enumerate()
    .map(|(i, d)| row(d, "13010", Some([1.0, 1.0, 1.0, i as f64]), Some(1.0)))
    .collect();
    publish_daily(&plane, rows);
    let view = plane.open_view().unwrap();
    let relations = qrp_data::Relations {
        daily_market: true,
        ..qrp_data::Relations::default()
    };
    let window = view
        .window(day("2024-02-01"), day("2024-03-31"), relations)
        .unwrap();
    // Asked for more days than it covers, a window gives the rows of its months only.
    let selection = window.daily_market(&["JP_1301"], day("2024-01-01"), day("2024-12-31"));
    let closes: Vec<f64> = selection
        .chunks(0)
        .flat_map(|chunk| BarColumns::new(&chunk).close.to_vec())
        .collect();
    assert_eq!(closes, [1.0, 2.0, 3.0]);
    // A relation the window does not map can be selected for no instrument only.
    assert_eq!(
        window
            .daily_adjustment(&[], day("2024-02-01"), day("2024-03-31"))
            .len(),
        0
    );
}

#[test]
fn windows_are_groups_of_calendar_months_counted_from_month_zero() {
    use qrp_data::{month_windows, window_span};
    // Three-month windows: January–March, April–June, ...
    assert_eq!(
        window_span(day("2024-02-15"), 3),
        (day("2024-01-01"), day("2024-03-31"))
    );
    assert_eq!(
        window_span(day("2024-04-01"), 3),
        (day("2024-04-01"), day("2024-06-30"))
    );
    assert_eq!(
        window_span(day("2024-12-31"), 12),
        (day("2024-01-01"), day("2024-12-31"))
    );
    let days: Vec<i32> = [
        "2024-03-28",
        "2024-03-29",
        "2024-04-01",
        "2024-06-28",
        "2024-07-01",
    ]
    .iter()
    .map(|d| day(d).0)
    .collect();
    assert_eq!(month_windows(&days, 3), [0..2, 2..4, 4..5]);
    // Days within as many months as a window holds are one window wherever they start.
    assert_eq!(
        month_windows(&days[..4], 4),
        std::iter::once(0..4).collect::<Vec<_>>()
    );
    assert_eq!(month_windows(&days, 1), [0..2, 2..3, 3..4, 4..5]);
    assert_eq!(
        month_windows(&days, u32::MAX),
        std::iter::once(0..5).collect::<Vec<_>>()
    );
    assert!(month_windows(&[], 3).is_empty());
}

#[test]
fn a_publish_reports_and_the_view_records_the_earliest_rewritten_day() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    publish_daily(&plane, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    let first = plane.open_view().unwrap();
    assert!(first.lineage().is_some());
    assert_eq!(first.rewritten_since(1), Some(None));
    // Appending a later day rewrites nothing.
    assert_eq!(
        publish_daily(&plane, vec![row("2024-01-05", "13010", Some(P), Some(1.0))]),
        Publication::Published {
            view: 2,
            rewritten_from: None
        }
    );
    // A late row of an already published day, and a changed value of an earlier one.
    assert_eq!(
        publish_daily(&plane, vec![row("2024-01-05", "72030", Some(P), Some(1.0))]),
        Publication::Published {
            view: 3,
            rewritten_from: Some(day("2024-01-05"))
        }
    );
    assert_eq!(
        publish_daily(
            &plane,
            vec![
                row("2024-01-04", "13010", Some(P), Some(0.5)),
                row("2024-01-08", "13010", Some(P), Some(1.0)),
            ]
        ),
        Publication::Published {
            view: 4,
            rewritten_from: Some(day("2024-01-04"))
        }
    );
    let view = plane.open_view().unwrap();
    assert_eq!(view.lineage(), first.lineage(), "the lineage is kept");
    assert_eq!(view.rewritten_since(1), Some(Some(day("2024-01-04"))));
    assert_eq!(view.rewritten_since(2), Some(Some(day("2024-01-04"))));
    assert_eq!(view.rewritten_since(3), Some(Some(day("2024-01-04"))));
    assert_eq!(view.rewritten_since(4), Some(None));
    assert_eq!(view.rewritten_since(5), None, "a newer view is not known");
    // A Data Plane fetched again from nothing has another lineage.
    let other = tempfile::tempdir().unwrap();
    let again = DataPlane::new(other.path());
    publish_daily(&again, vec![row("2024-01-04", "13010", Some(P), Some(1.0))]);
    assert_ne!(again.open_view().unwrap().lineage(), view.lineage());
}
