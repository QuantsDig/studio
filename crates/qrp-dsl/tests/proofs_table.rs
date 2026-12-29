//! The table that ties the functions of the DSL to the shapes the proofs are about
//! (`proofs/pit/functions.tsv`, `proofs/pit/QrpPit/Expr.lean`): every function has one row,
//! and its shape is one the theorem `Expr.pit` covers. A function added without a row fails
//! here, so the question "which shape is it, and does it read a later bar" is asked when it
//! is added.

use qrp_dsl::Function;

#[test]
fn every_function_has_a_shape_the_proof_covers() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../proofs/pit/functions.tsv"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let rows: Vec<(&str, &str)> = text
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| line.split_once('\t').unwrap_or_else(|| panic!("{line}")))
        .collect();
    // The constructors of `Expr` but `lead`, which no function may be.
    const SHAPES: [&str; 7] = ["map1", "map2", "map3", "clock", "past1", "past2", "past3"];
    for (name, shape) in &rows {
        assert!(
            Function::from_name(name).is_some(),
            "{name} is not a function"
        );
        assert!(SHAPES.contains(shape), "{name}: {shape}");
    }
    let names: Vec<&str> = rows.iter().map(|(name, _)| *name).collect();
    let all: Vec<&str> = Function::ALL.into_iter().map(Function::name).collect();
    assert_eq!(
        names, all,
        "one row per function, in the order of Function::ALL"
    );
    // The shapes are those of the model.
    let model = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../proofs/pit/QrpPit/Expr.lean"
    ))
    .unwrap();
    for shape in SHAPES {
        assert!(model.contains(&format!("  | {shape} (")), "{shape}");
    }
}
