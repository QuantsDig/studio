//! The codes of the currency pairs and the bars read by them (旧Issue 2223, a step before the
//! registry of declared pairs): the pairs 0 to 14 of `FX_PAIRS` are read as they were, by one
//! way, whichever read it is.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FX_PAIRS, FX_REAL_PAIRS, FxBar, FxFrame};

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

#[test]
fn the_pairs_of_the_table_are_read_by_their_place_in_it() {
    let first = i64::from(Date::parse("2026-12-01").unwrap().0) * 1440 * FX_MINUTE_MICROS;
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    // Every pair of the table has bars of a level of its own, so that a read of the wrong
    // code is seen at once.
    for (code, pair) in FX_PAIRS.iter().enumerate() {
        ingest
            .add_fx_bars(pair, &bars(100.0 + 10.0 * code as f64, first, 60))
            .unwrap();
    }
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();

    assert_eq!(FX_PAIRS.len(), 15);
    assert_eq!(FX_REAL_PAIRS[..], FX_PAIRS[..14]);
    for (code, pair) in FX_PAIRS.iter().enumerate() {
        assert_eq!(view.fx_code_of(pair), Some(code as u32), "{pair}");
        // The rows of the pair are its own, in order, and the frame made of them too.
        let level = 100.0 + 10.0 * code as f64;
        let minutes: Vec<f64> = view
            .fx_bars_m1(pair, first, first + 60 * FX_MINUTE_MICROS)
            .iter()
            .flat_map(|chunk| qrp_data::FxBarColumns::new(chunk).bid[0].to_vec())
            .collect();
        assert_eq!(minutes.len(), 60, "{pair}");
        assert!((minutes[0] - level).abs() < 1e-9, "{pair}: {}", minutes[0]);
        let m5 = view.fx_bars(pair, FxFrame::M5, first, first + 60 * FX_MINUTE_MICROS, 0);
        assert_eq!(m5.open_times.len(), 12, "{pair}");
        assert!((m5.bid[0][0] - level).abs() < 1e-9, "{pair}");
    }
    for name in [
        "",
        "usd_jpy",
        "USDJPY",
        "XTS_JPY ",
        "synth-fx:LUM_JPY",
        "EUR_USD2",
    ] {
        assert_eq!(view.fx_code_of(name), None, "{name:?}");
        assert!(
            view.fx_bars_m1(name, first, first + FX_MINUTE_MICROS)
                .is_empty()
        );
    }
}
