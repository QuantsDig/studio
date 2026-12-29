//! `auto` of an `fx_trial_vary` (docs/spec/qql.md §2.11c): the query written with nothing to
//! vary. The numbers the rules write are the names, each with a range around its value, and
//! the search is the points of a `sample`, the stages of a `narrow` and a `hold`.
//!
//! [`expand`] writes the query out: what it gives is an `fx_trial_vary` as one written by
//! hand, and what was decided for the asker (the names, their ranges, what was left out).
//! Nothing here reads a bar.

use serde_json::{Map, Value, json};

use crate::QqlError;
use crate::fx_trial_vary::MAX_AXES;

/// The keys that say what to vary and how: decided here, so not written beside `auto`.
const DECIDED: [&str; 5] = ["vary", "sample", "refine", "chance", "roll"];

/// The fields of a bar that are a time of the clock or the calendar: a number compared with
/// one is not a size to search (a range around 9 o'clock is not half to twice 9).
const CLOCK: [&str; 7] = [
    "hour",
    "minute",
    "weekday",
    "month",
    "day",
    "week_index",
    "month_index",
];

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// A number written in the rules: its text, and where.
struct Spot {
    text: String,
    /// The place for a reader (`let fast`, `long.entry`).
    place: String,
    /// The `let` it is in, or the rule's key (`stop_loss`).
    key: String,
    /// Why it is not varied, when it is not.
    left: Option<&'static str>,
}

const LEFT_SHAPE: &str = "0 と 1 は式の形の一部として扱います";
const LEFT_CLOCK: &str = "時刻・曜日・暦と比べる数は、自動では振りません";
const LEFT_PREV: &str = "`prev(名前, k)` の何本前かは、数字のまま書きます";
const LEFT_MANY: &str = "一度に振る名前は6つまでです（auto の names で選べます）";
const LEFT_NOT_NAMED: &str = "auto の names に書かれていません";

/// The numbers of a DSL text, each with why it stays as written when it does: it is compared
/// with a time of the clock, or it is how many bars back a `prev(name, k)` reads (a digit
/// of the language, not a size). A number in a string, in a name (`h1`, `ema20`) or with an
/// exponent is not read.
fn numbers(text: &str) -> Vec<(usize, usize, Option<&'static str>)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            i += 1;
        } else if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
        } else if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            let token = &text[start..i];
            let plain = token.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && token.bytes().filter(|b| *b == b'.').count() <= 1
                && !token.ends_with('.');
            if plain {
                let stays = if beside_clock(text, start, i) {
                    Some(LEFT_CLOCK)
                } else if bars_back(text, start) {
                    Some(LEFT_PREV)
                } else {
                    None
                };
                out.push((start, i, stays));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Whether the number at `start` is the `k` of a `prev(name, k)`.
fn bars_back(text: &str, start: usize) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let Some(before) = text[..start].trim_end().strip_suffix(',') else {
        return false;
    };
    let before = before.trim_end().trim_end_matches(word).trim_end();
    before
        .strip_suffix('(')
        .map(str::trim_end)
        .and_then(|before| before.strip_suffix("prev"))
        .is_some_and(|before| !before.chars().next_back().is_some_and(word))
}

/// Whether the number at `start..end` is compared with a field of [`CLOCK`], on either side.
fn beside_clock(text: &str, start: usize, end: usize) -> bool {
    let compares = |c: char| matches!(c, '=' | '!' | '<' | '>');
    let before = text[..start].trim_end();
    let name_before = before
        .trim_end_matches(compares)
        .trim_end()
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()
        .unwrap_or_default();
    let after = text[end..].trim_start();
    let name_after = after
        .trim_start_matches(compares)
        .trim_start()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .next()
        .unwrap_or_default()
        .rsplit('.')
        .next()
        .unwrap_or_default();
    (before.ends_with(compares) && CLOCK.contains(&name_before))
        || (after.starts_with(compares) && CLOCK.contains(&name_after))
}

