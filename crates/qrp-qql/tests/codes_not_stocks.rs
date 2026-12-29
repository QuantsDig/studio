//! A search's `codes` that are never an ordinary domestic stock (an ETF, a REIT) are told in
//! `codes_not_stocks`: the universe holds no row of theirs (docs/spec/qql.md).

use qrp_data::{DataPlane, Date};
use serde_json::{Value, json};

#[test]
fn a_code_that_is_never_an_ordinary_stock_is_told_and_gives_no_row() {
    // Weekdays of 2024-01: a stock (1301), an ETF (1306, another product category), and a
    // product that became a stock's code only after the period read (1400).
    let mut calendar = Vec::new();
    let mut d = Date::parse("2024-01-01").unwrap();
    while d <= Date::parse("2024-01-31").unwrap() {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for (code, category) in [("13010", "011"), ("13060", "012"), ("14000", "012")] {
        for (t, date) in sessions.iter().enumerate() {
            let close = 100.0 + t as f64;
            bars.push(
                json!({"Date": date.to_string(), "Code": code, "O": close, "H": close,
                "L": close, "C": close, "Vo": 1000.0, "AdjFactor": 1.0}),
            );
            let last = t + 1 == sessions.len();
            let category = if code == "14000" && last {
                "011"
            } else {
                category
            };
            master.push(
                json!({"Date": date.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": category}),
            );
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let days: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": days }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let mut view = plane.open_view().unwrap();

    let before_last = sessions[sessions.len() - 2].to_string();
    let mut search = |codes: Value, to: &str| {
        let query = json!({
            "kind": "search",
            "period": {"from": "2024-01-10", "to": to},
            "codes": codes,
            "group_by": ["code"],
            "agg": {"n": "count()"},
        });
        let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
        qrp_qql::run(&mut view, None, &search).unwrap()
    };
    // The ETF and the product that is not a stock yet: told, and no row of theirs.
    let out = search(json!(["1301", "1306", "1400"]), &before_last);
    assert_eq!(out.codes_not_stocks, ["JP_1306", "JP_1400"]);
    let codes: Vec<&str> = out.rows.iter().map(|r| r[0].as_str().unwrap()).collect();
    assert_eq!(codes, ["JP_1301"]);
    let told = serde_json::to_value(&out).unwrap();
    assert_eq!(told["codes_not_stocks"], json!(["JP_1306", "JP_1400"]));
    // Read to the day it became a stock, the product is not told.
    let later = search(json!(["1306", "1400"]), "2024-01-31");
    assert_eq!(later.codes_not_stocks, ["JP_1306"]);
    // Stocks only: the result does not carry the key.
    let stocks = search(json!(["1301"]), &before_last);
    assert!(stocks.codes_not_stocks.is_empty());
    let told = serde_json::to_value(&stocks).unwrap();
    assert!(told.get("codes_not_stocks").is_none());
}
