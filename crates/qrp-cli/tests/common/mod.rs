//! Tests write a Strategy role by role (`declarations`, `filter`, `entry`, `exit`, ...) and
//! send it as the screen does, as a script (docs/spec/strategy.md §2.2): [`script_form`]
//! turns every such object of a request into the script form with `lift` (the arguments of
//! `entry` are the Filter's `&` terms, those of `exit` the Exit's `|` terms).

#![allow(dead_code)]

use qrp_strategy::script::lift;
use qrp_strategy::{Definition, Threshold};
use serde_json::{Map, Value, json};

/// The role-by-role Strategy objects inside `value`, as `{script, limits}` objects.
pub fn script_form(value: Value) -> Value {
    match value {
        Value::Object(map) if is_roles(&map) => Value::Object(convert(map)),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, script_form(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(script_form).collect()),
        other => other,
    }
}

fn is_roles(map: &Map<String, Value>) -> bool {
    map.get("declarations").is_some_and(Value::is_string)
        && (map.contains_key("entry") || map.contains_key("exit"))
}

fn convert(mut map: Map<String, Value>) -> Map<String, Value> {
    let text = |map: &mut Map<String, Value>, key: &str| match map.remove(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text),
        _ => None,
    };
    let declarations = text(&mut map, "declarations").unwrap_or_default();
    let filter = text(&mut map, "filter");
    let entry = text(&mut map, "entry").unwrap_or_default();
    let selection = text(&mut map, "selection");
    let exit = text(&mut map, "exit").unwrap_or_default();
    let exit1 = text(&mut map, "exit1");
    let exit_signal = text(&mut map, "exit_signal");
    let exit_threshold = map.remove("exit_threshold").and_then(|v| v.as_f64());
    let exit1_ratio = map.remove("exit1_ratio").and_then(|v| v.as_f64());
    let threshold = match map.remove("entry_threshold") {
        Some(Value::Number(n)) => Some(Threshold::Value(n.as_f64().unwrap())),
        Some(Value::String(name)) => Threshold::parse_reference(&name),
        _ => None,
    };
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        declarations,
        filter,
        entry,
        selection,
        exit,
        exit1,
        exit_signal,
        exit_threshold,
        entry_threshold: threshold
            .unwrap_or(Threshold::Value(qrp_strategy::OMITTED_SIGNAL_THRESHOLD)),
        exit1_ratio,
        exit_more_ratios: Vec::new(),
    };
    map.insert("script".into(), json!(lift(&definition)));
    map
}