/// Every number of the rules, in written order: of the `let` texts, then of each side's
/// rules.
fn spots(query: &Map<String, Value>) -> Vec<Spot> {
    let mut out = Vec::new();
    let mut read = |value: &Value, place: String, key: &str| match value {
        Value::String(text) => {
            for (start, end, stays) in numbers(text) {
                let number = &text[start..end];
                // A rule's key names a number that is the whole of the rule, not one inside
                // an expression written there.
                let key = if number == text.trim() || place.starts_with("let ") {
                    key
                } else {
                    "entry"
                };
                let shape = number.parse::<f64>().is_ok_and(|v| v == 0.0 || v == 1.0);
                out.push(Spot {
                    text: number.to_owned(),
                    place: place.clone(),
                    key: key.to_owned(),
                    left: if stays.is_some() {
                        stays
                    } else if shape {
                        Some(LEFT_SHAPE)
                    } else {
                        None
                    },
                });
            }
        }
        Value::Number(number) if number.as_f64().is_some_and(|v| v > 0.0) => out.push(Spot {
            text: number.to_string(),
            place,
            key: key.to_owned(),
            left: None,
        }),
        _ => {}
    };
    if let Some(lets) = query.get("let").and_then(Value::as_object) {
        for (name, text) in lets {
            read(text, format!("let {name}"), name);
        }
    }
    for side in ["long", "short"] {
        let Some(rules) = query.get(side).and_then(Value::as_object) else {
            continue;
        };
        for key in ["entry", "exit", "stop_loss", "take_profit", "max_bars"] {
            if let Some(value) = rules.get(key) {
                read(value, format!("{side}.{key}"), key);
            }
        }
    }
    out
}

/// A number as few digits as say it (the ends of a range are not the value's own digits).
fn rounded(value: f64) -> f64 {
    format!("{value:.3e}").parse().unwrap_or(value)
}

