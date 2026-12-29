//! The engine against the model of the proofs. `proofs/pit/oracle.tsv` is written by the
//! Lean program `proofs/pit/Oracle.lean`: bars of whole numbers, and the values of some
//! expressions over them computed from their definitions in `proofs/pit/QrpPit/Functions.lean`
//! (the expressions the theorem `Expr.pit` is proved of, `cases_pass`). Here the engine
//! evaluates the same texts over the same bars and must give the same values, and be unknown
//! where the model is. Whole numbers, so that floating point gives them exactly.
//!
//! `scripts/check-proofs.sh` checks that the file is what the Lean program writes.

use qrp_data::{FX_MINUTE_MICROS, FxBars};
use qrp_dsl::{BarProgram, JpDays, evaluate_bars};

#[test]
fn the_engine_gives_the_values_of_the_model() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../proofs/pit/oracle.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let mut bars = FxBars::default();
    let mut cases: Vec<(&str, Vec<Option<f64>>)> = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let mut cells = line.split('\t');
        match cells.next() {
            Some("bar") => {
                // 2024-03-04 00:00 UTC on, one bar every 5 minutes; the two sides the same,
                // so that the middle is the number itself.
                let t = bars.len() as i64;
                bars.open_times
                    .push((19_786 * 1440 + t * 5) * FX_MINUTE_MICROS);
                for (v, cell) in cells.enumerate() {
                    let price: f64 = cell.parse().unwrap();
                    bars.bid[v].push(price);
                    bars.ask[v].push(price);
                }
                bars.minutes.push(5);
            }
            Some("case") => {
                let source = cells.next().unwrap();
                let values = cells
                    .next()
                    .unwrap()
                    .split(' ')
                    .map(|cell| (cell != "-").then(|| cell.parse().unwrap()))
                    .collect();
                cases.push((source, values));
            }
            _ => panic!("{line}"),
        }
    }
    assert!(bars.len() >= 100 && cases.len() >= 20, "the file is whole");
    for (source, expected) in cases {
        let program = BarProgram::compile(&format!("input primary m: fx_bar\n{source}"), &[])
            .unwrap_or_else(|d| panic!("{source}: {d:?}"));
        let column = evaluate_bars(&[&program], &bars, &JpDays::default())
            .unwrap()
            .remove(0);
        let got: Vec<Option<f64>> = column
            .values
            .iter()
            .zip(&column.reasons)
            .map(|(value, reason)| reason.is_none().then_some(*value))
            .collect();
        assert_eq!(got.len(), expected.len(), "{source}");
        for (t, (got, expected)) in got.iter().zip(&expected).enumerate() {
            assert_eq!(got, expected, "`{source}` at bar {t}");
        }
        // The model's values are not all unknown.
        assert!(
            expected.iter().flatten().count() * 2 > expected.len(),
            "{source}"
        );
    }
}
