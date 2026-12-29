//! The engine's side of the external cross-check (docs/spec/cross-check.md): from a RunSpec
//! (`runspec/v1`) and a Data Plane view, the Entry-lit set (`entry_lit/v1`) and the all-buy
//! trade list (`trades/v1`), written as the checker writes them, and a diff of two such
//! outputs that gives counts and the first rows only (the AI sees that summary, not the data).
//!
//! The engine side is the `instruments` path followed one instrument at a time
//! ([`crate::instruments::trace`]); nothing is added to the path that runs a query, so its
//! speed does not change.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use qrp_data::View;
use qrp_strategy::script::lift;
use qrp_strategy::{Definition, Strategy, parameter_values};
use serde_json::{Value, json};

use crate::QqlError;
use crate::instruments::{compile, follow_all};
use crate::portfolio::Resolved;

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("INVALID_RUNSPEC", message)
}

/// The `definition` of a RunSpec.
pub fn definition(spec: &Value) -> Result<Definition, QqlError> {
    let d = &spec["definition"];
    let text = |key: &str| d[key].as_str().map(str::to_owned);
    Ok(Definition {
        chart_reads: Vec::new(),
        declarations: text("declarations").ok_or_else(|| invalid("definition.declarations"))?,
        filter: text("filter"),
        entry: text("entry").unwrap_or_default(),
        selection: text("selection"),
        exit: text("exit").ok_or_else(|| invalid("definition.exit"))?,
        exit_held: text("exit_held"),
        exit1: text("exit1"),
        exit_signal: text("exit_signal"),
        exit_threshold: d["exit_threshold"].as_f64(),
        entry_threshold: serde_json::from_value(d["entry_threshold"].clone())
            .map_err(|_| invalid("definition.entry_threshold is a number or `$name`"))?,
        exit1_ratio: d["exit1_ratio"].as_f64(),
        exit_more_ratios: d["exit_more_ratios"]
            .as_array()
            .map(|ratios| ratios.iter().map(Value::as_f64).collect())
            .unwrap_or_default(),
    })
}

/// The number the Entry's threshold stands for: the literal, or the value of the `Number`
/// parameter `$name` named by it under the RunSpec's `settings.parameters` over the declared
/// defaults (read by the Strategy's own parser).
pub fn threshold_value(spec: &Value) -> Result<f64, QqlError> {
    let parameters = match spec["settings"]["parameters"].as_object() {
        Some(map) => parameter_values(map)
            .ok_or_else(|| invalid("settings.parameters are numbers or booleans"))?,
        None => Vec::new(),
    };
    let bound: Vec<(&str, _)> = parameters.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let strategy = Strategy::compile(&definition(spec)?, &bound)
        .map_err(|e| invalid(format!("the RunSpec's definition does not compile: {e:?}")))?;
    Ok(strategy.entry_threshold)
}

/// What the engine gives for a RunSpec.
pub struct Emitted {
    /// The first line of `entry_lit.ndjson`.
    pub header: Value,
    /// Per observed market day of the period: the date, the instruments in the population
    /// that day, and the lit ones (ascending ids).
    pub days: Vec<(String, u64, Vec<String>)>,
    /// `trades/v1` rows, by instrument then buy date.
    pub trades: Vec<Value>,
    /// Instruments the trace refused (usually: in the universe on no day), with the code.
    pub skipped: Vec<(String, String)>,
}

/// Follows the RunSpec's `instruments` path over `only` (every instrument of the view when
/// `None`), no costs, no cash, no slots.
pub fn emit(view: &mut View, spec: &Value, only: Option<&[String]>) -> Result<Emitted, QqlError> {
    let d = definition(spec)?;
    let threshold = threshold_value(spec)?;
    let settings = &spec["settings"];
    let (from, to) = (
        settings["from"].as_str().unwrap_or_default().to_owned(),
        settings["to"].as_str().unwrap_or_default().to_owned(),
    );
    let name = spec["strategy"]["id"].as_str().unwrap_or("x").to_owned();
    let query = json!({
        "kind": "instruments",
        "strategy": {"id": name, "version": spec["strategy"]["version"]},
        "parameters": settings["parameters"],
        "period": {"from": from, "to": to},
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
        "top": 100,
    });
    let resolve = |_: &Value| -> Result<Resolved, QqlError> {
        Ok(Resolved {
            source: json!({"script": lift(&d)}),
            definition: d.clone(),
        })
    };
    let instruments = compile(&query, &resolve)?;
    // Every instrument followed in one pass: the lanes share no cash, so an instrument's days
    // and trades are those of a trace of it alone (which would evaluate the cross-sectional
    // nodes over every instrument again, once for each of them).
    let followed = follow_all(view, &instruments)?;
    let wanted: Option<BTreeSet<&str>> = only.map(|o| o.iter().map(String::as_str).collect());
    let keep = |id: &str| wanted.as_ref().is_none_or(|w| w.contains(id));
    let mut skipped = Vec::new();
    if let Some(only) = only {
        let known: BTreeSet<&str> = followed.ids.iter().map(String::as_str).collect();
        for id in only {
            if !known.contains(id.as_str()) {
                skipped.push((id.clone(), "QQL_UNKNOWN_CODE".to_owned()));
            }
        }
        skipped.sort();
        skipped.dedup();
    }
    let kept: Vec<bool> = followed.ids.iter().map(|id| keep(id)).collect();
    let days: Vec<(String, u64, Vec<String>)> = followed
        .days
        .into_iter()
        .filter(|(date, _, _)| date.as_str() >= from.as_str() && date.as_str() <= to.as_str())
        .map(|(date, qualified, lit)| {
            // The population is of the instruments asked for, when a subset is.
            let count = qualified.iter().filter(|&&i| kept[i as usize]).count() as u64;
            let lit: Vec<String> = lit
                .into_iter()
                .filter(|&i| kept[i as usize])
                .map(|i| followed.ids[i as usize].clone())
                .collect();
            (date, count, lit)
        })
        .collect();
    let trades: Vec<Value> = followed
        .trades
        .iter()
        .filter(|t| keep(&t.instrument_id))
        .map(|t| {
            let sells: Vec<Value> = t
                .sells
                .iter()
                .map(|(date, all)| json!({"date": date, "all": all}))
                .collect();
            json!({
                "instrument_id": t.instrument_id, "buy_date": t.buy_date,
                "sells": sells, "open": t.open,
            })
        })
        .collect();
    let header = json!({
        "format": "entry_lit/v1",
        "strategy": spec["strategy"],
        "parameters": settings["parameters"],
        "from": from, "to": to,
        "threshold": threshold,
        "build_id": spec["build_id"],
        "view": view.number(),
    });
    Ok(Emitted {
        header,
        days,
        trades,
        skipped,
    })
}

