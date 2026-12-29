//! The middle of a BID and an ASK is `qrp_data::decimal::middle` everywhere in the product
//! code (旧番号 1384): `(bid + ask) / 2` is a unit in the last place off the decimal in between for a
//! quarter of the pairs on a grid of 0.001 or 0.00001, which made `m.close`, the base of a limit
//! order and the middle of `fx_bars` three numbers. A line of Rust that adds a BID and an ASK
//! and halves the sum fails here, unless it is of `Decimal` (exact) or says `naive-middle-ok`
//! and why. The code of a file after its first `#[cfg(test)]` is not read.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn halves_a_sum_of_a_bid_and_an_ask(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or("");
    let lower = code.to_lowercase();
    (lower.contains("bid") && lower.contains("ask"))
        && code.contains('+')
        && (code.contains("/ 2.0") || code.contains("/ 2)") || code.contains("* 0.5"))
        && !code.contains("Decimal")
        && !line.contains("naive-middle-ok")
}

#[test]
fn no_product_code_adds_a_bid_and_an_ask_and_halves_the_sum() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    assert!(files.len() > 100, "{}", files.len());
    let mut found = Vec::new();
    for file in &files {
        if file.ends_with("qrp-data/src/decimal.rs") {
            continue;
        }
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.contains("#[cfg(test)]") {
                break;
            }
            if halves_a_sum_of_a_bid_and_an_ask(line) {
                found.push(format!("{}:{}: {}", file.display(), n + 1, line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "use qrp_data::decimal::middle:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_sees_what_it_is_for() {
    assert!(halves_a_sum_of_a_bid_and_an_ask(
        "let m = (bar.bid[3] + bar.ask[3]) / 2.0;"
    ));
    assert!(halves_a_sum_of_a_bid_and_an_ask("(ask + bid) * 0.5"));
    assert!(!halves_a_sum_of_a_bid_and_an_ask(
        "let half = (ask - bid) / 2.0;"
    ));
    assert!(!halves_a_sum_of_a_bid_and_an_ask(
        ".map(|q| (q.bid + q.ask) / Decimal::from(2))"
    ));
    assert!(!halves_a_sum_of_a_bid_and_an_ask(
        "(b + a) / 2.0 // naive-middle-ok: a mean of two prices"
    ));
    assert!(!halves_a_sum_of_a_bid_and_an_ask("// (bid + ask) / 2.0"));
}
