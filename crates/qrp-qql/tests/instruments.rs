//! `instruments` over a small Data Plane: each instrument's trades are the same alone or
//! with the others, the Filter applies and the limits are ignored, and the result lists the cases.

use qrp_data::{DataPlane, Date, View};
use qrp_qql::QqlError;
use qrp_qql::instruments::{Told, Watch, compile, run, run_watched, run_with, trace};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::script::{lift, lower};
use qrp_strategy::{Definition, Threshold};
use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

thread_local! {
    /// The sessions (by index) on which every instrument's volume is missing (null), for the
    /// world this thread builds next.
    static NULL_VOLUME_ON: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Weekdays 2024-01-01..=2024-08-30, a deterministic price path per instrument (the path
/// of `CODES[k]` does not depend on which of the others are present).
fn world(codes: &[&str]) -> (TempDir, View) {
    world_with_split(codes, None)
}

/// `split`: a code and the session index where its price halves (a 2-for-1 split, `AdjFactor`
/// 0.5 that day), the series otherwise as without it.
fn world_with_split(codes: &[&str], split: Option<(&str, usize)>) -> (TempDir, View) {
    world_with(codes, split.map(|(code, at)| (code, at, 0.5)), None, None)
}

/// `change`: a code, the session index and the `AdjFactor` of that day (0.5 a 2-for-1 split, 3
/// a 1-for-3 consolidation): the prices from then on are the factor times what they were.
fn world_with_factor(codes: &[&str], change: Option<(&str, usize, f64)>) -> (TempDir, View) {
    world_with(codes, change, None, None)
}

/// `ends`: a code and the last session index with a price row (a delisting or a long halt:
/// no bar after it), the series otherwise as without it.
/// `jumps`: every fourth session is a jump to twice the last close, far past the upper price
/// limit: a one-price day (`Some(true)`, open = high = low = close, stuck at the limit) or a
/// day that traded (`Some(false)`, the same open and close with a range).
fn world_with(
    codes: &[&str],
    change: Option<(&str, usize, f64)>,
    ends: Option<(&str, usize)>,
    jumps: Option<bool>,
) -> (TempDir, View) {
    world_made(codes, change, ends, jumps, None)
}

/// `nobody`: a session index on which no instrument has a row (the exchange did not trade:
/// known-limits.md K37), the calendar still holding the day.
fn world_made(
    codes: &[&str],
    change: Option<(&str, usize, f64)>,
    ends: Option<(&str, usize)>,
    jumps: Option<bool>,
    nobody: Option<usize>,
) -> (TempDir, View) {
    world_made_on(codes, change, ends, jumps, nobody, false)
}

/// `holiday`: the `nobody` session is a day off in the calendar rather than a session nobody
/// traded on (the same rows).
fn world_made_on(
    codes: &[&str],
    change: Option<(&str, usize, f64)>,
    ends: Option<(&str, usize)>,
    jumps: Option<bool>,
    nobody: Option<usize>,
    holiday: bool,
) -> (TempDir, View) {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    if holiday && let Some(t) = nobody {
        let at = calendar
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| *s == 1)
            .nth(t)
            .unwrap()
            .0;
        calendar[at].1 = 0;
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars = Vec::new();
    let mut master = Vec::new();
    for code in codes {
        let k = CODES.iter().position(|c| c == code).unwrap();
        let mut last_close = 0.0;
        for (t, date) in sessions.iter().enumerate() {
            if let Some((end_code, last)) = ends
                && end_code == *code
                && t > last
            {
                continue;
            }
            if nobody == Some(t) {
                continue;
            }
            let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
            let mut close = 100.0 * (k + 1) as f64 + x;
            let normal_close = close;
            let mut open = close * (1.0 + 0.003 * ((t + k) % 5) as f64 - 0.006);
            let mut factor = 1.0;
            if let Some((change_code, at, to)) = change
                && change_code == *code
                && t >= at
            {
                (close, open) = (close * to, open * to);
                if t == at {
                    factor = to;
                }
            }
            let (mut high, mut low) = (open.max(close), open.min(close));
            if let Some(flat) = jumps
                && t % 4 == 1
            {
                let up = last_close * 2.0;
                (open, close) = (up, up);
                (high, low) = if flat {
                    (up, up)
                } else {
                    (up * 1.01, up * 0.99)
                };
            }
            last_close = normal_close;
            bars.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": open, "H": high, "L": low, "C": close,
                "Vo": if NULL_VOLUME_ON.with(|on| on.borrow().contains(&t)) { Value::Null } else { json!(1000.0) },
                "AdjFactor": factor,
            }));
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x",
                // The even-numbered codes are Prime, the others Growth.
                "S33": "0050", "S33Nm": "x", "Mkt": if k % 2 == 0 { "0111" } else { "0113" },
                "ProdCat": "011",
            }));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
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
    let view = plane.open_view().unwrap();
    (root, view)
}

fn base_definition() -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "$w:3\nimport primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "linear_score(rolling_mean(s.close, $w) - s.close, -4, 4)".into(),
        exit: "s.close < position.entry_price * 0.97 | position.bars_held >= 6".into(),
        exit1: None,
        entry_threshold: Threshold::Value(0.6),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn resolved(d: Definition) -> Resolved {
    // Through the script, which writes the terms that read the position as an `exit_held`.
    let script = lift(&d);
    Resolved {
        source: json!({"script": script}),
        definition: lower(&script).unwrap().definition(),
    }
}

fn resolve(strategy: &Value) -> Result<Resolved, QqlError> {
    let mut definition = base_definition();
    match strategy["id"].as_str() {
        Some("s") => {}
        // The canonical form: the resolved definition.
        None if strategy.get("definition").is_some() => {
            let written = &strategy["definition"];
            let lowered = lower(written["script"].as_str().expect("a script")).unwrap();
            return Ok(Resolved {
                source: written.clone(),
                definition: lowered.definition(),
            });
        }
        // The same, restricted to the Prime market.
        Some("prime") => {
            definition.declarations =
                "$w:3\nimport primary jquants.equity.daily as s markets 111".into();
        }
        // A dynamic `universe` term: the instruments whose 3-day mean close is above 250 (the
        // third code and the ones after it; the closes of the codes are 100 apart).
        Some("dynamic") => {
            let script = format!(
                "{}\nuniverse(rolling_mean(s.close, $w) > 250)\n",
                lift(&definition)
            );
            return Ok(Resolved {
                source: json!({"script": script}),
                definition: lower(&script).unwrap().definition(),
            });
        }
        // Restricted to a price band that cuts the second code's closes (about 200-225).
        Some("band") => {
            definition.declarations =
                "$w:3\nimport primary jquants.equity.daily as s price 205..1000".into();
        }
        // The same band written as a dynamic `universe` term on the traded close.
        Some("band_dynamic") => {
            let script = format!(
                "{}\nuniverse(s.close >= 205 & s.close <= 1000)\n",
                lift(&definition)
            );
            return Ok(Resolved {
                source: json!({"script": script}),
                definition: lower(&script).unwrap().definition(),
            });
        }
        // A band no close of the world is outside of.
        Some("wide_band") => {
            definition.declarations =
                "$w:3\nimport primary jquants.equity.daily as s price 1..1000000".into();
        }
        // Only one of the instruments of the world named.
        Some("named") => {
            definition.declarations =
                "$w:3\nimport primary jquants.equity.daily as s codes 1302".into();
        }
        // A Filter that nothing passes.
        Some("filtered") => definition.filter = Some("s.close < 0".into()),
        // An Entry that ranks the instruments among each other.
        Some("ranked") => {
            definition.entry = "rank(rolling_mean(s.close, $w) - s.close)".into();
        }
        // An exit1 that sells half on a 1% gain, before the Exit.
        Some("staged") => definition.exit1 = Some("s.close > position.entry_price * 1.01".into()),
        // A Filter that some days pass.
        Some("rising") => definition.filter = Some("s.close > s.open".into()),
        // A Filter of two terms, and an Exit of two terms (the default one).
        Some("terms") => {
            definition.filter =
                Some("s.close > s.open & s.close < rolling_mean(s.close, $w) * 10".into());
        }
        // An Exit Signal, and the same Exit written by hand.
        Some("exit_signal") => {
            definition.entry = "linear_score(rolling_mean(s.close, $w) - s.close, -4, 4)".into();
            definition.exit = "s.close < position.entry_price * 0.97".into();
            definition.exit_signal =
                Some("linear_score(s.close - rolling_mean(s.close, $w), -4, 4)".into());
            definition.exit_threshold = Some(0.6);
        }
        Some("exit_written") => {
            definition.exit = "s.close < position.entry_price * 0.97 | (linear_score(s.close - rolling_mean(s.close, $w), -4, 4)) >= 0.6".into();
        }
        // A level that reads further back than the roles do: inside a prefix function.
        Some("late_level") => {
            definition.entry = "linear_score(value_when(s.close > 0, s.adj_low / rolling_mean(s.adj_close, 20), start=\"2024-02-01\"), 0, 2)".into();
            definition.exit = "s.adj_close < lag(rolling_min(s.adj_close, $w), 1)".into();
        }
        // Price levels in every role, one written in traded prices.
        Some("levels") => {
            let mean = "rolling_mean(s.adj_close, $w)";
            definition.entry = format!("linear_score(s.adj_close / {mean}, 0, 2)");
            definition.filter = Some(format!("s.close > {mean} * s.close / s.adj_close"));
            definition.exit =
                "s.adj_close < lag(rolling_min(s.adj_close, 3), 1) | rolling_std(s.adj_close, 5) < 0"
                    .into();
        }
        _ => return Err(QqlError::new("STRATEGY_NOT_FOUND", "no such version")),
    }
    Ok(resolved(definition))
}

/// `query` with the grade asked for.
fn graded(mut extra: Value) -> Value {
    extra["grade"] = json!(true);
    query(extra)
}

fn query(extra: Value) -> Value {
    let mut q = json!({
        "kind": "instruments",
        "strategy": {"id": "s", "version": 1},
        "parameters": {"w": 3},
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
        "commission_rate": 0.001,
        "slippage_bps": 5.0,
        "top": 100,
    });
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

fn result(view: &mut View, q: &Value) -> Value {
    let instruments = compile(q, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    run_with(view, &instruments, &scratch.path().join("run"), &|stage| {
        compile(stage, &resolve)
    })
    .unwrap()
}

fn case<'a>(result: &'a Value, id: &str) -> &'a Value {
    result["worst"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["instrument_id"] == id)
        .unwrap_or_else(|| panic!("{id} is not a traded case"))
}

#[test]
fn an_instrument_trades_the_same_alone_and_among_the_others() {
    let (_a, mut all) = world(&CODES);
    let together = result(&mut all, &query(json!({})));
    let traded = together["instruments"]["traded"].as_u64().unwrap();
    assert!(traded >= 3, "the fixture trades: {together}");
    for code in ["13020", "13030", "13060"] {
        let id = format!("JP_{}", &code[..4]);
        let (_b, mut one) = world(&[code]);
        let alone = result(&mut one, &query(json!({})));
        if alone["instruments"]["traded"] == 0 {
            assert!(
                together["worst"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|c| c["instrument_id"] != id.as_str())
            );
            continue;
        }
        assert_eq!(case(&alone, &id), case(&together, &id), "{code}");
    }
}

/// A session of the calendar on which no instrument has a row, with rows after it, does not
/// stop the query (as it does not stop a Preview): by the direct path and by the engine's.
#[test]
fn a_session_nobody_traded_on_does_not_stop_the_query() {
    let (_a, mut view) = world_made(&CODES, None, None, None, Some(60));
    for extra in [json!({}), json!({"withholding_tax": true})] {
        let answer = result(&mut view, &query(extra));
        assert!(
            answer["instruments"]["traded"].as_u64().unwrap() >= 3,
            "{answer}"
        );
    }
}

#[test]
fn the_filter_applies_and_the_limits_are_ignored() {
    let (_a, mut view) = world(&CODES);
    let plain = result(&mut view, &query(json!({})));
    let blocked = result(
        &mut view,
        &query(json!({"strategy": {"id": "filtered", "version": 1}})),
    );
    // A Filter nothing passes: no instrument enters.
    assert_eq!(blocked["instruments"]["traded"].as_u64(), Some(0));
    assert_eq!(blocked["trades"]["total"].as_u64(), Some(0));
    // A Filter some days pass: fewer trades, never more.
    let rising = result(
        &mut view,
        &query(json!({"strategy": {"id": "rising", "version": 1}})),
    );
    let (all, some) = (
        plain["trades"]["total"].as_u64().unwrap(),
        rising["trades"]["total"].as_u64().unwrap(),
    );
    assert!(some > 0 && some < all, "{some} of {all}");
    // The definition's `max_positions: 1` did not limit the instruments traded at once.
    assert!(plain["instruments"]["traded"].as_u64().unwrap() > 1);
}

#[test]
fn the_cases_are_ordered_by_e_and_capped_by_top() {
    let (_a, mut view) = world(&CODES);
    let r = result(&mut view, &query(json!({"top": 2})));
    let es = |list: &str| -> Vec<f64> {
        r[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["e"].as_f64().unwrap())
            .collect()
    };
    let (worst, best) = (es("worst"), es("best"));
    assert_eq!((worst.len(), best.len()), (2, 2));
    assert!(worst[0] <= worst[1] && best[0] >= best[1] && worst[0] <= best[0]);
    let held = r["d"]["held"].as_u64().unwrap() + r["d"]["not_held"].as_u64().unwrap();
    assert_eq!(
        held,
        r["instruments"]["qualified_at_peak"].as_u64().unwrap()
    );
}

/// The id names what decides the answer (docs/spec/qql.md): not the saved version the
/// definition was read from, nor the comments and spaces of its script.
#[test]
fn the_id_is_of_the_computation_not_of_how_the_strategy_was_written() {
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    let saved = id(&query(json!({})));
    // The same definition from another version of the saved Strategy.
    assert_eq!(
        id(&query(json!({"strategy": {"id": "s", "version": 2}}))),
        saved
    );
    // The same definition written in the query, with a comment and spaces the script ignores.
    let script = lift(&base_definition());
    let inline = |script: &str| query(json!({"strategy": {"definition": {"script": script}}}));
    let plain = id(&inline(&script));
    assert_eq!(
        id(&inline(&format!("# a note\n\n{script}\n# another note\n"))),
        plain
    );
    // What the answer is made of still changes it.
    assert_ne!(
        id(&query(
            json!({"strategy": {"id": "exit_written", "version": 1}})
        )),
        saved
    );
    assert_ne!(id(&query(json!({"parameters": {"w": 4}}))), saved);
    assert_ne!(id(&query(json!({"grade": true}))), saved);
}

#[test]
fn the_id_changes_with_the_query_and_refusals() {
    let a = compile(&query(json!({})), &resolve).unwrap();
    let b = compile(&query(json!({"top": 5})), &resolve).unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.id, compile(&query(json!({})), &resolve).unwrap().id);
    let refused = |extra: Value| compile(&query(extra), &resolve).unwrap_err().code;
    assert_eq!(refused(json!({"top": 0})), "QQL_INVALID_QUERY");
    assert_eq!(refused(json!({"top": 101})), "QQL_INVALID_QUERY");
    assert_eq!(
        refused(json!({"windows": {"sessions": 5}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(json!({"initial_cash": [1000]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(json!({"slippage_bps": null})),
        "PREVIEW_CONDITION_REQUIRED"
    );
}

/// The instrument screen follows each instrument alone and does not apply the Selection
/// (strategy.md §4.3): a Selection that holds for nothing changes none of its answers.
#[test]
fn the_selection_is_not_applied_to_instruments_followed_alone() {
    let (_a, mut view) = world(&CODES);
    let plain = result(&mut view, &query(json!({})));
    let resolve = |strategy: &Value| {
        let mut d = resolve(strategy)?;
        d.definition.selection = Some("s.close < 0".into());
        Ok(d)
    };
    let instruments = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let selected = run(&mut view, &instruments, &scratch.path().join("run")).unwrap();
    assert_eq!(plain, selected);
    assert!(plain["instruments"]["traded"].as_u64().unwrap() > 0);
    // The engine's path (the query's own Settings) leaves it out too.
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let plain = result(&mut view, &query(engine.clone()));
    let instruments = compile(&query(engine), &resolve).unwrap();
    assert!(instruments.uses_engine());
    let selected = run(&mut view, &instruments, &scratch.path().join("engine")).unwrap();
    assert_eq!(plain, selected);
    assert!(plain["instruments"]["traded"].as_u64().unwrap() > 0);
}

/// A half written as the exit1 share is the default half, also when a consolidation shrinks
/// the shares under a lot (the position followed alone starts from the same lots either way).
#[test]
fn a_half_written_as_the_exit1_share_is_the_default_half_across_a_consolidation() {
    let sold_by_exit1 = |ratio: Option<f64>, view: &mut View| {
        let resolve = |strategy: &Value| {
            let mut d = resolve(strategy)?;
            d.definition.exit1 = Some("s.close >= position.entry_price * 1.01".into());
            d.definition.exit1_ratio = ratio;
            Ok(d)
        };
        let instruments = compile(&query(json!({})), &resolve).unwrap();
        let scratch = tempfile::tempdir().unwrap();
        run(view, &instruments, &scratch.path().join("run")).unwrap()
    };
    for at in (30..140).step_by(9) {
        // A 1-for-3 consolidation: two lots (200 shares) become 66 shares, under a lot.
        let (_a, mut view) = world_with_factor(&CODES, Some((CODES[0], at, 3.0)));
        let omitted = sold_by_exit1(None, &mut view);
        let half = sold_by_exit1(Some(0.5), &mut view);
        assert_eq!(omitted, half, "consolidation at {at}");
    }
}

/// The query's own Settings (a budget no trade reaches) run the trades in the engine; the
/// trades followed without it are the same (the costs' arithmetic differs in the last
/// digits; an exit1 sells exactly half, where the engine's lots round).
#[test]
fn the_trades_followed_alone_are_the_engines() {
    let (_a, mut view) = world(&CODES);
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    // An exit1 sells half of the lots, or the share the Strategy gives it (30%, 70%).
    for (exit1, ratio) in [
        (false, None),
        (true, None),
        (true, Some(0.3)),
        (true, Some(0.7)),
    ] {
        let resolve = |strategy: &Value| {
            let mut d = resolve(strategy)?;
            if exit1 {
                d.definition.exit1 = Some("s.close >= position.entry_price * 1.01".into());
                d.definition.exit1_ratio = ratio;
            }
            Ok(d)
        };
        let run_with = |view: &mut View, q: &Value| {
            let instruments = compile(q, &resolve).unwrap();
            let scratch = tempfile::tempdir().unwrap();
            run(view, &instruments, &scratch.path().join("run")).unwrap()
        };
        let with_filter = query(json!({"strategy": {"id": "rising", "version": 1}}));
        let mut with_filter_engine = query(engine.clone());
        with_filter_engine["strategy"] = json!({"id": "rising", "version": 1});
        for (alone, preview) in [
            (&query(json!({})), &query(engine.clone())),
            (&with_filter, &with_filter_engine),
        ] {
            let (a, b) = (run_with(&mut view, alone), run_with(&mut view, preview));
            assert_eq!(a["instruments"], b["instruments"], "exit1: {exit1}");
            assert_eq!(a["trades"], b["trades"], "exit1: {exit1}");
        }
        let alone = run_with(&mut view, &query(json!({})));
        let preview = run_with(&mut view, &query(engine.clone()));
        assert_eq!(alone["instruments"], preview["instruments"]);
        assert_eq!(alone["trades"], preview["trades"]);
        assert_eq!(alone["d"], preview["d"], "exit1: {exit1}");
        let tolerance = if exit1 { 1e-4 } else { 1e-12 };
        for list in ["worst", "best"] {
            let (a, b) = (
                alone[list].as_array().unwrap(),
                preview[list].as_array().unwrap(),
            );
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                for key in ["instrument_id", "first_entry_date", "trades"] {
                    assert_eq!(a[key], b[key], "{list} {key} exit1: {exit1}");
                }
                let close = |key: &str, tolerance: f64| {
                    let (x, y) = (a[key].as_f64().unwrap(), b[key].as_f64().unwrap());
                    assert!(
                        (x - y).abs() <= tolerance * y.abs(),
                        "{key} {x} {y} exit1: {exit1}"
                    );
                };
                close("first_entry_price", 1e-12);
                close("e", tolerance);
            }
        }
    }
}

/// A BUY whose next day is a one-price day at the upper price limit does not fill (user
/// A sale decided on the session before one nobody traded on is not carried over it (K37), by
/// the direct path as by the engine's: the two give the same trades wherever the halt falls,
/// and where the sale was waiting the result is not that of a day off (it fills a session
/// later).
#[test]
fn a_sale_decided_before_a_session_nobody_traded_on_is_not_carried_alike_by_both_paths() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let mut moved = 0;
    for nobody in (20..150).step_by(3) {
        let (_a, mut halt) = world_made(&CODES, None, None, None, Some(nobody));
        let alone = result(&mut halt, &query(json!({})));
        let preview = result(&mut halt, &query(engine.clone()));
        assert_eq!(alone["instruments"], preview["instruments"], "{nobody}");
        assert_eq!(alone["trades"], preview["trades"], "{nobody}");
        for list in ["worst", "best"] {
            let (x, y) = (
                alone[list].as_array().unwrap(),
                preview[list].as_array().unwrap(),
            );
            assert_eq!(x.len(), y.len(), "{list} {nobody}");
            for (x, y) in x.iter().zip(y) {
                for key in ["instrument_id", "first_entry_date", "trades"] {
                    assert_eq!(x[key], y[key], "{list} {key} {nobody}");
                }
                let (p, q) = (
                    x["first_entry_price"].as_f64().unwrap(),
                    y["first_entry_price"].as_f64().unwrap(),
                );
                assert!((p - q).abs() <= 1e-12 * q.abs(), "{list} {p} {q} {nobody}");
            }
        }
        let (_b, mut off) = world_made_on(&CODES, None, None, None, Some(nobody), true);
        if result(&mut off, &query(json!({})))["worst"] != alone["worst"] {
            moved += 1;
        }
    }
    assert!(
        moved > 0,
        "no sale was waiting across a halt: the case is vacuous"
    );
}

/// decision 2026-11-10); the direct path and the engine path agree on it. The same jumps with
/// a range (traded) do fill, so the rule is not vacuous.
#[test]
fn a_buy_on_a_one_price_day_at_the_upper_limit_is_removed_alike_by_both_paths() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let (_a, mut stuck) = world_with(&CODES, None, None, Some(true));
    let (_b, mut traded) = world_with(&CODES, None, None, Some(false));
    let run_in = |view: &mut View, q: &Value| result(view, q);
    let alone = run_in(&mut stuck, &query(json!({})));
    let preview = run_in(&mut stuck, &query(engine.clone()));
    assert_eq!(alone["instruments"], preview["instruments"]);
    assert_eq!(alone["trades"], preview["trades"]);
    for list in ["worst", "best"] {
        let (x, y) = (
            alone[list].as_array().unwrap(),
            preview[list].as_array().unwrap(),
        );
        assert_eq!(x.len(), y.len(), "{list}");
        for (x, y) in x.iter().zip(y) {
            for key in ["instrument_id", "first_entry_date", "trades"] {
                assert_eq!(x[key], y[key], "{list} {key}");
            }
            let (p, q) = (
                x["first_entry_price"].as_f64().unwrap(),
                y["first_entry_price"].as_f64().unwrap(),
            );
            assert!((p - q).abs() <= 1e-12 * q.abs(), "{list} {p} {q}");
        }
    }
    let ran = run_in(&mut traded, &query(json!({})));
    assert_ne!(
        alone["trades"], ran["trades"],
        "the removed buys are visible: {alone} {ran}"
    );
}

/// A fee table, the withheld tax or the query's own Settings keep the engine; otherwise the
/// trades are followed without it.
#[test]
fn the_engine_runs_only_for_a_fee_table_the_tax_or_settings() {
    let engine = |extra: Value| compile(&query(extra), &resolve).unwrap().uses_engine();
    assert!(!engine(json!({})));
    assert!(!engine(json!({"provider": "RATE"})));
    assert!(engine(json!({"provider": "TACHIBANA"})));
    assert!(engine(json!({"provider": "MOOMOO"})));
    assert!(engine(json!({"withholding_tax": true})));
    assert!(!engine(json!({"withholding_tax": false})));
    assert!(engine(json!({"settings": {
        "target_gross_budget_jpy": 1_000_000,
        "minimum_purchasable_lots": 1,
    }})));
}

/// Settings change the answer, so they are in the canonical form and the id, and the form
/// compiles again to the same query (a page re-runs it from the history).
#[test]
fn the_settings_given_are_part_of_the_canonical_query_and_it_compiles_again() {
    let with = |budget: u64, lots: u64| {
        compile(
            &query(json!({"settings": {
                "target_gross_budget_jpy": budget,
                "minimum_purchasable_lots": lots,
            }})),
            &resolve,
        )
        .unwrap()
    };
    let (a, b, c) = (with(1_000_000, 1), with(500_000, 1), with(1_000_000, 5));
    assert_eq!(
        a.canonical["settings"],
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})
    );
    assert!(a.id != b.id && a.id != c.id && b.id != c.id);
    // Omitted: the form of before (no `settings`), so the old ids stay.
    assert!(
        compile(&query(json!({})), &resolve)
            .unwrap()
            .canonical
            .get("settings")
            .is_none()
    );
    for x in [&a, &b, &c] {
        let again = compile(&x.canonical, &resolve).unwrap();
        assert_eq!(again.canonical, x.canonical);
        assert_eq!(again.id, x.id);
        assert!(again.uses_engine());
    }
}

#[test]
fn the_trace_of_an_instrument_has_its_days_and_the_trades_of_its_case() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let all = result(&mut view, &q);
    let first = all["worst"][0].clone();
    let id = first["instrument_id"].as_str().unwrap();
    let instruments = compile(&q, &resolve).unwrap();
    let traced = trace(&mut view, &instruments, id).unwrap();
    let trades = traced["trades"].as_array().unwrap();
    assert_eq!(trades.len() as u64, first["trades"].as_u64().unwrap());
    assert_eq!(trades[0]["buy_date"], first["first_entry_date"]);
    let days = &traced["days"];
    let dates = days["date"].as_array().unwrap();
    for column in ["close", "adj_close", "signal", "condition", "qualified"] {
        assert_eq!(
            days[column].as_array().unwrap().len(),
            dates.len(),
            "{column}"
        );
    }
    // Every buy is the open after a day where the Entry held: the score reached the
    // threshold, the Filter was true, and the instrument was in the universe.
    let threshold = traced["threshold"].as_f64().unwrap();
    for trade in trades {
        let buy = trade["buy_date"].as_str().unwrap();
        let at = dates.iter().position(|d| d == buy).unwrap();
        assert!(at > 0, "a buy on the first day has no signal day");
        assert!(days["signal"][at - 1].as_f64().unwrap() >= threshold);
        assert_eq!(days["condition"][at - 1], json!(true));
        assert_eq!(days["qualified"][at - 1], json!(true));
    }
    // An unknown instrument is refused.
    let error = trace(&mut view, &instruments, "JP_0000").unwrap_err();
    assert_eq!(error.code, "QQL_UNKNOWN_CODE");
}

/// The trace says why an instrument was not in the population on the days it was not: an
/// instrument a Strategy does not name is out for that reason (`MARKET_NOT_SELECTED`), not
/// for the kind of instrument it is, and the named one is in on every day it has a price.
#[test]
fn the_trace_counts_the_days_out_of_the_population_by_the_reason() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({"strategy": {"id": "named", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let outside = trace(&mut view, &instruments, "JP_1303").unwrap();
    let days = &outside["days"];
    let dates = days["date"].as_array().unwrap().len() as u64;
    assert!(dates > 0);
    assert!(
        days["qualified"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q == &json!(false))
    );
    assert_eq!(days["not_qualified"], json!({"MARKET_NOT_SELECTED": dates}));
    // The named instrument: no day is out for being unnamed.
    let named = trace(&mut view, &instruments, "JP_1302").unwrap();
    assert!(
        named["days"]["not_qualified"]
            .get("MARKET_NOT_SELECTED")
            .is_none()
    );
    assert!(
        named["days"]["qualified"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q == &json!(true))
    );
    // A Strategy that names nobody: every day of an instrument in the population is counted
    // as qualified, and the counts add up to the days that were not.
    let all = compile(&query(json!({})), &resolve).unwrap();
    let plain = trace(&mut view, &all, "JP_1303").unwrap();
    let out: u64 = plain["days"]["not_qualified"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_u64().unwrap())
        .sum();
    let not_in = plain["days"]["qualified"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| *q == &json!(false))
        .count() as u64;
    assert_eq!(out, not_in);
}

/// The levels of the roles come with the days, on the axis of the adjusted prices: a level in
/// traded prices is rescaled onto it, so the same line written either way draws the same.
#[test]
fn the_trace_has_the_levels_of_the_roles_on_the_adjusted_axis() {
    const AT: usize = 100;
    let (_a, mut view) = world_with_split(&CODES, Some((CODES[0], AT)));
    let q = query(json!({"strategy": {"id": "levels", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[0][..4]))
        .unwrap()
        .to_owned();
    let traced = trace(&mut view, &instruments, &id).unwrap();
    let levels = traced["levels"].as_array().unwrap();
    let labels: Vec<&str> = levels
        .iter()
        .map(|l| l["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        labels,
        [
            "rolling_mean(s.adj_close, $w)",
            "((rolling_mean(s.adj_close, $w) * s.close) / s.adj_close)",
            "lag(rolling_min(s.adj_close, 3), 1)",
        ]
    );
    assert_eq!(traced["levels_omitted"], json!(0));
    let close: Vec<f64> = traced["days"]["adj_close"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let values = |k: usize| levels[k]["values"].as_array().unwrap();
    for at in 5..close.len() {
        let expected = close[at - 2..=at].iter().sum::<f64>() / 3.0;
        for k in [0, 1] {
            let got = values(k)[at].as_f64().unwrap();
            assert!(
                (got - expected).abs() < 1e-9,
                "line {k}, day {at}: {got} {expected}"
            );
        }
        let low = close[at - 3..at]
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        assert!(
            (values(2)[at].as_f64().unwrap() - low).abs() < 1e-9,
            "day {at}"
        );
    }
}

/// The comparison of an overview: holding works out from its first prices, and QQL's
/// `instruments` does not change.
#[test]
fn an_overview_compares_with_holding() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let plain = qrp_qql::instruments::overview(&mut view, &instruments).unwrap();
    let compare = &plain["compare"];
    assert!(compare.get("random").is_none());
    assert!(compare["hold"]["instruments"].as_u64().unwrap() > 0);
    // The comparison adds to the result, nothing else moves.
    let dir = tempfile::tempdir().unwrap();
    let alone = run(&mut view, &instruments, dir.path()).unwrap();
    assert!(alone.get("compare").is_none());
    assert_eq!(plain["e"], alone["e"]);
    assert_eq!(plain["worst"], alone["worst"]);
}

/// Holding from the first qualified day: the next open, with the query's costs, to the last close.
#[test]
fn holding_is_the_next_open_to_the_last_close_with_costs() {
    let code = CODES[0];
    let (_a, mut view) = world(&[code]);
    let q = query(
        json!({"strategy": {"id": "s", "version": 1}, "period": {"from": "2024-03-01", "to": "2024-08-30"}, "slippage_bps": 0.0, "commission_rate": 0.0}),
    );
    let instruments = compile(&q, &resolve).unwrap();
    let id = view.instrument_ids().next().unwrap().to_owned();
    let days = trace(&mut view, &instruments, &id).unwrap();
    let (dates, qualified, opens, closes) = (
        days["days"]["date"].as_array().unwrap(),
        days["days"]["qualified"].as_array().unwrap(),
        days["days"]["adj_open"].as_array().unwrap(),
        days["days"]["adj_close"].as_array().unwrap(),
    );
    let first = qualified.iter().position(|q| q == &json!(true)).unwrap();
    assert!(first + 1 < dates.len());
    let expected = closes.last().unwrap().as_f64().unwrap() / opens[first + 1].as_f64().unwrap();
    let got = qrp_qql::instruments::overview(&mut view, &instruments).unwrap();
    let median = got["compare"]["hold"]["distribution"]["median"]
        .as_f64()
        .unwrap();
    assert!((median - expected).abs() < 1e-9, "{median} {expected}");
}

/// An Exit Signal sells as the same Exit written by hand does, and comes with the days.
#[test]
fn an_exit_signal_trades_as_the_written_exit_and_shows_on_the_trace() {
    let (_a, mut view) = world(&CODES);
    let run = |view: &mut View, id: &str, code: &str| {
        let q = query(json!({"strategy": {"id": id, "version": 1}}));
        trace(view, &compile(&q, &resolve).unwrap(), code).unwrap()
    };
    let code = view.instrument_ids().next().unwrap().to_owned();
    let signal = run(&mut view, "exit_signal", &code);
    let written = run(&mut view, "exit_written", &code);
    assert!(!signal["trades"].as_array().unwrap().is_empty());
    assert_eq!(signal["trades"], written["trades"]);
    assert_eq!(signal["exit_threshold"], json!(0.6));
    assert_eq!(written["exit_threshold"], Value::Null);
    let values = signal["days"]["exit_signal"].as_array().unwrap();
    assert_eq!(
        values.len(),
        signal["days"]["date"].as_array().unwrap().len()
    );
    assert!(values.iter().any(Value::is_number));
    assert!(
        written["days"]["exit_signal"]
            .as_array()
            .unwrap()
            .iter()
            .all(Value::is_null)
    );
}

/// The period's start is chosen for the roles; a line that reads further back starts the trace
/// where its history is complete instead of refusing the chart.
#[test]
fn the_trace_starts_where_a_level_has_its_history() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({
        "strategy": {"id": "late_level", "version": 1},
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
    }));
    let instruments = compile(&q, &resolve).unwrap();
    let id = view.instrument_ids().next().unwrap().to_owned();
    let traced = trace(&mut view, &instruments, &id).unwrap();
    // The 20th session of the calendar, the first with a 20-day mean.
    assert_eq!(traced["period"]["from"], json!("2024-01-26"));
    assert_eq!(traced["days"]["date"][0], json!("2024-01-26"));
    assert!(traced["levels"][0]["values"][0].is_number());
}

/// A split steps the traded close and leaves the adjusted close continuous (the chart draws
/// the adjusted one); the trades' returns do not see the split.
#[test]
fn the_trace_of_a_split_instrument_has_a_continuous_adjusted_close() {
    const AT: usize = 100;
    let (_a, mut view) = world_with_split(&CODES, Some((CODES[0], AT)));
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[0][..4]))
        .unwrap()
        .to_owned();
    let traced = trace(&mut view, &instruments, &id).unwrap();
    let days = &traced["days"];
    let column = |name: &str| -> Vec<f64> {
        days[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect()
    };
    let (raw, adjusted) = (column("close"), column("adj_close"));
    // The split day is where the traded close falls the most.
    let ratio = |c: &[f64], i: usize| c[i] / c[i - 1];
    let split_day = (1..raw.len())
        .min_by(|a, b| ratio(&raw, *a).total_cmp(&ratio(&raw, *b)))
        .unwrap();
    assert!(
        ratio(&raw, split_day) < 0.7,
        "the traded close halves: {}",
        ratio(&raw, split_day)
    );
    assert!(
        ratio(&adjusted, split_day) > 0.8,
        "the adjusted close does not: {}",
        ratio(&adjusted, split_day)
    );
}

/// The EMA of `values` as the DSL's `ema(x, span, start=first)`: the first `span` known values'
/// plain average at the span-th, then `(1 - a) * previous + a * x`, a = 2 / (span + 1); nothing
/// before. (Values are known from `from`: NaN is unknown, and the average starts there.)
fn reference_ema(values: &[f64], span: usize) -> Vec<f64> {
    let known: Vec<usize> = (0..values.len())
        .filter(|&i| values[i].is_finite())
        .collect();
    let mut out = vec![f64::NAN; values.len()];
    if known.len() < span {
        return out;
    }
    let alpha = 2.0 / (span as f64 + 1.0);
    let seed_at = known[span - 1];
    out[seed_at] = known[..span].iter().map(|&i| values[i]).sum::<f64>() / span as f64;
    let mut previous = out[seed_at];
    for &i in &known[span..] {
        previous = (1.0 - alpha) * previous + alpha * values[i];
        out[i] = previous;
    }
    out
}

/// The MACD written as chart statements (the averages on the price axis, the line with its
/// signal and the histogram in a pane) is the EMAs of the DSL on the trace's days: the
/// averages start at the first stored session, a few sessions before the trace's first day.
#[test]
fn the_macd_written_as_chart_statements_is_the_dsl_emas() {
    use qrp_qql::instruments::charts;
    let (_a, mut view) = world(&CODES);
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[1][..4]))
        .unwrap()
        .to_owned();
    let traced = trace(&mut view, &instruments, &id).unwrap();
    // A chart statement does not change the trace: it has no MACD, and no chart.
    assert!(traced.get("macd").is_none() && traced.get("charts").is_none());
    let dates = traced["days"]["date"].as_array().unwrap();
    let day = |i: usize| day(dates[i].as_str().unwrap());
    let drawn = charts(
        &view,
        &chart_plans(MACD_CHARTS),
        &id,
        day(0),
        day(dates.len() - 1),
    )
    .unwrap();
    assert_eq!(drawn["days"], traced["days"]["date"]);
    let column = |value: &Value| -> Vec<f64> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap_or(f64::NAN))
            .collect()
    };
    let skipped = 5;
    assert_eq!(
        dates[0],
        json!("2024-01-08"),
        "the trace starts after the stored history"
    );
    let k = 1.0;
    let path = |t: usize| {
        100.0 * (k + 1.0)
            + (t as f64 * (0.37 + k * 0.11)).sin() * 8.0
            + (t as f64) * (k + 1.0) * 0.05
    };
    let shown = column(&traced["days"]["adj_close"]);
    for (i, c) in shown.iter().enumerate() {
        assert!(
            (c - path(skipped + i)).abs() < 1e-9,
            "the fixture's path, day {i}"
        );
    }
    let close: Vec<f64> = (0..skipped + shown.len()).map(path).collect();
    let (fast, slow) = (reference_ema(&close, 12), reference_ema(&close, 26));
    let line: Vec<f64> = fast.iter().zip(&slow).map(|(f, s)| f - s).collect();
    let signal = reference_ema(&line, 9);
    let hist: Vec<f64> = line.iter().zip(&signal).map(|(m, s)| m - s).collect();
    let (overlay, pane) = (&drawn["charts"][0], &drawn["charts"][1]);
    let named = |chart: &Value, name: &str| {
        let line = chart["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap();
        column(&line["values"])
    };
    for (name, got, expected) in [
        ("ema_fast", named(overlay, "ema_fast"), &fast),
        ("ema_slow", named(overlay, "ema_slow"), &slow),
        ("macd_line", named(pane, "macd_line"), &line),
        ("macd_signal", named(pane, "macd_signal"), &signal),
        ("macd_hist", column(&pane["bars"]["values"]), &hist),
    ] {
        let expected = &expected[skipped..];
        assert_eq!(got.len(), dates.len(), "{name}");
        for (t, (g, e)) in got.iter().zip(expected).enumerate() {
            assert_eq!(g.is_nan(), e.is_nan(), "{name} day {t}: known or not");
            assert!(
                g.is_nan() || (g - e).abs() < 1e-9,
                "{name} day {t}: {g} {e}"
            );
        }
    }
    // Known where the slow average and then the signal have their seeds: 26 days, then 9 more
    // of the line.
    let slow_shown = named(overlay, "ema_slow");
    assert!(slow_shown[24 - skipped].is_nan() && slow_shown[25 - skipped].is_finite());
    let signal_shown = named(pane, "macd_signal");
    assert!(signal_shown[32 - skipped].is_nan() && signal_shown[33 - skipped].is_finite());
}