pub const ENTRY_LIT: &str = "entry_lit.ndjson";
pub const TRADES: &str = "trades.ndjson";

impl Emitted {
    /// Writes `entry_lit.ndjson` and `trades.ndjson` into `dir` (created; nothing existing is
    /// overwritten).
    pub fn write(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let create = |name: &str| {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(name))
                .map(BufWriter::new)
        };
        let mut out = create(ENTRY_LIT)?;
        writeln!(out, "{}", self.header)?;
        for (date, universe, lit) in &self.days {
            writeln!(
                out,
                "{}",
                json!({"date": date, "universe": universe, "lit": lit})
            )?;
        }
        out.flush()?;
        let mut out = create(TRADES)?;
        for trade in &self.trades {
            writeln!(out, "{trade}")?;
        }
        out.flush()
    }
}

/// The (date, instrument) pairs of an `entry_lit.ndjson` and the trades of a `trades.ndjson`
/// in `dir`.
type Lit = BTreeSet<(String, String)>;

fn read(dir: &Path) -> io::Result<(Lit, Vec<Value>)> {
    let parse = |line: &str| serde_json::from_str::<Value>(line).map_err(io::Error::other);
    let mut lit = BTreeSet::new();
    let text = fs::read_to_string(dir.join(ENTRY_LIT))?;
    for line in text.lines().skip(1) {
        let row = parse(line)?;
        let date = row["date"].as_str().unwrap_or_default().to_owned();
        for id in row["lit"].as_array().into_iter().flatten() {
            lit.insert((date.clone(), id.as_str().unwrap_or_default().to_owned()));
        }
    }
    let mut trades = Vec::new();
    for line in fs::read_to_string(dir.join(TRADES))?.lines() {
        trades.push(parse(line)?);
    }
    Ok((lit, trades))
}

/// Compares two outputs (`a`: the checker's, `b`: the engine's) and returns the counts and
/// the first `limit` differences of each kind. Dates and instruments are compared exactly; no
/// number is compared.
pub fn diff(a: &Path, b: &Path, limit: usize) -> io::Result<Value> {
    let (lit_a, trades_a) = read(a)?;
    let (lit_b, trades_b) = read(b)?;
    let rows = |set: Vec<&(String, String)>| -> Vec<Value> {
        set.into_iter()
            .take(limit)
            .map(|(date, id)| json!({"date": date, "instrument_id": id}))
            .collect()
    };
    let only_a: Vec<_> = lit_a.difference(&lit_b).collect();
    let only_b: Vec<_> = lit_b.difference(&lit_a).collect();
    let key = |t: &Value| (t["instrument_id"].to_string(), t["buy_date"].to_string());
    let by_key = |trades: &[Value]| -> BTreeMap<(String, String), Value> {
        trades.iter().map(|t| (key(t), t.clone())).collect()
    };
    let (map_a, map_b) = (by_key(&trades_a), by_key(&trades_b));
    let first = |keys: Vec<&(String, String)>, map: &BTreeMap<(String, String), Value>| {
        keys.into_iter()
            .take(limit)
            .map(|k| map[k].clone())
            .collect::<Vec<_>>()
    };
    let trades_only_a: Vec<_> = map_a.keys().filter(|k| !map_b.contains_key(*k)).collect();
    let trades_only_b: Vec<_> = map_b.keys().filter(|k| !map_a.contains_key(*k)).collect();
    // The same key with different sells or open.
    let changed: Vec<_> = map_a
        .iter()
        .filter(|(k, t)| map_b.get(*k).is_some_and(|u| u != *t))
        .map(|(k, t)| json!({"checker": t, "engine": map_b[k]}))
        .collect();
    Ok(json!({
        "format": "cross_check_diff/v1",
        "entry_lit": {
            "checker": lit_a.len(), "engine": lit_b.len(),
            "only_checker": only_a.len(), "only_engine": only_b.len(),
            "first_only_checker": rows(only_a), "first_only_engine": rows(only_b),
        },
        "trades": {
            "checker": trades_a.len(), "engine": trades_b.len(),
            "only_checker": trades_only_a.len(), "only_engine": trades_only_b.len(),
            "different": changed.len(),
            "first_only_checker": first(trades_only_a, &map_a),
            "first_only_engine": first(trades_only_b, &map_b),
            "first_different": changed.into_iter().take(limit).collect::<Vec<_>>(),
        },
    }))
}