/// `text` with the numbers of `named` (text → name) written over by their names.
fn put(text: &str, named: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end, stays) in numbers(text) {
        if stays.is_some() {
            continue;
        }
        if let Some((_, name)) = named.iter().find(|(of, _)| *of == text[start..end]) {
            out.push_str(&text[last..start]);
            out.push_str(name);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The query with `auto` written out, and what was decided: `None` for a query without
/// `auto`.
pub fn expand(query: &Value) -> Result<Option<(Value, Value)>, QqlError> {
    let Some(object) = query.as_object() else {
        return Ok(None);
    };
    let written = match object.get("auto") {
        None | Some(Value::Null) => return Ok(None),
        Some(written) => written,
    };
    let shape = || {
        invalid(format!(
            "auto は {{\"names\": [名前, …], \"parameters\": [{{\"name\", \"value\", \"from\"?, \"to\"?}}, …], \"runs\": 2以上の整数, \"seed\": 整数, \"hold\": true か false}} です（どれも省ける。parameters を書くと振る名前はそれだけで、省くと規則の数を拾う。names を省くと書いた順に{MAX_AXES}つまで、runs は名前の数 × 40〔80〜250〕、seed は 1、hold は true = 期間の後ろ3割で確かめる）"
        ))
    };
    let auto = written.as_object().ok_or_else(shape)?;
    if auto
        .keys()
        .any(|key| !["names", "runs", "seed", "hold", "parameters"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    if let Some(key) = DECIDED
        .iter()
        .find(|key| object.get(**key).is_some_and(|v| !v.is_null()))
    {
        return Err(invalid(format!(
            "auto と {key} は一緒に書けません（auto は、振る名前・範囲・点の置き方を決めます。自分で決めるなら auto を書かずに vary と sample を書きます）"
        )));
    }
    let asked: Option<Vec<&str>> = match auto.get("names") {
        None | Some(Value::Null) => None,
        Some(names) => Some(
            names
                .as_array()
                .filter(|names| !names.is_empty() && names.len() <= MAX_AXES)
                .and_then(|names| names.iter().map(Value::as_str).collect())
                .ok_or_else(shape)?,
        ),
    };
    let hold = match auto.get("hold") {
        None => true,
        Some(Value::Bool(hold)) => *hold,
        Some(_) => return Err(shape()),
    };
    let seed = match auto.get("seed") {
        None => 1,
        Some(seed) => seed.as_u64().ok_or_else(shape)?,
    };

    if let Some(given) = auto.get("parameters").filter(|given| !given.is_null()) {
        return declared(
            object,
            given,
            asked.as_deref(),
            &Asked { auto, seed, hold },
            &shape,
        );
    }

    // The numbers, each once (the same text in two places moves together), named by where
    // they are written.
    let spots = spots(object);
    let mut taken: Vec<String> = crate::fx_trial_vary::words(object);
    struct Found {
        text: String,
        name: String,
        places: Vec<String>,
        left: Option<&'static str>,
    }
    let mut found: Vec<Found> = Vec::new();
    let mut plain = 0;
    for spot in &spots {
        if let Some(at) = found
            .iter_mut()
            .find(|f| f.text == spot.text && f.left.is_some() == spot.left.is_some())
        {
            if !at.places.contains(&spot.place) {
                at.places.push(spot.place.clone());
            }
            continue;
        }
        let name = if spot.left.is_some() {
            String::new()
        } else {
            let keys: Vec<&str> = spots
                .iter()
                .filter(|s| s.text == spot.text && s.left.is_none())
                .map(|s| s.key.as_str())
                .collect();
            let one = keys.iter().all(|key| *key == keys[0]).then_some(keys[0]);
            let base = match one {
                Some(key) if ["entry", "exit"].contains(&key) => None,
                Some(key) if ["stop_loss", "take_profit", "max_bars"].contains(&key) => {
                    Some(key.to_owned())
                }
                Some(key) => Some(format!("{key}_n")),
                None => None,
            };
            let mut name = base.unwrap_or_else(|| {
                plain += 1;
                format!("n{plain}")
            });
            let mut more = 1;
            let first = name.clone();
            while taken.contains(&name) {
                more += 1;
                name = format!("{first}{more}");
            }
            taken.push(name.clone());
            name
        };
        found.push(Found {
            text: spot.text.clone(),
            name,
            places: vec![spot.place.clone()],
            left: spot.left,
        });
    }
    if let Some(asked) = &asked {
        if let Some(unknown) = asked
            .iter()
            .find(|name| !found.iter().any(|f| f.left.is_none() && f.name == **name))
        {
            return Err(invalid(format!(
                "auto の names の {unknown} は、規則の数の名前にありません。ある名前: {}",
                found
                    .iter()
                    .filter(|f| f.left.is_none())
                    .map(|f| format!("{}（{} = {}）", f.name, f.places.join("・"), f.text))
                    .collect::<Vec<_>>()
                    .join("、")
            )));
        }
        for f in found.iter_mut().filter(|f| f.left.is_none()) {
            if !asked.contains(&f.name.as_str()) {
                f.left = Some(LEFT_NOT_NAMED);
            }
        }
    } else {
        for f in found.iter_mut().filter(|f| f.left.is_none()).skip(MAX_AXES) {
            f.left = Some(LEFT_MANY);
        }
    }
    let varied: Vec<&Found> = found.iter().filter(|f| f.left.is_none()).collect();
    if varied.is_empty() {
        return Err(invalid(
            "auto: 規則に振る数がありません（0・1 と、時刻・曜日と比べる数のほかに、数が書かれていません）",
        ));
    }

    let left_out: Vec<Value> = found
        .iter()
        .filter_map(|f| {
            Some(json!([
                (!f.name.is_empty()).then_some(&f.name),
                f.text.parse::<f64>().ok(),
                f.places,
                f.left?
            ]))
        })
        .collect();
    let named: Vec<(String, String)> = varied
        .iter()
        .map(|f| (f.text.clone(), f.name.clone()))
        .collect();
    let mut out = object.clone();
    out.remove("auto");
    if let Some(Value::Object(lets)) = out.get_mut("let") {
        for text in lets.values_mut() {
            if let Value::String(text) = text {
                *text = put(text, &named);
            }
        }
    }
    for side in ["long", "short"] {
        let Some(Value::Object(rules)) = out.get_mut(side) else {
            continue;
        };
        for key in ["entry", "exit", "stop_loss", "take_profit", "max_bars"] {
            match rules.get_mut(key) {
                Some(Value::String(text)) => *text = put(text, &named),
                Some(value @ Value::Number(_)) => {
                    let text = value.to_string();
                    if let Some((_, name)) = named.iter().find(|(of, _)| *of == text) {
                        *value = json!(name);
                    }
                }
                _ => {}
            }
        }
    }
    let varied = varied
        .iter()
        .map(|f| Varied {
            name: f.name.clone(),
            text: f.text.clone(),
            range: None,
            places: json!(f.places),
        })
        .collect();
    written_out(
        object,
        out,
        varied,
        left_out,
        "rules",
        &Asked { auto, seed, hold },
        &shape,
    )
}

/// A name to vary: the value written, the range declared for it (else half to twice the
/// value), and where it is written.
struct Varied {
    name: String,
    text: String,
    range: Option<(f64, f64)>,
    places: Value,
}

/// What `auto` was written with.
struct Asked<'a> {
    auto: &'a Map<String, Value>,
    seed: u64,
    hold: bool,
}

/// `auto` with `parameters`: the names are those given (the rules read them already), each
/// with its value and, when declared, its range. Those not varied are written over by their
/// values.
fn declared(
    object: &Map<String, Value>,
    given: &Value,
    asked_names: Option<&[&str]>,
    asked: &Asked<'_>,
    shape: &dyn Fn() -> QqlError,
) -> Result<Option<(Value, Value)>, QqlError> {
    let wrong = || {
        invalid(
            "auto の parameters は [{\"name\": 名前, \"value\": 数, \"from\": 数, \"to\": from より大きい数}, …] です（from と to は省ける。規則の式は、その名前をそのまま読みます）",
        )
    };
    let rows = given
        .as_array()
        .filter(|rows| !rows.is_empty())
        .ok_or_else(wrong)?;
    let mut all: Vec<(Varied, Option<&'static str>)> = Vec::new();
    for row in rows {
        let row = row.as_object().ok_or_else(wrong)?;
        if row
            .keys()
            .any(|key| !["name", "value", "from", "to"].contains(&key.as_str()))
        {
            return Err(wrong());
        }
        let name = row.get("name").and_then(Value::as_str).ok_or_else(wrong)?;
        let value = row
            .get("value")
            .filter(|value| value.as_f64().is_some_and(f64::is_finite))
            .ok_or_else(wrong)?;
        let range = match (row.get("from"), row.get("to")) {
            (None, None) => None,
            (Some(from), Some(to)) => Some(
                from.as_f64()
                    .zip(to.as_f64())
                    .filter(|(from, to)| from.is_finite() && to.is_finite() && from < to)
                    .ok_or_else(wrong)?,
            ),
            _ => return Err(wrong()),
        };
        if all.iter().any(|(other, _)| other.name == name) {
            return Err(wrong());
        }
        all.push((
            Varied {
                name: name.to_owned(),
                text: value.to_string(),
                range,
                places: json!(["parameter"]),
            },
            None,
        ));
    }
    match asked_names {
        Some(names) => {
            if let Some(unknown) = names
                .iter()
                .find(|name| !all.iter().any(|(v, _)| v.name == **name))
            {
                return Err(invalid(format!(
                    "auto の names の {unknown} は、parameter の名前にありません。ある名前: {}",
                    all.iter()
                        .map(|(v, _)| format!("{}（= {}）", v.name, v.text))
                        .collect::<Vec<_>>()
                        .join("、")
                )));
            }
            for (v, left) in &mut all {
                if !names.contains(&v.name.as_str()) {
                    *left = Some(LEFT_NOT_NAMED);
                }
            }
        }
        None => {
            for (_, left) in all.iter_mut().skip(MAX_AXES) {
                *left = Some(LEFT_MANY);
            }
        }
    }
    // The names not varied are their values in the rules.
    let fixed: std::collections::BTreeMap<String, String> = all
        .iter()
        .filter(|(_, left)| left.is_some())
        .map(|(v, _)| (v.name.clone(), v.text.clone()))
        .collect();
    let mut out = object.clone();
    out.remove("auto");
    for key in ["let", "long", "short"] {
        if let Some(rules) = out.get_mut(key) {
            crate::fx_trial_vary::put(rules, &fixed);
        }
    }
    let left_out: Vec<Value> = all
        .iter()
        .filter_map(|(v, left)| {
            Some(json!([
                v.name,
                v.text.parse::<f64>().ok(),
                v.places,
                (*left)?
            ]))
        })
        .collect();
    let varied = all
        .into_iter()
        .filter(|(_, left)| left.is_none())
        .map(|(v, _)| v)
        .collect();
    written_out(object, out, varied, left_out, "parameters", asked, shape)
}

/// The query with the names in its rules (`out`) and the search written out, and what was
/// decided. `from` says where the names are from: the numbers of the `rules`, or the
/// `parameters` given.
fn written_out(
    object: &Map<String, Value>,
    mut out: Map<String, Value>,
    varied: Vec<Varied>,
    left_out: Vec<Value>,
    from: &str,
    asked: &Asked<'_>,
    shape: &dyn Fn() -> QqlError,
) -> Result<Option<(Value, Value)>, QqlError> {
    let (auto, seed, hold) = (asked.auto, asked.seed, asked.hold);
    // Half to twice the value, spread by ratio, unless a range is declared; a whole number
    // stays whole, 2 at the least.
    let mut vary = Vec::new();
    let mut candidates = Vec::new();
    for f in &varied {
        let value: f64 = f.text.parse().map_err(|_| shape())?;
        let whole = !f.text.contains(['.', 'e', 'E']);
        let (from, to) = match f.range {
            Some(range) => range,
            None if whole => {
                let from = (value / 2.0).floor().max(2.0);
                (from, (value * 2.0).max(from + 2.0))
            }
            None if value > 0.0 => (rounded(value / 2.0), rounded(value * 2.0)),
            None => {
                return Err(invalid(format!(
                    "auto: {} の値 {} は 0 以下なので、範囲を決められません（`@range` か parameters の from・to で範囲を書きます）",
                    f.name, f.text
                )));
            }
        };
        let mut axis = json!({"name": f.name, "from": from, "to": to});
        if from > 0.0 {
            axis["scale"] = json!("log");
        }
        if whole {
            axis["whole"] = json!(true);
        }
        vary.push(axis);
        candidates.push(json!([f.name, value, from, to, whole, f.places]));
    }
    let runs = match auto.get("runs") {
        None => (varied.len() * 40).clamp(80, 250) as u64,
        Some(runs) => runs.as_u64().filter(|runs| *runs >= 2).ok_or_else(shape)?,
    };
    out.insert("vary".into(), Value::Array(vary));
    out.insert("sample".into(), json!({"runs": runs, "seed": seed}));
    // The figure that holds both how often and how much, unless one is written.
    out.entry("daily").or_insert(json!(true));
    let by = if out["daily"] == json!(true) {
        "day_ratio"
    } else {
        "mean_return"
    };
    for key in ["narrow", "effects"] {
        let spec = out.entry(key).or_insert_with(|| json!({}));
        if let Value::Object(spec) = spec {
            spec.entry("by").or_insert(json!(by));
        }
    }
    // The last three tenths of the period are kept to try the places found, once.
    let mut hold_from = Value::Null;
    if hold && out.get("hold").is_none_or(Value::is_null) {
        let instant = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .and_then(crate::fx::instant)
        };
        if let (Some(from), Some(to)) = (instant("from"), instant("to"))
            && to > from
        {
            let at = crate::fx::jst_text(from + (to - from) / 10 * 7);
            let day = at.split('T').next().unwrap_or_default().to_owned();
            // A day inside the period (a period of a few days has none to keep).
            if crate::fx::instant(&day).is_some_and(|split| split > from && split < to) {
                out.insert("hold".into(), json!({"from": day}));
                hold_from = json!(day);
            }
        }
    } else if let Some(written) = out.get("hold").filter(|hold| !hold.is_null()) {
        hold_from = written["from"].clone();
    }
    let decided = json!({
        "names": {
            "columns": ["name", "value", "from", "to", "whole", "places"],
            "rows": candidates,
        },
        "left_out": {
            "columns": ["name", "value", "places", "why"],
            "rows": left_out,
        },
        "names_from": from,
        "runs": runs,
        "seed": seed,
        "by": by,
        "hold_from": hold_from,
    });
    Ok(Some((Value::Object(out), decided)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(change: &dyn Fn(&mut Value)) -> Value {
        let mut query = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
            "from": "2024-01-01", "to": "2024-11-01", "slippage_bps": 0,
            "let": {
                "fast": "ema(m.close, 12, start=first)",
                "slow": "ema(h4.close, 48, start=first)",
                "push": "rolling_zscore(m.close, 20) > 1.5 & m.hour >= 9",
            },
            "long": {"entry": "fast > slow & push & lag(m.close, 1) > 0 & m.close > 150.25",
                "stop_loss": 0.004, "max_bars": 24},
            "short": {"entry": "fast < slow & 16 > m.hour", "stop_loss": 0.004,
                "take_profit": "(m.high - m.low) / m.close * 2.5"},
            "auto": {},
        });
        change(&mut query);
        query
    }

    /// The numbers of the rules are the names, each once with a range of half to twice its
    /// value; 0, 1, the hours and the numbers of names (`h4`) are left as written.
    #[test]
    fn the_numbers_of_the_rules_are_the_names_with_ranges_around_them() {
        let (query, decided) = expand(&asked(&|_| {})).unwrap().unwrap();
        let names: Vec<(String, f64, f64, f64, bool)> = decided["names"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row[0].as_str().unwrap().to_owned(),
                    row[1].as_f64().unwrap(),
                    row[2].as_f64().unwrap(),
                    row[3].as_f64().unwrap(),
                    row[4].as_bool().unwrap(),
                )
            })
            .collect();
        // The first six in written order (the `let` in the order of their names, then the
        // sides); 0.004 is one name in its two places.
        assert_eq!(
            names,
            vec![
                ("fast_n".to_owned(), 12.0, 6.0, 24.0, true),
                ("push_n".to_owned(), 20.0, 10.0, 40.0, true),
                ("push_n2".to_owned(), 1.5, 0.75, 3.0, false),
                ("slow_n".to_owned(), 48.0, 24.0, 96.0, true),
                ("n1".to_owned(), 150.25, 75.12, 300.5, false),
                ("stop_loss".to_owned(), 0.004, 0.002, 0.008, false),
            ]
        );
        assert_eq!(query["let"]["fast"], "ema(m.close, fast_n, start=first)");
        assert_eq!(query["let"]["slow"], "ema(h4.close, slow_n, start=first)");
        assert_eq!(
            query["let"]["push"],
            "rolling_zscore(m.close, push_n) > push_n2 & m.hour >= 9"
        );
        assert_eq!(
            query["long"]["entry"],
            "fast > slow & push & lag(m.close, 1) > 0 & m.close > n1"
        );
        assert_eq!(query["long"]["stop_loss"], "stop_loss");
        assert_eq!(query["short"]["stop_loss"], "stop_loss");
        assert_eq!(
            query["short"]["take_profit"],
            "(m.high - m.low) / m.close * 2.5"
        );
        assert_eq!(query["short"]["entry"], "fast < slow & 16 > m.hour");
        // What was left, with why.
        let left: Vec<(Value, f64, &str)> = decided["left_out"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row[0].clone(),
                    row[1].as_f64().unwrap(),
                    row[3].as_str().unwrap(),
                )
            })
            .collect();
        assert!(left.contains(&(Value::Null, 9.0, LEFT_CLOCK)));
        assert!(left.contains(&(Value::Null, 16.0, LEFT_CLOCK)));
        assert!(left.contains(&(Value::Null, 1.0, LEFT_SHAPE)));
        assert!(left.contains(&(Value::Null, 0.0, LEFT_SHAPE)));
        assert!(left.contains(&(json!("max_bars"), 24.0, LEFT_MANY)));
        assert!(left.contains(&(json!("n2"), 2.5, LEFT_MANY)));
        // The search: points, stages and the last three tenths held, by the days' ratio.
        assert!(query.get("auto").is_none());
        assert_eq!(query["sample"], json!({"runs": 240, "seed": 1}));
        assert_eq!(query["narrow"], json!({"by": "day_ratio"}));
        assert_eq!(query["effects"], json!({"by": "day_ratio"}));
        assert_eq!(query["daily"], true);
        assert_eq!(query["hold"], json!({"from": "2024-08-01"}));
        assert_eq!(decided["hold_from"], "2024-08-01");
        // The written-out query is one the sweep takes.
        crate::fx_trial_vary::compile(&query).unwrap();
        let vary = crate::fx_trial_vary::compile(&asked(&|_| {})).unwrap();
        assert!(vary.canonical.get("auto").is_none());
        assert_eq!(vary.canonical["sample"]["runs"], 240);
    }

    /// With `parameters`, the names are those given and no number of the rules is picked up:
    /// a declared range is the range, and a name not varied is its value in the rules.
    /// How many bars back a `prev(name, k)` reads stays a digit; the other numbers of a
    /// `carry` row are names.
    #[test]
    fn the_bars_back_of_a_carried_row_stay_as_written() {
        let (query, decided) = expand(&asked(&|q| {
            q["let"] = json!({
                "f": "carry 0.25 * m.close + 0.5 * prev.f + 0.25 * prev(f, 2) from m.close",
            });
            q["long"] = json!({"entry": "m.close > f", "max_bars": 2});
            q["short"] = Value::Null;
        }))
        .unwrap()
        .unwrap();
        assert_eq!(
            query["let"]["f"],
            "carry f_n * m.close + f_n2 * prev.f + f_n * prev(f, 2) from m.close"
        );
        crate::fx_trial_vary::compile(&query).unwrap();
        let left: Vec<&str> = decided["left_out"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row[3].as_str())
            .collect();
        assert!(left.contains(&LEFT_PREV), "{decided}");
    }

    #[test]
    fn the_parameters_given_are_the_only_names() {
        let asked = |auto: Value| {
            json!({
                "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
                "from": "2024-01-01", "to": "2024-11-01", "slippage_bps": 0,
                "let": {"mean": "rolling_mean(m.close, n)",
                    "low": "rolling_rank(m.close, 20) * 100 < level"},
                "long": {"entry": "m.close > mean & low", "stop_loss": "stop", "max_bars": "hold"},
                "auto": auto,
            })
        };
        let parameters = json!([
            {"name": "n", "value": 14},
            {"name": "level", "value": 15, "from": 5, "to": 30},
            {"name": "stop", "value": 0.004},
            {"name": "hold", "value": 24},
        ]);
        let (query, decided) = expand(&asked(json!({"parameters": parameters})))
            .unwrap()
            .unwrap();
        assert_eq!(decided["names_from"], "parameters");
        assert_eq!(
            query["vary"],
            json!([
                {"name": "n", "from": 7.0, "to": 28.0, "scale": "log", "whole": true},
                {"name": "level", "from": 5.0, "to": 30.0, "scale": "log", "whole": true},
                {"name": "stop", "from": 0.002, "to": 0.008, "scale": "log"},
                {"name": "hold", "from": 12.0, "to": 48.0, "scale": "log", "whole": true},
            ])
        );
        // The 20 and the 100 of the rules are not names.
        assert_eq!(
            query["let"]["low"],
            "rolling_rank(m.close, 20) * 100 < level"
        );
        assert_eq!(decided["left_out"]["rows"], json!([]));
        crate::fx_trial_vary::compile(&query).unwrap();
        // Only some of them: the others are their values.
        let (query, decided) = expand(&asked(
            json!({"parameters": parameters, "names": ["level", "stop"]}),
        ))
        .unwrap()
        .unwrap();
        assert_eq!(query["let"]["mean"], "rolling_mean(m.close, (14))");
        assert_eq!(query["long"]["max_bars"], 24);
        assert_eq!(query["long"]["stop_loss"], "stop");
        assert_eq!(decided["left_out"]["rows"].as_array().unwrap().len(), 2);
        crate::fx_trial_vary::compile(&query).unwrap();
        for wrong in [
            json!({"parameters": []}),
            json!({"parameters": [{"name": "n", "value": 14, "from": 3}]}),
            json!({"parameters": [{"name": "n", "value": 14, "from": 30, "to": 3}]}),
            json!({"parameters": parameters, "names": ["nothing"]}),
            json!({"parameters": [{"name": "n", "value": -2.5}]}),
        ] {
            assert!(expand(&asked(wrong.clone())).is_err(), "{wrong}");
        }
    }

    /// `names` picks what to vary; the others stay as written.
    #[test]
    fn only_the_names_asked_for_are_varied() {
        let (query, decided) = expand(&asked(&|q| {
            q["auto"] = json!({"names": ["max_bars", "slow_n"], "hold": false, "runs": 30});
        }))
        .unwrap()
        .unwrap();
        assert_eq!(
            query["vary"],
            json!([
                {"name": "slow_n", "from": 24.0, "to": 96.0, "scale": "log", "whole": true},
                {"name": "max_bars", "from": 12.0, "to": 48.0, "scale": "log", "whole": true},
            ])
        );
        assert_eq!(query["long"]["max_bars"], "max_bars");
        assert_eq!(query["let"]["fast"], "ema(m.close, 12, start=first)");
        assert_eq!(query["sample"]["runs"], 30);
        assert!(query.get("hold").is_none());
        assert_eq!(decided["hold_from"], Value::Null);
        let refused = expand(&asked(&|q| q["auto"] = json!({"names": ["nothing"]}))).unwrap_err();
        assert!(refused.message.contains("fast_n"), "{}", refused.message);
        // What `auto` decides is not written beside it.
        let refused = expand(&asked(&|q| q["sample"] = json!({"runs": 10}))).unwrap_err();
        assert!(refused.message.contains("sample"), "{}", refused.message);
        assert!(expand(&asked(&|q| q["auto"] = json!({"points": 3}))).is_err());
        assert!(
            expand(&asked(&|q| {
                q.as_object_mut().unwrap().remove("auto");
            }))
            .unwrap()
            .is_none()
        );
    }
}