/// A trace evaluates the roots for the instrument alone, which gives the answer of evaluating
/// every instrument: roots that read no other instrument read none, and roots that rank the
/// instruments among each other (`ranked`) still compute the ranks over all of them.
#[test]
fn the_trace_of_one_instrument_alone_is_the_one_of_all() {
    use qrp_qql::instruments::trace_all_instruments;
    let (_a, mut view) = world(&CODES);
    for strategy in [
        "s",
        "rising",
        "exit_signal",
        "late_level",
        "levels",
        "ranked",
    ] {
        let q = query(json!({"strategy": {"id": strategy, "version": 1}}));
        let instruments = compile(&q, &resolve).unwrap();
        for code in CODES {
            let id = view
                .instrument_ids()
                .find(|id| id.contains(&code[..4]))
                .unwrap()
                .to_owned();
            let alone = trace(&mut view, &instruments, &id).unwrap();
            let all = trace_all_instruments(&mut view, &instruments, &id).unwrap();
            assert_eq!(alone, all, "{strategy} {id}");
        }
    }
}

/// A trade of the trace: fill day, the buy price (traded, slippage in), the sales' days and prices.
type Trade = (usize, f64, Vec<(usize, f64)>);

/// A trade's figures recomputed, to be listed as the grade lists them.
#[derive(Debug)]
struct Row {
    ret: f64,
    id: String,
    fill: usize,
    drawdown: f64,
    runup: f64,
    score: f64,
    days: usize,
    buy: f64,
}

/// One instrument's days and trades as `trace` gives them, for the reference of the grade.
struct Followed {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    qualified: Vec<bool>,
    /// The Entry held on the day (qualified, the score at the threshold, the Filter true).
    signal: Vec<bool>,
    /// The trades.
    trades: Vec<Trade>,
}

fn followed(view: &mut View, q: &Value, id: &str) -> Followed {
    let instruments = compile(q, &resolve).unwrap();
    let traced = trace(view, &instruments, id).unwrap();
    let days = &traced["days"];
    let dates = days["date"].as_array().unwrap();
    let column = |name: &str| -> Vec<f64> {
        days[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap_or(f64::NAN))
            .collect()
    };
    let threshold = traced["threshold"].as_f64().unwrap();
    let qualified: Vec<bool> = days["qualified"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v == &json!(true))
        .collect();
    let (score, close) = (column("signal"), column("adj_close"));
    let signal = (0..dates.len())
        .map(|t| {
            qualified[t]
                && close[t].is_finite()
                && score[t] >= threshold
                && days["condition"][t] == json!(true)
        })
        .collect();
    let at = |date: &Value| dates.iter().position(|d| d == date).unwrap();
    let trades = traced["trades"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                at(&t["buy_date"]),
                t["buy_price"].as_f64().unwrap(),
                t["sells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| (at(&s["date"]), s["price"].as_f64().unwrap()))
                    .collect(),
            )
        })
        .collect();
    Followed {
        open: column("adj_open"),
        high: column("adj_high"),
        low: column("adj_low"),
        close,
        qualified,
        signal,
        trades,
    }
}

fn moments(values: &[f64]) -> (usize, f64) {
    let known: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    (known.len(), known.iter().sum::<f64>() / known.len() as f64)
}

fn assert_distribution(got: &Value, expected: &[f64], what: &str) {
    let (count, mean) = moments(expected);
    assert_eq!(got["count"].as_u64().unwrap() as usize, count, "{what}");
    if count > 0 {
        let got_mean = got["mean"].as_f64().unwrap();
        assert!((got_mean - mean).abs() < 1e-9, "{what}: {got_mean} {mean}");
    }
}

/// The Entry's grade is the forward returns of the days the Entry held, apart from the Exit and
/// the position, against the same day's qualified instruments; the Exit's grade is the trades
/// the run made, each also sold at fixed sessions or held. Recomputed here from the traces.
#[test]
fn the_grade_of_the_entry_and_the_exit_is_recomputed_from_the_traces() {
    for strategy in ["s", "rising"] {
        let (_a, mut view) = world(&CODES);
        let q = graded(json!({"strategy": {"id": strategy, "version": 1}}));
        let result = result(&mut view, &q);
        let grade = &result["grade"];
        let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
        let traces: Vec<Followed> = ids.iter().map(|id| followed(&mut view, &q, id)).collect();
        let (commission, slippage) = (0.001, 5.0 / 10_000.0);
        let keep = (1.0 - slippage) * (1.0 - commission) / (1.0 + commission);

        // The Entry.
        let entry = &grade["entry"];
        let sessions = traces[0].open.len();
        let qualified_days: usize = traces
            .iter()
            .map(|f| f.qualified.iter().filter(|q| **q).count())
            .sum();
        let lit_days: usize = traces
            .iter()
            .map(|f| f.signal.iter().filter(|s| **s).count())
            .sum();
        assert!(lit_days > 10, "the fixture signals: {strategy}");
        assert_eq!(
            entry["qualified_days"].as_u64().unwrap() as usize,
            qualified_days
        );
        assert_eq!(entry["lit_days"].as_u64().unwrap() as usize, lit_days);
        let mut gaps = Vec::new();
        for f in &traces {
            for t in 0..sessions - 1 {
                if f.signal[t] && f.open[t + 1] > 0.0 {
                    gaps.push(f.open[t + 1] / f.close[t] - 1.0);
                }
            }
        }
        assert_distribution(&entry["gap"], &gaps, "gap");
        for (at, h) in [3_usize, 5, 10, 20].into_iter().enumerate() {
            let want = &entry["horizons"][at];
            assert_eq!(want["h"], h);
            let (mut returns, mut excess, mut drawdown, mut runup, mut pool_means) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for t in 0..sessions.saturating_sub(h) {
                // The same day's qualified instruments' average return.
                let pool: Vec<f64> = traces
                    .iter()
                    .filter(|f| f.qualified[t] && f.close[t].is_finite())
                    .filter(|f| f.open[t + 1] > 0.0 && f.close[t + h].is_finite())
                    .map(|f| f.close[t + h] / f.open[t + 1] - 1.0)
                    .collect();
                for f in &traces {
                    if !f.signal[t]
                        || !(f.open[t + 1].is_finite() && f.open[t + 1] > 0.0)
                        || !f.close[t + h].is_finite()
                    {
                        continue;
                    }
                    let value = f.close[t + h] / f.open[t + 1] - 1.0;
                    let mean = pool.iter().sum::<f64>() / pool.len() as f64;
                    returns.push(value);
                    excess.push(value - mean);
                    pool_means.push(mean);
                    let lows = f.low[t + 1..=t + h]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite());
                    let highs = f.high[t + 1..=t + h]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite());
                    drawdown.push(lows.fold(f64::INFINITY, f64::min) / f.open[t + 1] - 1.0);
                    runup.push(highs.fold(f64::NEG_INFINITY, f64::max) / f.open[t + 1] - 1.0);
                }
            }
            assert!(returns.len() > 5, "h={h}");
            assert_distribution(&want["return"], &returns, "return");
            assert_distribution(&want["excess"], &excess, "excess");
            assert_distribution(&want["max_drawdown"], &drawdown, "drawdown");
            assert_distribution(&want["max_runup"], &runup, "runup");
            let (_, pool_mean) = moments(&pool_means);
            assert!((want["same_day_mean"].as_f64().unwrap() - pool_mean).abs() < 1e-9);
            // The drawdown is no more than 0 from an open inside the day's range; the run-up no less.
            assert!(want["max_drawdown"]["max"].as_f64().unwrap() <= 1e-12);
            assert!(want["max_runup"]["min"].as_f64().unwrap() >= -1e-12);
        }

        // The Exit.
        let exit = &grade["exit"];
        let mut actual = Vec::new();
        let mut all_returns = Vec::new();
        let mut versus_high = Vec::new();
        let mut days_held = Vec::new();
        let (mut drawdowns, mut runups) = (Vec::new(), Vec::new());
        let mut fixed: [Vec<f64>; 4] = Default::default();
        let mut fixed_diff: [Vec<f64>; 4] = Default::default();
        let mut hold = Vec::new();
        let mut hold_diff = Vec::new();
        let mut after: [Vec<f64>; 4] = Default::default();
        let (mut closed, mut total) = (0, 0);
        for f in &traces {
            let last = f
                .close
                .iter()
                .rev()
                .find(|c| c.is_finite())
                .copied()
                .unwrap();
            for (fill, buy, sells) in &f.trades {
                total += 1;
                let entry_price = buy;
                let ended = sells.last();
                let ret = match ended {
                    Some((_, sell)) => sell / buy * (1.0 - commission) / (1.0 + commission) - 1.0,
                    None => last / buy / (1.0 + commission) - 1.0,
                };
                all_returns.push(ret);
                let end = ended.map_or(sessions - 1, |(at, _)| *at);
                // The extremes of the position over its fill price: through the day before
                // the sale, or the last day while it is held.
                let through = ended.map_or(sessions, |(at, _)| *at);
                let (mut lowest, mut highest) = (f64::INFINITY, f64::NEG_INFINITY);
                for day in *fill..through {
                    if f.low[day].is_finite() {
                        lowest = lowest.min(f.low[day]);
                    }
                    if f.high[day].is_finite() {
                        highest = highest.max(f.high[day]);
                    }
                }
                drawdowns.push(lowest / buy - 1.0);
                runups.push(highest / buy - 1.0);
                days_held.push((end - fill) as f64);
                if let Some((sale, sell)) = ended {
                    closed += 1;
                    actual.push(ret);
                    let high = f.high[*fill..*sale]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .fold(f64::NEG_INFINITY, f64::max);
                    // The sale's open (adjusted, no slippage) over the highest high.
                    versus_high.push(f.open[*sale] / high);
                    let _ = sell;
                    for (at, h) in [3_usize, 5, 10, 20].into_iter().enumerate() {
                        if sale + h < sessions && f.close[sale + h].is_finite() {
                            after[at].push(f.close[sale + h] / f.open[*sale] - 1.0);
                        }
                    }
                }
                for (at, h) in [3_usize, 5, 10, 20].into_iter().enumerate() {
                    if fill + h < sessions && f.open[fill + h] > 0.0 {
                        let alt = f.open[fill + h] / entry_price * keep - 1.0;
                        fixed[at].push(alt);
                        if ended.is_some() {
                            fixed_diff[at].push(ret - alt);
                        }
                    }
                }
                let alt = last / buy / (1.0 + commission) - 1.0;
                hold.push(alt);
                if ended.is_some() {
                    hold_diff.push(ret - alt);
                }
            }
        }
        assert!(
            closed > 3 && total >= closed,
            "{strategy}: {closed} {total}"
        );
        assert_eq!(exit["trades"]["total"].as_u64().unwrap() as usize, total);
        assert_eq!(exit["trades"]["total"], result["trades"]["total"]);
        assert_eq!(exit["trades"]["closed"].as_u64().unwrap() as usize, closed);
        assert_distribution(&exit["closed"]["return"], &actual, "closed return");
        assert_distribution(&exit["all_trades"]["return"], &all_returns, "all return");
        assert_distribution(&exit["all_trades"]["days"], &days_held, "days");
        assert_distribution(
            &exit["all_trades"]["max_drawdown"],
            &drawdowns,
            "trade drawdown",
        );
        assert_distribution(&exit["all_trades"]["max_runup"], &runups, "trade runup");
        assert_distribution(
            &exit["closed"]["sale_over_high"],
            &versus_high,
            "sale over high",
        );
        for (at, h) in [3_usize, 5, 10, 20].into_iter().enumerate() {
            let fixed_at = &exit["fixed_days"][at];
            assert_eq!(fixed_at["h"], h);
            assert_distribution(&fixed_at["return"], &fixed[at], "fixed");
            assert_distribution(&fixed_at["actual_minus"], &fixed_diff[at], "fixed diff");
            let moves = &exit["closed"]["after"][at];
            assert_eq!(moves["h"], h);
            assert_distribution(&moves["move"], &after[at], "after");
        }
        assert_distribution(&exit["hold"]["return"], &hold, "hold");
        assert_distribution(&exit["hold"]["actual_minus"], &hold_diff, "hold diff");
        // The worst and best trades: ordered by return, with the instrument, the days and the score.
        let mut rows: Vec<Row> = Vec::new();
        for (f, id) in traces.iter().zip(&ids) {
            let score: Vec<f64> = {
                let traced = trace(&mut view, &compile(&q, &resolve).unwrap(), id).unwrap();
                traced["days"]["signal"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap_or(f64::NAN))
                    .collect()
            };
            let last = f
                .close
                .iter()
                .rev()
                .find(|c| c.is_finite())
                .copied()
                .unwrap();
            for (fill, buy, sells) in &f.trades {
                let ended = sells.last();
                let ret = match ended {
                    Some((_, sell)) => sell / buy * (1.0 - commission) / (1.0 + commission) - 1.0,
                    None => last / buy / (1.0 + commission) - 1.0,
                };
                let through = ended.map_or(sessions, |(at, _)| *at);
                let lowest = f.low[*fill..through]
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                let highest = f.high[*fill..through]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                let end = ended.map_or(sessions - 1, |(at, _)| *at);
                rows.push(Row {
                    ret,
                    id: id.clone(),
                    fill: *fill,
                    drawdown: lowest / buy - 1.0,
                    runup: highest / buy - 1.0,
                    score: score[fill - 1],
                    days: end - fill,
                    buy: *buy,
                });
            }
        }
        rows.sort_by(|a, b| {
            a.ret
                .total_cmp(&b.ret)
                .then(a.id.cmp(&b.id))
                .then(a.fill.cmp(&b.fill))
        });
        let top = result["worst"].as_array().unwrap().len().min(5);
        assert!(top > 0);
        let few = graded(json!({"strategy": {"id": strategy, "version": 1}, "top": 5}));
        let few = self::result(&mut view, &few);
        let dates: Vec<String> = {
            let traced = trace(&mut view, &compile(&q, &resolve).unwrap(), &ids[0]).unwrap();
            traced["days"]["date"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d.as_str().unwrap().to_owned())
                .collect()
        };
        for (listed, wanted) in [
            (
                &few["grade"]["exit"]["worst"],
                rows.iter().take(5).collect::<Vec<_>>(),
            ),
            (
                &few["grade"]["exit"]["best"],
                rows.iter().rev().take(5).collect::<Vec<_>>(),
            ),
        ] {
            let listed = listed.as_array().unwrap();
            assert_eq!(listed.len(), wanted.len().min(5), "{strategy}");
            for (got, want) in listed.iter().zip(&wanted) {
                assert!(
                    (got["return"].as_f64().unwrap() - want.ret).abs() < 1e-9,
                    "{got} {want:?}"
                );
                assert_eq!(got["buy_date"], dates[want.fill].as_str());
                assert!((got["max_drawdown"].as_f64().unwrap() - want.drawdown).abs() < 1e-9);
                assert!((got["max_runup"].as_f64().unwrap() - want.runup).abs() < 1e-9);
                assert!((got["entry_score"].as_f64().unwrap() - want.score).abs() < 1e-9);
                assert_eq!(got["days"].as_u64().unwrap() as usize, want.days);
                assert!((got["buy_price"].as_f64().unwrap() - want.buy).abs() < 1e-9);
            }
        }
        // E is the product of a trade's multiples; with one trade each it is the trade's.
        let e_mean_check = result["e"]["distribution"]["count"].as_u64().unwrap();
        assert!(e_mean_check > 0);
    }
}

/// The grade belongs to the instrument-by-instrument run: the overview gives the one `run`
/// gives, and a query that runs in the engine has none.
#[test]
fn the_grade_is_the_followed_runs_and_the_engines_query_has_none() {
    let (_a, mut view) = world(&CODES);
    let q = graded(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let alone = run(&mut view, &instruments, dir.path()).unwrap();
    assert!(
        alone["grade"]["entry"]["horizons"]
            .as_array()
            .unwrap()
            .len()
            == 4
    );
    let plain = qrp_qql::instruments::overview(&mut view, &instruments).unwrap();
    assert_eq!(plain["grade"], alone["grade"]);
    // The same query again gives the same grade.
    let again = run(&mut view, &instruments, dir.path()).unwrap();
    assert_eq!(again["grade"], alone["grade"]);
    // With Settings the trades are a Preview's, which the grade does not follow.
    let engine = graded(json!({
        "strategy": {"id": "rising", "version": 1},
        "settings": {"target_gross_budget_jpy": 1_000_000_000u64, "minimum_purchasable_lots": 1},
    }));
    let engine = compile(&engine, &resolve).unwrap();
    assert!(engine.uses_engine());
    let scratch = tempfile::tempdir().unwrap();
    let got = run(&mut view, &engine, &scratch.path().join("run")).unwrap();
    assert!(got.get("grade").is_none());
}

/// A trade that sold its first stage (exit1) is told so, sold out or still held: the counts and the
/// listed trades agree with the traces' sales.
#[test]
fn the_grade_counts_the_trades_that_sold_a_first_stage() {
    let (_a, mut view) = world(&CODES);
    let q = graded(json!({"strategy": {"id": "staged", "version": 1}}));
    let got = result(&mut view, &q);
    let instruments = compile(&q, &resolve).unwrap();
    let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
    let (mut closed_staged, mut staged_dates) = (0_u64, Vec::new());
    for id in &ids {
        let traced = trace(&mut view, &instruments, id).unwrap();
        for t in traced["trades"].as_array().unwrap() {
            let sells = t["sells"].as_array().unwrap();
            let staged = sells.iter().any(|s| s["all"] == json!(false));
            if staged {
                staged_dates.push((id.clone(), t["buy_date"].clone()));
                closed_staged += u64::from(sells.iter().any(|s| s["all"] == json!(true)));
            }
        }
    }
    let trades = &got["grade"]["exit"]["trades"];
    assert!(closed_staged > 0, "the fixture sells a first stage");
    assert_eq!(trades["first_stage"].as_u64().unwrap(), closed_staged);
    // Every listed trade says whether it sold a first stage, as its trace does.
    let few = result(
        &mut view,
        &graded(json!({"strategy": {"id": "staged", "version": 1}, "top": 100})),
    );
    for key in ["worst", "best"] {
        for t in few["grade"]["exit"][key].as_array().unwrap() {
            let said = staged_dates.contains(&(
                t["instrument_id"].as_str().unwrap().to_owned(),
                t["buy_date"].clone(),
            ));
            assert_eq!(t["first_stage"] == json!(true), said, "{t}");
        }
    }
}

/// An instrument whose price rows stopped before the end of the period is held to the end at its
/// last known close, as `e` and the engine do: its trades are in the hold-to-the-end summaries.
#[test]
fn the_grade_holds_an_instrument_whose_price_rows_stopped_at_its_last_close() {
    let ended = CODES[1];
    let (_a, mut view) = world_with(&CODES, None, Some((ended, 140)), None);
    let q = graded(json!({"strategy": {"id": "s", "version": 1}}));
    let got = result(&mut view, &q);
    let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
    let (mut total, mut of_ended) = (0_u64, 0_u64);
    for id in &ids {
        let n = followed(&mut view, &q, id).trades.len() as u64;
        total += n;
        if id.contains(&ended[..4]) {
            of_ended = n;
        }
    }
    assert!(of_ended > 0, "the fixture trades the instrument that ends");
    let exit = &got["grade"]["exit"];
    assert_eq!(exit["trades"]["total"].as_u64().unwrap(), total);
    assert_eq!(
        exit["hold"]["return"]["count"].as_u64().unwrap(),
        total,
        "{}",
        exit["hold"]
    );
}

/// The grade costs a good part of the run again, so it is asked for with `grade: true`: without it
/// the result has none and the query is the one it was before (same id); asked for, it is in the
/// canonical form a re-run is built from.
#[test]
fn the_grade_is_asked_for() {
    let (_a, mut view) = world(&CODES);
    let plain_query = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let plain = compile(&plain_query, &resolve).unwrap();
    assert!(plain.canonical.get("grade").is_none());
    let scratch = tempfile::tempdir().unwrap();
    let without = run(&mut view, &plain, &scratch.path().join("a")).unwrap();
    assert!(without.get("grade").is_none());
    // false and null are the same query as none.
    for given in [json!(false), json!(null)] {
        let mut q = plain_query.clone();
        q["grade"] = given;
        assert_eq!(compile(&q, &resolve).unwrap().id, plain.id);
    }
    let asked = compile(
        &graded(json!({"strategy": {"id": "rising", "version": 1}})),
        &resolve,
    )
    .unwrap();
    assert_eq!(asked.canonical["grade"], json!(true));
    assert_ne!(asked.id, plain.id);
    let with = run(&mut view, &asked, &scratch.path().join("b")).unwrap();
    assert!(with["grade"]["entry"].is_object());
    // The rest of the answer is the same; a re-run from the canonical form grades again.
    for key in ["e", "d", "instruments", "trades", "worst", "best"] {
        assert_eq!(with[key], without[key], "{key}");
    }
    let again = compile(&asked.canonical, &resolve).unwrap();
    assert_eq!(again.id, asked.id);
    // Only true or false.
    let mut wrong = plain_query.clone();
    wrong["grade"] = json!("yes");
    assert_eq!(
        compile(&wrong, &resolve).unwrap_err().code,
        "QQL_INVALID_QUERY"
    );
}

/// The default definition of `resolve`, written out as a query carries an unsaved one; `extra`
/// replaces its `entry`, `exit`, `filter` or `exit1` expression.
fn written(extra: Value) -> Value {
    let mut definition = base_definition();
    let text = |key: &str| extra[key].as_str().map(str::to_owned);
    if let Some(entry) = text("entry") {
        definition.entry = entry;
    }
    if let Some(exit) = text("exit") {
        definition.exit = exit;
    }
    if let Some(filter) = text("filter") {
        definition.filter = Some(filter);
    }
    if let Some(exit1) = text("exit1") {
        definition.exit1 = Some(exit1);
    }
    json!({"definition": {
        "script": lift(&definition),
    }})
}

/// The script of the default definition with `extra` replacing its expressions (a variant's
/// patch).
fn script_with(extra: Value) -> Value {
    json!({"script": written(extra)["definition"]["script"]})
}

fn trades_of(result: &Value) -> Vec<Value> {
    result["trade_list"]["rows"].as_array().unwrap().clone()
}

#[test]
fn a_definition_written_in_the_query_runs_as_the_saved_version_does() {
    let (_a, mut view) = world(&CODES);
    let saved = result(&mut view, &query(json!({})));
    let unsaved = result(&mut view, &query(json!({"strategy": written(json!({}))})));
    assert_eq!(saved, unsaved);
    // Another Exit is another answer.
    let other = result(
        &mut view,
        &query(json!({"strategy": written(json!({"exit": "position.bars_held >= 2"}))})),
    );
    assert_ne!(saved["e"], other["e"]);
}

#[test]
fn the_trades_listed_are_the_trades_followed() {
    let (_a, mut view) = world(&CODES);
    let plain = result(&mut view, &query(json!({})));
    assert!(plain.get("trade_list").is_none(), "only when asked for");
    let listed = result(
        &mut view,
        &query(json!({"trade_list": {"limit": 10000, "exit_terms": true}})),
    );
    // Asking for the list changes nothing else.
    let mut without = listed.clone();
    without.as_object_mut().unwrap().remove("trade_list");
    assert_eq!(without, plain);
    let rows = trades_of(&listed);
    assert_eq!(
        rows.len() as u64,
        plain["trades"]["total"].as_u64().unwrap(),
        "{listed}"
    );
    assert_eq!(listed["trade_list"]["total"], json!(rows.len()));
    assert_eq!(listed["trade_list"]["truncated"], json!(false));
    // An instrument's trades multiply to its E.
    for case in plain["worst"].as_array().unwrap() {
        let id = case["instrument_id"].as_str().unwrap();
        let growth: f64 = rows
            .iter()
            .filter(|r| r["instrument_id"] == id)
            .map(|r| 1.0 + r["return"].as_f64().unwrap())
            .product();
        let e = case["e"].as_f64().unwrap();
        assert!((growth - e).abs() < 1e-9 * e.max(1.0), "{id}: {growth} {e}");
    }
    let terms = listed["trade_list"]["exit_terms"]
        .as_array()
        .unwrap_or_else(|| panic!("{}", listed["trade_list"]["exit_terms_unavailable"]));
    assert_eq!(terms.len(), 2, "{listed}");
    let mut sold = 0;
    for row in &rows {
        assert!(row["sessions"].as_u64().is_some());
        if row["open"] == true {
            assert_eq!(row["exit"], "OPEN");
            assert!(row["sell_date"].is_null());
            continue;
        }
        sold += 1;
        assert_eq!(row["exit"], "EXIT");
        assert!(row["sell_date"].as_str() > row["buy_date"].as_str());
        let hit: Vec<u64> = row["exit_terms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_u64().unwrap())
            .collect();
        assert!(!hit.is_empty(), "a sale has the term that sold it: {row}");
        // The second term is `position.bars_held >= 6`: sold by it alone, six bars were held.
        if hit == [1] {
            assert!(row["sessions"].as_u64().unwrap() >= 6, "{row}");
        }
    }
    assert!(sold > 0, "the fixture sells");
}

#[test]
fn the_trade_list_is_paged_and_ordered() {
    let (_a, mut view) = world(&CODES);
    let all = result(
        &mut view,
        &query(json!({"trade_list": {"limit": 10000, "order_by": "return desc"}})),
    );
    let rows = trades_of(&all);
    assert!(rows.len() > 4);
    let returns: Vec<f64> = rows.iter().map(|r| r["return"].as_f64().unwrap()).collect();
    assert!(returns.windows(2).all(|w| w[0] >= w[1]));
    let page = result(
        &mut view,
        &query(json!({"trade_list": {"limit": 3, "offset": 2, "order_by": "return desc"}})),
    );
    assert_eq!(trades_of(&page), rows[2..5].to_vec());
    assert_eq!(page["trade_list"]["truncated"], json!(true));
    assert_eq!(page["trade_list"]["total"], json!(rows.len()));
    let by_days = result(
        &mut view,
        &query(json!({"trade_list": {"limit": 10000, "order_by": "days"}})),
    );
    let days: Vec<u64> = trades_of(&by_days)
        .iter()
        .map(|r| r["sessions"].as_u64().unwrap())
        .collect();
    assert!(days.windows(2).all(|w| w[0] <= w[1]));
}

/// Each trade row tells how far the position went against and for it: the lowest low and the
/// highest high since the fill over the fill's price (as the grade's `all_trades`), and the
/// lowest close. Recomputed from the traces, and equal to the grade's figures for the same
/// trades.
#[test]
fn the_trade_rows_tell_the_lowest_and_the_highest_the_position_reached() {
    for strategy in ["s", "rising"] {
        let (_a, mut view) = world(&CODES);
        let q = graded(json!({
            "strategy": {"id": strategy, "version": 1},
            "trade_list": {"limit": 10000},
        }));
        let out = result(&mut view, &q);
        let rows = trades_of(&out);
        assert!(rows.len() > 4, "{strategy}");
        let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
        let mut checked = 0;
        let (mut drawdowns, mut runups) = (Vec::new(), Vec::new());
        for id in &ids {
            let f = followed(&mut view, &q, id);
            let sessions = f.open.len();
            let mine: Vec<&Value> = rows
                .iter()
                .filter(|r| r["instrument_id"] == json!(id))
                .collect();
            assert_eq!(mine.len(), f.trades.len(), "{strategy} {id}");
            for ((fill, buy, sells), row) in f.trades.iter().zip(&mine) {
                // Through the session before the sale fills, or the last session while held.
                let through = sells.last().map_or(sessions, |(at, _)| *at);
                let known = |values: &[f64]| -> Vec<f64> {
                    values[*fill..through]
                        .iter()
                        .copied()
                        .filter(|v| v.is_finite())
                        .collect()
                };
                let lowest = known(&f.low).into_iter().fold(f64::INFINITY, f64::min);
                let highest = known(&f.high).into_iter().fold(f64::NEG_INFINITY, f64::max);
                let lowest_close = known(&f.close).into_iter().fold(f64::INFINITY, f64::min);
                let near = |got: &Value, want: f64, what: &str| {
                    let got = got
                        .as_f64()
                        .unwrap_or_else(|| panic!("{strategy} {id} {what}: {got}"));
                    assert!(
                        (got - want).abs() < 1e-9,
                        "{strategy} {id} {what}: {got} {want}"
                    );
                };
                near(&row["max_drawdown"], lowest / buy - 1.0, "max_drawdown");
                near(&row["max_runup"], highest / buy - 1.0, "max_runup");
                near(
                    &row["max_close_drawdown"],
                    lowest_close / buy - 1.0,
                    "max_close_drawdown",
                );
                // The lowest close is no lower than the lowest low.
                assert!(
                    row["max_close_drawdown"].as_f64() >= row["max_drawdown"].as_f64(),
                    "{row}"
                );
                drawdowns.push(row["max_drawdown"].as_f64().unwrap());
                runups.push(row["max_runup"].as_f64().unwrap());
                checked += 1;
            }
        }
        assert_eq!(checked, rows.len());
        // The same figures as the grade's, over the same trades.
        let all = &out["grade"]["exit"]["all_trades"];
        for (name, values) in [("max_drawdown", &drawdowns), ("max_runup", &runups)] {
            assert_distribution(&all[name], values, name);
            let least = values.iter().copied().fold(f64::INFINITY, f64::min);
            let most = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            assert!(
                (all[name]["min"].as_f64().unwrap() - least).abs() < 1e-9,
                "{name}"
            );
            assert!(
                (all[name]["max"].as_f64().unwrap() - most).abs() < 1e-9,
                "{name}"
            );
        }
        // And the trades the grade names carry their own figures.
        for kind in ["worst", "best"] {
            for named in out["grade"]["exit"][kind].as_array().unwrap() {
                let row = rows
                    .iter()
                    .find(|r| {
                        r["instrument_id"] == named["instrument_id"]
                            && r["buy_date"] == named["buy_date"]
                    })
                    .unwrap();
                for name in ["max_drawdown", "max_runup"] {
                    assert_eq!(row[name], named[name], "{strategy} {kind} {name}");
                }
            }
        }
    }
}

/// A split or a consolidation while a position is held does not move the extremes: they are
/// read on the same adjusted basis as the fill's price (the fill's adjusted open times the
/// slippage), so that a 2-for-1 split is not a drop to half and a consolidation not a jump.
#[test]
fn the_extremes_of_a_trade_are_on_the_basis_of_its_fill_price_across_a_split() {
    let mut crossed = 0;
    for factor in [0.5, 3.0] {
        for at in [30_usize, 60, 90, 120, 150] {
            let (_a, mut view) = world_with_factor(&CODES, Some((CODES[0], at, factor)));
            let q = query(json!({"trade_list": {"limit": 10000}}));
            let out = result(&mut view, &q);
            let rows = trades_of(&out);
            let id = view
                .instrument_ids()
                .find(|id| id.contains(&CODES[0][..4]))
                .unwrap()
                .to_owned();
            let id = id.as_str();
            let f = followed(&mut view, &q, id);
            let mine: Vec<&Value> = rows
                .iter()
                .filter(|r| r["instrument_id"] == json!(id))
                .collect();
            assert_eq!(mine.len(), f.trades.len());
            for ((fill, _, sells), row) in f.trades.iter().zip(&mine) {
                let through = sells.last().map_or(f.open.len(), |(sale, _)| *sale);
                let entry = f.open[*fill] * (1.0 + 5.0 / 10_000.0);
                let lowest = f.low[*fill..through]
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                let highest = f.high[*fill..through]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                let got = |name: &str| row[name].as_f64().unwrap();
                assert!(
                    (got("max_drawdown") - (lowest / entry - 1.0)).abs() < 1e-9,
                    "{factor} {at} {row}"
                );
                assert!(
                    (got("max_runup") - (highest / entry - 1.0)).abs() < 1e-9,
                    "{factor} {at} {row}"
                );
                if *fill < at && at < through {
                    crossed += 1;
                    // Not a halving or a tripling of the price.
                    assert!(
                        got("max_drawdown") > -0.5 && got("max_runup") < 1.0,
                        "{row}"
                    );
                }
            }
        }
    }
    assert!(crossed > 0, "a trade held across a split is in the fixture");
}

/// `trade_stats` reads the extremes as it reads `return`, and cuts the trades by them.
#[test]
fn trade_stats_read_the_extremes_of_the_trades_and_cut_by_them() {
    let (_a, mut view) = world(&CODES);
    let listed = result(&mut view, &query(json!({"trade_list": {"limit": 10000}})));
    let rows = trades_of(&listed);
    let table = result(
        &mut view,
        &query(json!({"trade_stats": {
            "group_by": [{"column": "return", "edges": [0.0]}],
            "agg": {
                "down": "mean(max_drawdown)",
                "deep": "share(max_drawdown <= -0.05)",
                "up": "max(max_runup)",
                "close": "median(max_close_drawdown)",
                "n": "count",
            },
        }})),
    );
    let groups = stats_rows(&table);
    let labels: Vec<&str> = groups
        .iter()
        .map(|g| g["return"].as_str().unwrap())
        .collect();
    assert!(
        labels.iter().all(|l| ["<0", ">=0"].contains(l)),
        "{labels:?}"
    );
    for group in &groups {
        let members: Vec<&Value> = rows
            .iter()
            .filter(|r| (r["return"].as_f64().unwrap() >= 0.0) == (group["return"] == json!(">=0")))
            .collect();
        assert_eq!(group["trades"].as_u64().unwrap() as usize, members.len());
        let down: Vec<f64> = members
            .iter()
            .map(|r| r["max_drawdown"].as_f64().unwrap())
            .collect();
        let mean = down.iter().sum::<f64>() / down.len() as f64;
        assert!((group["down"].as_f64().unwrap() - mean).abs() < 1e-9);
        let deep = down.iter().filter(|v| **v <= -0.05).count() as f64 / down.len() as f64;
        assert!((group["deep"].as_f64().unwrap() - deep).abs() < 1e-9);
        let up = members
            .iter()
            .map(|r| r["max_runup"].as_f64().unwrap())
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((group["up"].as_f64().unwrap() - up).abs() < 1e-9);
    }
    // A column of the same name is read instead of the figure (the earlier queries keep
    // their meaning); the figure stays readable under its own name.
    let named = result(
        &mut view,
        &query(json!({"trade_stats": {
            "columns": {"max_runup": "s.close"},
            "agg": {"column": "mean(max_runup)", "figure": "mean(max_drawdown)"},
        }})),
    );
    let row = &stats_rows(&named)[0];
    assert!(row["column"].as_f64().unwrap() > 1.0, "{row}");
    assert!(row["figure"].as_f64().unwrap() <= 1e-12, "{row}");
}

#[test]
fn a_variants_share_that_is_not_a_number_is_refused() {
    let (_a, _view) = world(&CODES);
    let refused = compile(
        &query(json!({"variants": {"half": {"exit1_ratio": "half"}}})),
        &resolve,
    )
    .unwrap_err();
    assert_eq!(refused.code, "QQL_INVALID_QUERY", "{refused:?}");
    assert!(refused.message.contains("exit1_ratio"), "{refused:?}");
}

#[test]
fn the_terms_of_an_exit_are_told_with_a_first_stage_and_its_share() {
    let (_a, mut view) = world(&CODES);
    let staged = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({
                "exit1": "position.bars_held >= 3",
                "exit1_ratio": 0.3,
            })),
            "trade_list": {"limit": 10000, "exit_terms": true},
        })),
    );
    // The terms are told (the check of a term alone does not meet a share with no first stage).
    let terms = staged["trade_list"]["exit_terms"]
        .as_array()
        .unwrap_or_else(|| panic!("{}", staged["trade_list"]["exit_terms_unavailable"]));
    assert_eq!(terms.len(), 2, "{staged}");
    // The share stays the run's: the same answer as without asking for the terms.
    let mut without = staged.clone();
    without.as_object_mut().unwrap().remove("trade_list");
    let plain = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({
                "exit1": "position.bars_held >= 3",
                "exit1_ratio": 0.3,
            })),
        })),
    );
    assert_eq!(without, plain);
}

