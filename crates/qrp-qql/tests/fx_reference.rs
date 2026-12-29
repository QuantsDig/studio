//! The kinds that read a pair's bars, over the daily bars made of the ECB's reference rates
//! (`series/fx_ref_ecb.csv` beside the Data Plane): one value a day, the BID and the ASK
//! set `spread_pips` apart around it.

use qrp_data::{DataPlane, FxReference, RatesKnown, View};
use serde_json::{Value, json};
use tempfile::TempDir;

/// One euro in dollars (2 every day) and in yen: USD/JPY is 100, 101, 103, 102, 99, 104 on
/// the six days of January, and 110 on a day of summer.
const RATES: &str = "Date,USD,JPY,\n2024-07-01,2,220,\n2024-01-09,2,208,\n2024-01-08,2,198,\n2024-01-05,2,204,\n2024-01-04,2,206,\n2024-01-03,2,202,\n2024-01-02,2,200,\n";

fn world() -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.ingest().unwrap().publish().unwrap();
    let mut reference = FxReference::default();
    reference.import(RATES, RatesKnown::NextDay).unwrap();
    reference.write(root.path()).unwrap();
    (root, plane.open_view().unwrap())
}

fn trial(change: &dyn Fn(&mut Value)) -> Value {
    let mut query = json!({
        "kind": "fx_trial", "asset": "ecb.fx.usdjpy.d1", "frame": "d1", "spread_pips": 2,
        "from": "2024-01-01", "to": "2024-02-01",
        "long": {"entry": "m.close > 100.5 & m.close < 101.5", "stop_loss": 0.02},
        "slippage_bps": 0,
    });
    change(&mut query);
    query
}

fn run_trial(view: &View, query: &Value) -> Value {
    qrp_qql::fx_trial::run(view, &qrp_qql::fx_trial::compile(query).unwrap()).unwrap()
}

