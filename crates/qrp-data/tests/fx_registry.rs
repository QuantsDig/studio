//! The registry of the currency pairs providers declared (旧Issue 2223): a relation `fx_instrument` that
//! names the pairs from code 15 up, beside the table `FX_PAIRS` of 0 to 14. The table, the codes
//! the stored rows hold and the format of the Data Plane are as they were.

use qrp_data::{
    DataPlane, Date, FX_FIRST_REGISTERED_CODE, FX_MINUTE_MICROS, FX_PAIRS, FxBar, FxBarColumns,
    FxFrame, FxInstrument, Publication,
};
use serde_json::Value;

fn bars(level: f64, first: i64, count: i64) -> Vec<FxBar> {
    (0..count)
        .map(|k| {
            let l = level + k as f64 * 0.001;
            FxBar {
                open_time: first + k * FX_MINUTE_MICROS,
                bid: [l, l + 0.02, l - 0.02, l + 0.01],
                ask: [l + 0.002, l + 0.022, l - 0.018, l + 0.012],
            }
        })
        .collect()
}

fn spec(provider: &str, key: &str) -> FxInstrument {
    FxInstrument {
        provider: provider.to_owned(),
        key: key.to_owned(),
        display: format!("{}/JPY", key.trim_end_matches("_JPY")),
        base: key.trim_end_matches("_JPY").to_owned(),
        quote: "JPY".to_owned(),
        price_digits: 3,
        tick: "0.001".to_owned(),
        pip: "0.01".to_owned(),
        synthetic: true,
    }
}

fn first_minute() -> i64 {
    i64::from(Date::parse("2026-12-01").unwrap().0) * 1440 * FX_MINUTE_MICROS
}

fn today() -> Date {
    Date::parse("2026-12-28").unwrap()
}

fn code(error: qrp_data::Error) -> String {
    error.to_string()
}

fn minutes(view: &qrp_data::View, pair: &str, count: i64) -> Vec<f64> {
    let first = first_minute();
    view.fx_bars_m1(pair, first, first + count * FX_MINUTE_MICROS)
        .iter()
        .flat_map(|chunk| FxBarColumns::new(chunk).bid[0].to_vec())
        .collect()
}

#[test]
fn registered_pairs_have_codes_from_15_and_are_read_by_their_keys_beside_the_table() {
    let first = first_minute();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    // A pair of the table and three declared, the declaration listing them out of order.
    ingest
        .add_fx_bars("USD_JPY", &bars(150.0, first, 60))
        .unwrap();
    let specs = [
        spec("synth-fx", "ZED_JPY"),
        spec("synth-fx", "ABC_JPY"),
        spec("synth-fx", "MID_JPY"),
    ];
    let codes = ingest.register_fx_instruments(today(), &specs).unwrap();
    // Codes by the order of (provider, key), not of the list: ABC 15, MID 16, ZED 17.
    assert_eq!(codes, vec![17, 15, 16]);
    assert_eq!(FX_FIRST_REGISTERED_CODE, 15);
    for (i, key) in ["ZED_JPY", "ABC_JPY", "MID_JPY"].into_iter().enumerate() {
        ingest
            .add_fx_bars_registered(key, &bars(10.0 * (i as f64 + 1.0), first, 60))
            .unwrap();
    }
    assert!(matches!(
        ingest.publish().unwrap(),
        Publication::Published { .. }
    ));
    let view = plane.open_view().unwrap();

    // The table is as it was.
    assert_eq!(view.fx_code_of("USD_JPY"), Some(0));
    assert_eq!(FX_PAIRS.len(), 15);
    assert!((minutes(&view, "USD_JPY", 60)[0] - 150.0).abs() < 1e-9);
    // The registry, in code order, and each pair read by its key, by `provider:key`, and as a frame.
    let registry = view.fx_instruments();
    assert_eq!(
        registry.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
        [15, 16, 17]
    );
    assert_eq!(
        registry
            .iter()
            .map(|(_, s)| s.key.as_str())
            .collect::<Vec<_>>(),
        ["ABC_JPY", "MID_JPY", "ZED_JPY"]
    );
    for (key, level) in [("ZED_JPY", 10.0), ("ABC_JPY", 20.0), ("MID_JPY", 30.0)] {
        for name in [key.to_owned(), format!("synth-fx:{key}")] {
            let m1 = minutes(&view, &name, 60);
            assert_eq!(m1.len(), 60, "{name}");
            assert!((m1[0] - level).abs() < 1e-9, "{name}: {}", m1[0]);
            let m5 = view.fx_bars(&name, FxFrame::M5, first, first + 60 * FX_MINUTE_MICROS, 0);
            assert_eq!(m5.open_times.len(), 12, "{name}");
            assert!((m5.bid[0][0] - level).abs() < 1e-9, "{name}");
        }
    }
    assert_eq!(view.fx_highest_code(), Some(17));
    // A name nobody registered is no pair, and a key that is a table's name never reaches the registry.
    for name in ["QRS_JPY", "synth-fx:", "other:ABC_JPY", "abc_jpy"] {
        assert_eq!(view.fx_code_of(name), None, "{name}");
        assert!(minutes(&view, name, 1).is_empty(), "{name}");
    }
}