#[test]
fn the_terms_of_an_exit_are_only_told_where_a_term_alone_decides() {
    let (_a, mut view) = world(&CODES);
    // One term: it is the one that sold.
    let single = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({"exit": "position.bars_held >= 4"})),
            "trade_list": {"limit": 10000, "exit_terms": true},
        })),
    );
    assert_eq!(
        single["trade_list"]["exit_terms"],
        json!(["position.bars_held >= 4"])
    );
    assert!(
        trades_of(&single)
            .iter()
            .filter(|r| r["open"] == false)
            .all(|r| r["exit_terms"] == json!([0]))
    );
    // A `|` inside parentheses is not a split.
    let grouped = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({"exit": "(position.bars_held >= 4 | position.bars_held >= 5) & s.close > 0"})),
            "trade_list": {"exit_terms": true},
        })),
    );
    assert_eq!(
        grouped["trade_list"]["exit_terms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // An Exit Signal is part of the Exit that the terms do not show: the answer says so.
    let signal = result(
        &mut view,
        &query(json!({
            "strategy": {"id": "exit_signal", "version": 1},
            "trade_list": {"exit_terms": true},
        })),
    );
    assert!(
        signal["trade_list"]["exit_terms_unavailable"].is_string(),
        "{signal}"
    );
    assert!(signal["trade_list"].get("exit_terms").is_none());
    assert!(
        trades_of(&signal)
            .iter()
            .all(|r| r.get("exit_terms").is_none())
    );
}

#[test]
fn variants_run_the_same_entry_with_each_exit_and_pair_the_first_trades() {
    let (_a, mut view) = world(&CODES);
    let both = result(
        &mut view,
        &query(json!({
            "variants": {
                "base": {},
                "quick": script_with(json!({"exit": "position.bars_held >= 2"})),
                "slow": script_with(json!({"exit": "position.bars_held >= 12"})),
            },
            "baseline": "base",
            "trade_list": {"limit": 10000},
        })),
    );
    let variants = both["variants"].as_array().unwrap();
    let names: Vec<&str> = variants
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["base", "quick", "slow"]);
    // Each variant is the query of its own Exit, alone.
    let plain = result(&mut view, &query(json!({"trade_list": {"limit": 10000}})));
    let mut base = variants[0].clone();
    base.as_object_mut().unwrap().remove("name");
    // Each variant says the script it ran: the Strategy's own for `{}`, the edited one else.
    let script_of = |at: usize| variants[at]["script"].as_str().unwrap().to_owned();
    assert_eq!(script_of(0), written(json!({}))["definition"]["script"]);
    assert!(script_of(1).contains("position.bars_held >= 2"));
    assert!(script_of(2).contains("position.bars_held >= 12"));
    base.as_object_mut().unwrap().remove("script");
    let mut expected = plain.clone();
    for key in ["kind", "period"] {
        expected.as_object_mut().unwrap().remove(key);
    }
    assert_eq!(base, expected);
    let quick = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({"exit": "position.bars_held >= 2"})),
            "trade_list": {"limit": 10000},
        })),
    );
    assert_eq!(variants[1]["e"], quick["e"]);
    assert_eq!(variants[1]["trade_list"], quick["trade_list"]);
    // The pairing: the first trade of an instrument is bought the same day, so the difference
    // of the two Exits is all that is left.
    let paired = &both["paired"];
    assert_eq!(paired["baseline"], "base");
    let against = &paired["variants"][0];
    assert_eq!(against["name"], "quick");
    let first = |rows: &[Value]| -> std::collections::BTreeMap<String, (String, f64)> {
        let mut map = std::collections::BTreeMap::new();
        for row in rows {
            map.entry(row["instrument_id"].as_str().unwrap().to_owned())
                .or_insert_with(|| {
                    (
                        row["buy_date"].as_str().unwrap().to_owned(),
                        1.0 + row["return"].as_f64().unwrap(),
                    )
                });
        }
        map
    };
    let (base_first, quick_first) = (first(&trades_of(&plain)), first(&trades_of(&quick)));
    let mut differences = Vec::new();
    for (id, (date, multiple)) in &quick_first {
        let (base_date, base_multiple) = &base_first[id];
        assert_eq!(date, base_date, "{id}: the first buy is the same");
        differences.push(multiple - base_multiple);
    }
    assert_eq!(against["instruments"], json!(differences.len()));
    let mean = differences.iter().sum::<f64>() / differences.len() as f64;
    let reported = against["difference"]["mean"].as_f64().unwrap();
    assert!((mean - reported).abs() < 1e-9, "{mean} {reported}");
}

#[test]
fn paired_timing_tells_the_trades_cut_by_the_variant_and_what_followed() {
    let (_a, mut view) = world(&CODES);
    let both = result(
        &mut view,
        &query(json!({
            "variants": {
                "base": {},
                "quick": script_with(json!({"exit": "position.bars_held >= 2"})),
                "slow": script_with(json!({"exit": "position.bars_held >= 12"})),
            },
            "baseline": "base",
            "trade_list": {"limit": 10000},
        })),
    );
    let variants = both["variants"].as_array().unwrap();
    // The first trade of each instrument: its sale (day, price), `None` while open.
    type Sale = Option<(String, f64)>;
    let first = |rows: &[Value]| -> std::collections::BTreeMap<String, Sale> {
        let mut map = std::collections::BTreeMap::new();
        for row in rows {
            map.entry(row["instrument_id"].as_str().unwrap().to_owned())
                .or_insert_with(|| {
                    row["sell_date"]
                        .as_str()
                        .map(|d| (d.to_owned(), row["sell_price"].as_f64().unwrap()))
                });
        }
        map
    };
    let base = first(&trades_of(&variants[0]));
    for (at, name) in [(1, "quick"), (2, "slow")] {
        let other = first(&trades_of(&variants[at]));
        let (mut cut, mut longer, mut same, mut both_open) = (vec![], vec![], 0, 0);
        // The trades whose other side is still held: counted, with a difference, no `after`.
        let (mut cut_open, mut longer_open) = (0, 0);
        for (id, own) in &other {
            match (own, &base[id]) {
                (Some((a, x)), Some((b, y))) if a < b => cut.push(y / x - 1.0),
                (Some((a, x)), Some((b, y))) if a > b => longer.push(x / y - 1.0),
                (Some(_), Some(_)) => same += 1,
                (Some(_), None) => cut_open += 1,
                (None, Some(_)) => longer_open += 1,
                (None, None) => both_open += 1,
            }
        }
        let timing = &both["paired"]["variants"][at - 1]["timing"];
        assert_eq!(both["paired"]["variants"][at - 1]["name"], name);
        for (part, moves, open) in [
            ("cut", &cut, cut_open),
            ("held_longer", &longer, longer_open),
        ] {
            assert_eq!(
                timing[part]["count"],
                json!(moves.len() + open),
                "{name} {part}"
            );
            // The differences are over all of them, as the count is.
            assert_eq!(
                timing[part]["difference"]["count"].as_u64().unwrap_or(0),
                (moves.len() + open) as u64,
                "{name} {part}"
            );
        }
        assert_eq!(timing["same_day"], json!(same), "{name}");
        assert_eq!(timing["both_open"], json!(both_open), "{name}");
        assert_eq!(
            timing["cut"]["after"]["count"].as_u64().unwrap_or(0),
            cut.len() as u64,
            "{name}"
        );
        assert_eq!(
            timing["held_longer"]["after"]["count"]
                .as_u64()
                .unwrap_or(0),
            longer.len() as u64,
            "{name}"
        );
        for (shown, moves) in [
            (&timing["cut"]["after"], &cut),
            (&timing["held_longer"]["after"], &longer),
        ] {
            if moves.is_empty() {
                continue;
            }
            let mean = moves.iter().sum::<f64>() / moves.len() as f64;
            let reported = shown["mean"].as_f64().unwrap();
            assert!((mean - reported).abs() < 1e-9, "{name}: {mean} {reported}");
        }
        if name == "quick" {
            assert!(!cut.is_empty(), "the quick exit cut nothing");
            assert!(longer.is_empty(), "the quick exit held longer");
        } else {
            assert!(!longer.is_empty(), "the slow exit held no longer");
        }
    }
}

#[test]
fn ablate_drops_the_arguments_of_a_call_one_at_a_time_beside_the_base() {
    let (_a, mut view) = world(&CODES);
    let cases = [
        ("exit", "s", "exit_held_drop"),
        ("entry", "terms", "entry_drop"),
    ];
    for (role, strategy, field) in cases {
        let ablated = query(json!({
            "strategy": {"id": strategy, "version": 1},
            "ablate": role,
            "trade_list": {"limit": 10000},
        }));
        let out = result(&mut view, &ablated);
        let variants = out["variants"].as_array().unwrap();
        let names: Vec<&str> = variants
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect();
        assert_eq!(names[0], "base");
        assert_eq!(names.len(), 3, "{role}: {names:?}");
        assert!(
            names[1..].iter().all(|n| n.starts_with("drop:")),
            "{names:?}"
        );
        // The same as writing the variants by hand.
        let by_hand: serde_json::Map<String, Value> = names
            .iter()
            .map(|n| {
                let patch = match n.strip_prefix("drop:") {
                    Some(text) => json!({ field: [text] }),
                    None => json!({}),
                };
                (n.to_string(), patch)
            })
            .collect();
        let written_out = result(
            &mut view,
            &query(json!({
                "strategy": {"id": strategy, "version": 1},
                "variants": by_hand,
                "trade_list": {"limit": 10000},
            })),
        );
        assert_eq!(out["variants"], written_out["variants"], "{role}");
        assert_eq!(out["paired"], written_out["paired"], "{role}");
        // The script each ran is told, and lacks the argument it dropped.
        for variant in &variants[1..] {
            let dropped = variant["name"]
                .as_str()
                .unwrap()
                .strip_prefix("drop:")
                .unwrap();
            let script = variant["script"].as_str().unwrap();
            assert!(!script.contains(dropped), "{role}: {dropped} in {script}");
        }
        assert!(variants[0]["script"].as_str().unwrap().contains("exit"));
        // A different question from the plain one, and from the hand-written variants.
        let id = |q: &Value| compile(q, &resolve).unwrap().id;
        assert_ne!(
            id(&ablated),
            id(&query(json!({"strategy": {"id": strategy, "version": 1}})))
        );
        let canonical = compile(&ablated, &resolve).unwrap().canonical;
        assert_eq!(canonical["ablate"], json!(role));
        assert!(canonical.get("variants").is_none());
    }
}

#[test]
fn ablate_writes_a_repeated_argument_once() {
    let (_a, mut view) = world(&CODES);
    let stop = "s.close < position.entry_price * 0.97";
    let strategy = written(json!({"exit": format!("{stop} | {stop} | position.bars_held >= 6")}));
    let out = result(
        &mut view,
        &query(json!({"strategy": strategy, "ablate": "exit"})),
    );
    let names: Vec<&str> = out["variants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "base",
            "drop:position.bars_held >= 6",
            &format!("drop:{stop}")
        ]
    );
    // Dropping the repeated one leaves the other: the same script as before, less one copy.
    let dropped = out["variants"][2]["script"].as_str().unwrap();
    assert_eq!(dropped.matches(stop).count(), 1, "{dropped}");
}

#[test]
fn variants_that_differ_in_blanks_say_each_its_own_script() {
    let (_a, mut view) = world(&CODES);
    let one =
        written(json!({"exit1": "s.close > position.entry_price * 1.01"}))["definition"]["script"]
            .as_str()
            .unwrap()
            .to_owned();
    // The same definition but for a blank; the two run with different shares sold first.
    let other = one.replace("exit_held(", "exit_held( ");
    assert_ne!(one, other);
    let out = result(
        &mut view,
        &query(json!({"variants": {
            "a": {"script": one, "exit1_ratio": 0.3},
            "b": {"script": other, "exit1_ratio": 0.6},
        }})),
    );
    assert_eq!(out["variants"][0]["script"], json!(one));
    assert_eq!(out["variants"][1]["script"], json!(other));
}

#[test]
fn ablate_refuses_what_it_cannot_make() {
    let refused = |extra: Value| {
        compile(&query(extra), &resolve)
            .map(|_| ())
            .expect_err("refused")
            .message
    };
    assert!(refused(json!({"ablate": "select"})).contains("ablate"));
    assert!(refused(json!({"ablate": "exit", "variants": {"a": {}}})).contains("variants"));
    // The default Entry has only a score and a threshold: no condition to drop.
    assert!(refused(json!({"ablate": "entry"})).contains("外せる"));
    // The baseline is named as the variants are.
    let ok = compile(
        &query(json!({"ablate": "exit", "baseline": "base"})),
        &resolve,
    )
    .unwrap();
    assert_eq!(ok.variants[0], "base");
    assert!(
        compile(
            &query(json!({"ablate": "exit", "baseline": "nope"})),
            &resolve
        )
        .is_err()
    );
}

#[test]
fn variants_that_change_the_entry_pair_only_the_first_trades_bought_alike() {
    let (_a, mut view) = world(&CODES);
    let both = result(
        &mut view,
        &query(json!({
            "variants": {
                "base": {},
                "late": script_with(json!({"entry": "linear_score(rolling_mean(s.close, $w) - s.close, -2, 6)"})),
            },
            "baseline": "base",
            "trade_list": {"limit": 10000},
        })),
    );
    let variants = both["variants"].as_array().unwrap();
    let first = |rows: &[Value]| -> std::collections::BTreeMap<String, (String, u64, f64)> {
        let mut map = std::collections::BTreeMap::new();
        for row in rows {
            map.entry(row["instrument_id"].as_str().unwrap().to_owned())
                .or_insert_with(|| {
                    (
                        row["buy_date"].as_str().unwrap().to_owned(),
                        row["buy_price"].as_f64().unwrap().to_bits(),
                        1.0 + row["return"].as_f64().unwrap(),
                    )
                });
        }
        map
    };
    let (base_first, late_first) = (
        first(&trades_of(&variants[0])),
        first(&trades_of(&variants[1])),
    );
    let mut differences = Vec::new();
    let mut unpaired = 0;
    for (id, (date, price, multiple)) in &late_first {
        let Some((base_date, base_price, base_multiple)) = base_first.get(id) else {
            continue;
        };
        if date == base_date && price == base_price {
            differences.push(multiple - base_multiple);
        } else {
            unpaired += 1;
        }
    }
    // The fixture must have both kinds, or the test says nothing.
    assert!(!differences.is_empty(), "no instrument bought alike");
    assert!(unpaired > 0, "no instrument bought differently");
    let against = &both["paired"]["variants"][0];
    assert_eq!(against["instruments"], json!(differences.len()));
    assert_eq!(against["unpaired"], json!(unpaired));
    let mean = differences.iter().sum::<f64>() / differences.len() as f64;
    let reported = against["difference"]["mean"].as_f64().unwrap();
    assert!((mean - reported).abs() < 1e-9, "{mean} {reported}");
}

/// An Entry whose score rises with the close (the fixture's instruments keep their order of
/// close, the last code the highest) and passes the threshold for all of them.
fn rising_entry() -> Value {
    written(json!({"entry": "linear_score(rolling_mean(s.close, $w), -2000, 1000)"}))
}

fn buys_per_day(result: &Value) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut days: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for row in trades_of(result) {
        days.entry(row["buy_date"].as_str().unwrap().to_owned())
            .or_default()
            .push(row["instrument_id"].as_str().unwrap().to_owned());
    }
    days
}

#[test]
fn top_k_buys_the_best_k_of_each_days_candidates() {
    let (_a, mut view) = world(&CODES);
    let plain = result(
        &mut view,
        &query(json!({"strategy": rising_entry(), "trade_list": {"limit": 10000}})),
    );
    let cut = result(
        &mut view,
        &query(json!({
            "strategy": rising_entry(),
            "trade_list": {"limit": 10000},
            "top_k": {"k": 1},
        })),
    );
    // One buy a day at most, and the first day it is the highest score (the last code).
    let days = buys_per_day(&cut);
    assert!(days.values().all(|ids| ids.len() == 1), "{days:?}");
    let first = buys_per_day(&plain).into_iter().next().unwrap();
    assert!(
        first.1.len() > 1,
        "the plain run buys several on the first day"
    );
    assert_eq!(
        days.values().next().unwrap()[0],
        qrp_data::instrument_id(CODES[5]).unwrap()
    );
    // The counts are the cut's own.
    let top = &cut["top_k"];
    assert_eq!(top["k"], 1);
    let picks = &top["picks"];
    // A buy decided on the last day has no next open to fill at: it is picked, not traded.
    let unfilled = |picks: &Value, trades: &Value| {
        picks["picked"].as_u64().unwrap() - trades["trades"].as_u64().unwrap()
    };
    assert!(unfilled(picks, &top["trades"]) <= 1, "{picks}");
    assert!(picks["candidates"].as_u64() > picks["picked"].as_u64());
    assert!(picks["cut_days"].as_u64().unwrap() > 0);
    assert_eq!(picks["tie_days"], 0, "the scores differ: {picks}");
    // The trade figures are the listed trades'.
    let rows = trades_of(&cut);
    let mean: f64 = rows
        .iter()
        .map(|r| r["return"].as_f64().unwrap())
        .sum::<f64>()
        / rows.len() as f64;
    let reported = top["trades"]["mean_return"].as_f64().unwrap();
    assert!((mean - reported).abs() < 1e-12, "{mean} {reported}");
    assert_eq!(top["trades"]["trades"], json!(rows.len()));
    // A `k` over every day's candidates cuts nothing: the answer is the plain one.
    let wide = result(
        &mut view,
        &query(json!({
            "strategy": rising_entry(),
            "trade_list": {"limit": 10000},
            "top_k": {"k": 6},
        })),
    );
    assert_eq!(wide["top_k"]["picks"]["cut_days"], 0);
    let mut without = wide.clone();
    without.as_object_mut().unwrap().remove("top_k");
    assert_eq!(without, plain);
}

#[test]
fn equal_scores_are_cut_by_the_order_of_the_instruments_and_say_so() {
    let (_a, mut view) = world(&CODES);
    // A score that saturates at 1: every candidate equal.
    let cut = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({"entry": "linear_score(rolling_mean(s.close, $w), -1000, 0)"})),
            "trade_list": {"limit": 10000},
            "top_k": {"k": 1},
        })),
    );
    let picks = &cut["top_k"]["picks"];
    assert!(picks["cut_days"].as_u64().unwrap() > 0);
    assert_eq!(picks["tie_days"], picks["cut_days"], "{picks}");
    let days = buys_per_day(&cut);
    assert_eq!(
        days.values().next().unwrap()[0],
        qrp_data::instrument_id(CODES[0]).unwrap()
    );
}

#[test]
fn the_cut_does_not_depend_on_the_order_the_data_was_ingested_in() {
    let reversed: Vec<&str> = CODES.iter().rev().copied().collect();
    let (_a, mut forward) = world(&CODES);
    let (_b, mut backward) = world(&reversed);
    // Equal scores (a saturated score) are told apart by the ID.
    for strategy in [
        written(json!({"entry": "linear_score(rolling_mean(s.close, $w), -1000, 0)"})),
        rising_entry(),
    ] {
        let q = query(json!({
            "strategy": strategy,
            "trade_list": {"limit": 10000},
            "top_k": {"k": 2},
        }));
        let a = result(&mut forward, &q);
        let b = result(&mut backward, &q);
        assert!(a["top_k"]["picks"]["cut_days"].as_u64().unwrap() > 0);
        assert_eq!(a["top_k"], b["top_k"]);
        assert_eq!(a["trade_list"], b["trade_list"]);
    }
}