/// `fx_bars` of an asset of the reference rates: a bar a day with a value, beginning when
/// the value is set (14:10 of central European time: 22:10 in Japan in winter, 21:10 in
/// summer), its four prices one value, the BID and the ASK `spread_pips` apart around the
/// ratio of the two currencies' rates.
#[test]
fn the_bars_of_the_reference_rates_are_one_value_a_day_with_the_spread_given() {
    let (_root, view) = world();
    let query = json!({
        "kind": "fx_bars", "asset": "ecb.fx.usdjpy.d1", "frame": "d1", "spread_pips": 2,
        "from": "2024-01-01", "to": "2024-08-01",
    });
    let compiled = qrp_qql::fx::compile(&query).unwrap();
    assert_eq!(compiled.canonical["asset"], "ecb.fx.usdjpy.d1");
    assert_eq!(compiled.canonical["spread_pips"], json!(2.0));
    let result = qrp_qql::fx::run(&view, &compiled).unwrap();
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0][0], "2024-01-02T22:10+09:00");
    assert_eq!(rows[6][0], "2024-07-01T21:10+09:00");
    for value in 1..5 {
        assert_eq!(rows[1][value].as_f64(), Some(101.0 - 0.01));
        assert_eq!(rows[1][value + 4].as_f64(), Some(101.0 + 0.01));
    }
    assert_eq!(result["asset"], "ecb.fx.usdjpy.d1");
    assert_eq!(result["held"]["first_day"], "2024-01-02T22:10+09:00");
    assert!(result["notes"].to_string().contains("出典 ECB"));
    // A pair with the euro reads the other currency's rate as it is told.
    let euro = qrp_qql::fx::run(
        &view,
        &qrp_qql::fx::compile(&json!({
            "kind": "fx_bars", "asset": "ecb.fx.eurusd.d1", "frame": "d1", "spread_pips": 0,
            "from": "2024-01-01", "to": "2024-02-01",
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(euro["rows"][0][1].as_f64(), Some(2.0));
    assert_eq!(euro["rows"][0][5].as_f64(), Some(2.0));
    // Without the file there is no bar, and the answer says what is held: nothing.
    let bare_root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(bare_root.path());
    plane.ingest().unwrap().publish().unwrap();
    let bare = qrp_qql::fx::run(&plane.open_view().unwrap(), &compiled).unwrap();
    assert_eq!(bare["rows"].as_array().unwrap().len(), 0);
    assert_eq!(bare["held"], Value::Null);
}

/// A trial over the reference rates: decided after a day's value, filled at the next day's
/// (a buy at the ASK of the spread given), and a stop fills at the first value beyond its
/// level, at that value's BID.
#[test]
fn a_trial_fills_at_the_next_value_and_a_stop_at_the_first_value_beyond_it() {
    let (_root, view) = world();
    let result = run_trial(&view, &trial(&|_| {}));
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    // Decided on 01-03 (101), bought on 01-04 at 103 and half the spread; the stop 2% below
    // is first passed by 01-08's value (99), whose BID it is sold at.
    assert_eq!(rows[0][0], "2024-01-04T22:10+09:00");
    assert_eq!(rows[0][2].as_f64(), Some(103.0 + 0.01));
    assert_eq!(rows[0][3], "2024-01-08T22:10+09:00");
    assert_eq!(rows[0][4].as_f64(), Some(99.0 - 0.01));
    assert_eq!(rows[0][5], "STOP");
    assert_eq!(rows[0][6], 3);
    assert_eq!(result["asset"], "ecb.fx.usdjpy.d1");
    let notes = result["notes"].to_string();
    assert!(
        notes.contains("出典 ECB") && notes.contains("spread_pips（2）"),
        "{notes}"
    );
    // The spread is the query's own: another one is another query, with other fills.
    let wide = trial(&|q| q["spread_pips"] = json!(10));
    let (narrow_id, wide_id) = (
        qrp_qql::fx_trial::compile(&trial(&|_| {})).unwrap().id,
        qrp_qql::fx_trial::compile(&wide).unwrap().id,
    );
    assert_ne!(narrow_id, wide_id);
    assert_eq!(
        run_trial(&view, &wide)["rows"][0][2].as_f64(),
        Some(103.0 + 0.05)
    );
    // The rate of another pair is read from the same source.
    let beside = run_trial(
        &view,
        &trial(&|q| {
            q["long"] = json!({"entry": "eurusd.close > 1.5 & m.close < 99.5", "max_bars": 1})
        }),
    );
    assert_eq!(beside["rows"][0][0], "2024-01-09T22:10+09:00");
}

/// `until` reads the rates as they were known then: a day's value is known from the next
/// day (UTC), so a trial walled on the evening of the day itself does not read it.
#[test]
fn a_trial_walled_at_a_time_reads_the_values_known_by_then() {
    let (_root, view) = world();
    let walled = |until: &str| {
        run_trial(
            &view,
            &trial(&|q| {
                q["long"] = json!({"entry": "m.close < 99.5", "max_bars": 5});
                q["to"] = json!("2024-01-09");
                q["until"] = json!(until);
            }),
        )
    };
    // Decided on 01-08 (99), to be bought at 01-09's value.
    assert_eq!(walled("2024-01-09T20:00Z")["open_position"], Value::Null);
    assert_eq!(
        walled("2024-01-10T20:00Z")["open_position"]["entry_time"],
        "2024-01-09T22:10+09:00"
    );
}

/// `fx_search` reads the same bars; what the reference rates cannot give is refused with
/// the reason.
#[test]
fn a_search_reads_the_same_bars_and_what_cannot_be_read_is_refused() {
    let (_root, view) = world();
    let search = json!({
        "kind": "fx_search", "asset": "ecb.fx.usdjpy.d1", "frame": "d1", "spread_pips": 2,
        "from": "2024-01-01", "to": "2024-02-01", "where": "m.close > 101.5",
    });
    let compiled = qrp_qql::fx_search::compile(&search).unwrap();
    assert_eq!(compiled.canonical["spread_pips"], json!(2.0));
    let found = qrp_qql::fx_search::run(&view, &compiled).unwrap();
    assert_eq!(found["rows"].as_array().unwrap().len(), 3);
    assert!(found["notes"].to_string().contains("出典 ECB"));

    let refused = |query: Value, part: &str| {
        let error = match query["kind"].as_str() {
            Some("fx_shapes") => qrp_qql::fx_shapes::compile(&query).err(),
            Some("fx_bars") => qrp_qql::fx::compile(&query).err(),
            _ => qrp_qql::fx_trial::compile(&query).err(),
        }
        .expect("refused");
        assert!(error.message.contains(part), "{}", error.message);
    };
    refused(trial(&|q| q["frame"] = json!("h1")), "frame は d1 だけ");
    refused(
        trial(&|q| {
            q.as_object_mut().unwrap().remove("spread_pips");
        }),
        "spread_pips（0以上の数",
    );
    refused(
        trial(&|q| q["spread_pips"] = json!(-1)),
        "spread_pips（0以上の数",
    );
    refused(
        trial(&|q| q["asset"] = json!("ecb.fx.usdjpy.m1")),
        "はありません",
    );
    refused(
        trial(&|q| {
            q["asset"] = json!("gmo.fx.usdjpy.m1");
            q["frame"] = json!("m15");
        }),
        "ECB の参照レートの asset",
    );
    refused(
        json!({"kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "d1", "spread_pips": 1,
            "from": "2024-01-01", "to": "2024-02-01"}),
        "ECB の参照レートの asset",
    );
    refused(
        json!({"kind": "fx_shapes", "asset": "ecb.fx.usdjpy.d1", "frame": "d1", "spread_pips": 1,
            "from": "2024-01-01", "to": "2024-02-01"}),
        "fx_shapes は ECB",
    );
    // The kinds that try many values of a trial take the asset as the trial does.
    let vary = qrp_qql::fx_trial_vary::compile(&json!({
        "kind": "fx_trial_vary", "asset": "ecb.fx.usdjpy.d1", "frame": "d1", "spread_pips": 2,
        "from": "2024-01-01", "to": "2024-02-01", "slippage_bps": 0,
        "long": {"entry": "m.close > 100.5", "max_bars": "n"},
        "vary": [{"name": "n", "values": [1, 2]}],
    }));
    assert!(vary.is_ok(), "{:?}", vary.err().map(|e| e.message));
}

/// The calls of a trial over the reference bars: what the last bar decides is called for at
/// once, its fill waiting for the next value (a day's bar is whole when its value is there).
#[test]
fn the_last_value_decides_a_call_whose_fill_waits_for_the_next() {
    let (_root, view) = world();
    let upto = |until: &str| {
        let query = trial(&|q| {
            q["to"] = json!(&until[..10]);
            q["until"] = json!(until);
        });
        qrp_qql::fx_trial::calls(&view, &qrp_qql::fx_trial::compile(&query).unwrap()).unwrap()
    };
    // 01-03's value (101) is known and 01-04's is not: the entry is decided and waits.
    let waiting = upto("2024-01-04T20:00Z").calls;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert!(waiting[0].entry && waiting[0].filled.is_none() && waiting[0].price.is_none());
    // With 01-04's value the same call has its fill.
    let filled = upto("2024-01-05T20:00Z").calls;
    assert_eq!(filled[0].decided, waiting[0].decided);
    assert_eq!(filled[0].price, Some(103.0 + 0.01));
}