#[test]
fn a_declaration_is_taken_whole_or_not_at_all_and_the_same_one_again_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    assert_eq!(
        ingest
            .register_fx_instruments(today(), &[spec("synth-fx", "ABC_JPY")])
            .unwrap(),
        vec![15]
    );
    ingest.publish().unwrap();

    let mut ingest = plane.ingest().unwrap();
    // The same declaration again: the same code, and nothing to publish.
    assert_eq!(
        ingest
            .register_fx_instruments(today(), &[spec("synth-fx", "ABC_JPY")])
            .unwrap(),
        vec![15]
    );
    assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);

    let mut ingest = plane.ingest().unwrap();
    // One spec of the declaration that is not whole refuses the whole: the good one is not registered.
    let mut tick = spec("synth-fx", "NEW_JPY");
    tick.tick = "0.0005".to_owned(); // not a multiple of 10^-3
    let mut table_name = spec("synth-fx", "USD_JPY"); // a synthetic pair may not take a real pair's name
    table_name.synthetic = true;
    let mut lower = spec("synth-fx", "low_JPY");
    lower.key = "low_jpy".to_owned();
    let mut pip = spec("synth-fx", "PIP_JPY");
    pip.pip = "0.0015".to_owned(); // not a multiple of the tick
    for bad in [tick, table_name, lower, pip] {
        let error = ingest
            .register_fx_instruments(today(), &[spec("synth-fx", "GOOD_JPY"), bad])
            .unwrap_err();
        assert_eq!(code(error), "FX_INSTRUMENT_INVALID");
    }
    // A known (provider, key) with other facts is a conflict, not a new pair.
    let mut other = spec("synth-fx", "ABC_JPY");
    other.price_digits = 5;
    other.tick = "0.00001".to_owned();
    let error = ingest
        .register_fx_instruments(today(), &[spec("synth-fx", "GOOD_JPY"), other])
        .unwrap_err();
    assert_eq!(code(error), "FX_INSTRUMENT_CONFLICT");
    // Nothing of the refused declarations was left staged: the next one gets the next code.
    assert_eq!(
        ingest
            .register_fx_instruments(today(), &[spec("synth-fx", "GOOD_JPY")])
            .unwrap(),
        vec![16]
    );
    // Another provider may declare the same key: a pair of its own, read as `provider:key`.
    assert_eq!(
        ingest
            .register_fx_instruments(today(), &[spec("other-fx", "ABC_JPY")])
            .unwrap(),
        vec![17]
    );
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    assert_eq!(
        view.fx_code_of("ABC_JPY"),
        None,
        "two providers: the bare key is ambiguous"
    );
    assert_eq!(view.fx_code_of("synth-fx:ABC_JPY"), Some(15));
    assert_eq!(view.fx_code_of("other-fx:ABC_JPY"), Some(17));
    assert_eq!(view.fx_code_of("GOOD_JPY"), Some(16));
}

#[test]
fn a_code_is_never_given_twice_even_when_the_registry_of_a_view_is_gone() {
    let first = first_minute();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .register_fx_instruments(today(), &[spec("synth-fx", "ABC_JPY")])
        .unwrap();
    ingest
        .add_fx_bars_registered("ABC_JPY", &bars(10.0, first, 10))
        .unwrap();
    ingest.publish().unwrap();
    // The registry's segments are taken out of the view (the case the guard is for: rows are left of
    // a pair whose registration is not there).
    let manifest = root.path().join("data-plane/views/1.json");
    let mut json: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert!(
        json["relations"]
            .as_object_mut()
            .unwrap()
            .remove("fx_instrument")
            .is_some()
    );
    std::fs::write(&manifest, json.to_string()).unwrap();

    let mut ingest = plane.ingest().unwrap();
    // The bars hold code 15: the next pair is 16, not the 15 the registry alone would give.
    assert_eq!(
        ingest
            .register_fx_instruments(today(), &[spec("synth-fx", "NEW_JPY")])
            .unwrap(),
        vec![16]
    );
}

#[test]
fn a_root_with_registered_pairs_keeps_what_a_build_that_does_not_know_them_does() {
    // What a build before the registry does to such a root is the case of
    // `a_relation_this_build_does_not_know_is_kept_across_a_publish` (data_plane.rs): it reads the table's
    // pairs, skips the relation it does not know, and keeps its segments in the next view. Here: the rows of
    // the pairs from code 15 up are not read as any pair of the table.
    let first = first_minute();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_fx_bars("EUR_USD", &bars(1.1, first, 30))
        .unwrap();
    ingest
        .register_fx_instruments(today(), &[spec("synth-fx", "ABC_JPY")])
        .unwrap();
    ingest
        .add_fx_bars_registered("ABC_JPY", &bars(10.0, first, 30))
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    for pair in FX_PAIRS {
        let n = minutes(&view, pair, 30).len();
        assert_eq!(n, if pair == "EUR_USD" { 30 } else { 0 }, "{pair}");
    }
}