#[test]
fn a_cut_without_any_trade_keeps_the_shape_of_the_answer() {
    let (_a, mut view) = world(&CODES);
    let some = result(
        &mut view,
        &query(json!({"strategy": rising_entry(), "top_k": {"k": 1}})),
    );
    let none = result(
        &mut view,
        &query(json!({
            "strategy": written(json!({"entry": "linear_score(rolling_mean(s.close, $w), 1000000, 2000000)"})),
            "top_k": {"k": 1},
        })),
    );
    let keys = |v: &Value| -> Vec<String> { v.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(none["top_k"]["trades"]["trades"], 0);
    assert_eq!(keys(&none["top_k"]), keys(&some["top_k"]));
    assert_eq!(
        keys(&none["top_k"]["trades"]),
        keys(&some["top_k"]["trades"])
    );
    for key in [
        "mean_return",
        "win_share",
        "mean_days",
        "return_per_day",
        "trades_per_day",
    ] {
        assert!(none["top_k"]["trades"][key].is_null(), "{key}");
    }
    assert_eq!(none["top_k"]["trades"]["open"], 0);
}

#[test]
fn top_k_is_part_of_the_question_and_is_checked() {
    let (_a, mut view) = world(&CODES);
    let plain = compile(&query(json!({})), &resolve).unwrap();
    assert!(plain.canonical.get("top_k").is_none());
    let with = |extra: Value| compile(&query(extra), &resolve);
    let one = with(json!({"top_k": {"k": 1}})).unwrap();
    let two = with(json!({"top_k": {"k": 2}})).unwrap();
    assert_ne!(one.id, plain.id);
    assert_ne!(one.id, two.id);
    assert_eq!(one.canonical["top_k"], json!({"k": 1}));
    for extra in [
        json!({"top_k": {}}),
        json!({"top_k": {"k": 0}}),
        json!({"top_k": {"k": 1001}}),
        json!({"top_k": 3}),
        json!({"top_k": {"k": 1, "other": 1}}),
        json!({"top_k": {"k": 1, "extra": 1}}),
        json!({"top_k": {"k": 1}, "provider": "TACHIBANA"}),
    ] {
        let Err(error) = with(extra.clone()) else {
            panic!("{extra} should be refused");
        };
        assert_eq!(error.code, "QQL_INVALID_QUERY", "{extra}");
    }
    // Each variant is cut too.
    let both = result(
        &mut view,
        &query(json!({
            "strategy": rising_entry(),
            "variants": {"a": {}, "b": script_with(json!({"exit": "position.bars_held >= 3"}))},
            "baseline": "a",
            "top_k": {"k": 1},
        })),
    );
    for variant in both["variants"].as_array().unwrap() {
        assert!(variant["top_k"]["picks"]["cut_days"].as_u64().unwrap() > 0);
    }
}

#[test]
fn variants_and_the_list_are_part_of_the_question_and_are_checked() {
    let (_a, mut view) = world(&CODES);
    let plain = compile(&query(json!({})), &resolve).unwrap();
    for key in ["variants", "baseline", "trade_list"] {
        assert!(plain.canonical.get(key).is_none(), "{key}");
    }
    let with = |extra: Value| compile(&query(extra), &resolve);
    let a = with(json!({"variants": {"a": {}, "b": script_with(json!({"exit": "position.bars_held >= 2"}))}})).unwrap();
    let b = with(json!({"variants": {"a": {}, "b": script_with(json!({"exit": "position.bars_held >= 3"}))}})).unwrap();
    assert_ne!(a.id, b.id);
    assert_ne!(a.id, plain.id);
    let refused = |extra: Value| with(extra).unwrap_err().code;
    for extra in [
        json!({"variants": {}}),
        json!({"variants": {"a": {"max_positions": 3}}}),
        json!({"variants": {"a": {"initial_cash": 1000}}}),
        json!({"variants": {"a": 3}}),
        json!({"variants": {"a": {}, "b": {}}, "baseline": "c"}),
        json!({"baseline": "a"}),
        json!({"trade_list": {"limit": 0}}),
        json!({"trade_list": {"order_by": "e"}}),
        json!({"trade_list": {"nothing": 1}}),
        json!({"trade_list": {"exit_terms": 1}}),
        json!({"trade_list": {"limit": 5}, "provider": "TACHIBANA"}),
    ] {
        assert_eq!(refused(extra.clone()), "QQL_INVALID_QUERY", "{extra}");
    }
    // Two variants that are one computation are the portfolio's duplicate.
    assert_eq!(
        refused(json!({"variants": {"a": {}, "b": {}}})),
        "QQL_DUPLICATE_RUN"
    );
    // The engine's path runs a variant each too.
    let engine = result(
        &mut view,
        &query(json!({
            "provider": "TACHIBANA",
            "variants": {"a": {}, "b": script_with(json!({"exit": "position.bars_held >= 2"}))},
        })),
    );
    assert_eq!(engine["variants"].as_array().unwrap().len(), 2);
    assert!(
        engine["paired"]["variants"][0]["instruments"]
            .as_u64()
            .unwrap()
            > 0
    );
    // The sales are not followed on the engine's path.
    assert_eq!(engine["paired"]["variants"][0]["timing"], Value::Null);
}

/// With `parts` a trace says per day whether each term of the Condition (its top-level `&`) and
/// of the Exit (its top-level `|`) held, and the terms add up to the roles: the Condition is the
/// terms' conjunction, and a whole sale was decided on a day an Exit term held.
#[test]
fn the_trace_says_which_terms_of_the_condition_and_the_exit_held() {
    use qrp_qql::instruments::trace_with_parts;
    let (_a, mut view) = world(&CODES);
    let q = query(json!({"strategy": {"id": "terms", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let mut checked_sales = 0;
    for code in CODES.iter() {
        let id = view
            .instrument_ids()
            .find(|id| id.contains(&code[..4]))
            .unwrap()
            .to_owned();
        let plain = trace(&mut view, &instruments, &id).unwrap();
        assert!(plain.get("parts").is_none());
        let traced = trace_with_parts(&mut view, &instruments, &id).unwrap();
        // The rest of the answer is the same.
        let mut rest = traced.clone();
        rest.as_object_mut().unwrap().remove("parts");
        assert_eq!(rest, plain);

        let parts = &traced["parts"];
        let days = traced["days"]["date"].as_array().unwrap().len();
        let condition = parts["condition"].as_array().unwrap();
        let exit = parts["exit"].as_array().unwrap();
        assert_eq!(condition.len(), 2);
        assert_eq!(condition[0]["text"], "s.close > s.open");
        assert_eq!(
            condition[1]["text"],
            "s.close < rolling_mean(s.close, $w) * 10"
        );
        assert_eq!(exit.len(), 2);
        assert_eq!(exit[0]["text"], "s.close < position.entry_price * 0.97");
        assert_eq!(exit[1]["text"], "position.bars_held >= 6");
        let letters = |part: &Value| part["days"].as_str().unwrap().as_bytes().to_vec();
        for part in condition.iter().chain(exit) {
            assert_eq!(letters(part).len(), days);
        }
        // The Condition is the conjunction of its terms.
        let (first, second) = (letters(&condition[0]), letters(&condition[1]));
        for (k, whole) in traced["days"]["condition"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let expected = match (first[k], second[k]) {
                (b'f', _) | (_, b'f') => json!(false),
                (b't', b't') => json!(true),
                _ => Value::Null,
            };
            assert_eq!(*whole, expected, "day {k}");
        }
        // The Exit's terms are told on the days held only, and a whole sale was decided on
        // the day before it sold, when one of them held.
        let dates = traced["days"]["date"].as_array().unwrap();
        let (cut, hold) = (letters(&exit[0]), letters(&exit[1]));
        for trade in traced["trades"].as_array().unwrap() {
            for sell in trade["sells"].as_array().unwrap() {
                if sell["all"] != json!(true) {
                    continue;
                }
                let at = dates.iter().position(|d| *d == sell["date"]).unwrap();
                if at == 0 {
                    continue;
                }
                assert!(
                    cut[at - 1] == b't' || hold[at - 1] == b't',
                    "{id}: sold on {} without a term true the day before",
                    sell["date"]
                );
                checked_sales += 1;
            }
        }
        assert!(
            cut.iter()
                .zip(&hold)
                .all(|(a, b)| (*a == b'-') == (*b == b'-'))
        );
    }
    assert!(checked_sales > 0, "no whole sale was checked");

    // A condition with a top-level `|` is one term for `&` (`&` binds tighter), and a role
    // that is one term has one part.
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let id = view.instrument_ids().next().unwrap().to_owned();
    let traced = trace_with_parts(&mut view, &instruments, &id).unwrap();
    // ("rising" has a Condition of one term: that term, with the Condition's own answer.)
    let condition = traced["parts"]["condition"].as_array().unwrap();
    assert_eq!(condition.len(), 1);
    assert_eq!(condition[0]["text"], "s.close > s.open");
    let letters = condition[0]["days"].as_str().unwrap();
    for (k, whole) in traced["days"]["condition"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let expected = match letters.as_bytes()[k] {
            b't' => json!(true),
            b'f' => json!(false),
            _ => Value::Null,
        };
        assert_eq!(*whole, expected, "day {k}");
    }
    // A Condition with a top-level `|` is one term too, whole.
    let q = query(
        json!({"strategy": written(json!({"filter": "s.close > s.open | s.close < s.open"}))}),
    );
    let instruments = compile(&q, &resolve).unwrap();
    let traced = trace_with_parts(&mut view, &instruments, &id).unwrap();
    let condition = traced["parts"]["condition"].as_array().unwrap();
    assert_eq!(condition.len(), 1);
    assert_eq!(condition[0]["text"], "s.close > s.open | s.close < s.open");
    // No Condition: no terms.
    let q = query(json!({"strategy": {"id": "s", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    let traced = trace_with_parts(&mut view, &instruments, &id).unwrap();
    assert_eq!(traced["parts"]["condition"], json!([]));
}

/// The days of an instrument's trace: dates, raw closes and the adjusted open and close.
struct Days {
    dates: Vec<String>,
    close: Vec<f64>,
    adj_open: Vec<f64>,
    adj_close: Vec<f64>,
}

fn days_of(view: &mut View, q: &Value, id: &str) -> Days {
    let instruments = compile(q, &resolve).unwrap();
    let traced = trace(view, &instruments, id).unwrap();
    let days = &traced["days"];
    let numbers = |name: &str| -> Vec<f64> {
        days[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap_or(f64::NAN))
            .collect()
    };
    Days {
        dates: days["date"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().to_owned())
            .collect(),
        close: numbers("close"),
        adj_open: numbers("adj_open"),
        adj_close: numbers("adj_close"),
    }
}

#[test]
fn the_columns_of_the_trade_list_are_read_on_the_decision_day_and_over_the_holding_days() {
    let (_a, mut view) = world(&CODES);
    let columns = json!({
        "close": "s.close",
        "down": "s.adj_close < s.adj_open",
        "down_held": {"expr": "s.adj_close < s.adj_open", "over": "hold"},
        "down_count": {"expr": "s.adj_close < s.adj_open", "over": "hold", "as": "count"},
        "down_first": {"expr": "s.adj_close < s.adj_open", "over": "hold", "as": "first_offset"},
        "down_two": {"expr": "s.adj_close < s.adj_open", "over": {"sessions": 2}, "as": "count"},
    });
    let plain_query = query(json!({"trade_list": {"limit": 10000}}));
    let with_query = query(json!({"trade_list": {"limit": 10000, "columns": columns}}));
    let plain = result(&mut view, &plain_query);
    let listed = result(&mut view, &with_query);
    // The columns add to the rows and change nothing else.
    let strip = |mut value: Value| {
        for row in value["trade_list"]["rows"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("columns");
        }
        value
    };
    assert_eq!(strip(listed.clone()), plain);
    let rows = trades_of(&listed);
    assert!(rows.len() > 5, "the fixture trades");

    let mut cache: std::collections::HashMap<String, Days> = std::collections::HashMap::new();
    let (mut counted, mut held_open) = (0, 0);
    for row in &rows {
        let id = row["instrument_id"].as_str().unwrap().to_owned();
        let days = cache
            .entry(id.clone())
            .or_insert_with(|| days_of(&mut view, &with_query, &id));
        let buy = days
            .dates
            .iter()
            .position(|d| d == row["buy_date"].as_str().unwrap())
            .unwrap();
        // The last session of the holding days: the final sale's fill, or the period's last.
        let last = match row["sell_date"].as_str() {
            Some(date) => days.dates.iter().position(|d| d == date).unwrap(),
            None => {
                held_open += 1;
                days.dates.len() - 1
            }
        };
        let down = |t: usize| days.adj_close[t] < days.adj_open[t];
        let value = &row["columns"];
        // The decision day is the session before the buy.
        assert_eq!(value["close"], json!(days.close[buy - 1]), "{row}");
        assert_eq!(value["down"], json!(down(buy - 1)), "{row}");
        let held: Vec<usize> = (buy..=last).collect();
        assert_eq!(
            value["down_held"],
            json!(held.iter().any(|&t| down(t))),
            "{row}"
        );
        assert_eq!(
            value["down_count"],
            json!(held.iter().filter(|&&t| down(t)).count()),
            "{row}"
        );
        assert_eq!(
            value["down_first"],
            held.iter()
                .position(|&t| down(t))
                .map_or(Value::Null, |n| json!(n)),
            "{row}"
        );
        assert_eq!(
            value["down_two"],
            json!(held.iter().take(2).filter(|&&t| down(t)).count()),
            "{row}"
        );
        counted += 1;
    }
    assert_eq!(counted, rows.len());
    assert!(held_open <= rows.len());

    // A string and the same written as an object are one column; the canonical form has the
    // columns by name and the list without them is the old one.
    let object = query(json!({"trade_list": {"limit": 10000, "columns": {
        "close": {"expr": "s.close", "over": "decision", "as": "value"},
    }}}));
    let string = query(json!({"trade_list": {"limit": 10000, "columns": {"close": "s.close"}}}));
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    assert_eq!(id(&object), id(&string));
    assert_ne!(id(&string), id(&plain_query));
    assert_eq!(
        compile(&plain_query, &resolve).unwrap().canonical["trade_list"].get("columns"),
        None
    );
    assert_eq!(
        compile(&string, &resolve).unwrap().canonical["trade_list"]["columns"]["close"],
        json!({"expr": "s.close", "over": "decision", "as": "value"})
    );
}

/// A folded column is a value only when every holding day it rests on is known: with an unknown
/// day a count or a first offset is not decided (null, and the days are told), and `any` is true
/// when a known day is true, else null while a day is unknown.
#[test]
fn folded_columns_over_unknown_days_are_decided_or_null() {
    let (_a, mut view) = world(&CODES);
    let plain = result(&mut view, &query(json!({"trade_list": {"limit": 10000}})));
    let first = trades_of(&plain)[0].clone();
    let id = first["instrument_id"].as_str().unwrap().to_owned();
    let days_query = query(json!({"trade_list": {"limit": 10000}}));
    let days = days_of(&mut view, &days_query, &id);
    let buy = days
        .dates
        .iter()
        .position(|d| d == first["buy_date"].as_str().unwrap())
        .unwrap();
    // 0/0 is unknown on the sessions whose close is `level`, true on all others.
    let level = days.close[buy];
    let known = format!("(s.close - {level}) / (s.close - {level}) >= 1");
    let columns = json!({
        "any": {"expr": known, "over": "hold"},
        "count": {"expr": known, "over": "hold", "as": "count"},
        "offset": {"expr": known, "over": "hold", "as": "first_offset"},
        "never": {"expr": format!("(s.close - {level}) / (s.close - {level}) < 0"), "over": "hold"},
    });
    let with_query = query(json!({"trade_list": {"limit": 10000, "columns": columns}}));
    let listed = result(&mut view, &with_query);
    let (mut unknown_rows, mut clean_rows, mut leading) = (0, 0, 0);
    for row in trades_of(&listed) {
        let id = row["instrument_id"].as_str().unwrap().to_owned();
        let days = days_of(&mut view, &with_query, &id);
        let buy = days
            .dates
            .iter()
            .position(|d| d == row["buy_date"].as_str().unwrap())
            .unwrap();
        let last = match row["sell_date"].as_str() {
            Some(date) => days.dates.iter().position(|d| d == date).unwrap(),
            None => days.dates.len() - 1,
        };
        let held: Vec<usize> = (buy..=last).collect();
        let is_unknown = |t: usize| days.close[t] == level;
        let unknown = held.iter().filter(|&&t| is_unknown(t)).count();
        let trues = held.len() - unknown;
        let value = &row["columns"];
        let expected_any = if trues > 0 { json!(true) } else { Value::Null };
        assert_eq!(value["any"], expected_any, "{row}");
        assert_eq!(
            value["count"],
            if unknown > 0 {
                Value::Null
            } else {
                json!(trues)
            },
            "{row}"
        );
        let first_true = held.iter().position(|&t| !is_unknown(t));
        let expected_offset = match first_true {
            Some(n) if held[..n].iter().all(|&t| !is_unknown(t)) => json!(n),
            _ => Value::Null,
        };
        assert_eq!(value["offset"], expected_offset, "{row}");
        // False on the known days, so false when none is unknown, else undecided.
        assert_eq!(
            value["never"],
            if unknown > 0 {
                Value::Null
            } else {
                json!(false)
            },
            "{row}"
        );
        if unknown > 0 {
            unknown_rows += 1;
            assert_eq!(
                row["columns_unknown_days"]["count"],
                json!(unknown),
                "{row}"
            );
            assert_eq!(
                row["columns_unknown_days"]["never"],
                json!(unknown),
                "{row}"
            );
            if first_true.is_some_and(|n| n > 0) {
                leading += 1;
            }
        } else {
            clean_rows += 1;
            assert_eq!(row.get("columns_unknown_days"), None, "{row}");
        }
    }
    assert!(
        unknown_rows > 0 && clean_rows > 0,
        "{unknown_rows} {clean_rows}"
    );
    assert!(leading > 0, "no trade began on an unknown day");

    // A column only the table asks for is not in the rows of the list (nor its unknown days).
    let split = result(
        &mut view,
        &query(json!({
            "trade_list": {"limit": 10000, "columns": {"close": "s.close"}},
            "trade_stats": {
                "columns": {"stats_only": columns["count"].clone()},
                "agg": {"c": "mean(stats_only)"},
            },
        })),
    );
    for row in trades_of(&split) {
        assert_eq!(row.get("columns_unknown_days"), None, "{row}");
        assert!(row["columns"].get("stats_only").is_none(), "{row}");
    }

    // The table reads the same cells: an undecided count or offset is not in a mean.
    let stats = result(
        &mut view,
        &query(json!({
            "trade_stats": {
                "columns": columns,
                "agg": {"c": "mean(count)", "o": "mean(offset)"},
            },
        })),
    );
    let table = stats_rows(&stats);
    assert_eq!(table.len(), 1);
    let mean_of = |name: &str| {
        let known: Vec<f64> = trades_of(&listed)
            .iter()
            .filter_map(|r| r["columns"][name].as_f64())
            .collect();
        known.iter().sum::<f64>() / known.len() as f64
    };
    for (figure, column) in [("c", "count"), ("o", "offset")] {
        let got = table[0][figure].as_f64().unwrap();
        assert!((got - mean_of(column)).abs() < 1e-9, "{figure}: {got}");
    }
}

#[test]
fn the_columns_of_a_cut_and_the_refusals() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({
        "top_k": {"k": 1},
        "trade_list": {"limit": 10000, "columns": {"close": "s.close", "wide": "s.close * $w"}},
    }));
    let out = result(&mut view, &q);
    {
        let rows = out["trade_list"]["rows"].as_array().unwrap();
        assert!(!rows.is_empty());
        for row in rows {
            let close = row["columns"]["close"].as_f64().unwrap();
            // `$w` is the query's parameter (3).
            assert_eq!(row["columns"]["wide"].as_f64().unwrap(), close * 3.0);
        }
    }
    let refused = |columns: Value| {
        compile(
            &query(json!({"trade_list": {"columns": columns}})),
            &resolve,
        )
        .unwrap_err()
    };
    for (columns, what) in [
        (json!({"1x": "s.close"}), "name"),
        (json!({"a": ""}), "empty"),
        (
            json!({"a": {"expr": "s.close", "as": "count"}}),
            "as without over",
        ),
        (
            json!({"a": {"expr": "s.close", "over": "hold"}}),
            "number folded",
        ),
        (
            json!({"a": {"expr": "s.close", "over": "tomorrow"}}),
            "over",
        ),
        (json!({"a": {"expr": "s.close", "extra": 1}}), "field"),
        (json!({"a": 3}), "shape"),
    ] {
        assert_eq!(refused(columns).code, "QQL_INVALID_QUERY", "{what}");
    }
    // An expression the DSL refuses says why.
    let error = refused(json!({"a": "s.nonexistent"}));
    assert!(error.message.contains("`a`"), "{}", error.message);
}

fn stats_rows(result: &Value) -> Vec<Value> {
    result["trade_stats"]["rows"].as_array().unwrap().clone()
}

#[test]
fn trade_stats_group_the_trades_of_the_list() {
    let (_a, mut view) = world(&CODES);
    let both = query(json!({
        "trade_list": {"limit": 10000, "columns": {
            "close": "s.close",
            "down": "s.adj_close < s.adj_open",
        }},
        "trade_stats": {
            "group_by": ["buy_month", "down"],
            "agg": {
                "mean": "mean(return)", "median": "median(return)", "q10": "quantile(return, 0.1)",
                "lost": "share(return <= -0.01)", "day": "per_day", "days": "sum(sessions)",
                "open": "open", "lo": "min(return)", "hi": "max(return)", "sd": "std(return)",
                "ndown": "share(down)",
            },
            "limit": 10000,
        },
    }));
    let plain = result(&mut view, &query(json!({"trade_list": {"limit": 10000}})));
    let out = result(&mut view, &both);
    // The table adds to the answer and changes nothing else.
    let mut without = out.clone();
    without.as_object_mut().unwrap().remove("trade_stats");
    for row in without["trade_list"]["rows"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("columns");
    }
    assert_eq!(without, plain);

    // Recomputed from the rows of the list.
    let rows = trades_of(&out);
    assert!(rows.len() > 10);
    let table = stats_rows(&out);
    assert_eq!(out["trade_stats"]["total_groups"], json!(table.len()));
    assert_eq!(out["trade_stats"]["truncated"], json!(false));
    let mut seen = 0;
    for group in &table {
        let in_group: Vec<&Value> = rows
            .iter()
            .filter(|r| {
                r["buy_date"].as_str().unwrap()[..7] == *group["buy_month"].as_str().unwrap()
                    && r["columns"]["down"] == group["down"]
            })
            .collect();
        assert_eq!(group["trades"], json!(in_group.len()), "{group}");
        seen += in_group.len();
        let mut returns: Vec<f64> = in_group
            .iter()
            .map(|r| r["return"].as_f64().unwrap())
            .collect();
        let n = returns.len() as f64;
        let mean = returns.iter().sum::<f64>() / n;
        let close = |key: &str, want: f64| {
            let got = group[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{key}: {group}"));
            assert!((got - want).abs() < 1e-9, "{key}: {got} {want} {group}");
        };
        close("mean", mean);
        close(
            "sd",
            (returns.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt(),
        );
        close(
            "lost",
            returns.iter().filter(|&&x| x <= -0.01).count() as f64 / n,
        );
        let days: f64 = in_group
            .iter()
            .map(|r| r["sessions"].as_f64().unwrap())
            .sum();
        close("days", days);
        close("day", returns.iter().sum::<f64>() / days);
        returns.sort_by(f64::total_cmp);
        close("lo", returns[0]);
        close("hi", returns[returns.len() - 1]);
        let position = |p: f64| {
            let at = p * (returns.len() - 1) as f64;
            let (a, b) = (at.floor() as usize, at.ceil() as usize);
            returns[a] + (returns[b] - returns[a]) * (at - a as f64)
        };
        close("median", position(0.5));
        close("q10", position(0.1));
        assert_eq!(
            group["open"],
            json!(in_group.iter().filter(|r| r["open"] == true).count())
        );
        // `down` is the key: its share of the true ones is 1 or 0 within the group.
        close(
            "ndown",
            if group["down"] == json!(true) {
                1.0
            } else {
                0.0
            },
        );
    }
    assert_eq!(seen, rows.len(), "every trade is in one group");
    // The groups come by the keys.
    let keys: Vec<String> = table
        .iter()
        .map(|g| format!("{}{}", g["buy_month"].as_str().unwrap(), g["down"]))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys.len(), sorted.len());
}

#[test]
fn trade_stats_without_group_by_is_one_row_also_without_trades() {
    let (_a, mut view) = world(&CODES);
    // A Filter that nothing passes: no trade.
    let out = result(
        &mut view,
        &query(json!({
            "strategy": {"id": "filtered", "version": 1},
            "trade_stats": {"agg": {"n": "count", "m": "mean(return)", "o": "open"}},
        })),
    );
    let table = stats_rows(&out);
    assert_eq!(out["trade_stats"]["total_groups"], json!(1));
    assert_eq!(table.len(), 1);
    assert_eq!(table[0]["trades"], json!(0));
    assert_eq!(table[0]["n"], json!(0));
    assert_eq!(table[0]["o"], json!(0));
    assert_eq!(table[0]["m"], Value::Null);
    // With keys, no trade is no group.
    let keyed = result(
        &mut view,
        &query(json!({
            "strategy": {"id": "filtered", "version": 1},
            "trade_stats": {"group_by": ["buy_year"], "agg": {"n": "count"}},
        })),
    );
    assert_eq!(keyed["trade_stats"]["total_groups"], json!(0));
}

#[test]
fn trade_stats_cut_a_column_into_bins_and_order_and_limit_the_groups() {
    let (_a, mut view) = world(&CODES);
    let q = query(json!({
        "trade_stats": {
            "columns": {"close": "s.close"},
            "group_by": [{"column": "close", "edges": [200.0, 400.0]}],
            "agg": {"mean": "mean(return)"},
        },
    }));
    let out = result(&mut view, &q);
    let table = stats_rows(&out);
    let labels: Vec<&str> = table.iter().map(|g| g["close"].as_str().unwrap()).collect();
    assert_eq!(labels, ["<200", "[200,400)", ">=400"]);
    let total: u64 = table.iter().map(|g| g["trades"].as_u64().unwrap()).sum();
    assert_eq!(total, out["trades"]["total"].as_u64().unwrap());
    // No keys: one overall row. By instrument, ordered by the mean and limited.
    let overall = result(
        &mut view,
        &query(json!({"trade_stats": {"agg": {"n": "count"}}})),
    );
    assert_eq!(stats_rows(&overall).len(), 1);
    assert_eq!(stats_rows(&overall)[0]["n"], out["trades"]["total"]);
    let top = result(
        &mut view,
        &query(json!({"trade_stats": {
            "group_by": ["instrument_id"], "agg": {"mean": "mean(return)"},
            "order_by": "mean desc", "limit": 2,
        }})),
    );
    let rows = stats_rows(&top);
    assert_eq!(rows.len(), 2);
    assert!(rows[0]["mean"].as_f64() >= rows[1]["mean"].as_f64());
    assert_eq!(top["trade_stats"]["truncated"], json!(true));
}

#[test]
fn trade_stats_are_checked_and_part_of_the_canonical_query() {
    let plain = query(json!({}));
    let with = |stats: Value| query(json!({"trade_stats": stats}));
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    let a = with(json!({"agg": {"m": "mean(return)"}}));
    let b = with(json!({"agg": {"m": "mean( return )"}, "limit": 200}));
    assert_eq!(id(&a), id(&b));
    assert_ne!(id(&a), id(&plain));
    for (stats, what) in [
        (json!({}), "no agg"),
        (json!({"agg": {}}), "empty agg"),
        (json!({"agg": {"m": 3}}), "agg not text"),
        (json!({"agg": {"m": "mean(nothing)"}}), "unknown value"),
        (json!({"agg": {"m": "avg(return)"}}), "unknown function"),
        (json!({"agg": {"m": "quantile(return, 2)"}}), "p"),
        (json!({"agg": {"trades": "count"}}), "name taken"),
        (
            json!({"agg": {"m": "count"}, "group_by": ["nothing"]}),
            "key",
        ),
        (
            json!({"agg": {"m": "count"}, "group_by": ["buy_year", "buy_year"]}),
            "twice",
        ),
        (
            json!({"agg": {"m": "count"}, "columns": {"c": "s.close"},
                   "group_by": [{"column": "c", "edges": [2, 1]}]}),
            "edges",
        ),
        (
            json!({"agg": {"m": "count"}, "order_by": "nothing"}),
            "order_by",
        ),
        (json!({"agg": {"m": "count"}, "limit": 0}), "limit"),
        (json!({"agg": {"m": "count"}, "extra": 1}), "field"),
    ] {
        assert_eq!(
            compile(&with(stats), &resolve).unwrap_err().code,
            "QQL_INVALID_QUERY",
            "{what}"
        );
    }
    // The same column in the list and the table must be the same.
    let clash = query(json!({
        "trade_list": {"columns": {"c": "s.close"}},
        "trade_stats": {"columns": {"c": "s.open"}, "agg": {"m": "count"}},
    }));
    assert_eq!(
        compile(&clash, &resolve).unwrap_err().code,
        "QQL_INVALID_QUERY"
    );
}

#[test]
fn trade_stats_come_with_each_variant() {
    let (_a, mut view) = world(&CODES);
    let out = result(
        &mut view,
        &query(json!({
            "variants": {
                "a": {},
                "b": script_with(json!({"exit": "position.bars_held >= 2"})),
            },
            "trade_stats": {"agg": {"n": "count", "mean": "mean(return)"}},
        })),
    );
    let variants = out["variants"].as_array().unwrap();
    assert_eq!(variants.len(), 2);
    for variant in variants {
        let rows = stats_rows(variant);
        assert_eq!(rows.len(), 1, "{variant}");
        assert_eq!(rows[0]["n"], variant["trades"]["total"]);
    }
    assert_ne!(
        stats_rows(&variants[0])[0]["n"],
        stats_rows(&variants[1])[0]["n"]
    );
}

/// A Strategy restricted to a market runs the instruments query, its trace and its grade
/// (the price, peak and Exit roots share its universe), and what it gives is the unrestricted
/// Strategy's for the instruments of that market.
#[test]
fn a_strategy_of_one_market_gives_the_cases_of_that_markets_instruments() {
    let (_a, mut view) = world(&CODES);
    let all = result(&mut view, &graded(json!({})));
    let prime_query = graded(json!({"strategy": {"id": "prime", "version": 1}}));
    let prime = result(&mut view, &prime_query);
    let is_prime = |id: &str| {
        CODES
            .iter()
            .position(|c| id == format!("JP_{}", &c[..4]))
            .is_some_and(|k| k % 2 == 0)
    };
    let cases = |r: &Value| r["worst"].as_array().unwrap().clone();
    assert!(!cases(&prime).is_empty(), "{prime}");
    for case in cases(&prime) {
        let id = case["instrument_id"].as_str().unwrap();
        assert!(is_prime(id), "{id}");
        assert_eq!(&case, self::case(&all, id), "{id}");
    }
    let expected: Vec<Value> = cases(&all)
        .into_iter()
        .filter(|c| is_prime(c["instrument_id"].as_str().unwrap()))
        .collect();
    assert_eq!(cases(&prime).len(), expected.len());
    assert_eq!(
        prime["instruments"]["traded"].as_u64().unwrap(),
        expected.len() as u64
    );
    // The peak day's population is the market's too.
    assert!(
        prime["instruments"]["qualified_at_peak"].as_u64().unwrap()
            < all["instruments"]["qualified_at_peak"].as_u64().unwrap()
    );
    // The trace of a case runs and is the unrestricted Strategy's.
    let id = cases(&prime)[0]["instrument_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let restricted = compile(&prime_query, &resolve).unwrap();
    let traced = trace(&mut view, &restricted, &id).unwrap();
    let plain = compile(&graded(json!({})), &resolve).unwrap();
    let plain = trace(&mut view, &plain, &id).unwrap();
    assert_eq!(traced["trades"], plain["trades"]);
}

/// The sessions of `world`: the weekdays by its calendar rule.
fn sessions() -> Vec<Date> {
    let mut sessions = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        if (d.0 + 3).rem_euclid(7) < 5 {
            sessions.push(d);
        }
        d = d.next();
    }
    sessions
}

/// `world` with a notice that a delisting was decided on `decided_on` for the code `code`
/// (four digits): usable from the next session. The delisting day is the last session.
fn with_notice(root: &TempDir, code: &str, decided_on: Date) -> View {
    use qrp_data::{Delisted, Designation, Supervision};
    let all = sessions();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[Delisted {
                date: fetched,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                reason: "上場維持基準への不適合".into(),
            }]),
            Some(&[Supervision {
                date: decided_on,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                released: None,
                designation: Designation::DelistingDecided,
                note: String::new(),
            }]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

#[test]
fn a_notice_stops_the_buys_and_sells_what_is_held_alike_by_both_paths() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let listed = |extra: Value| {
        let mut q = query(json!({"trade_list": {"limit": 10000}}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    };
    let (root, mut view) = world(&CODES);
    let before = result(&mut view, &listed(json!({})));
    let mine = |r: &Value| -> Vec<Value> {
        trades_of(r)
            .into_iter()
            .filter(|t| t["instrument_id"] == "JP_1301")
            .collect()
    };
    let all = sessions();
    let index = |text: &str| all.iter().position(|d| d.to_string() == text).unwrap();
    // A trade that is sold by the Exit at least two sessions after the buy.
    let held = mine(&before)
        .into_iter()
        .find(|t| {
            !t["sell_date"].is_null()
                && index(t["sell_date"].as_str().unwrap())
                    >= index(t["buy_date"].as_str().unwrap()) + 2
        })
        .unwrap_or_else(|| panic!("the fixture holds 1301 for two sessions: {before}"));
    let bought = held["buy_date"].as_str().unwrap();
    // The notice is usable from the session of the buy: its decision day is the one after the
    // fill, so the position is sold at the next open, and nothing is bought from then on.
    let from = all[index(bought) - 1];
    let mut noticed = with_notice(&root, "1301", from);
    let after = result(&mut noticed, &listed(json!({})));
    let rows = mine(&after);
    assert!(rows.len() < mine(&before).len(), "{after}");
    let row = rows
        .iter()
        .find(|t| t["buy_date"] == bought)
        .unwrap_or_else(|| panic!("the buy before the notice stays: {after}"));
    assert_eq!(
        row["sell_date"].as_str(),
        Some(all[index(bought) + 1].to_string().as_str()),
        "sold at the first open after the notice: {row}"
    );
    for t in &rows {
        assert!(
            t["buy_date"].as_str().unwrap() <= bought,
            "nothing is bought after the notice: {t}"
        );
    }
    // The others are untouched.
    let others = |r: &Value| -> Vec<Value> {
        trades_of(r)
            .into_iter()
            .filter(|t| t["instrument_id"] != "JP_1301")
            .collect()
    };
    assert_eq!(others(&after), others(&before));
    // The engine path (no trade list there) tells the same cases.
    let plain = result(&mut noticed, &query(json!({})));
    let preview = result(&mut noticed, &query(engine));
    assert_eq!(plain["instruments"], preview["instruments"]);
    assert_eq!(plain["trades"], preview["trades"]);
    for list in ["worst", "best"] {
        let (x, y) = (
            plain[list].as_array().unwrap(),
            preview[list].as_array().unwrap(),
        );
        assert_eq!(x.len(), y.len(), "{list}");
        for (x, y) in x.iter().zip(y) {
            for key in ["instrument_id", "first_entry_date", "trades"] {
                assert_eq!(x[key], y[key], "{list} {key}");
            }
            let (p, q) = (x["e"].as_f64().unwrap(), y["e"].as_f64().unwrap());
            assert!((p - q).abs() <= 1e-9 * q.abs().max(1.0), "{list} {p} {q}");
        }
    }
    let after = result(&mut noticed, &listed(json!({})));
    let row = mine(&after)
        .into_iter()
        .find(|t| t["buy_date"] == bought)
        .unwrap();
    assert_eq!(row["exit"], "DELISTED", "{row}");
}

/// `world` with 1301 designated as 監理銘柄（確認中）on `designated` (usable from the next
/// session), never released.
fn with_supervision(root: &TempDir, code: &str, designated: Date) -> View {
    use qrp_data::{Designation, Supervision};
    let all = sessions();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[]),
            Some(&[Supervision {
                date: designated,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                released: None,
                designation: Designation::SupervisionConfirming,
                note: String::new(),
            }]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

#[test]
fn a_supervised_instrument_is_not_bought_and_what_is_held_is_not_sold_for_it() {
    let listed = |extra: Value| {
        let mut q = query(json!({"trade_list": {"limit": 10000}}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    };
    let (root, mut view) = world(&CODES);
    let before = result(&mut view, &listed(json!({})));
    let mine = |r: &Value| -> Vec<Value> {
        trades_of(r)
            .into_iter()
            .filter(|t| t["instrument_id"] == "JP_1301")
            .collect()
    };
    let all = sessions();
    let index = |text: &str| all.iter().position(|d| d.to_string() == text).unwrap();
    let held = mine(&before)
        .into_iter()
        .find(|t| {
            !t["sell_date"].is_null()
                && index(t["sell_date"].as_str().unwrap())
                    >= index(t["buy_date"].as_str().unwrap()) + 2
        })
        .unwrap_or_else(|| panic!("the fixture holds 1301 for two sessions: {before}"));
    let bought = held["buy_date"].as_str().unwrap();
    // Usable from the session of the buy: nothing is bought from then on, and the position
    // is sold by its Exit as before (a supervised holding is sold at the 整理銘柄 notice).
    let mut supervised = with_supervision(&root, "1301", all[index(bought) - 1]);
    let after = result(&mut supervised, &listed(json!({})));
    let rows = mine(&after);
    assert!(rows.len() < mine(&before).len(), "{after}");
    let row = rows
        .iter()
        .find(|t| t["buy_date"] == bought)
        .unwrap_or_else(|| panic!("the buy before the designation stays: {after}"));
    assert_eq!(row["sell_date"], held["sell_date"], "{row}");
    assert_eq!(row["exit"], held["exit"], "{row}");
    for t in &rows {
        assert!(
            t["buy_date"].as_str().unwrap() <= bought,
            "nothing is bought after the designation: {t}"
        );
    }
}

/// `world` with the JPX list saying `code` (four digits) is delisted on `delisting`, and no
/// decision day: the notice is usable from the delisting day itself (`NO_NOTICE`).
fn with_listed(root: &TempDir, code: &str, delisting: Date) -> View {
    use qrp_data::Delisted;
    let all = sessions();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[Delisted {
                date: delisting,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                reason: "他社による買収".into(),
            }]),
            Some(&[]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

/// A holding of an instrument whose price rows stopped on its delisting day is settled at the
/// latest close (quantity-engine.md §4.6a): the trade is closed there (`SETTLED`) instead of
/// being counted `OPEN`, at the value the open holding had, and the engine path agrees.
#[test]
fn a_delisted_holding_is_settled_at_its_last_close_alike_by_both_paths() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let listed = |extra: Value| {
        let mut q = query(json!({"trade_list": {"limit": 10000}}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    };
    let all = sessions();
    let ended = CODES[1];
    let mine = |r: &Value| -> Vec<Value> {
        trades_of(r)
            .into_iter()
            .filter(|t| t["instrument_id"] == "JP_1302")
            .collect()
    };
    // The index where the instrument's last row is: one at which it is held at the end.
    for last in 100..160 {
        let (root, mut view) = world_with(&CODES, None, Some((ended, last)), None);
        let before = result(&mut view, &listed(json!({})));
        let Some(open) = mine(&before).into_iter().find(|t| t["open"] == json!(true)) else {
            continue;
        };
        let mut settled = with_listed(&root, "1302", all[last + 1]);
        let after = result(&mut settled, &listed(json!({})));
        let row = mine(&after)
            .into_iter()
            .find(|t| t["buy_date"] == open["buy_date"])
            .unwrap_or_else(|| panic!("the trade stays: {after}"));
        assert_eq!(row["open"], json!(false), "{row}");
        assert_eq!(row["exit"], "SETTLED", "{row}");
        assert_eq!(
            row["sell_date"].as_str(),
            Some(all[last + 1].to_string().as_str()),
            "{row}"
        );
        // Cashed in at the latest close: the value the open holding had.
        let (x, y) = (
            row["return"].as_f64().unwrap(),
            open["return"].as_f64().unwrap(),
        );
        assert!((x - y).abs() <= 1e-12, "{x} {y}");
        // Nothing else changes.
        let others = |r: &Value| -> Vec<Value> {
            trades_of(r)
                .into_iter()
                .filter(|t| t["instrument_id"] != "JP_1302")
                .collect()
        };
        assert_eq!(others(&after), others(&before));
        // The engine path settles the same cases.
        let plain = result(&mut settled, &query(json!({})));
        let preview = result(&mut settled, &query(engine));
        assert_eq!(plain["instruments"], preview["instruments"]);
        assert_eq!(plain["trades"], preview["trades"]);
        // The value of the trade too (the engine path counted the fills alone, and a settled
        // holding has no sale: its `e` was 0, 旧Issue 1736).
        let e_of = |r: &Value| -> f64 {
            ["worst", "best"]
                .iter()
                .flat_map(|k| r[k].as_array().into_iter().flatten())
                .find(|c| c["instrument_id"] == "JP_1302")
                .unwrap_or_else(|| panic!("JP_1302 is listed: {r}"))["e"]
                .as_f64()
                .unwrap()
        };
        let (a, b) = (e_of(&plain), e_of(&preview));
        assert!(
            b > 0.0 && (a - b).abs() <= 1e-9 * a.abs(),
            "e: direct {a} engine {b}"
        );
        return;
    }
    panic!("no end of the instrument leaves a holding at its last row");
}

/// The `e` of `id` in the instruments answer (the worst/best lists hold it).
fn e_in(answer: &Value, id: &str) -> Option<f64> {
    ["worst", "best"]
        .iter()
        .flat_map(|k| answer[k].as_array().into_iter().flatten())
        .find(|c| c["instrument_id"] == id)
        .and_then(|c| c["e"].as_f64())
}

/// A consolidation pays cash for the fraction of a share it leaves: the engine path counts
/// it (旧Issue 1736: it counted the fills alone, and its value ran below the direct path's by
/// the cash). The direct path does not cash the fraction (旧Issue 1699: the engine only, about
/// 0.1%), so the two agree to that and no further, and the engine path moves up to it.
#[test]
fn a_consolidation_pays_its_fraction_on_the_engine_path() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let mut closer = 0;
    for factor in [3.0, 7.0] {
        for at in [60_usize, 110] {
            let (_a, mut view) = world_with_factor(&CODES, Some((CODES[0], at, factor)));
            let plain = result(&mut view, &query(json!({})));
            let preview = result(&mut view, &query(engine.clone()));
            let (a, b) = (e_in(&plain, "JP_1301"), e_in(&preview, "JP_1301"));
            let (Some(a), Some(b)) = (a, b) else {
                panic!("JP_1301 is listed: {plain} {preview}");
            };
            // The fraction is cash the holding gets on top: never below what the fills say.
            assert!(
                (a - b).abs() <= 1e-3 * a.abs() && b >= a - 1e-12,
                "{factor} {at}: direct {a} engine {b}"
            );
            closer += 1;
        }
    }
    assert_eq!(closer, 4);
}

/// The lit days of an instrument as the trace tells them: `Some(true)` the Entry and the
/// Filter held, `Some(false)` one of them said no (or the instrument was not in the universe),
/// `None` they could not be told.
fn lit_states(traced: &Value) -> Vec<Option<bool>> {
    let days = &traced["days"];
    let threshold = traced["threshold"].as_f64().unwrap();
    let n = days["date"].as_array().unwrap().len();
    (0..n)
        .map(|t| {
            if days["qualified"][t] != json!(true) {
                return Some(false);
            }
            let score = days["signal"][t].as_f64().map(|x| x >= threshold);
            let filter = days["condition"][t].as_bool();
            match (score, filter) {
                (Some(true), Some(true)) => Some(true),
                (Some(false), _) | (_, Some(false)) => Some(false),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn reentry_off_is_the_query_and_the_answer_it_always_was() {
    let (_a, mut view) = world(&CODES);
    let plain = query(json!({}));
    let base = compile(&plain, &resolve).unwrap();
    for off in [json!(false), Value::Null] {
        let q = query(json!({ "reentry": off }));
        assert_eq!(compile(&q, &resolve).unwrap().id, base.id);
        assert_eq!(result(&mut view, &q), result(&mut view, &plain));
    }
    assert!(result(&mut view, &plain).get("entries").is_none());
    let on = compile(&query(json!({"reentry": true})), &resolve).unwrap();
    assert_ne!(on.id, base.id);
    assert_eq!(on.canonical["reentry"], json!(true));
    assert!(base.canonical.get("reentry").is_none());
    // Not a truth value, or the engine's path (one position per instrument).
    let error = compile(&query(json!({"reentry": "yes"})), &resolve).unwrap_err();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
    let error = compile(
        &query(json!({"reentry": true, "settings": {"target_gross_budget_jpy": 100_000_000, "minimum_purchasable_lots": 1}})),
        &resolve,
    )
    .unwrap_err();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
}

#[test]
fn reentry_buys_once_for_each_run_of_lit_days_and_the_trades_overlap_alone() {
    let (_a, mut view) = world(&CODES);
    let q = graded(json!({"reentry": true, "trade_list": {"limit": 10000}}));
    let instruments = compile(&q, &resolve).unwrap();
    let answer = result(&mut view, &q);
    let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
    let (mut lit_days, mut continued, mut buys, mut trades) = (0_u64, 0_u64, 0_usize, 0_usize);
    let mut overlapped = false;
    for id in &ids {
        let traced = trace(&mut view, &instruments, id).unwrap();
        let dates: Vec<String> = traced["days"]["date"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().to_owned())
            .collect();
        // The runs as the rule reads them: a day that says no ends a run, a day that cannot be
        // told carries it, and only a run's first day is bought.
        let mut on = false;
        let mut expected = Vec::new();
        for (t, state) in lit_states(&traced).into_iter().enumerate() {
            match state {
                Some(true) => {
                    lit_days += 1;
                    if on {
                        continued += 1;
                    } else {
                        on = true;
                        buys += 1;
                        if t + 1 < dates.len() {
                            expected.push(dates[t + 1].clone());
                        }
                    }
                }
                Some(false) => on = false,
                None => {}
            }
        }
        let got: Vec<String> = traced["trades"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["buy_date"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(got, expected, "{id}");
        trades += got.len();
        // A trade's sales are its own: a later buy can come before an earlier trade's last sale.
        let trade_list = traced["trades"].as_array().unwrap();
        for (a, trade) in trade_list.iter().enumerate() {
            let sells = trade["sells"].as_array().unwrap();
            if let Some(last) = sells.last().filter(|s| s["all"] == json!(true)) {
                let end = last["date"].as_str().unwrap();
                overlapped |= trade_list[a + 1..]
                    .iter()
                    .any(|later| later["buy_date"].as_str().unwrap() < end);
            }
        }
    }
    assert!(
        continued > 0 && overlapped,
        "the fixture continues runs and overlaps"
    );
    let entries = &answer["entries"];
    assert_eq!(entries["lit_days"], json!(lit_days));
    assert_eq!(entries["continued_days"], json!(continued));
    assert_eq!(answer["grade"]["entry"]["lit_days"], json!(lit_days));
    assert_eq!(
        entries["continued_share"].as_f64().unwrap(),
        continued as f64 / lit_days as f64
    );
    assert!(entries["max_open_seen"].as_u64().unwrap() >= 2);
    // The decisions, less the last day's (no next open), are the trades.
    assert_eq!(lit_days - continued, buys as u64);
    assert_eq!(answer["trades"]["total"], json!(trades));
    let rows = trades_of(&answer);
    assert_eq!(rows.len(), trades);
    // The ten most traded instruments' share of all trades.
    let mut counts: Vec<usize> = ids
        .iter()
        .map(|id| {
            rows.iter()
                .filter(|r| r["instrument_id"] == id.as_str())
                .count()
        })
        .collect();
    counts.sort_unstable_by(|a, b| b.cmp(a));
    let top: usize = counts.iter().take(10).sum();
    assert!((entries["top10_share"].as_f64().unwrap() - top as f64 / trades as f64).abs() < 1e-12);
    // An instrument's trades multiply to its E, overlapping or not.
    for case in answer["worst"].as_array().unwrap() {
        let id = case["instrument_id"].as_str().unwrap();
        let growth: f64 = rows
            .iter()
            .filter(|r| r["instrument_id"] == id)
            .map(|r| 1.0 + r["return"].as_f64().unwrap())
            .product();
        let e = case["e"].as_f64().unwrap();
        assert!((growth - e).abs() < 1e-9 * e.max(1.0), "{id}: {growth} {e}");
    }
}

#[test]
fn a_run_that_was_not_bought_on_its_first_day_is_not_bought_later() {
    let (_a, mut view) = world(&CODES);
    let all = result(
        &mut view,
        &query(json!({"reentry": true, "trade_list": {"limit": 10000}})),
    );
    // Only one candidate a day is taken: the others' runs are skipped to their end.
    let cut = result(
        &mut view,
        &query(json!({"reentry": true, "top_k": {"k": 1}, "trade_list": {"limit": 10000}})),
    );
    let key = |r: &Value| format!("{} {}", r["instrument_id"], r["buy_date"]);
    let every: Vec<String> = trades_of(&all).iter().map(key).collect();
    let taken: Vec<String> = trades_of(&cut).iter().map(key).collect();
    assert!(!taken.is_empty() && taken.len() < every.len());
    assert!(taken.iter().all(|t| every.contains(t)), "{taken:?}");
}

#[test]
fn overlapping_trades_stage_and_sell_each_on_its_own() {
    let (_a, mut view) = world(&CODES);
    let q = graded(json!({
        "strategy": {"id": "staged", "version": 1},
        "reentry": true,
        "trade_list": {"limit": 10000},
    }));
    let answer = result(&mut view, &q);
    let rows = trades_of(&answer);
    assert!(answer["entries"]["max_open_seen"].as_u64().unwrap() >= 2);
    assert_eq!(answer["trades"]["total"], json!(rows.len()));
    // Some trade sold a first stage and then the rest, while another was held.
    let instruments = compile(&q, &resolve).unwrap();
    let mut staged = 0;
    for id in view.instrument_ids().map(str::to_owned).collect::<Vec<_>>() {
        let traced = trace(&mut view, &instruments, &id).unwrap();
        for trade in traced["trades"].as_array().unwrap() {
            let sells = trade["sells"].as_array().unwrap();
            if sells.len() > 1 && sells[0]["all"] == json!(false) {
                staged += 1;
            }
        }
    }
    assert!(staged > 0, "the fixture stages: {answer}");
    for case in answer["worst"].as_array().unwrap() {
        let id = case["instrument_id"].as_str().unwrap();
        let growth: f64 = rows
            .iter()
            .filter(|r| r["instrument_id"] == id)
            .map(|r| 1.0 + r["return"].as_f64().unwrap())
            .product();
        let e = case["e"].as_f64().unwrap();
        assert!((growth - e).abs() < 1e-9 * e.max(1.0), "{id}: {growth} {e}");
    }
    assert_eq!(
        answer["grade"]["entry"]["lit_days"],
        answer["entries"]["lit_days"]
    );
}

/// The compiled expressions of a script's chart statements, under its declarations.
fn chart_plans(script: &str) -> Vec<qrp_qql::instruments::ChartPlan> {
    use qrp_qql::instruments::{ChartExpression, ChartPlan};
    let lowered = lower(script).unwrap();
    let definition = lowered.definition();
    let compile_one = |series: &qrp_strategy::script::ChartSeries| {
        let program = definition
            .compile_expression(&series.expanded, &[], &qrp_dsl::expand::NoFeatures)
            .unwrap()
            .0;
        ChartExpression {
            name: series.name.clone(),
            condition: series.hindsight.map_or_else(
                || matches!(program.output_type().kind, qrp_dsl::Kind::Condition),
                |h| h.kind.is_condition(),
            ),
            hindsight: series.hindsight,
            program,
        }
    };
    lowered
        .charts
        .iter()
        .map(|chart| ChartPlan {
            pane: chart.pane,
            log: chart.log,
            hline: chart.hline,
            ymin: chart.ymin,
            ymax: chart.ymax,
            lines: chart.lines.iter().map(compile_one).collect(),
            bars: chart.bars.as_ref().map(compile_one),
            mark: chart.mark.map(qrp_strategy::script::ChartMark::name),
            band: chart.band.unwrap_or(chart.mark.is_none()),
        })
        .collect()
}

const MACD_CHARTS: &str = "\
import primary jquants.equity.daily as s
ema_fast = ema(s.adj_close, 12, start=first)
ema_slow = ema(s.adj_close, 26, start=first)
macd_line = ema_fast - ema_slow
macd_signal = ema(macd_line, 9, start=first)
macd_hist = macd_line - macd_signal
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
chart(ema_fast, ema_slow)
chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)
";

/// A line beside the price is drawn on the price chart's axis (the adjusted prices): one in
/// traded prices is scaled by the day's split, so it is continuous across a split, and a line
/// in a pane is left as it is.
#[test]
fn a_chart_line_in_traded_prices_is_brought_to_the_adjusted_axis() {
    use qrp_qql::instruments::charts;
    const AT: usize = 100;
    let (_a, mut view) = world_with_split(&CODES, Some((CODES[0], AT)));
    let script = "\
import primary jquants.equity.daily as s
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
chart(s.close, s.adj_close)
chart(s.close, pane = true)
";
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[0][..4]))
        .unwrap()
        .to_owned();
    let (from, to) = (day("2024-01-01"), day("2024-08-30"));
    let drawn = charts(&view, &chart_plans(script), &id, from, to).unwrap();
    let column = |value: &Value| -> Vec<f64> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect()
    };
    let (traded, adjusted) = (
        column(&drawn["charts"][0]["lines"][0]["values"]),
        column(&drawn["charts"][0]["lines"][1]["values"]),
    );
    for (t, (a, b)) in traded.iter().zip(&adjusted).enumerate() {
        assert!((a - b).abs() < 1e-9 * b.abs(), "day {t}: {a} {b}");
    }
    // In a pane the traded close falls on the split day, as the stored one does.
    let raw = column(&drawn["charts"][1]["lines"][0]["values"]);
    assert!(
        (1..raw.len()).any(|t| raw[t] / raw[t - 1] < 0.7),
        "the traded close halves"
    );
    // The plain trace, from the same roles, is not changed by the statements.
    let q = query(json!({"strategy": {"id": "rising", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    assert!(
        trace(&mut view, &instruments, &id)
            .unwrap()
            .get("charts")
            .is_none()
    );
}

/// A line that reads more history than the period's start has is computed from the first day
/// that works: the days before it stay in the answer, unknown, and `evaluated_from` says where
/// the values begin (the screen need not read a refusal for the day).
#[test]
fn a_chart_line_that_needs_more_history_is_unknown_before_the_first_day_it_can_be_computed() {
    use qrp_qql::instruments::charts;
    let (_a, view) = world(&CODES);
    let script = "\
import primary jquants.equity.daily as s
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
chart(rolling_mean(s.adj_close, 30), pane = true)
";
    let id = view.instrument_ids().next().unwrap().to_owned();
    let (from, to) = (day("2024-01-01"), day("2024-08-30"));
    let drawn = charts(&view, &chart_plans(script), &id, from, to).unwrap();
    let days = drawn["days"].as_array().unwrap();
    let values = drawn["charts"][0]["lines"][0]["values"].as_array().unwrap();
    assert_eq!(days.len(), values.len());
    let evaluated = drawn["evaluated_from"].as_str().unwrap();
    let at = days.iter().position(|d| d == evaluated).unwrap();
    assert!(
        at > 0,
        "the period starts before the history the line needs"
    );
    assert!(values[..at].iter().all(Value::is_null), "unknown before");
    assert!(
        values[at..].iter().all(|v| v.is_f64()),
        "computed from there"
    );
    // The same line from the day it works gives the same values and the same days after it.
    let again = charts(&view, &chart_plans(script), &id, day(evaluated), to).unwrap();
    assert_eq!(again["evaluated_from"], json!(evaluated));
    assert_eq!(
        again["charts"][0]["lines"][0]["values"].as_array().unwrap()[..],
        values[at..]
    );
    // A period that already has the history is not changed: from = evaluated_from.
    assert_eq!(again["days"].as_array().unwrap()[..], days[at..]);
}

/// An expression that ranks the instruments (a chart line may) is the rank among all of them,
/// whichever instrument is drawn; an instrument the data does not have and a period without a
/// market day are refused.
#[test]
fn a_chart_expression_can_rank_among_the_instruments_and_a_bad_ask_is_refused() {
    use qrp_qql::instruments::charts;
    let (_a, view) = world(&CODES);
    let script = "\
import primary jquants.equity.daily as s
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
chart(rank(s.close), pane = true, ymin = 0, ymax = 1)
";
    let plans = chart_plans(script);
    let (from, to) = (day("2024-02-01"), day("2024-03-01"));
    // The instruments' closes are ordered by their code in the fixture (100 * (k + 1) plus a
    // swing of 8), so the ranks of a day run in the order of the codes.
    let mut ranks = Vec::new();
    for code in CODES {
        let id = view
            .instrument_ids()
            .find(|id| id.contains(&code[..4]))
            .unwrap()
            .to_owned();
        let drawn = charts(&view, &plans, &id, from, to).unwrap();
        let values = drawn["charts"][0]["lines"][0]["values"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            values
                .iter()
                .all(|v| v.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)))
        );
        ranks.push(values[0].as_f64().unwrap());
    }
    assert!(ranks.windows(2).all(|w| w[0] < w[1]), "{ranks:?}");
    assert_eq!(
        charts(&view, &plans, "JP_0000", from, to).unwrap_err().code,
        "QQL_UNKNOWN_CODE"
    );
    let id = view.instrument_ids().next().unwrap().to_owned();
    assert_eq!(
        charts(&view, &plans, &id, Date(0), Date(1))
            .unwrap_err()
            .code,
        "INVALID_RANGE"
    );
    // No statement, no series.
    let none = charts(&view, &[], &id, from, to).unwrap();
    assert_eq!(none["charts"], json!([]));
}

/// A price band is the universe's rule: an open band gives the unrestricted answer, and a
/// band that cuts an instrument's closes buys only on the days its close is inside (a
/// re-entry run is cut where the close leaves the band).
#[test]
fn a_price_band_is_the_universe_and_cuts_the_runs_where_the_close_leaves_it() {
    let (_a, mut view) = world(&CODES);
    let extra = json!({"reentry": true, "trade_list": {"limit": 10000}});
    let all = result(&mut view, &graded(extra.clone()));
    let mut wide_query = graded(extra.clone());
    wide_query["strategy"] = json!({"id": "wide_band", "version": 1});
    let wide = result(&mut view, &wide_query);
    assert_eq!(wide["trades"], all["trades"]);
    assert_eq!(wide["worst"], all["worst"]);

    let mut band_query = graded(extra);
    band_query["strategy"] = json!({"id": "band", "version": 1});
    let banded = result(&mut view, &band_query);
    let instruments = compile(&band_query, &resolve).unwrap();
    let plain = compile(&graded(json!({"reentry": true})), &resolve).unwrap();
    let mut bought = 0;
    for id in view.instrument_ids().map(str::to_owned).collect::<Vec<_>>() {
        let traced = trace(&mut view, &instruments, &id).unwrap();
        let unrestricted = trace(&mut view, &plain, &id).unwrap();
        let days = &traced["days"];
        let dates: Vec<&str> = days["date"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap())
            .collect();
        for (t, close) in days["close"].as_array().unwrap().iter().enumerate() {
            let inside = close.as_f64().is_some_and(|c| c >= 205.0);
            // Outside the band the instrument is outside the universe; inside, the day is
            // as qualified as it is without a band.
            assert_eq!(
                days["qualified"][t] == json!(true),
                inside && unrestricted["days"]["qualified"][t] == json!(true),
                "{id} {t}"
            );
        }
        for trade in traced["trades"].as_array().unwrap() {
            let buy = trade["buy_date"].as_str().unwrap();
            let decided = dates.iter().position(|d| *d == buy).unwrap() - 1;
            assert!(
                days["close"][decided].as_f64().unwrap() >= 205.0,
                "{id} {buy}"
            );
            bought += 1;
        }
    }
    assert!(bought > 0, "the band keeps some buys: {banded}");
    assert!(banded["trades"]["total"].as_u64().unwrap() < all["trades"]["total"].as_u64().unwrap());
}

fn rising_query(extra: Value) -> Value {
    let mut q = query(json!({
        "strategy": {"id": "rising", "version": 1},
    }));
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

#[test]
fn distinct_and_across_sum_up_the_groups_without_a_label() {
    let (_a, mut view) = world(&CODES);
    let out = result(
        &mut view,
        &rising_query(json!({
            "trade_list": {"limit": 10000},
            "trade_stats": {
                "group_by": ["buy_month"],
                "agg": {
                    "n": "count", "pd": "per_day", "months": "distinct(buy_month)",
                    "years": "distinct(buy_year)", "names": "distinct(instrument_id)",
                    "days": "distinct(buy_date)",
                },
                "across": {
                    "up": "positive(pd)", "down": "negative(pd)", "worst": "min(pd)",
                    "best": "max(pd)", "has": "known(pd)",
                },
                "limit": 10000,
            },
        })),
    );
    let table = &out["trade_stats"];
    let rows = stats_rows(&out);
    let trades = trades_of(&out);
    let distinct = |f: &dyn Fn(&Value) -> String| -> usize {
        trades
            .iter()
            .map(f)
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    // Per group: the number of different buy months is 1 (the group's own); over all trades
    // a table without keys counts them all.
    for row in &rows {
        assert_eq!(row["months"], json!(1), "{row}");
    }
    let all = rising_query(json!({
        "trade_list": {"limit": 10000},
        "trade_stats": {"agg": {
            "months": "distinct(buy_month)", "years": "distinct(buy_year)",
            "names": "distinct(instrument_id)", "days": "distinct(buy_date)",
        }},
    }));
    let whole = result(&mut view, &all);
    let one = &stats_rows(&whole)[0];
    let month = |r: &Value| r["buy_date"].as_str().unwrap()[..7].to_owned();
    assert_eq!(one["months"], json!(distinct(&month)));
    assert_eq!(
        one["years"],
        json!(distinct(
            &|r| r["buy_date"].as_str().unwrap()[..4].to_owned()
        ))
    );
    assert_eq!(
        one["names"],
        json!(distinct(&|r| r["instrument_id"]
            .as_str()
            .unwrap()
            .to_owned()))
    );
    assert_eq!(
        one["days"],
        json!(distinct(&|r| r["buy_date"].as_str().unwrap().to_owned()))
    );

    // `across` over all the groups of the table, from the figures it shows.
    let values: Vec<f64> = rows.iter().filter_map(|r| r["pd"].as_f64()).collect();
    let across = &table["across"];
    assert_eq!(
        across["up"]["value"],
        json!(values.iter().filter(|v| **v > 0.0).count())
    );
    assert_eq!(
        across["down"]["value"],
        json!(values.iter().filter(|v| **v < 0.0).count())
    );
    assert_eq!(across["has"]["value"], json!(values.len()));
    assert_eq!(across["up"]["groups"], json!(values.len()));
    assert_eq!(
        across["worst"]["value"].as_f64().unwrap(),
        values.iter().copied().fold(f64::INFINITY, f64::min)
    );
    assert_eq!(
        across["best"]["value"].as_f64().unwrap(),
        values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
    );
    // Without `across` there is none; a name that is not a figure is refused.
    let plain = rising_query(json!({
        "trade_stats": {"group_by": ["buy_month"], "agg": {"pd": "per_day"}},
    }));
    assert!(
        result(&mut view, &plain)["trade_stats"]
            .get("across")
            .is_none()
    );
    for bad in [
        json!({"agg": {"pd": "per_day"}, "across": {"x": "positive(nothing)"}}),
        json!({"agg": {"pd": "per_day"}, "across": {"x": "mean(pd)"}}),
        json!({"agg": {"pd": "per_day"}, "across": {}}),
        json!({"agg": {"d": "distinct(nothing)"}}),
    ] {
        assert_eq!(
            compile(&query(json!({"trade_stats": bad})), &resolve)
                .unwrap_err()
                .code,
            "QQL_INVALID_QUERY"
        );
    }
}

/// `regime(condition)` in the table's `group_by` is a hidden column of that condition on the
/// decision day: the same groups as naming the column, shown under the key as written.
#[test]
fn a_regime_key_of_the_table_is_a_condition_column_of_the_decision_day() {
    let (_a, mut view) = world(&CODES);
    let condition = "s.adj_close < s.adj_open";
    let by_regime = result(
        &mut view,
        &query(json!({
            "trade_stats": {
                "group_by": [format!("regime({condition})")],
                "agg": {"n": "count", "mean": "mean(return)"},
            },
        })),
    );
    let by_column = result(
        &mut view,
        &query(json!({
            "trade_stats": {
                "columns": {"down": condition},
                "group_by": ["down"],
                "agg": {"n": "count", "mean": "mean(return)"},
            },
        })),
    );
    let key = format!("regime({condition})");
    let (a, b) = (stats_rows(&by_regime), stats_rows(&by_column));
    assert_eq!(a.len(), 2, "{a:?}");
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x[&key], y["down"]);
        assert_eq!(x["n"], y["n"]);
        assert_eq!(x["mean"], y["mean"]);
    }
    assert_eq!(by_regime["trade_stats"]["group_by"], json!([key]));
    // The hidden column is not in the canonical query, which compiles again to the same id.
    let first = compile(
        &query(json!({"trade_stats": {"group_by": [format!("regime( {condition} )")], "agg": {"n": "count"}}})),
        &resolve,
    )
    .unwrap();
    assert!(first.canonical["trade_stats"].get("columns").is_none());
    assert_eq!(
        first.canonical["trade_stats"]["group_by"],
        json!([format!("regime({condition})")])
    );
    let again = compile(&first.canonical, &resolve).unwrap();
    assert_eq!(again.id, first.id);
    // What it groups by is a condition.
    let number = compile(
        &query(json!({"trade_stats": {"group_by": ["regime(s.close)"], "agg": {"n": "count"}}})),
        &resolve,
    )
    .expect_err("refused");
    assert!(number.message.contains("条件"), "{}", number.message);
    let empty = compile(
        &query(json!({"trade_stats": {"group_by": ["regime()"], "agg": {"n": "count"}}})),
        &resolve,
    )
    .expect_err("refused");
    assert!(empty.message.contains("regime"), "{}", empty.message);
}

fn search_with_entries(extra: Value) -> Result<qrp_qql::Search, QqlError> {
    let mut q = json!({
        "kind": "search",
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
        "entries": {"rising": {"strategy": {"id": "rising", "version": 1}}},
        "agg": {"n": "count()"},
    });
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    qrp_qql::compile_with(&q, &qrp_dsl::expand::NoFeatures, &resolve)
}

fn count_of(view: &mut View, extra: Value) -> u64 {
    let search = search_with_entries(extra).unwrap();
    let out = qrp_qql::run(view, None, &search).unwrap();
    let at = out.columns.iter().position(|c| c == "n").unwrap();
    out.rows.first().map_or(0, |row| row[at].as_u64().unwrap())
}

/// `entry_lit(name)` in a search is the Entry's lit day as `grade.entry` counts it (the Filter
/// holds and the Entry's score is at or above its threshold, among the universe's rows).
#[test]
fn entry_lit_in_a_search_counts_the_days_the_grade_counts() {
    let (_a, mut view) = world(&CODES);
    let graded = result(
        &mut view,
        &graded(json!({"strategy": {"id": "rising", "version": 1}})),
    );
    let lit_days = graded["grade"]["entry"]["lit_days"].as_u64().unwrap();
    assert!(lit_days > 10, "the fixture signals: {lit_days}");
    assert_eq!(
        count_of(&mut view, json!({"where": "entry_lit(rising)"})),
        lit_days
    );
    // Not lit, and the rows altogether.
    let total = count_of(&mut view, json!({}));
    let unlit = count_of(&mut view, json!({"where": "!entry_lit(rising)"}));
    assert_eq!(lit_days + unlit, total);
    assert!(unlit > 0);
    // A term beside the DSL's own, in either order, and in parentheses.
    let both = count_of(
        &mut view,
        json!({"where": "(entry_lit(rising)) & s.close > 0"}),
    );
    assert_eq!(both, lit_days);
    let flipped = count_of(
        &mut view,
        json!({"where": "s.close > 0 & entry_lit(rising)"}),
    );
    assert_eq!(flipped, lit_days);
    let narrower = count_of(
        &mut view,
        json!({"where": "entry_lit(rising) & s.close > 205"}),
    );
    assert!(narrower < lit_days && narrower > 0, "{narrower}");
    // A let that is the call alone is the condition; `where` may name it; the tables read it.
    let named = search_with_entries(json!({
        "let": {"lit": "entry_lit(rising)"},
        "where": "lit",
    }))
    .unwrap();
    let out = qrp_qql::run(&mut view, None, &named).unwrap();
    assert_eq!(
        out.rows[0][out.columns.iter().position(|c| c == "n").unwrap()],
        json!(lit_days)
    );
    // A let that names it can be the key of a table.
    let keyed = search_with_entries(json!({
        "let": {"lit": "entry_lit(rising)"},
        "group_by": ["regime(lit)"],
    }))
    .unwrap();
    let out = qrp_qql::run(&mut view, None, &keyed).unwrap();
    let n = out.columns.iter().position(|c| c == "n").unwrap();
    let lit_row = out
        .rows
        .iter()
        .find(|r| r[0] == json!(true))
        .expect("the lit group");
    assert_eq!(lit_row[n], json!(lit_days));
    let share = search_with_entries(json!({
        "let": {"lit": "entry_lit(rising)"},
        "agg": {"n": "count()", "share": "mean(lit)"},
    }))
    .unwrap();
    let out = qrp_qql::run(&mut view, None, &share).unwrap();
    let (n, s) = (
        out.columns.iter().position(|c| c == "n").unwrap(),
        out.columns.iter().position(|c| c == "share").unwrap(),
    );
    let rows = out.rows[0][n].as_u64().unwrap() as f64;
    assert!((out.rows[0][s].as_f64().unwrap() * rows - lit_days as f64).abs() < 1e-6);
}

/// `entry_lit(name)` joins other conditions with `!`, `&`, `|` and parentheses, in `where` and
/// in a `let`: the rows are those the same conditions count apart.
#[test]
fn entry_lit_joins_other_conditions_with_or_and_not() {
    let (_a, mut view) = world(&CODES);
    let lit = count_of(&mut view, json!({"where": "entry_lit(rising)"}));
    let high = count_of(&mut view, json!({"where": "s.close > 205"}));
    let both = count_of(
        &mut view,
        json!({"where": "entry_lit(rising) & s.close > 205"}),
    );
    let total = count_of(&mut view, json!({}));
    assert!(both > 0 && both < lit && high > both && high < total);
    let either = count_of(
        &mut view,
        json!({"where": "entry_lit(rising) | s.close > 205"}),
    );
    assert_eq!(either, lit + high - both);
    // `|` binds looser than `&`: the Entry alone, or both of the others.
    let loose = count_of(
        &mut view,
        json!({"where": "entry_lit(rising) | s.close > 205 & s.close > 0"}),
    );
    assert_eq!(loose, either);
    let grouped = count_of(
        &mut view,
        json!({"where": "(entry_lit(rising) | s.close > 205) & s.close > 205"}),
    );
    assert_eq!(grouped, high);
    // Neither: the prices are always known here, so the rest of the rows.
    let neither = count_of(
        &mut view,
        json!({"where": "!(entry_lit(rising) | s.close > 205)"}),
    );
    assert_eq!(neither, total - either);
    // A let of the same is a condition column: `where` names it, the tables read it, and a
    // let may be made of another.
    let named = count_of(
        &mut view,
        json!({
            "let": {"lit": "entry_lit(rising)", "wide": "lit | s.close > 205", "narrow": "wide & !lit"},
            "where": "narrow",
        }),
    );
    assert_eq!(named, high - both);
    let share = search_with_entries(json!({
        "let": {"wide": "entry_lit(rising) | s.close > 205"},
        "agg": {"n": "count()", "share": "mean(wide)"},
    }))
    .unwrap();
    let out = qrp_qql::run(&mut view, None, &share).unwrap();
    let (n, s) = (
        out.columns.iter().position(|c| c == "n").unwrap(),
        out.columns.iter().position(|c| c == "share").unwrap(),
    );
    assert_eq!(out.rows[0][n], json!(total));
    assert!((out.rows[0][s].as_f64().unwrap() * total as f64 - either as f64).abs() < 1e-6);
    // The key of a table is one condition of one program: a joined let is not one.
    let keyed = search_with_entries(json!({
        "let": {"wide": "entry_lit(rising) | s.close > 205"},
        "group_by": ["regime(wide)"],
    }));
    assert!(keyed.err().unwrap().message.contains("entry_lit"));
    // A let no table reads costs nothing and refuses nothing.
    let unread = count_of(
        &mut view,
        json!({"let": {"wide": "entry_lit(rising) | s.close > 205"}}),
    );
    assert_eq!(unread, total);
}

/// A day the Strategy buys nothing (here a supervised instrument) is not lit on `entry_lit`, as
/// `grade.entry` counts it, and the answer counts each Entry's lit, not lit and unknown rows.
#[test]
fn entry_lit_is_not_lit_on_a_supervised_day_and_the_answer_counts_the_rows() {
    let (root, mut view) = world(&CODES);
    let plain = count_of(&mut view, json!({"where": "entry_lit(rising)"}));
    let designated = sessions()[40];
    let mut supervised = with_supervision(&root, "1301", designated);
    let graded = result(
        &mut supervised,
        &graded(json!({"strategy": {"id": "rising", "version": 1}})),
    );
    let lit_days = graded["grade"]["entry"]["lit_days"].as_u64().unwrap();
    assert!(lit_days < plain, "{lit_days} < {plain}");
    assert_eq!(
        count_of(&mut supervised, json!({"where": "entry_lit(rising)"})),
        lit_days
    );
    // The rows beside it: the lit and the not lit are the universe's rows less the unknown.
    let total = count_of(&mut supervised, json!({}));
    let out = qrp_qql::run(
        &mut supervised,
        None,
        &search_with_entries(json!({})).unwrap(),
    )
    .unwrap();
    let c = &out.entry_counts[0];
    assert_eq!(c["name"], "rising");
    let (lit, not_lit, unknown, banned) = (
        c["lit"].as_u64().unwrap(),
        c["not_lit"].as_u64().unwrap(),
        c["unknown"].as_u64().unwrap(),
        c["banned"].as_u64().unwrap(),
    );
    assert_eq!(lit, lit_days);
    assert_eq!(lit + not_lit + unknown, total);
    assert_eq!(lit, plain - banned);
    assert!(banned > 0);
    // A query without `entries` has no counts.
    let plain_search = qrp_qql::compile(
        &json!({
            "kind": "search",
            "period": {"from": "2024-01-08", "to": "2024-08-30"},
            "agg": {"n": "count()"},
        }),
        &qrp_dsl::expand::NoFeatures,
    )
    .unwrap();
    let none = qrp_qql::run(&mut supervised, None, &plain_search).unwrap();
    assert!(none.entry_counts.is_empty());
}

#[test]
fn entries_are_part_of_the_question_and_are_checked() {
    let with = search_with_entries(json!({"where": "entry_lit(rising)"})).unwrap();
    assert_eq!(
        with.canonical["entries"],
        json!({"rising": {"strategy": {"id": "rising", "version": 1}}})
    );
    // The canonical query compiles again to the same id; without `entries` the form is the old one.
    let again =
        qrp_qql::compile_with(&with.canonical, &qrp_dsl::expand::NoFeatures, &resolve).unwrap();
    assert_eq!(again.id, with.id);
    let mut plain = json!({
        "kind": "search",
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
        "agg": {"n": "count()"},
    });
    let plain_search = qrp_qql::compile(&plain, &qrp_dsl::expand::NoFeatures).unwrap();
    assert!(plain_search.canonical.get("entries").is_none());
    plain["entries"] = json!({});
    assert_eq!(
        qrp_qql::compile(&plain, &qrp_dsl::expand::NoFeatures)
            .unwrap()
            .id,
        plain_search.id
    );
    let message = |extra: Value| search_with_entries(extra).err().expect("refused").message;
    assert!(message(json!({"where": "entry_lit(other)"})).contains("other"));
    // Inside a function or a comparison it is not a condition to join.
    assert!(message(json!({"where": "if(entry_lit(rising), 1, 0) > 0"})).contains("entry_lit"));
    assert!(message(json!({"let": {"x": "entry_lit(rising) == 1"}})).contains("entry_lit"));
    assert!(message(json!({"where": "entry_lit(rising) | entry_lit(other)"})).contains("other"));
    assert!(
        message(json!({"entries": {"a": {"strategy": {"id": "none", "version": 1}}}}))
            .contains("no such")
    );
    assert!(message(json!({"entries": {"a": {}}})).contains("strategy"));
    assert!(
        message(json!({"entries": {"a": {"strategy": {"id": "s", "version": 1}, "x": 1}}}))
            .contains("x")
    );
    assert!(
        message(json!({"entries": {"1a": {"strategy": {"id": "s", "version": 1}}}})).contains("1a")
    );
}

/// The strategy `rising` with the Entry every qualified instrument passes: its trades (with
/// `reentry`, a trade each) are every candidate's.
fn every_candidate() -> Value {
    written(json!({"entry": "linear_score(rolling_mean(s.close, $w), -1, 0)"}))
}

fn rows_by_buy_date(result: &Value) -> std::collections::BTreeMap<String, Vec<Value>> {
    let mut days: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
    for row in trades_of(result) {
        days.entry(row["buy_date"].as_str().unwrap().to_owned())
            .or_default()
            .push(row);
    }
    days
}

/// The expectation is the mean over all the ways to pick the strategy's number of candidates
/// each day: here worked out from the trade lists of the strategy and of a run that buys every
/// candidate, outside the expectation's own code.
#[test]
fn the_expectation_is_the_weighted_mean_of_every_candidates_trade() {
    let (_a, mut view) = world(&CODES);
    let strategy = rising_entry();
    let out = result(
        &mut view,
        &query(json!({
            "strategy": strategy,
            "trade_list": {"limit": 10000},
            "expected": true,
        })),
    );
    let mine = rows_by_buy_date(&out);
    assert!(!mine.is_empty());
    // Per fill day: the strategy's trades k and, from a run that starts on the decision day (the
    // session before) and buys every candidate on its first day, every candidate's n trades.
    let previous_session = |date: &str| {
        let mut d = day(date);
        loop {
            d = Date(d.0 - 1);
            if (d.0 + 3).rem_euclid(7) < 5 {
                return d;
            }
        }
    };
    let (mut weight, mut sum, mut days, mut wins) = (0.0, 0.0, 0.0, 0.0);
    for (date, bought) in &mine {
        let decided = previous_session(date);
        let started = result(
            &mut view,
            &query(json!({
                "strategy": every_candidate(),
                "period": {"from": decided.to_string(), "to": "2024-08-30"},
                "trade_list": {"limit": 10000},
            })),
        );
        let candidates: Vec<Value> = trades_of(&started)
            .into_iter()
            .filter(|row| row["buy_date"] == json!(date))
            .collect();
        assert!(candidates.len() >= bought.len(), "{date}");
        let w = bought.len() as f64 / candidates.len() as f64;
        for row in &candidates {
            let r = row["return"].as_f64().unwrap();
            weight += w;
            sum += w * r;
            days += w * row["sessions"].as_f64().unwrap();
            wins += w * f64::from(r > 0.0);
        }
    }
    let summary = &out["expected"]["summary"];
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1.0);
    let figure = |name: &str| summary[name]["expected"].as_f64().unwrap();
    assert!(close(figure("trades"), weight), "{summary}");
    assert!(close(figure("mean_return"), sum / weight), "{summary}");
    assert!(close(figure("win_share"), wins / weight), "{summary}");
    assert!(close(figure("mean_days"), days / weight), "{summary}");
    assert!(close(figure("return_per_day"), sum / days), "{summary}");
    let mean = summary["mean_return"]["strategy"].as_f64().unwrap();
    let difference = summary["mean_return"]["difference"].as_f64().unwrap();
    assert!(close(difference, mean - sum / weight));
    // No draw: the same question gives the same numbers, and without `expected` nothing moves.
    let again = result(
        &mut view,
        &query(json!({"strategy": strategy, "trade_list": {"limit": 10000}, "expected": true})),
    );
    assert_eq!(again["expected"], out["expected"]);
    let plain = result(
        &mut view,
        &query(json!({"strategy": strategy, "trade_list": {"limit": 10000}})),
    );
    assert!(plain.get("expected").is_none());
    assert_eq!(plain["trades"], out["trades"]);
    assert_eq!(plain["trade_list"], out["trade_list"]);
    // Picking every candidate each day is the expectation of picking all of them: the trades
    // of a run that bought everything are their own expectation.
    let own = result(
        &mut view,
        &query(json!({
            "strategy": every_candidate(),
            "reentry": true,
            "expected": true,
        })),
    );
    let figure = &own["expected"]["summary"]["mean_return"];
    assert!(
        figure["difference"]
            .as_f64()
            .unwrap_or_else(|| panic!("{}", own["expected"]))
            .abs()
            < 1e-9,
        "{figure}"
    );
}

/// A strategy buys one position per instrument, so it cannot buy a candidate it holds. With
/// `exclude_held` the expectation picks among the candidates the strategy could buy: a strategy
/// that buys every one of them has the expectation's figures exactly; without it, the held
/// candidates' trades are counted too and the figures differ. An `exclude_held` that is not
/// asked for changes nothing, and it does not go with `reentry`.
#[test]
fn the_expectation_can_leave_out_the_candidates_the_strategy_holds() {
    let (_a, mut view) = world(&CODES);
    let ask = |view: &mut View, expected: Value| {
        result(
            view,
            &query(json!({"strategy": every_candidate(), "expected": expected})),
        )
    };
    let plain = ask(&mut view, json!(true));
    let empty = ask(&mut view, json!({}));
    let explicit_false = ask(&mut view, json!({"exclude_held": false}));
    assert_eq!(plain["expected"], empty["expected"]);
    assert_eq!(plain["expected"], explicit_false["expected"]);
    assert_eq!(plain["expected"]["exclude_held"], json!(false));
    let left = ask(&mut view, json!({"exclude_held": true}));
    assert_eq!(left["expected"]["exclude_held"], json!(true));
    let id_of = |expected: Value| {
        compile(
            &query(json!({"strategy": every_candidate(), "expected": expected})),
            &resolve,
        )
        .unwrap()
        .id
    };
    assert_ne!(id_of(json!(true)), id_of(json!({"exclude_held": true})));
    assert_eq!(id_of(json!(true)), id_of(json!({})));
    let diff = |out: &Value, name: &str| out["expected"]["summary"][name]["difference"].as_f64();
    for name in ["mean_return", "win_share", "mean_days", "return_per_day"] {
        let d = diff(&left, name).unwrap_or_else(|| panic!("{name}: {}", left["expected"]));
        assert!(d.abs() < 1e-9, "{name}: {d}");
    }
    assert!(
        diff(&plain, "mean_return").unwrap().abs() > 1e-6,
        "{}",
        plain["expected"]
    );
    // A bad ask is refused where it is made.
    let refused = |expected: Value, extra: Value| {
        let mut q = query(json!({"strategy": every_candidate(), "expected": expected}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q, &resolve).err().map(|e| e.message)
    };
    assert!(refused(json!({"held": 1}), json!({})).is_some());
    assert!(refused(json!({"exclude_held": 1}), json!({})).is_some());
    assert!(refused(json!({"exclude_held": true}), json!({"reentry": true})).is_some());
}

/// `series` splits the expectation's and the population's figures by the fill day's month or
/// day: the sums over the periods are the totals, the differences are the periods' own, and
/// without it (or without something to split) nothing moves.
#[test]
fn series_split_the_expectation_and_the_population_by_period() {
    let (_a, mut view) = world(&CODES);
    let strategy = rising_entry();
    let asked = |series: Value| {
        let mut q = query(json!({
            "strategy": strategy, "expected": {"exclude_held": true}, "population_baseline": true,
        }));
        if !series.is_null() {
            q["series"] = series;
        }
        q
    };
    let whole = result(&mut view, &asked(Value::Null));
    assert!(whole["expected"].get("series").is_none());
    assert!(whole["population_baseline"].get("series").is_none());
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1.0);
    for (by, length) in [("month", 7), ("day", 10)] {
        let out = result(&mut view, &asked(json!(by)));
        // Nothing else moves.
        assert_eq!(out["expected"]["summary"], whole["expected"]["summary"]);
        assert_eq!(
            out["population_baseline"]["by_year"],
            whole["population_baseline"]["by_year"]
        );
        let series = &out["expected"]["series"];
        assert_eq!(series["by"], json!(by));
        let rows = series["rows"].as_array().unwrap();
        assert!(
            rows.len() >= if by == "month" { 3 } else { 20 },
            "{by}: {}",
            rows.len()
        );
        assert!(
            rows.iter()
                .all(|r| r["period"].as_str().unwrap().len() == length)
        );
        let sum = |who: &str, field: &str| -> f64 {
            rows.iter()
                .map(|r| r[who][field].as_f64().unwrap_or(0.0))
                .sum()
        };
        let summary = &out["expected"]["summary"];
        assert!(close(
            sum("strategy", "trades"),
            summary["trades"]["strategy"].as_f64().unwrap()
        ));
        assert!(close(
            sum("expected", "trades"),
            summary["trades"]["expected"].as_f64().unwrap()
        ));
        assert!(close(
            sum("strategy", "sum_return") / sum("strategy", "sessions"),
            summary["return_per_day"]["strategy"].as_f64().unwrap()
        ));
        assert!(close(
            sum("expected", "sum_return") / sum("expected", "sessions"),
            summary["return_per_day"]["expected"].as_f64().unwrap()
        ));
        for r in rows {
            let (a, b) = (
                &r["strategy"]["return_per_day"],
                &r["expected"]["return_per_day"],
            );
            match (a.as_f64(), b.as_f64()) {
                (Some(x), Some(y)) => assert!(close(r["difference"].as_f64().unwrap(), x - y)),
                _ => assert!(r["difference"].is_null(), "{r}"),
            }
        }
        // The population: the periods' days and member-days add up to the totals.
        let series = &out["population_baseline"]["series"];
        let rows = series["rows"].as_array().unwrap();
        let total = &out["population_baseline"]["population"];
        let days: u64 = rows
            .iter()
            .map(|r| r["population"]["days"].as_u64().unwrap())
            .sum();
        assert_eq!(days, total["days"].as_u64().unwrap());
        let mean_of_means: f64 = rows
            .iter()
            .map(|r| {
                r["population"]["return_per_day"].as_f64().unwrap_or(0.0)
                    * r["population"]["days"].as_f64().unwrap()
            })
            .sum::<f64>()
            / days as f64;
        assert!(close(
            mean_of_means,
            total["return_per_day"].as_f64().unwrap()
        ));
        let market_days: u64 = rows
            .iter()
            .map(|r| r["market"]["days"].as_u64().unwrap())
            .sum();
        assert_eq!(
            market_days,
            out["population_baseline"]["market"]["days"]
                .as_u64()
                .unwrap()
        );
    }
    // The id names it; a bad ask is refused where it is made.
    let id = |series: Value| compile(&asked(series), &resolve).unwrap().id;
    assert_ne!(id(json!("month")), id(Value::Null));
    assert_ne!(id(json!("month")), id(json!("day")));
    let refused = |q: Value| compile(&q, &resolve).err().map(|e| e.message);
    assert!(refused(asked(json!("week"))).is_some());
    let mut alone = query(json!({"strategy": strategy}));
    alone["series"] = json!("month");
    assert!(refused(alone).is_some());
}

/// The table's groups are set beside the expectation's, the weighted figures reduce to the
/// plain ones when every weight is 1, and `across` sums up the differences.
#[test]
fn trade_stats_come_with_the_expectation_group_by_group() {
    let (_a, mut view) = world(&CODES);
    let out = result(
        &mut view,
        &query(json!({
            "strategy": every_candidate(),
            "reentry": true,
            "expected": true,
            "trade_stats": {
                "group_by": ["buy_month"],
                "agg": {
                    "n": "count",
                    "m": "mean(return)",
                    "med": "median(return)",
                    "q": "quantile(return, 0.05)",
                    "win": "share(return > 0)",
                    "sd": "std(return)",
                    "pd": "per_day",
                },
                "across": {"months": "known(m)", "better": "positive(m)"},
            },
        })),
    );
    let table = &out["trade_stats"];
    let versus = &table["vs_expected"];
    let shown = table["rows"].as_array().unwrap();
    let beside = versus["rows"].as_array().unwrap();
    assert_eq!(shown.len(), beside.len());
    assert!(!shown.is_empty());
    // The strategy buys every candidate on every day: all the weights are 1, so each group's
    // figures are the strategy's own (the quantile and the median by the same rule).
    for (mine, theirs) in shown.iter().zip(beside) {
        assert_eq!(theirs["trades"], mine["trades"]);
        let n = mine["trades"].as_f64().unwrap();
        assert!((theirs["expected_trades"].as_f64().unwrap() - n).abs() < 1e-9);
        for name in ["m", "med", "q", "win", "sd", "pd"] {
            let (a, b) = (
                mine[name].as_f64().unwrap(),
                theirs["figures"][name]["expected"].as_f64().unwrap(),
            );
            assert!((a - b).abs() <= 1e-9 * a.abs().max(1.0), "{name}: {a} {b}");
            assert!(
                theirs["figures"][name]["difference"]
                    .as_f64()
                    .unwrap()
                    .abs()
                    < 1e-9,
                "{name}"
            );
        }
    }
    assert_eq!(
        versus["across"]["months"]["value"].as_u64().unwrap() as usize,
        shown.len()
    );
    assert_eq!(versus["across"]["better"]["value"], json!(0));
}

#[test]
fn the_expectation_is_checked() {
    let (_a, view) = world(&CODES);
    drop(view);
    let refused = |extra: Value| {
        compile(&query(extra), &resolve)
            .map(|_| String::new())
            .unwrap_err()
            .message
    };
    assert!(refused(json!({"expected": 1})).contains("真偽値"));
    assert!(
        refused(json!({"expected": true, "settings": {
            "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}}))
        .contains("expected")
    );
    assert!(
        refused(json!({"expected": true, "trade_stats": {
            "group_by": [{"column": "return", "edges": [0.0]}], "agg": {"n": "count"}}}))
        .contains("expected")
    );
    // Part of the question: another id, and false is the absence.
    let id = |extra: Value| compile(&query(extra), &resolve).unwrap().id.clone();
    assert_ne!(id(json!({"expected": true})), id(json!({})));
    assert_eq!(id(json!({"expected": false})), id(json!({})));
}

/// The adjusted open of `CODES[k]` on session `t` in [`world`].
fn world_open(k: usize, t: usize) -> f64 {
    let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
    let close = 100.0 * (k + 1) as f64 + x;
    close * (1.0 + 0.003 * ((t + k) % 5) as f64 - 0.006)
}

/// The mean daily return of holding `members` from the open of the session after each decision
/// day to the open of the one after that: the figures the answer must have, worked out from the
/// world's own formula. `first`..=`last` are the decision days' session numbers.
fn held_open_to_open(members: &[usize], first: usize, last: usize) -> (u64, f64, f64, f64) {
    let (mut days, mut sum_of_means, mut member_days, mut sum) = (0u64, 0.0, 0u64, 0.0);
    for t in first..=last {
        let returns: Vec<f64> = members
            .iter()
            .map(|&k| world_open(k, t + 2) / world_open(k, t + 1) - 1.0)
            .collect();
        days += 1;
        sum_of_means += returns.iter().sum::<f64>() / returns.len() as f64;
        member_days += returns.len() as u64;
        sum += returns.iter().sum::<f64>();
    }
    (
        days,
        sum_of_means / days as f64,
        member_days as f64,
        sum / member_days as f64,
    )
}

/// The population's and the market's returns are the open-to-open returns of the instruments
/// the universe lets through on the decision day and of all of them, from the open after the
/// decision day: worked out here from the world's formula. The strategy's own figure is its trades'.
#[test]
fn the_population_baseline_is_the_open_to_open_return_of_the_universe_and_of_the_market() {
    let (_a, mut view) = world(&CODES);
    let mut sessions = 0usize;
    let mut d = day("2024-01-01");
    let (mut first, mut last_session) = (usize::MAX, 0usize);
    while d <= day("2024-08-30") {
        if (d.0 + 3).rem_euclid(7) < 5 {
            if d >= day("2024-01-08") && first == usize::MAX {
                first = sessions;
            }
            last_session = sessions;
            sessions += 1;
        }
        d = d.next();
    }
    let last = last_session - 2;
    let prime = json!({"id": "prime", "version": 1});
    let out = result(
        &mut view,
        &query(json!({"strategy": prime, "population_baseline": true})),
    );
    let baseline = &out["population_baseline"];
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs().max(1.0);
    // Prime is the even-numbered codes; the market is all six.
    for (name, members) in [
        ("population", vec![0, 2, 4]),
        ("market", vec![0, 1, 2, 3, 4, 5]),
    ] {
        let (days, per_day, member_days, pooled) = held_open_to_open(&members, first, last);
        let got = &baseline[name];
        assert_eq!(got["days"], json!(days), "{name}: {got}");
        assert_eq!(
            got["member_days"].as_f64().unwrap(),
            member_days,
            "{name}: {got}"
        );
        assert!(
            close(got["return_per_day"].as_f64().unwrap(), per_day),
            "{name}: {got}"
        );
        assert!(
            close(got["pooled_return_per_day"].as_f64().unwrap(), pooled),
            "{name}: {got}"
        );
    }
    // The differences are the differences of the parts, and the years add up to the whole.
    let part = |v: &Value| v.as_f64().unwrap();
    let (strategy, population, market) = (
        part(&baseline["strategy"]["return_per_day"]),
        part(&baseline["population"]["return_per_day"]),
        part(&baseline["market"]["return_per_day"]),
    );
    let difference = &baseline["difference"];
    assert!(close(
        part(&difference["strategy_minus_population"]),
        strategy - population
    ));
    assert!(close(
        part(&difference["population_minus_market"]),
        population - market
    ));
    assert!(close(
        part(&difference["strategy_minus_market"]),
        strategy - market
    ));
    let years = baseline["by_year"].as_array().unwrap();
    assert_eq!(
        years
            .iter()
            .map(|y| y["population"]["days"].as_u64().unwrap())
            .sum::<u64>(),
        baseline["population"]["days"].as_u64().unwrap()
    );
    // Asked for, the answer is added and nothing else moves; not asked for, the id and the
    // answer are what they were.
    let plain = result(&mut view, &query(json!({"strategy": prime})));
    assert!(plain.get("population_baseline").is_none());
    let (with, without) = (
        compile(
            &query(json!({"strategy": prime, "population_baseline": true})),
            &resolve,
        )
        .unwrap(),
        compile(&query(json!({"strategy": prime})), &resolve).unwrap(),
    );
    assert_ne!(with.id, without.id);
    assert_eq!(
        compile(
            &query(json!({"strategy": prime, "population_baseline": false})),
            &resolve
        )
        .unwrap()
        .id,
        without.id
    );
    let mut stripped = out.clone();
    stripped
        .as_object_mut()
        .unwrap()
        .remove("population_baseline");
    assert_eq!(stripped["trades"], plain["trades"]);
    // The same question gives the same numbers.
    let again = result(
        &mut view,
        &query(json!({"strategy": prime, "population_baseline": true})),
    );
    assert_eq!(again["population_baseline"], out["population_baseline"]);
}

/// A strategy with no restriction has the market for its population: the two are one number.
#[test]
fn an_unrestricted_universe_is_the_market() {
    let (_a, mut view) = world(&CODES);
    let out = result(&mut view, &query(json!({"population_baseline": true})));
    let baseline = &out["population_baseline"];
    assert_eq!(baseline["population"], baseline["market"]);
    assert_eq!(
        baseline["difference"]["population_minus_market"],
        json!(0.0)
    );
}

#[test]
fn the_population_baseline_needs_the_direct_path() {
    let (_a, _view) = world(&CODES);
    let refused = compile(
        &query(json!({"population_baseline": true, "withholding_tax": true})),
        &resolve,
    )
    .expect_err("refused");
    assert!(
        refused.message.contains("population_baseline"),
        "{}",
        refused.message
    );
    assert!(compile(&query(json!({"population_baseline": 1})), &resolve).is_err());
}

/// A condition is drawn as true, false or unknown (null): an unknown day is not false, the mark
/// and the band are what the statement says, and a number's line is as it was.
#[test]
fn a_chart_condition_is_true_false_or_unknown_with_its_mark_and_band() {
    use qrp_qql::instruments::charts;
    let (_a, view) = world(&CODES);
    let script = "\
import primary jquants.equity.daily as s
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
up = s.close > lag(s.close, 5)
chart(up)
chart(up, mark = filled)
chart(up, mark = hollow, band = true, pane = true)
chart(s.close)
";
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[0][..4]))
        .unwrap()
        .to_owned();
    let (from, to) = (day("2024-01-01"), day("2024-08-30"));
    let drawn = charts(&view, &chart_plans(script), &id, from, to).unwrap();
    let line = |k: usize| &drawn["charts"][k]["lines"][0];
    // Neither mark nor band: a band. A mark alone: no band. Both: both.
    assert_eq!(
        (line(0)["kind"].as_str(), &line(0)["mark"], &line(0)["band"]),
        (Some("condition"), &Value::Null, &json!(true))
    );
    assert_eq!(
        (&line(1)["mark"], &line(1)["band"]),
        (&json!("filled"), &json!(false))
    );
    assert_eq!(
        (&line(2)["mark"], &line(2)["band"]),
        (&json!("hollow"), &json!(true))
    );
    assert_eq!(line(3)["kind"], json!("number"));
    // Worked out from the world: the close five sessions back is unknown for the first five.
    let values = line(0)["values"].as_array().unwrap();
    let close = |t: usize| {
        let x = (t as f64 * 0.37).sin() * 8.0 + (t as f64) * 0.05;
        100.0 + x
    };
    for (t, v) in values.iter().enumerate() {
        if t < 5 {
            assert!(v.is_null(), "day {t}: {v}");
        } else {
            assert_eq!(v, &json!(close(t) > close(t - 5)), "day {t}");
        }
    }
    assert_eq!(line(0)["values"], line(1)["values"]);
}

/// A strategy with a dynamic `universe` term runs as the others do (the price roots share the
/// roles' population), and its population is the instruments the term lets through.
#[test]
fn a_dynamic_universe_runs_in_instruments_and_is_the_population_of_the_baseline() {
    let (_a, mut view) = world(&CODES);
    let dynamic = json!({"id": "dynamic", "version": 1});
    let out = result(
        &mut view,
        &query(json!({"strategy": dynamic, "population_baseline": true})),
    );
    assert!(
        out["population_baseline"]["population"]["days"]
            .as_u64()
            .unwrap()
            > 0,
        "{out}"
    );
    let mut first = usize::MAX;
    let (mut sessions, mut last_session) = (0usize, 0usize);
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        if (d.0 + 3).rem_euclid(7) < 5 {
            if d >= day("2024-01-08") && first == usize::MAX {
                first = sessions;
            }
            last_session = sessions;
            sessions += 1;
        }
        d = d.next();
    }
    let (days, per_day, member_days, _) = held_open_to_open(&[2, 3, 4, 5], first, last_session - 2);
    let got = &out["population_baseline"]["population"];
    assert_eq!(got["days"], json!(days), "{got}");
    assert_eq!(got["member_days"].as_f64().unwrap(), member_days, "{got}");
    assert!(
        (got["return_per_day"].as_f64().unwrap() - per_day).abs() < 1e-12,
        "{got}"
    );
    // The same strategy on the engine's path (a Settings given) reads the same population.
    let engine = result(
        &mut view,
        &query(json!({"strategy": dynamic, "withholding_tax": true})),
    );
    assert!(engine["worst"].is_array(), "{engine}");
}

/// A static price band (`price 205..1000`) and the same band as a dynamic `universe` term on
/// the traded close have the same population, on the days the close crosses the band.
#[test]
fn a_static_price_band_and_the_same_band_as_a_universe_term_have_one_population() {
    let (_a, mut view) = world(&CODES);
    let population = |view: &mut View, id: &str| {
        let out = result(
            view,
            &query(json!({"strategy": {"id": id, "version": 1}, "population_baseline": true})),
        );
        out["population_baseline"]["population"].clone()
    };
    let wide = population(&mut view, "wide_band");
    let fixed = population(&mut view, "band");
    let written = population(&mut view, "band_dynamic");
    assert_eq!(fixed, written, "{fixed} {written}");
    // The band does cut: fewer member-days than the wide one.
    assert!(
        fixed["member_days"].as_f64().unwrap() < wide["member_days"].as_f64().unwrap(),
        "{fixed} {wide}"
    );
}

/// The chart statements of a script with a dynamic `universe` term are evaluated too (the
/// price roots that scale a traded price share the population), and the trace runs.
#[test]
fn charts_and_traces_run_under_a_dynamic_universe() {
    use qrp_qql::instruments::charts;
    let (_a, mut view) = world(&CODES);
    let script = "\
import primary jquants.equity.daily as s
universe(rolling_mean(s.close, 3) > 250)
entry(s.close > 0)
exit_held(s.close < position.entry_price * 0.9)
chart(s.close, s.adj_close)
chart(s.close > s.open, pane = true)
";
    let id = view
        .instrument_ids()
        .find(|id| id.contains(&CODES[3][..4]))
        .unwrap()
        .to_owned();
    let (from, to) = (day("2024-01-01"), day("2024-08-30"));
    let drawn = charts(&view, &chart_plans(script), &id, from, to).unwrap();
    assert_eq!(drawn["charts"].as_array().unwrap().len(), 2);
    let q = query(json!({"strategy": {"id": "dynamic", "version": 1}}));
    let instruments = compile(&q, &resolve).unwrap();
    assert!(trace(&mut view, &instruments, &id).is_ok());
}

/// Over the window of each closed trade the baselines are the mean return of the instruments the
/// universe (or the market) held on its decision day, from the open after it to the open of the
/// trade's last session: worked out here from the trade list and the world's formula.
#[test]
fn the_same_window_baseline_holds_the_universe_over_each_trades_window() {
    let (_a, mut view) = world(&CODES);
    let mut dates: Vec<String> = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        if (d.0 + 3).rem_euclid(7) < 5 {
            dates.push(d.to_string());
        }
        d = d.next();
    }
    let out = result(
        &mut view,
        &query(json!({
            "strategy": {"id": "prime", "version": 1},
            "population_baseline": true,
            "trade_list": {"limit": 10000},
            "commission_rate": 0.0,
            "slippage_bps": 0.0,
        })),
    );
    let same = &out["population_baseline"]["same_window"];
    let (mut n, mut ret, mut pop, mut mkt, mut sessions) = (0u64, 0.0, 0.0, 0.0, 0.0);
    for row in trades_of(&out) {
        if row["open"] == json!(true) {
            continue;
        }
        let bought = dates
            .iter()
            .position(|x| x == row["buy_date"].as_str().unwrap())
            .unwrap();
        let end = bought + row["sessions"].as_u64().unwrap() as usize;
        let held = |members: &[usize]| {
            members
                .iter()
                .map(|&k| world_open(k, end) / world_open(k, bought) - 1.0)
                .sum::<f64>()
                / members.len() as f64
        };
        n += 1;
        ret += row["return"].as_f64().unwrap();
        pop += held(&[0, 2, 4]);
        mkt += held(&[0, 1, 2, 3, 4, 5]);
        sessions += row["sessions"].as_f64().unwrap();
    }
    assert!(n > 0, "{out}");
    let close = |a: &Value, b: f64| (a.as_f64().unwrap() - b).abs() <= 1e-9 * b.abs().max(1.0);
    assert_eq!(same["trades"], json!(n), "{same}");
    assert!(
        close(&same["strategy"]["mean_return"], ret / n as f64),
        "{same}"
    );
    assert!(
        close(&same["population"]["mean_return"], pop / n as f64),
        "{same}"
    );
    assert!(
        close(&same["market"]["mean_return"], mkt / n as f64),
        "{same}"
    );
    assert!(
        close(&same["population"]["return_per_day"], pop / sessions),
        "{same}"
    );
    assert!(
        close(&same["market"]["return_per_day"], mkt / sessions),
        "{same}"
    );
    assert!(
        close(
            &same["difference"]["strategy_minus_population"]["mean_return"],
            (ret - pop) / n as f64
        ),
        "{same}"
    );
}

/// Variants run on the free rooms of a job, as many as the process's memory limit has room
/// for, sharing the window budget, give the answer of the variants run one after another:
/// the limit changes how many run at once, never the answer.
#[test]
fn variants_on_free_rooms_give_the_answer_of_one_after_another() {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let (_a, mut view) = world(&CODES);
    let q = query(json!({
        "variants": {
            "base": {},
            "quick": script_with(json!({"exit": "position.bars_held >= 2"})),
            "slow": script_with(json!({"exit": "position.bars_held >= 12"})),
            "later": script_with(json!({"exit": "position.bars_held >= 20"})),
        },
        "baseline": "base",
        "trade_list": {"limit": 10000},
        "expected": {"exclude_held": true},
    }));
    let alone = result(&mut view, &q);
    // A budget of one month a window, split further between the runs.
    view.set_window_bytes(1);
    assert_eq!(result(&mut view, &q), alone);
    view.set_window_bytes(qrp_data::WINDOW_BYTES);
    // The least limit leaves no room beside the first run; a run of this world is taken to
    // hold 40KB an instrument, so the next limits have room for one more run and for all.
    use qrp_data::memory::{self, LEAST_LIMIT_BYTES};
    let each = view.instrument_ids().count() as u64 * 40_000;
    for (limit, beside) in [
        (LEAST_LIMIT_BYTES, 0),
        (LEAST_LIMIT_BYTES + each, 1),
        (LEAST_LIMIT_BYTES + 100 * each, 3),
    ] {
        memory::set_limit_bytes(limit);
        assert_eq!(memory::reserve(each, 3).len(), beside);
        for rooms in [2, 4, 8] {
            let together = Scheduler::new(rooms)
                .submit(Priority::Interactive, Weight::Heavy)
                .run(|_| result(&mut view, &q))
                .unwrap();
            assert_eq!(together, alone, "{rooms} rooms, {beside} beside");
        }
        // What the runs reserved is given back.
        assert_eq!(memory::reserve(each, 3).len(), beside);
    }
    assert_eq!(view.window_bytes(), qrp_data::WINDOW_BYTES);
}

/// The expectation follows the days the strategy's run evaluated (one evaluation for the two
/// runs): the roots that run reads alone (the terms of the Exit, for `exit_terms`) are not
/// among them, and it gives the same answer outside a job as in one, whatever its rooms.
#[test]
fn the_expectation_follows_the_days_of_the_strategys_run() {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let (_a, mut view) = world(&CODES);
    let plain = result(
        &mut view,
        &query(json!({
            "trade_list": {"limit": 10000},
            "expected": {"exclude_held": true},
        })),
    );
    let q = query(json!({
        "trade_list": {"limit": 10000, "exit_terms": true},
        "expected": {"exclude_held": true},
    }));
    let alone = result(&mut view, &q);
    // The terms are told (the first run has roots of its own), and the expectation is that of
    // the run without them.
    assert!(
        alone["trade_list"]["exit_terms"]
            .as_array()
            .is_some_and(|t| t.len() > 1),
        "{}",
        alone["trade_list"]
    );
    assert!(alone["expected"]["summary"]["trades"]["expected"].as_f64() > Some(0.0));
    assert_eq!(alone["expected"], plain["expected"]);
    for rooms in [1, 2, 8] {
        let together = Scheduler::new(rooms)
            .submit(Priority::Interactive, Weight::Heavy)
            .run(|_| result(&mut view, &q))
            .unwrap();
        assert_eq!(together, alone, "{rooms} rooms");
    }
}

/// With free rooms, the trades of every candidate are followed on threads of their own, a part
/// of the instruments on each: the sums by period and the groups of the trades are, to the
/// last bit, those of one run over all the instruments.
#[test]
fn the_expectation_split_over_rooms_adds_the_same_sums() {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let (_a, mut view) = world(&CODES);
    let q = query(json!({
        "trade_list": {"limit": 10000},
        "expected": {"exclude_held": true},
        "series": "month",
        "trade_stats": {
            "group_by": ["instrument_id", "buy_month"],
            "agg": {"n": "count", "mean": "mean(return)", "held": "median(sessions)"},
        },
    }));
    // Outside a job the trades of every candidate are followed on the one thread.
    let alone = result(&mut view, &q);
    assert!(alone["expected"]["summary"]["trades"]["expected"].as_f64() > Some(0.0));
    for rooms in [2, 3, 8] {
        let together = Scheduler::new(rooms)
            .submit(Priority::Interactive, Weight::Heavy)
            .run(|_| result(&mut view, &q))
            .unwrap();
        assert_eq!(together, alone, "{rooms} rooms");
    }
}

/// `sample` runs each point as the query with those parameters written out, and lists per
/// point its values and the figures beside the expectation, in the order of the points.
#[test]
fn a_sample_point_is_the_query_with_its_parameters_written_out() {
    let (_a, mut view) = world(&CODES);
    // From a day every window of the range has its history.
    let period = json!({"from": "2024-02-01", "to": "2024-08-30"});
    let sampled = query(json!({
        "period": period,
        "expected": {"exclude_held": true},
        "series": "month",
        "sample": {"names": [{"name": "w", "from": 2, "to": 8, "whole": true}], "runs": 5},
    }));
    let out = result(&mut view, &sampled);
    assert!(out.get("variants").is_none() && out.get("paired").is_none());
    let sample = &out["sample"];
    assert_eq!(sample["names"], json!(["w"]));
    assert_eq!(sample["query"]["seed"], json!(1));
    let points = sample["points"].as_array().unwrap();
    assert!(points.len() >= 2 && points.len() <= 5, "{sample}");
    let mut seen = Vec::new();
    for (at, point) in points.iter().enumerate() {
        assert_eq!(point["name"], json!(format!("p{:02}", at + 1)));
        let w = point["values"]["w"].as_i64().unwrap();
        assert!((2..=8).contains(&w), "{point}");
        assert!(
            !seen.contains(&w),
            "a point of the same values once: {sample}"
        );
        seen.push(w);
        let alone = result(
            &mut view,
            &query(json!({
                "parameters": {"w": w},
                "period": period,
                "expected": {"exclude_held": true},
                "series": "month",
            })),
        );
        assert_eq!(point["summary"], alone["expected"]["summary"], "w={w}");
        assert_eq!(point["series"], alone["expected"]["series"], "w={w}");
        assert_eq!(point["decision_days"], alone["expected"]["decision_days"]);
    }
    // The same query, the same points; another seed, other points (and another question).
    assert_eq!(result(&mut view, &sampled), out);
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    let mut other = sampled.clone();
    other["sample"]["seed"] = json!(2);
    assert_ne!(id(&other), id(&sampled));
    let canonical = compile(&sampled, &resolve).unwrap().canonical;
    assert_eq!(canonical["sample"], sample["query"]);
    assert_eq!(
        canonical["sample"]["names"][0],
        json!({"name": "w", "from": 2.0, "to": 8.0, "whole": true, "scale": "linear"})
    );
}

/// The two sides of E are told apart, sizes and all: the instruments above and below 1,
/// their sums, the largest ones, and the tails from the outside in. A point of a sample
/// has the same figures as its run alone.
#[test]
fn the_two_sides_of_e_are_told_with_their_sizes() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-02-01", "to": "2024-08-30"});
    let alone = result(
        &mut view,
        &query(json!({"parameters": {"w": 4}, "period": period, "expected": true})),
    );
    // Every traded instrument is among the best (`top` is 100).
    let es: Vec<f64> = alone["best"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| case["e"].as_f64().unwrap())
        .collect();
    assert_eq!(
        es.len() as u64,
        alone["instruments"]["traded"].as_u64().unwrap()
    );
    let e = &alone["e"];
    let mut gains: Vec<f64> = es.iter().filter(|e| **e > 1.0).map(|e| e - 1.0).collect();
    let mut losses: Vec<f64> = es.iter().filter(|e| **e < 1.0).map(|e| 1.0 - e).collect();
    assert!(!gains.is_empty(), "{e}");
    let near = |told: &Value, is: f64| {
        let told = told.as_f64().unwrap();
        assert!((told - is).abs() < 1e-9, "{told} is not {is}: {e}");
    };
    for (side, parts) in [("gains", &mut gains), ("losses", &mut losses)] {
        parts.sort_by(|a, b| b.total_cmp(a));
        let sum: f64 = parts.iter().sum();
        assert_eq!(e[side]["instruments"], parts.len());
        near(&e[side]["sum"], sum);
        near(&e[side]["top_1_sum"], parts.first().copied().unwrap_or(0.0));
        near(&e[side]["top_5_sum"], parts.iter().take(5).sum());
        near(&e[side]["top_10_sum"], sum);
        let squares: f64 = parts.iter().map(|p| p * p).sum();
        if parts.is_empty() {
            assert!(e[side]["effective"].is_null());
        } else {
            near(&e[side]["effective"], sum * sum / squares);
        }
    }
    let (gain, loss): (f64, f64) = (gains.iter().sum(), losses.iter().sum());
    near(&e["net"], gain - loss);
    if loss > 0.0 {
        near(&e["gain_to_loss"], gain / loss);
    } else {
        assert!(e["gain_to_loss"].is_null());
    }
    // The tails: 14 steps of the histogram's scale and three beyond, each side counted
    // from its size outwards (so no more than the step before it).
    let tails = e["tails"].as_array().unwrap();
    assert_eq!(tails.len(), 17);
    assert_eq!(tails[0]["times"], json!(1.05));
    assert_eq!(tails[16]["times"], json!(10.0));
    for (at, tail) in tails.iter().enumerate() {
        let times = tail["times"].as_f64().unwrap();
        let won: Vec<f64> = es
            .iter()
            .filter(|e| **e >= times)
            .map(|e| e - 1.0)
            .collect();
        let lost: Vec<f64> = es
            .iter()
            .filter(|e| **e <= 1.0 / times)
            .map(|e| 1.0 - e)
            .collect();
        assert_eq!(tail["gains"]["instruments"], won.len());
        assert_eq!(tail["losses"]["instruments"], lost.len());
        near(&tail["gains"]["sum"], won.iter().sum());
        near(&tail["losses"]["sum"], lost.iter().sum());
        assert_eq!(
            tail["net_instruments"],
            json!(won.len() as i64 - lost.len() as i64)
        );
        near(
            &tail["net"],
            won.iter().sum::<f64>() - lost.iter().sum::<f64>(),
        );
        if at > 0 {
            assert!(
                tail["gains"]["instruments"].as_u64()
                    <= tails[at - 1]["gains"]["instruments"].as_u64()
            );
        }
    }
    assert!(
        tails[0]["gains"]["instruments"].as_u64().unwrap() > 0,
        "{e}"
    );
    // A point of a sample tells the same of its values.
    let sampled = result(
        &mut view,
        &query(json!({"period": period, "expected": true,
            "sample": {"names": [{"name": "w", "from": 2, "to": 8, "whole": true}], "at": [[4]]}})),
    );
    let told = &sampled["sample"]["points"][0]["instruments"];
    assert_eq!(told["traded"], alone["instruments"]["traded"]);
    assert_eq!(
        told["trades_per_instrument"],
        alone["trades"]["per_instrument"]
    );
    assert_eq!(told["e"], e["distribution"]);
    for same in ["above_1", "gains", "losses", "net", "gain_to_loss", "tails"] {
        assert_eq!(told[same], e[same], "{same}");
    }
}

/// A watched run tells its stages and its points as they end, and answers as unwatched;
/// asked to stop, it runs no more points and is cancelled.
#[test]
fn a_watched_sample_tells_its_points_and_answers_the_same() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let asked = query(json!({
        "period": period,
        "expected": true,
        "series": "month",
        "sample": {"names": [{"name": "w", "from": 2, "to": 40, "whole": true}], "runs": 12},
        "narrow": {"by": "mean_return_difference", "min_trades": 1, "stages": 2, "runs": 6,
            "around": 2},
    }));
    let unwatched = result(&mut view, &asked);
    let instruments = compile(&asked, &resolve).unwrap();
    assert_eq!(instruments.sample_points(), Some((12, 24)));
    let (stages, points) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let stop = AtomicBool::new(false);
    let tell = |told: Told<'_>| match told {
        Told::Stage {
            stage,
            points: of,
            before,
            later,
            instruments,
            sessions,
        } => {
            // A stage is told when the points before it are all told.
            assert_eq!(points.lock().unwrap().len(), before);
            assert_eq!((instruments, sessions), (CODES.len(), 131));
            stages.lock().unwrap().push((stage, of, later));
        }
        Told::Point(point) => points.lock().unwrap().push(point.clone()),
    };
    let scratch = tempfile::tempdir().unwrap();
    let watched = run_watched(
        &mut view,
        &instruments,
        &scratch.path().join("run"),
        &|stage| compile(stage, &resolve),
        Some(&Watch {
            tell: &tell,
            stop: &stop,
        }),
    )
    .unwrap();
    assert_eq!(watched, unwatched);
    let answered = watched["sample"]["points"].as_array().unwrap();
    let mut told = points.into_inner().unwrap();
    assert_eq!(told.len(), answered.len());
    // Each point told is the answer's point of that name, without its series.
    for point in &mut told {
        assert!(point.get("series").is_none());
        let mut same = answered
            .iter()
            .find(|p| p["name"] == point["name"])
            .unwrap_or_else(|| panic!("{} is not in the answer", point["name"]))
            .clone();
        same.as_object_mut().unwrap().remove("series");
        assert_eq!(*point, same);
    }
    let stages = stages.into_inner().unwrap();
    assert_eq!(stages[0], (0, 12, 12));
    let done = watched["narrow"]["done"].as_array().unwrap();
    assert_eq!(stages.len(), 1 + done.len());
    for (stage, done) in stages[1..].iter().zip(done) {
        assert_eq!(json!(stage.0), done["stage"]);
        assert_eq!(json!(stage.1), done["runs"]);
        assert_eq!(stage.2, (2 - stage.0) * 6);
    }
    // Asked to stop before it begins: no point is run.
    stop.store(true, Ordering::Relaxed);
    let none = Mutex::new(0);
    let count = |told: Told<'_>| {
        if let Told::Point(_) = told {
            *none.lock().unwrap() += 1;
        }
    };
    let refused = run_watched(
        &mut view,
        &instruments,
        &scratch.path().join("stopped"),
        &|stage| compile(stage, &resolve),
        Some(&Watch {
            tell: &count,
            stop: &stop,
        }),
    )
    .unwrap_err();
    assert_eq!(refused.code, "QQL_CANCELLED");
    assert_eq!(none.into_inner().unwrap(), 0);
}

/// Ten points and more: the names in their order are the points in theirs (`p10` is not
/// between `p01` and `p02`), so each point's figures are those of its own values.
#[test]
fn the_points_of_a_sample_of_ten_and_more_keep_their_own_figures() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let out = result(
        &mut view,
        &query(json!({
            "period": period,
            "expected": true,
            "sample": {"names": [{"name": "w", "from": 2, "to": 20, "whole": true}], "runs": 40},
        })),
    );
    let points = out["sample"]["points"].as_array().unwrap();
    assert!(points.len() >= 12, "{} points", points.len());
    let mut differ = 0;
    for (at, point) in points.iter().enumerate() {
        assert_eq!(point["name"], json!(format!("p{:02}", at + 1)));
        let alone = result(
            &mut view,
            &query(json!({
                "parameters": {"w": point["values"]["w"]},
                "period": period,
                "expected": true,
            })),
        );
        assert_eq!(point["summary"], alone["expected"]["summary"], "{point}");
        differ += usize::from(point["summary"] != points[0]["summary"]);
    }
    // The values matter in this fixture: a point with another's figures would show.
    assert!(differ >= 5, "{differ} points differ from the first");
}

#[test]
fn a_sample_is_checked() {
    let (_a, view) = world(&CODES);
    drop(view);
    let refused = |extra: Value| {
        compile(&query(extra), &resolve)
            .map(|_| String::new())
            .unwrap_err()
            .message
    };
    let names = json!([{"name": "w", "from": 2, "to": 8, "whole": true}]);
    let with = |more: Value| {
        let mut extra = json!({"expected": true, "sample": {"names": names, "runs": 4}});
        for (k, v) in more.as_object().unwrap() {
            extra[k] = v.clone();
        }
        extra
    };
    assert!(refused(json!({"sample": {"names": names, "runs": 4}})).contains("expected"));
    assert!(refused(with(json!({"variants": {"a": {}}}))).contains("variants"));
    assert!(refused(with(json!({"ablate": "exit"}))).contains("ablate"));
    assert!(refused(with(json!({"trade_list": {"limit": 10}}))).contains("trade_list"));
    assert!(refused(with(json!({"grade": true}))).contains("grade"));
    for sample in [
        json!({"names": names, "runs": 1001}),
        json!({"names": names, "runs": 1}),
        json!({"names": [], "runs": 4}),
        json!({"names": names, "runs": 4, "seed": -1}),
        json!({"names": names, "runs": 4, "draws": 2}),
    ] {
        assert!(
            refused(json!({"expected": true, "sample": sample})).contains("sample は"),
            "{sample}"
        );
    }
    let twice = json!([{"name": "w", "from": 2, "to": 8}, {"name": "w", "from": 2, "to": 8}]);
    assert!(
        refused(json!({"expected": true, "sample": {"names": twice, "runs": 4}})).contains("2回")
    );
    let backwards = json!([{"name": "w", "from": 8, "to": 2}]);
    assert!(
        refused(json!({"expected": true, "sample": {"names": backwards, "runs": 4}}))
            .contains("sample の `w`")
    );
    // A name the strategy does not declare is refused as a written-out parameter would be.
    let unknown = json!([{"name": "nope", "from": 1, "to": 2}]);
    assert!(
        compile(
            &query(json!({"expected": true, "sample": {"names": unknown, "runs": 4}})),
            &resolve
        )
        .is_err()
    );
    // A thousand points is far more than `variants` takes, and is allowed.
    let many = json!([{"name": "w", "from": 1, "to": 2000, "whole": true}]);
    let wide = compile(
        &query(json!({"expected": true, "sample": {"names": many, "runs": 1000}})),
        &resolve,
    )
    .unwrap();
    assert_eq!(wide.variants.len(), 1000);
    assert_eq!(wide.sample.as_ref().unwrap().points.len(), 1000);
}

/// More points than the old sixty-four are run, and each is the run of its values alone.
#[test]
fn a_sample_of_many_points_gives_each_point_its_own_run() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-06-03", "to": "2024-08-30"});
    let names = json!([{"name": "w", "from": 2, "to": 100, "whole": true}]);
    let all = result(
        &mut view,
        &query(json!({"period": period, "expected": true,
            "sample": {"names": names, "runs": 90}})),
    );
    let points = all["sample"]["points"].as_array().unwrap();
    // Whole values that fall together are one point: 90 asked give fewer, and still more
    // than sixty-four.
    let mut values: Vec<u64> = points
        .iter()
        .map(|p| p["values"]["w"].as_u64().unwrap())
        .collect();
    values.sort_unstable();
    values.dedup();
    assert!(values.len() > 64, "{} different values", values.len());
    assert_eq!(values.len(), points.len());
    for at in [0, 64, points.len() - 1] {
        let w = points[at]["values"]["w"].clone();
        let alone = result(
            &mut view,
            &query(json!({"period": period, "expected": true,
                "sample": {"names": names, "at": [[w]]}})),
        );
        let one = &alone["sample"]["points"][0];
        for key in ["values", "summary", "instruments"] {
            assert_eq!(one[key], points[at][key], "{at} {key}");
        }
    }
}

/// `auto` decides the names and their ranges and is then the `sample` written out: the same
/// answer and the same id, with what was decided told beside.
#[test]
fn auto_is_the_sample_it_writes_out() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    // No `@range` in the script: every numeric parameter, over half to double its value.
    let asked = query(json!({"period": period, "expected": true, "auto": {"runs": 6}}));
    let compiled = compile(&asked, &resolve).unwrap();
    let sample = json!({
        "names": [{"name": "w", "from": 2.0, "to": 6.0, "whole": true, "scale": "log"}],
        "runs": 6,
        "seed": 1,
    });
    assert_eq!(compiled.canonical["sample"], sample);
    assert!(compiled.canonical.get("auto").is_none());
    let written = query(json!({"period": period, "expected": true, "sample": sample}));
    assert_eq!(compiled.id, compile(&written, &resolve).unwrap().id);
    let out = result(&mut view, &asked);
    let by_hand = result(&mut view, &written);
    assert_eq!(out["sample"], by_hand["sample"]);
    assert!(by_hand.get("auto").is_none());
    assert_eq!(
        out["auto"]["names"],
        json!([{"name": "w", "from": 2.0, "to": 6.0, "whole": true, "scale": "log",
            "range_from": "half_to_double", "value": 3.0}])
    );
    assert_eq!(out["auto"]["left_out"], json!([]));
    // The value written in `parameters` is the one the range is made around.
    let around = compile(
        &query(json!({"period": period, "parameters": {"w": 4}, "expected": true, "auto": {}})),
        &resolve,
    )
    .unwrap();
    assert_eq!(around.canonical["sample"]["names"][0]["from"], json!(2.0));
    assert_eq!(around.canonical["sample"]["names"][0]["to"], json!(8.0));
    assert_eq!(around.canonical["sample"]["runs"], json!(32));
}

/// Where the script writes `@range`, the parameters with one are the candidates, over the
/// range written; the others, and a truth value, are left out and told.
#[test]
fn auto_reads_the_ranges_the_script_writes() {
    let (_a, view) = world(&CODES);
    drop(view);
    let script = format!(
        "$on: true\n$other: 0.97\n@range 2..5\n{}\nuniverse(s.close > 0 | $on)\n",
        lift(&base_definition()).replace("0.97", "$other")
    );
    assert!(script.contains("@range 2..5\n$w:3"), "{script}");
    let strategy = json!({"definition": {"script": script}});
    let asked = |auto: Value| {
        compile(
            &query(json!({"strategy": strategy, "expected": true, "auto": auto})),
            &resolve,
        )
    };
    let compiled = asked(json!({})).unwrap();
    assert_eq!(
        compiled.canonical["sample"]["names"],
        json!([{"name": "w", "from": 2.0, "to": 5.0, "whole": true, "scale": "linear"}])
    );
    let decided = compiled.auto.as_ref().unwrap();
    assert_eq!(decided["names"][0]["range_from"], json!("declared"));
    let left: Vec<&str> = decided["left_out"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(left, ["on", "other"]);
    let refused = |auto: Value| asked(auto).map(|_| String::new()).unwrap_err().message;
    assert!(refused(json!({"names": ["nope"]})).contains("nope"));
    // A parameter without a range is not a candidate here, so naming it leaves nothing.
    assert!(refused(json!({"names": ["other"]})).contains("振る数がありません"));
    assert!(refused(json!({"runs": 1001})).contains("auto は"));
    assert!(refused(json!({"draws": 2})).contains("auto は"));
    assert!(refused(json!(true)).contains("auto は"));
    let both = compile(
        &query(json!({"strategy": strategy, "expected": true, "auto": {},
            "sample": {"names": [{"name": "w", "from": 2, "to": 5}], "runs": 4}})),
        &resolve,
    );
    assert!(both.unwrap_err().message.contains("sample と同時"));
    // `expected` is still required, as for the sample it stands for.
    let bare = compile(&query(json!({"strategy": strategy, "auto": {}})), &resolve);
    assert!(bare.unwrap_err().message.contains("expected"));
}

/// A number only a `chart(…)` of the script reads (旧Issue 2185) is no axis of `auto`: no run
/// reads it, so every value of it gives the same result and the sets would only be repeated.
#[test]
fn auto_leaves_out_a_number_only_a_chart_reads() {
    let (_a, view) = world(&CODES);
    drop(view);
    let script = format!(
        "$show: 14\n{}\nchart(rolling_mean(s.close, $show))\n",
        lift(&base_definition())
    );
    let strategy = json!({"definition": {"script": script}});
    let compiled = compile(
        &query(json!({"strategy": strategy, "expected": true, "auto": {}})),
        &resolve,
    )
    .unwrap();
    let axes: Vec<&str> = compiled.canonical["sample"]["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert_eq!(axes, ["w"], "{:?}", compiled.canonical["sample"]);
    let decided = compiled.auto.as_ref().unwrap();
    let left = decided["left_out"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "show")
        .unwrap_or_else(|| panic!("{decided}"));
    assert!(
        left["reason"].as_str().unwrap().contains("チャート"),
        "{left}"
    );
}

/// `effects` reads the points of a sample by one figure: the points cut by a name's value,
/// the middles of the parts side by side. `by` and `min_trades` are not left out.
#[test]
fn effects_read_the_points_of_a_sample_by_a_figure() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let sample = json!({"names": [{"name": "w", "from": 2, "to": 20, "whole": true}], "runs": 40});
    let asked = |effects: Value| {
        query(json!({"period": period, "expected": true, "sample": sample, "effects": effects}))
    };
    let with = asked(json!({"by": "mean_return_difference", "min_trades": 1}));
    let out = result(&mut view, &with);
    let plain = result(
        &mut view,
        &query(json!({"period": period, "expected": true, "sample": sample})),
    );
    // The points are the sample's own; the effects are read from them.
    assert_eq!(out["sample"], plain["sample"]);
    assert!(plain.get("effects").is_none());
    let effects = &out["effects"];
    assert_eq!(effects["by"], json!("mean_return_difference"));
    let points = out["sample"]["points"].as_array().unwrap();
    let counted = points
        .iter()
        .filter(|p| {
            p["summary"]["trades"]["strategy"].as_f64().unwrap_or(0.0) >= 1.0
                && p["summary"]["mean_return"]["difference"].is_number()
        })
        .count();
    assert_eq!(effects["runs"], json!(counted));
    assert_eq!(effects["left_out"], json!(points.len() - counted));
    assert_eq!(effects["names"]["rows"][0][0], json!("w"));
    assert!(effects["names"]["rows"][0][1].is_number());
    // The middle of all the points counted is the middle of their own figures.
    let mut figures: Vec<f64> = points
        .iter()
        .filter_map(|p| p["summary"]["mean_return"]["difference"].as_f64())
        .collect();
    figures.sort_by(f64::total_cmp);
    let middle = if figures.len() % 2 == 1 {
        figures[figures.len() / 2]
    } else {
        (figures[figures.len() / 2 - 1] + figures[figures.len() / 2]) / 2.0
    };
    assert_eq!(effects["all"]["median"].as_f64(), Some(middle));
    // The same answer every time, a part of the question, and written out in full.
    assert_eq!(result(&mut view, &with), out);
    let compiled = compile(&with, &resolve).unwrap();
    assert_eq!(
        compiled.canonical["effects"],
        json!({"by": "mean_return_difference", "bins": 4, "parts": 4, "min_trades": 1})
    );
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    assert_ne!(
        id(&with),
        id(&asked(
            json!({"by": "return_per_day_difference", "min_trades": 1})
        ))
    );
    let refused = |q: Value| {
        compile(&q, &resolve)
            .map(|_| String::new())
            .unwrap_err()
            .message
    };
    for effects in [
        json!({"min_trades": 1}),
        json!({"by": "mean_return_difference"}),
        json!({"by": "trades", "min_trades": 1}),
        json!({"by": "day_ratio", "min_trades": 1}),
        json!({"by": "mean_return", "min_trades": 1, "bins": 9}),
        json!({}),
    ] {
        assert!(
            refused(asked(effects.clone())).contains("effects は"),
            "{effects}"
        );
    }
    assert!(
        refused(query(json!({"expected": true,
            "effects": {"by": "mean_return", "min_trades": 1}})))
        .contains("sample")
    );
    // With `auto`, which stands for a sample.
    let auto = query(
        json!({"period": period, "expected": true, "auto": {"runs": 6},
        "effects": {"by": "mean_return", "min_trades": 1}}),
    );
    assert_eq!(
        result(&mut view, &auto)["effects"]["by"],
        json!("mean_return")
    );
}

/// `sample` with `at`: the points as written, each with the figures of its own values.
#[test]
fn a_sample_takes_points_written_out() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let names = json!([{"name": "w", "from": 2, "to": 20, "whole": true}]);
    let at: Vec<Value> = [5, 17, 2, 9, 12, 3, 20, 7, 14, 4, 11]
        .iter()
        .map(|w| json!([w]))
        .collect();
    let asked =
        query(json!({"period": period, "expected": true, "sample": {"names": names, "at": at}}));
    let out = result(&mut view, &asked);
    let points = out["sample"]["points"].as_array().unwrap();
    assert_eq!(points.len(), at.len());
    for (point, written) in points.iter().zip(&at) {
        assert_eq!(point["values"]["w"], written[0]);
        let alone = result(
            &mut view,
            &query(json!({"parameters": {"w": written[0]}, "period": period, "expected": true})),
        );
        assert_eq!(point["summary"], alone["expected"]["summary"], "{point}");
    }
    assert_eq!(
        compile(&asked, &resolve).unwrap().canonical["sample"]["at"],
        json!(at)
    );
    let refused = |sample: Value| {
        compile(
            &query(json!({"expected": true, "sample": sample})),
            &resolve,
        )
        .map(|_| String::new())
        .unwrap_err()
        .message
    };
    assert!(refused(json!({"names": names, "at": [[5]], "runs": 4})).contains("runs"));
    assert!(refused(json!({"names": names, "at": [[5], [5]]})).contains("2回"));
    assert!(refused(json!({"names": names, "at": [[5.5]]})).contains("整数"));
    assert!(refused(json!({"names": names, "at": [[5, 6]]})).contains("sample は"));
    assert!(refused(json!({"names": names, "at": []})).contains("sample は"));
}

/// `narrow`: after the sample's points, stages of points around the places that did best,
/// each run as a point of a sample is; the places are read over all of them at the end.
#[test]
fn narrow_adds_points_around_the_places_of_a_sample() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let sample = json!({"names": [{"name": "w", "from": 2, "to": 40, "whole": true}], "runs": 12});
    let asked = |narrow: Value| {
        query(json!({"period": period, "expected": true, "sample": sample, "narrow": narrow}))
    };
    let with = asked(
        json!({"by": "mean_return_difference", "min_trades": 1, "stages": 2, "runs": 6,
            "around": 2}),
    );
    let out = result(&mut view, &with);
    let plain = result(
        &mut view,
        &query(json!({"period": period, "expected": true, "sample": sample})),
    );
    assert!(plain.get("narrow").is_none());
    let points = out["sample"]["points"].as_array().unwrap();
    let sampled = plain["sample"]["points"].as_array().unwrap();
    // The sample's own points come first, as they were (stage 0).
    for (point, alone) in points.iter().zip(sampled) {
        let mut alone = alone.clone();
        alone["stage"] = json!(0);
        assert_eq!(*point, alone);
    }
    let narrow = &out["narrow"];
    let done = narrow["done"].as_array().unwrap();
    assert!(!done.is_empty(), "{narrow}");
    let added: u64 = done.iter().map(|d| d["runs"].as_u64().unwrap()).sum();
    assert!(
        added >= 4,
        "the stages add points in this fixture: {narrow}"
    );
    assert_eq!(points.len() as u64, sampled.len() as u64 + added);
    assert_eq!(narrow["runs"], json!(points.len()));
    assert_eq!(narrow["read"]["runs"], json!(points.len()));
    let value = |point: &Value| point["values"]["w"].as_f64().unwrap();
    let mut differ = 0;
    for (at, point) in points.iter().enumerate().skip(sampled.len()) {
        let stage = point["stage"].as_u64().unwrap();
        assert!(
            stage >= 1
                && point["name"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("s{stage}-p"))
        );
        // A new point, in the box of a place its stage went around.
        assert!(
            points[..at]
                .iter()
                .all(|other| value(other) != value(point)),
            "{point}"
        );
        let of = &done[stage as usize - 1];
        assert_eq!(of["stage"], json!(stage));
        let half = of["half_width"].as_f64().unwrap() * 38.0;
        let near = of["around"].as_array().unwrap().iter().any(|name| {
            let centre = points.iter().find(|p| p["name"] == *name).unwrap();
            (value(centre) - value(point)).abs() <= half + 0.5
        });
        assert!(near, "{point} {of}");
        // Its figures are those of its own values.
        let alone = result(
            &mut view,
            &query(
                json!({"parameters": {"w": point["values"]["w"]}, "period": period,
                "expected": true}),
            ),
        );
        assert_eq!(point["summary"], alone["expected"]["summary"], "{point}");
        differ += usize::from(point["summary"] != points[sampled.len()]["summary"]);
    }
    assert!(
        differ >= 2,
        "{differ} of the added points differ from the first"
    );
    // A place is one of the points, with its own figure.
    let places = narrow["places"].as_array().unwrap();
    assert!(!places.is_empty() && places.len() <= 2, "{narrow}");
    for place in places {
        let point = points.iter().find(|p| p["name"] == place["name"]).unwrap();
        assert_eq!(place["values"], point["values"]);
        assert_eq!(
            place["mean_return_difference"],
            point["summary"]["mean_return"]["difference"]
        );
        assert!(place["alike"]["points"].as_u64().unwrap() >= 1);
    }
    // The same answer every time, a part of the question, and written out in full.
    assert_eq!(result(&mut view, &with), out);
    let compiled = compile(&with, &resolve).unwrap();
    assert_eq!(
        compiled.canonical["narrow"],
        json!({"by": "mean_return_difference", "stages": 2, "around": 2, "runs": 6,
            "min_trades": 1})
    );
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    assert_ne!(
        id(&with),
        id(&asked(
            json!({"by": "mean_return", "min_trades": 1, "stages": 2, "runs": 6})
        ))
    );
    // `effects` beside it reads the sample's own points (stage 0), not the stages'.
    let effects = json!({"by": "mean_return_difference", "min_trades": 0});
    let mut both = with.clone();
    both["effects"] = effects.clone();
    let read = result(&mut view, &both);
    assert_eq!(read["sample"], out["sample"]);
    assert_eq!(read["narrow"], out["narrow"]);
    let without = result(
        &mut view,
        &query(json!({"period": period, "expected": true, "sample": sample,
            "effects": effects})),
    );
    // (The split into parts is seeded by the query's id, which `narrow` is a part of.)
    for key in ["bins", "runs", "left_out"] {
        assert_eq!(read["effects"][key], without["effects"][key], "{key}");
    }
    assert_eq!(read["effects"]["runs"], json!(sampled.len()));
    // No stage: the places of the sample alone.
    let none = result(
        &mut view,
        &asked(json!({"by": "mean_return_difference", "min_trades": 1, "stages": 0})),
    );
    assert_eq!(none["narrow"]["done"], json!([]));
    assert_eq!(none["narrow"]["runs"], json!(sampled.len()));
    // With `auto`, which stands for a sample.
    let auto = result(
        &mut view,
        &query(
            json!({"period": period, "expected": true, "auto": {"runs": 6},
            "narrow": {"by": "mean_return", "min_trades": 1, "stages": 1}}),
        ),
    );
    assert_eq!(auto["narrow"]["by"], json!("mean_return"));
    assert!(auto["auto"]["names"].is_array());
    let refused = |q: Value| {
        compile(&q, &resolve)
            .map(|_| String::new())
            .unwrap_err()
            .message
    };
    for narrow in [
        json!({"min_trades": 1}),
        json!({"by": "mean_return_difference"}),
        json!({"by": "trades", "min_trades": 1}),
        json!({"by": "mean_return", "min_trades": 1, "fresh": 1}),
        json!({"by": "mean_return", "min_trades": 1, "around": 6}),
        json!({}),
    ] {
        assert!(
            refused(asked(narrow.clone())).contains("narrow は"),
            "{narrow}"
        );
    }
    // The points of a query together are its most.
    assert!(
        refused(asked(
            json!({"by": "mean_return", "min_trades": 1, "stages": 9, "runs": 200})
        ))
        .contains("点の合計")
    );
    assert!(
        refused(query(json!({"expected": true,
            "narrow": {"by": "mean_return", "min_trades": 1}})))
        .contains("sample")
    );
    // Without the way to check a stage's query, the stages are not run.
    let instruments = compile(&with, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let alone = run(&mut view, &instruments, &scratch.path().join("run"));
    assert_eq!(alone.unwrap_err().code, "QQL_INTERNAL");
}

/// A number the script compares with `==` or `!=` picks one of several ways: `auto` does not
/// vary it unless it is named. More than six candidates are parted, and `part` picks a part.
#[test]
fn auto_leaves_a_number_that_picks_a_way_and_parts_many_candidates() {
    let (_a, view) = world(&CODES);
    drop(view);
    let numbers: Vec<String> = (1..=8).map(|n| format!("a{n}")).collect();
    let script = format!(
        "$mode: 1\n$pick: 2\n{}\n{}\nchosen = if($pick == 1, s.close, s.open)\nuniverse(chosen > 0 | $mode == 2 | {})\n",
        numbers
            .iter()
            .map(|name| format!("${name}: 5"))
            .collect::<Vec<_>>()
            .join("\n"),
        lift(&base_definition()),
        numbers
            .iter()
            .map(|name| format!("s.close > ${name}"))
            .collect::<Vec<_>>()
            .join(" | "),
    );
    let strategy = json!({"definition": {"script": script}});
    let asked = |auto: Value| {
        compile(
            &query(json!({"strategy": strategy, "expected": true, "auto": auto})),
            &resolve,
        )
    };
    let varied = |auto: Value| -> Vec<String> {
        asked(auto).unwrap().canonical["sample"]["names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|axis| axis["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // The candidates in the order declared: a1..a8, then the base's own `w`. Not the two
    // numbers compared with `==`.
    assert_eq!(varied(json!({})), ["a1", "a2", "a3", "a4", "a5", "a6"]);
    assert_eq!(varied(json!({"part": 2})), ["a7", "a8", "w"]);
    let compiled = asked(json!({})).unwrap();
    let decided = compiled.auto.as_ref().unwrap();
    assert_eq!(decided["part"], json!(1));
    assert_eq!(decided["parts"], json!(2));
    assert_eq!(
        decided["other_parts"],
        json!([{"part": 2, "names": ["a7", "a8", "w"]}])
    );
    let reason = |name: &str| {
        decided["left_out"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap_or_else(|| panic!("{name} is left out: {decided}"))["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(reason("mode").contains("=="));
    assert!(reason("pick").contains("=="));
    assert!(reason("a7").contains("part"));
    assert!(reason("w").contains("2 組目"));
    // Named, a number that picks a way is varied as any other.
    assert_eq!(varied(json!({"names": ["pick", "a2"]})), ["pick", "a2"]);
    let refused = |auto: Value| asked(auto).map(|_| String::new()).unwrap_err().message;
    assert!(refused(json!({"part": 3})).contains("part 3"));
    assert!(refused(json!({"part": 0})).contains("auto は"));
}

/// `hold`: one run a point over the whole period, its trades parted by the month they were
/// bought in. The search (`effects`, `narrow`) reads the months before `from` alone, and the
/// months from it are shown beside.
#[test]
fn hold_parts_the_trades_of_a_sample_by_the_month_bought() {
    let (_a, mut view) = world(&CODES);
    let period = json!({"from": "2024-03-01", "to": "2024-08-30"});
    let sample = json!({"names": [{"name": "w", "from": 2, "to": 40, "whole": true}], "runs": 12});
    let narrow = json!({"by": "mean_return_difference", "min_trades": 1, "stages": 1,
        "runs": 6, "around": 2});
    let asked = |more: Value| {
        let mut extra = json!({"period": period, "expected": true, "sample": sample});
        for (k, v) in more.as_object().unwrap() {
            extra[k] = v.clone();
        }
        query(extra)
    };
    let with = asked(json!({"hold": {"from": "2024-07"}, "narrow": narrow}));
    let out = result(&mut view, &with);
    let points = out["sample"]["points"].as_array().unwrap();
    assert!(
        points.len() > 12,
        "the stage adds points: {}",
        out["narrow"]
    );
    let number = |v: &Value| v.as_f64().unwrap();
    let mut differ = 0;
    for point in points {
        // The series was not asked for: it is not answered.
        assert!(point.get("series").is_none());
        // The same run alone, with its months: the two sides are the sums of their months.
        let alone = result(
            &mut view,
            &query(
                json!({"parameters": {"w": point["values"]["w"]}, "period": period,
                "expected": true, "series": "month"}),
            ),
        );
        assert_eq!(point["summary"], alone["expected"]["summary"], "{point}");
        let rows = alone["expected"]["series"]["rows"].as_array().unwrap();
        for (side, held) in [("search", false), ("hold", true)] {
            let of: Vec<&Value> = rows
                .iter()
                .filter(|row| (row["period"].as_str().unwrap() >= "2024-07") == held)
                .collect();
            let sum = |who: &str, key: &str| -> f64 {
                of.iter()
                    .map(|row| row[who][key].as_f64().unwrap_or(0.0))
                    .sum()
            };
            let figures = &point[side];
            assert_eq!(figures["periods"], json!(of.len()));
            assert_eq!(
                number(&figures["trades"]["strategy"]),
                sum("strategy", "trades")
            );
            let trades = sum("strategy", "trades");
            if trades > 0.0 {
                let mean = sum("strategy", "sum_return") / trades;
                assert_eq!(number(&figures["mean_return"]["strategy"]), mean, "{point}");
                let theirs = sum("expected", "sum_return") / sum("expected", "trades");
                assert_eq!(
                    number(&figures["mean_return"]["difference"]),
                    mean - theirs,
                    "{point}"
                );
                let per_day = sum("strategy", "sum_return") / sum("strategy", "sessions");
                assert_eq!(number(&figures["return_per_day"]["strategy"]), per_day);
            }
        }
        // Both sides together are the whole.
        assert_eq!(
            number(&point["search"]["trades"]["strategy"])
                + number(&point["hold"]["trades"]["strategy"]),
            number(&point["summary"]["trades"]["strategy"])
        );
        differ += usize::from(
            point["search"]["mean_return"]["difference"]
                != point["summary"]["mean_return"]["difference"],
        );
    }
    assert!(
        differ >= 10,
        "the months held matter in this fixture: {differ}"
    );
    // The places are read by the months searched, and shown in both.
    let places = out["narrow"]["places"].as_array().unwrap();
    assert!(!places.is_empty());
    let held = &out["hold"];
    assert_eq!(held["from"], json!("2024-07"));
    assert_eq!(held["places"].as_array().unwrap().len(), places.len());
    for (place, both) in places.iter().zip(held["places"].as_array().unwrap()) {
        let point = points.iter().find(|p| p["name"] == place["name"]).unwrap();
        assert_eq!(
            place["mean_return_difference"],
            point["search"]["mean_return"]["difference"]
        );
        assert_eq!(
            place["trades"],
            json!(number(&point["search"]["trades"]["strategy"]) as u64)
        );
        assert_eq!(both["name"], place["name"]);
        assert_eq!(both["search"], point["search"]);
        assert_eq!(both["hold"], point["hold"]);
    }
    // Over the sample's own points.
    assert_eq!(held["sample"]["points"], json!(12));
    let of = &held["sample"]["mean_return_difference"];
    let both: Vec<(f64, f64)> = points[..12]
        .iter()
        .filter_map(|p| {
            Some((
                p["search"]["mean_return"]["difference"].as_f64()?,
                p["hold"]["mean_return"]["difference"].as_f64()?,
            ))
        })
        .collect();
    assert_eq!(of["with_both"], json!(both.len()));
    assert_eq!(
        of["positive_both"],
        json!(both.iter().filter(|b| b.0 > 0.0 && b.1 > 0.0).count())
    );
    assert!(of["rank_correlation"].as_f64().unwrap().abs() <= 1.0);
    // The places differ from those read over the whole period (in this fixture), or at
    // least their figures do: the months held are not read.
    let whole = result(&mut view, &asked(json!({"narrow": narrow})));
    assert!(whole.get("hold").is_none());
    assert!(whole["sample"]["points"][0].get("search").is_none());
    assert_ne!(whole["narrow"]["places"], out["narrow"]["places"]);
    // The series, when asked for, is answered as before, and the day's works as the month's.
    let monthly = result(
        &mut view,
        &asked(json!({"hold": {"from": "2024-07"}, "series": "month"})),
    );
    assert!(monthly["sample"]["points"][0]["series"]["rows"].is_array());
    let daily = result(
        &mut view,
        &asked(json!({"hold": {"from": "2024-07"}, "series": "day"})),
    );
    for (a, b) in monthly["sample"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .zip(daily["sample"]["points"].as_array().unwrap())
    {
        assert_eq!(a["search"]["trades"], b["search"]["trades"]);
        assert_eq!(a["hold"]["trades"], b["hold"]["trades"]);
    }
    // The same answer every time, a part of the question.
    assert_eq!(result(&mut view, &with), out);
    let compiled = compile(&with, &resolve).unwrap();
    assert_eq!(compiled.canonical["hold"], json!({"from": "2024-07"}));
    assert!(compiled.canonical.get("series").is_none());
    let id = |q: &Value| compile(q, &resolve).unwrap().id;
    assert_ne!(
        id(&with),
        id(&asked(
            json!({"hold": {"from": "2024-06"}, "narrow": narrow})
        ))
    );
    let refused = |q: Value| {
        compile(&q, &resolve)
            .map(|_| String::new())
            .unwrap_err()
            .message
    };
    for hold in [
        json!({"from": "2024-7"}),
        json!({"from": "2024-13"}),
        json!({"from": "2024-07-01"}),
        json!({"from": "2024-07", "all": true}),
        json!({}),
        json!("2024-07"),
    ] {
        assert!(
            refused(asked(json!({"hold": hold}))).contains("hold は"),
            "{hold}"
        );
    }
    // Both sides have a month.
    assert!(refused(asked(json!({"hold": {"from": "2024-03"}}))).contains("両方"));
    assert!(refused(asked(json!({"hold": {"from": "2024-09"}}))).contains("両方"));
    assert!(
        refused(asked(json!({"hold": {"from": "2024-07"},
            "effects": {"by": "win_share_difference", "min_trades": 1}})))
        .contains("win_share")
    );
    assert!(
        refused(query(
            json!({"expected": true, "hold": {"from": "2024-07"}})
        ))
        .contains("sample")
    );
}

/// A number the expressions do not read under the values the query runs with (behind a
/// switch that is off) is not varied by `auto`: any value of it gives the same results.
#[test]
fn auto_leaves_a_number_behind_a_switch_that_is_off() {
    let (_a, mut view) = world(&CODES);
    let script = format!(
        "$avoid: false\n$limit: 50\n$mode: 1\n$days: 4\n$floor: 1\n{}\nuniverse(s.close > $floor & (!$avoid | s.close < $limit) & ($mode == 3 & s.close > $days | $mode != 3))\n",
        lift(&base_definition()),
    );
    let strategy = json!({"definition": {"script": script}});
    let asked = |more: Value| {
        let mut extra = json!({"strategy": strategy, "expected": true,
            "period": {"from": "2024-03-01", "to": "2024-08-30"}});
        for (k, v) in more.as_object().unwrap() {
            extra[k] = v.clone();
        }
        query(extra)
    };
    let decided = |more: Value| {
        let compiled = compile(&asked(more), &resolve).unwrap();
        let names: Vec<String> = compiled.canonical["sample"]["names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|axis| axis["name"].as_str().unwrap().to_owned())
            .collect();
        (names, compiled.auto.unwrap())
    };
    // `limit` is behind `!$avoid |` (true), `days` behind `$mode == 3 &` (false).
    let (names, auto) = decided(json!({"auto": {}}));
    assert_eq!(names, ["floor", "w"]);
    let reason = |auto: &Value, name: &str| {
        auto["left_out"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == name)
            .unwrap_or_else(|| panic!("{name} is left out: {auto}"))["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(reason(&auto, "limit").contains("読みません"));
    assert!(reason(&auto, "days").contains("読みません"));
    assert!(reason(&auto, "mode").contains("=="));
    // With the switch on in the query's parameters, the number behind it is read.
    let (names, _) = decided(json!({"auto": {}, "parameters": {"w": 3, "avoid": true}}));
    assert_eq!(names, ["limit", "floor", "w"]);
    let (names, _) = decided(json!({"auto": {}, "parameters": {"w": 3, "mode": 3}}));
    assert_eq!(names, ["days", "floor", "w"]);
    // Named, it is varied all the same.
    let (names, _) = decided(json!({"auto": {"names": ["limit", "w"]}}));
    assert_eq!(names, ["limit", "w"]);
    // What is told is so: the number left out does not move the results.
    let mut at = |limit: i64, days: i64| {
        result(
            &mut view,
            &asked(json!({"parameters": {"w": 3, "limit": limit, "days": days}})),
        )["expected"]["summary"]
            .clone()
    };
    let base = at(50, 4);
    assert!(base["trades"]["strategy"].as_f64().unwrap() > 0.0, "{base}");
    assert_eq!(at(1, 4), base);
    assert_eq!(at(50, 400_000), base);
}

/// A declared parameter the query leaves out runs at its declared default, by the path of the
/// trades followed alone as by the engine's (the withheld tax, Settings): the same query does
/// not run on one and get refused on the other.
#[test]
fn a_parameter_left_out_runs_at_its_default_on_both_paths() {
    let (_a, mut view) = world(&CODES);
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    for extra in [json!({}), json!({"withholding_tax": true}), engine] {
        let mut left_out = extra.clone();
        left_out["parameters"] = json!({});
        let mut written = extra;
        written["parameters"] = json!({"w": 3});
        let (left_out, written) = (
            result(&mut view, &query(left_out)),
            result(&mut view, &query(written)),
        );
        assert!(written["instruments"]["traded"].as_u64().unwrap() >= 3);
        for key in ["instruments", "trades", "worst", "best"] {
            assert_eq!(left_out[key], written[key], "{key}");
        }
    }
}

/// What the direct path (each instrument alone) is against the engine's, for the Strategies a
/// generator makes: the Filter, the Exit (reading the position) and an exit1 are generated,
/// the worlds hold a session nobody traded on, a split, a consolidation, a delisting and
/// one-price days. Neither path panics, both refuse or both run, and the cases and the trades
/// are the same (the returns to the last digits; an exit1 to 1e-4, as the lots round).
///
/// `INSTR_SEED` (default 1) and `INSTR_N` (default 40) set what is made.
#[test]
fn generated_strategies_trade_alike_on_the_direct_path_and_the_engines() {
    use exprgen::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("INSTR_SEED", 1), env("INSTR_N", 40) as usize);
    set_price_scale(35.0);
    std::panic::set_hook(Box::new(|_| {}));
    let all = &CODES;
    let worlds: Vec<(&str, (TempDir, View))> = vec![
        ("plain", world(all)),
        ("nobody 20", world_made(all, None, None, None, Some(20))),
        ("nobody 90", world_made(all, None, None, None, Some(90))),
        (
            "holiday 60",
            world_made_on(all, None, None, None, Some(60), true),
        ),
        ("split", world_with_split(all, Some(("13020", 50)))),
        (
            "delisting",
            world_with(all, None, Some(("13040", 80)), None),
        ),
        ("one-price days", world_with(all, None, None, Some(true))),
        ("jump days", world_with(all, None, None, Some(false))),
        (
            "split and nobody",
            world_made(all, Some(("13020", 50, 0.5)), None, None, Some(55)),
        ),
    ];
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let mut r = Rng::new(seed);
    let (mut compared, mut refused, mut excluded, mut traded) = (0, 0, 0, 0);
    let mut followed_compared = 0;
    let mut failures = Vec::new();
    for n in 0..count {
        let (world_name, (_root, view)) = &worlds[r.below(worlds.len())];
        let market = Reads {
            position: false,
            snapshot: false,
            track: false,
        };
        let held = Reads {
            position: true,
            snapshot: false,
            track: false,
        };
        let mut definition = base_definition();
        if r.chance(2) {
            definition.filter = Some(cond(&mut r, 2, market).render());
        }
        definition.exit = cond(&mut r, 3, held).render();
        if r.chance(3) {
            definition.exit1 = Some(cond(&mut r, 3, held).render());
        }
        // A difference of the paths the spec gives (qql.md 2.8): the lots a position holds
        // (1000 lots of the direct path, the engine's own count of the budget).
        if definition.exit.contains("position.lots")
            || definition
                .exit1
                .as_deref()
                .is_some_and(|e| e.contains("position.lots"))
        {
            excluded += 1;
            continue;
        }
        let label = format!(
            "#{n} {world_name}: filter {:?} exit {} exit1 {:?}",
            definition.filter, definition.exit, definition.exit1
        );
        let script = lift(&definition);
        let Ok(lowered) = lower(&script) else {
            refused += 1;
            continue;
        };
        let resolved = |_: &Value| -> Result<Resolved, QqlError> {
            Ok(Resolved {
                source: json!({"script": script.clone()}),
                definition: lowered.definition(),
            })
        };
        let run_one = |q: &Value| {
            catch_unwind(AssertUnwindSafe(|| {
                let instruments = compile(q, &resolved)?;
                let scratch = tempfile::tempdir().unwrap();
                let mut view = DataPlane::new(_root.path()).open_view().unwrap();
                run(&mut view, &instruments, &scratch.path().join("run"))
            }))
        };
        let _ = view;
        // The parameter the Strategy declares is written, or left to its declared default (the
        // screen's trace and overview send none): the same trades either way, on both paths.
        let (mut alone_query, mut engine_query) = (query(json!({})), query(engine.clone()));
        if r.chance(2) {
            alone_query.as_object_mut().unwrap().remove("parameters");
            engine_query.as_object_mut().unwrap().remove("parameters");
        }
        let (alone, preview) = (run_one(&alone_query), run_one(&engine_query));
        let (alone, preview) = match (alone, preview) {
            (Ok(a), Ok(b)) => (a, b),
            (a, b) => {
                let what = |x: &std::thread::Result<_>| match x {
                    Ok(_) => String::new(),
                    Err(p) => p
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                        .unwrap_or_default(),
                };
                let (a, b): (&std::thread::Result<Result<Value, QqlError>>, _) = (&a, &b);
                failures.push(format!(
                    "a path panics: direct [{}] engine [{}]\n  {label}",
                    what(a),
                    what(b)
                ));
                continue;
            }
        };
        match (alone, preview) {
            (Err(a), Err(b)) => {
                let _ = (a, b);
                refused += 1;
            }
            (Ok(a), Ok(b)) => {
                compared += 1;
                // The external cross-check follows every instrument in one pass
                // (`follow_all`): its trades are those a trace of each instrument gives.
                let cross = catch_unwind(AssertUnwindSafe(|| {
                    use qrp_qql::instruments::follow_all;
                    let instruments = compile(&alone_query, &resolved).unwrap();
                    let mut view = DataPlane::new(_root.path()).open_view().unwrap();
                    let followed = follow_all(&mut view, &instruments).unwrap();
                    let mut together = Vec::new();
                    for t in &followed.trades {
                        together.push((
                            t.instrument_id.clone(),
                            t.buy_date.clone(),
                            t.sells
                                .iter()
                                .map(|(d, all)| (d.clone(), *all))
                                .collect::<Vec<_>>(),
                        ));
                    }
                    let mut alone = Vec::new();
                    for id in &followed.ids {
                        let traced = trace(&mut view, &instruments, id).unwrap();
                        for t in traced["trades"].as_array().unwrap() {
                            alone.push((
                                id.clone(),
                                t["buy_date"].as_str().unwrap().to_owned(),
                                t["sells"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|s| {
                                        (
                                            s["date"].as_str().unwrap().to_owned(),
                                            s["all"].as_bool().unwrap(),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                            ));
                        }
                    }
                    together.sort();
                    alone.sort();
                    (together, alone)
                }));
                match cross {
                    Ok((together, alone)) => {
                        followed_compared += 1;
                        if together != alone {
                            failures.push(format!(
                                "follow_all gives {} trades, the traces of each {}\n  {label}",
                                together.len(),
                                alone.len()
                            ));
                        }
                    }
                    Err(_) => failures.push(format!("follow_all or a trace panics\n  {label}")),
                }
                if std::env::var("INSTR_ONLY")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    == Some(n)
                {
                    println!("A {}\nB {}", a, b);
                }
                if a["d"]["held"].as_u64().unwrap_or(0) + a["d"]["not_held"].as_u64().unwrap_or(0)
                    > 0
                {
                    traded += 1;
                }
                let tolerance = if definition.exit1.is_some() {
                    1e-4
                } else {
                    1e-12
                };
                let mut why = Vec::new();
                for key in ["instruments", "trades", "d"] {
                    if a[key] != b[key] {
                        why.push(format!("{key} differ"));
                    }
                }
                for list in ["worst", "best"] {
                    let (x, y) = (a[list].as_array(), b[list].as_array());
                    let (Some(x), Some(y)) = (x, y) else { continue };
                    if x.len() != y.len() {
                        why.push(format!("{list} length {} {}", x.len(), y.len()));
                        continue;
                    }
                    for (x, y) in x.iter().zip(y) {
                        for key in ["instrument_id", "first_entry_date", "trades"] {
                            if x[key] != y[key] {
                                why.push(format!("{list} {key}: {} {}", x[key], y[key]));
                            }
                        }
                        for key in ["first_entry_price", "e"] {
                            if let (Some(p), Some(q)) = (x[key].as_f64(), y[key].as_f64())
                                && (p - q).abs() > tolerance * q.abs()
                            {
                                why.push(format!("{list} {key}: {p} {q}"));
                            }
                        }
                    }
                }
                if !why.is_empty() {
                    failures.push(format!("{}\n  {label}", why.join("; ")));
                }
            }
            (Ok(_), Err(e)) | (Err(e), Ok(_)) => {
                failures.push(format!("one path refuses, the other runs: {e}\n  {label}"));
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "INSTR|seed={seed} n={count} compared={compared} followed_compared={followed_compared} traded={traded} refused={refused} excluded_by_spec={excluded} failures={}",
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} of {count} differ", failures.len());
}

/// An Exit of the market that could not be computed on a day (a reason other than missing
/// input: `ZERO_DENOMINATOR`, `ZERO_STANDARD_DEVIATION`, `DOMAIN_ERROR`, `NO_EVENT`,
/// `NON_FINITE_RESULT`) skips the instrument that day, on the direct path as on the engine's:
/// the engine does not buy (`EXIT_INPUT_UNAVAILABLE`, strategy.md §4.3) and the direct path did.
/// An Exit unknown for missing input does not skip it, and an Exit that is computed gives the
/// trades it always did.
#[test]
fn an_exit_that_could_not_be_computed_stops_the_buy_on_both_paths() {
    let (_a, mut view) = world(&CODES);
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let mut traded = |exit: &str, extra: &Value| -> (u64, u64) {
        let mut definition = base_definition();
        definition.exit = exit.into();
        let mut q = query(extra.clone());
        q["strategy"] = json!({"definition": {"script": lift(&definition)}});
        let r = result(&mut view, &q);
        (
            r["instruments"]["traded"].as_u64().unwrap(),
            r["trades"]["total"].as_u64().unwrap(),
        )
    };
    // An Exit that is computed everywhere trades as it did (the figures of the build before an
    // Exit that cannot be computed was skipped, v2026.12.24.5): both paths agree on them.
    for (exit, expected) in [
        (
            "s.close < position.entry_price * 0.97 | position.bars_held >= 6",
            (6, 119),
        ),
        ("s.close > 1000000", (6, 6)),
        ("s.close > rolling_mean(s.close, 3) * 1.01", (6, 102)),
    ] {
        for extra in [json!({}), engine.clone()] {
            assert_eq!(traded(exit, &extra), expected, "{exit}");
        }
    }
    // Not computed: no buy, whatever the reason.
    for (reason, exit) in [
        ("ZERO_DENOMINATOR", "s.close / (s.close - s.close) > 5"),
        (
            "ZERO_STANDARD_DEVIATION",
            "rolling_zscore(s.close * 0 + 1, 3) > 5",
        ),
        ("DOMAIN_ERROR", "log((s.close - s.close) / s.close) > 1"),
        (
            "NO_EVENT",
            "bars_since(s.close > 100000000, start=first) > 3",
        ),
        ("NON_FINITE_RESULT", "s.close * 1e200 * 1e200 > 1"),
    ] {
        for (path, extra) in [("direct", json!({})), ("engine", engine.clone())] {
            assert_eq!(
                traded(exit, &extra),
                (0, 0),
                "{reason} on the {path} path: {exit}"
            );
        }
    }
    // Unknown for missing input (the volume is null on some sessions): the buy is let through,
    // by both paths alike, as when the Exit is known to be false.
    NULL_VOLUME_ON.with(|on| *on.borrow_mut() = (20..60).collect());
    let (_b, mut missing) = world(&CODES);
    NULL_VOLUME_ON.with(|on| on.borrow_mut().clear());
    let mut traded_missing = |exit: &str, extra: &Value| -> (u64, u64) {
        let mut definition = base_definition();
        definition.exit = exit.into();
        let mut q = query(extra.clone());
        q["strategy"] = json!({"definition": {"script": lift(&definition)}});
        let r = result(&mut missing, &q);
        (
            r["instruments"]["traded"].as_u64().unwrap(),
            r["trades"]["total"].as_u64().unwrap(),
        )
    };
    for extra in [json!({}), engine.clone()] {
        let known = traded_missing("s.close > 1000000", &extra);
        assert!(known.0 >= 3 && known.1 >= 3, "{known:?}");
        assert_eq!(
            traded_missing("s.volume > 1000000", &extra),
            known,
            "{extra}"
        );
        // ... and with the failing reason beside it, the days of the other reason are skipped
        // and the sessions without a volume are not what skips them.
        assert_eq!(
            traded_missing(
                "s.volume > 1000000 | s.close / (s.close - s.close) > 5",
                &extra
            ),
            (0, 0)
        );
    }
}

/// The buys themselves, by instrument and day (not only how many): both paths buy the same
/// instruments on the same days, for an Exit that is computed, one that could not be, one that is
/// unknown for missing input only on some days (the volume is null on sessions 20..60), and one
/// that is both on different days. The missing-input cases buy as they did before an Exit that
/// could not be computed was skipped (v2026.12.24.5).
#[test]
fn the_buys_by_instrument_and_day_are_the_same_on_both_paths() {
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    NULL_VOLUME_ON.with(|on| *on.borrow_mut() = (20..60).collect());
    let (_c, mut gaps) = world(&CODES);
    NULL_VOLUME_ON.with(|on| on.borrow_mut().clear());
    // The direct path's buys: the trace of each instrument has its trades with the buy day. The
    // engine's: the instruments' trade counts of the run that ends on each day (a buy fills on
    // the day or it does not, whatever comes after), so the count that day less the day before is
    // the buys of that day. Both are by instrument and day.
    let buys = |view: &mut View, exit: &str| -> Vec<(String, String)> {
        let mut definition = base_definition();
        definition.exit = exit.into();
        let mut q = query(json!({}));
        q["strategy"] = json!({"definition": {"script": lift(&definition)}});
        let instruments = compile(&q, &resolve).unwrap();
        let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
        let mut out = Vec::new();
        for id in ids {
            let traced = trace(view, &instruments, &id).unwrap();
            for t in traced["trades"].as_array().unwrap() {
                out.push((id.clone(), t["buy_date"].as_str().unwrap().to_owned()));
            }
        }
        out.sort();
        out
    };
    let engine_buys = |view: &mut View, exit: &str, days: &[String]| -> Vec<(String, String)> {
        let mut definition = base_definition();
        definition.exit = exit.into();
        let mut out = Vec::new();
        let mut before: std::collections::BTreeMap<String, u64> = Default::default();
        for day in days {
            let mut q = query(engine.clone());
            q["strategy"] = json!({"definition": {"script": lift(&definition)}});
            q["period"]["to"] = json!(day);
            let r = result(view, &q);
            let mut now: std::collections::BTreeMap<String, u64> = Default::default();
            for list in ["worst", "best"] {
                for row in r[list].as_array().into_iter().flatten() {
                    now.insert(
                        row["instrument_id"].as_str().unwrap().to_owned(),
                        row["trades"].as_u64().unwrap(),
                    );
                }
            }
            for (id, n) in &now {
                for _ in before.get(id).copied().unwrap_or(0)..*n {
                    out.push((id.clone(), day.clone()));
                }
            }
            before = now;
        }
        out.sort();
        out
    };
    let days: Vec<String> = {
        let q = query(json!({}));
        let instruments = compile(&q, &resolve).unwrap();
        let id = gaps.instrument_ids().next().unwrap().to_owned();
        let traced = trace(&mut gaps, &instruments, &id).unwrap();
        traced["days"]["date"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().to_owned())
            .take(75)
            .collect()
    };
    for (what, exit, expect_some) in [
        (
            "computed",
            "s.close > rolling_mean(s.close, 3) * 1.01",
            true,
        ),
        ("computed, a level", "s.close > 1000000", true),
        ("not computed", "s.close / (s.close - s.close) > 5", false),
        ("missing input, true where known", "s.volume > 500", true),
        (
            "missing input, false where known",
            "s.volume > 1000000",
            true,
        ),
        (
            "missing input beside a failing reason",
            "s.volume > 1000000 | s.close / (s.close - s.close) > 5",
            false,
        ),
        (
            "a failing reason where the volume is known, missing input where it is not",
            "s.volume / (s.volume - 1000) > 5",
            true,
        ),
    ] {
        let direct: Vec<_> = buys(&mut gaps, exit)
            .into_iter()
            .filter(|b| b.1 <= *days.last().unwrap())
            .collect();
        let engined = engine_buys(&mut gaps, exit, &days);
        assert_eq!(direct, engined, "{what}: {exit}");
        assert_eq!(!direct.is_empty(), expect_some, "{what}: {exit}");
        println!(
            "BUYS {what}: {} buys, {:?}",
            direct.len(),
            direct
                .iter()
                .map(|b| b.1.as_str())
                .collect::<std::collections::BTreeSet<_>>()
        );
    }
}

/// The external cross-check's lit days (`qrp_qql::cross_check::emit`, `entry_lit/v1`) are the
/// days the engine's own decisions say the Entry is lit, on generated Strategies.
///
/// The cross-check follows every instrument alone with no cash and no slots; the engine
/// decides each instrument's row on each day inside a Preview with a cash and a holding limit
/// nobody reaches (the run `instruments` makes with `settings`). For a row the position is not
/// held on, the Entry is lit (the filter holds and the Entry reaches the threshold) exactly
/// where the engine's outcome is one of those that come after the Entry (`CANDIDATE`, the
/// Exit holding on the day). A row whose Exit is not computable is told so before the Entry
/// is compared with its threshold, so there the Entry's value and the Filter's decide.
///
/// `CROSS_SEED` (default 1) and `CROSS_N` (default 30) set what is made.
#[test]
fn generated_strategies_are_lit_where_the_engines_decisions_say() {
    use exprgen::*;
    use qrp_strategy::{Filter, PreviewArea, PreviewRequest};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("CROSS_SEED", 1), env("CROSS_N", 30) as usize);
    set_price_scale(35.0);
    let all = &CODES;
    let worlds: Vec<(&str, (TempDir, View))> = vec![
        ("plain", world(all)),
        ("nobody 20", world_made(all, None, None, None, Some(20))),
        ("split", world_with_split(all, Some(("13020", 50)))),
        (
            "delisting",
            world_with(all, None, Some(("13040", 80)), None),
        ),
        ("one-price days", world_with(all, None, None, Some(true))),
    ];
    let mut r = Rng::new(seed);
    let (mut compared, mut refused, mut lit_rows, mut dark_rows) = (0, 0, 0u64, 0u64);
    let mut failures = Vec::new();
    for n in 0..count {
        let (world_name, (root, _)) = &worlds[r.below(worlds.len())];
        let market = Reads {
            position: false,
            snapshot: false,
            track: false,
        };
        let held = Reads {
            position: true,
            snapshot: false,
            track: false,
        };
        let mut definition = base_definition();
        if r.chance(2) {
            definition.filter = Some(cond(&mut r, 2, market).render());
        }
        definition.exit = cond(&mut r, 3, held).render();
        let label = format!(
            "#{n} {world_name}: filter {:?} exit {}",
            definition.filter, definition.exit
        );
        let script = lift(&definition);
        let Ok(lowered) = lower(&script) else {
            refused += 1;
            continue;
        };
        let lowered = lowered.definition();
        let spec = json!({
            "strategy": {"id": "s", "version": 1},
            "build_id": "test",
            "settings": {"from": "2024-01-08", "to": "2024-08-30", "parameters": {"w": 3}},
            "definition": {
                "declarations": lowered.declarations,
                "filter": lowered.filter,
                "entry": lowered.entry,
                "selection": lowered.selection,
                "exit": lowered.exit,
                "exit_held": lowered.exit_held,
                "exit1": lowered.exit1,
                "exit_signal": null,
                "exit_threshold": null,
                "entry_threshold": 0.6,
            },
        });
        let mut view = DataPlane::new(root.path()).open_view().unwrap();
        let emitted = match qrp_qql::cross_check::emit(&mut view, &spec, None) {
            Ok(e) => e,
            Err(_) => {
                refused += 1;
                continue;
            }
        };
        // The engine's decisions, in the run `instruments` makes with `settings`.
        let scratch = tempfile::tempdir().unwrap();
        let area = scratch.path().join("area");
        let settings = qrp_dsl::Settings {
            target_gross_budget_jpy: 1_000_000_000_000_000,
            minimum_purchasable_lots: 1,
        };
        let request = PreviewRequest {
            holding: qrp_strategy::Holding {
                max_positions: Some(1_000_000),
                ..Default::default()
            },
            from: day("2024-01-08"),
            to: day("2024-08-30"),
            initial_cash: "1000000000000000".parse().unwrap(),
            costs: qrp_engine::Costs {
                commission_rate: 0.0,
                slippage_bps: 0.0,
                withholding_tax: false,
            },
            settings,
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            record_volume: false,
        };
        let parameters = [("w", qrp_dsl::ParamValue::Int(3))];
        let view = DataPlane::new(root.path()).open_view().unwrap();
        if qrp_strategy::preview(&view, &lowered, &parameters, &request, &area, |_| {
            std::ops::ControlFlow::Continue(())
        })
        .is_err()
        {
            refused += 1;
            continue;
        }
        let decisions = PreviewArea::open(&area)
            .unwrap()
            .with_page_rows(10_000_000)
            .decisions_page(&Filter::default(), 0)
            .unwrap();
        // The days and instruments the engine lit the Entry on, among the rows not held.
        const AFTER_ENTRY: [&str; 3] = [
            "CANDIDATE",
            "EXIT_CONDITION_MATCHED",
            "EXIT_INPUT_UNAVAILABLE",
        ];
        let mut engine_lit: std::collections::BTreeSet<(String, String)> = Default::default();
        let mut engine_rows: std::collections::BTreeSet<(String, String)> = Default::default();
        for row in &decisions.rows {
            if row.held {
                continue;
            }
            let key = (row.observation_day.clone(), row.instrument_id.clone());
            engine_rows.insert(key.clone());
            // A row whose Exit could not be read is told so before the Entry is compared with
            // its threshold: the Entry's own value and the Filter's say whether it was lit.
            let lit = if row.outcome == "EXIT_INPUT_UNAVAILABLE" {
                row.entry.value.is_some_and(|e| e >= 0.6)
                    && row
                        .filter
                        .as_ref()
                        .is_none_or(|f| f.value.is_some_and(|v| v != 0.0))
            } else {
                AFTER_ENTRY.contains(&row.outcome)
            };
            if lit {
                engine_lit.insert(key);
            }
        }
        let mut emit_lit: std::collections::BTreeSet<(String, String)> = Default::default();
        for (date, _, ids) in &emitted.days {
            for id in ids {
                emit_lit.insert((date.clone(), id.clone()));
            }
        }
        compared += 1;
        // Only the rows the engine did not hold are compared: a held instrument is lit or not
        // without anyone buying it.
        let emit_lit: std::collections::BTreeSet<_> = emit_lit
            .into_iter()
            .filter(|k| engine_rows.contains(k))
            .collect();
        lit_rows += engine_lit.len() as u64;
        dark_rows += (engine_rows.len() - engine_lit.len()) as u64;
        if emit_lit != engine_lit {
            let only_emit: Vec<_> = emit_lit.difference(&engine_lit).take(3).collect();
            let only_engine: Vec<_> = engine_lit.difference(&emit_lit).take(3).collect();
            if std::env::var("CROSS_ROWS").is_ok() {
                for k in only_emit.iter().chain(only_engine.iter()) {
                    for row in &decisions.rows {
                        if (&row.observation_day, &row.instrument_id) == (&k.0, &k.1) {
                            println!("ROW {row:?}");
                        }
                    }
                }
            }
            failures.push(format!(
                "lit days differ: cross-check only {only_emit:?}, engine only {only_engine:?}\n  {label}"
            ));
        }
    }
    println!(
        "CROSS|seed={seed} n={count} compared={compared} refused={refused} lit_rows={lit_rows} dark_rows={dark_rows} failures={}",
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} of {count} differ", failures.len());
    assert!(
        compared > 0 && lit_rows > 0,
        "the generator reaches lit rows"
    );
}
