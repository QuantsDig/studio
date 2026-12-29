//! `rate(x, y)` in the rules of an `fx_trial` (docs/spec/qql.md §2.11, docs/spec/dsl.md §3):
//! the price of one `x` in `y`, written without naming the pair, so that one Strategy that
//! names no pair reads the currencies of whichever pair it is run on.
//!
//! It is a way of writing, not a function of the DSL: once the pair traded is known, each
//! `rate(x, y)` is written out as the close it stands for, and the expression is compiled as
//! if that had been written. So it reads other pairs exactly as `eurusd.close` does (the
//! same bars, the same rule of which minutes are read), and nothing new is evaluated.

use serde_json::Value;

use crate::QqlError;

/// The word the rules write a rate with: `rate(x, y)`.
pub const NAME: &str = "rate";

/// A query that names a rate no pair gives.
pub const NO_PAIR: &str = "FX_RATE_NO_PAIR";

fn invalid(message: String) -> QqlError {
    QqlError::new("QQL_INVALID_EXPRESSION", message)
}

/// The currencies of the pairs, lower case.
fn currencies() -> Vec<String> {
    let mut all: Vec<String> = qrp_data::FX_REAL_PAIRS
        .into_iter()
        .flat_map(|pair| pair.split('_'))
        .map(str::to_ascii_lowercase)
        .collect();
    all.sort();
    all.dedup();
    all
}

/// The currency `name` stands for when `pair` (`USD_JPY`) is traded: `base` its left,
/// `quote` its right, or the currency's own name.
fn currency(name: &str, pair: &str) -> Result<String, QqlError> {
    let (base, quote) = pair.split_once('_').unwrap_or((pair, ""));
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "base" => Ok(base.to_ascii_lowercase()),
        "quote" => Ok(quote.to_ascii_lowercase()),
        _ if currencies().contains(&name) => Ok(name),
        _ => Err(invalid(format!(
            "rate(x, y) の x・y は、通貨の名前（{}）か base・quote です（`{name}`）",
            currencies().join("・")
        ))),
    }
}

/// What `rate(x, y)` is written out as when `pair` is traded.
fn written(x: &str, y: &str, pair: &str) -> Result<String, QqlError> {
    let (x, y) = (currency(x, pair)?, currency(y, pair)?);
    if x == y {
        // 1 wherever the bar is known.
        return Ok("(m.close / m.close)".to_owned());
    }
    let name = format!("{x}{y}");
    match qrp_data::fx_pair_of_input(&name) {
        Some(found) if found == pair => Ok("m.close".to_owned()),
        Some(_) => Ok(format!("{name}.close")),
        None => Err(QqlError::new(
            NO_PAIR,
            format!(
                "rate({x}, {y}): {} のペアがありません（{pair} で動かすとき）。逆向きのペアがあるなら 1 / rate({y}, {x}) と書きます",
                name.to_ascii_uppercase()
            ),
        )),
    }
}

/// `text` with every `rate(x, y)` written out for `pair`.
pub fn expand(text: &str, pair: &str) -> Result<String, QqlError> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // The quote a literal (`start="…"`) was opened with, while inside one.
    let mut quoted: Option<char> = None;
    while let Some(at) = rest.find(NAME) {
        let (before, from) = rest.split_at(at);
        let after = &from[NAME.len()..];
        let call = after.trim_start();
        for c in before.chars().filter(|c| matches!(c, '"' | '\'')) {
            quoted = match quoted {
                None => Some(c),
                Some(open) if open == c => None,
                open => open,
            };
        }
        // Inside a literal, part of a longer name (`pirate`, `rate_x`), or a name that is
        // not called: left as written.
        if quoted.is_some()
            || before.chars().next_back().is_some_and(word)
            || !call.starts_with('(')
        {
            out.push_str(before);
            out.push_str(NAME);
            rest = after;
            continue;
        }
        let shape = || {
            invalid(
                "rate は rate(x, y) と書きます（x を1つ買うのに要る y。例: rate(base, jpy)）"
                    .to_owned(),
            )
        };
        let close = call.find(')').ok_or_else(shape)?;
        let (x, y) = call[1..close].split_once(',').ok_or_else(shape)?;
        let (x, y) = (x.trim(), y.trim());
        if x.is_empty() || y.is_empty() || !x.chars().chain(y.chars()).all(word) {
            return Err(shape());
        }
        out.push_str(before);
        out.push_str(&written(x, y, pair)?);
        rest = &call[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Every text under `value` (the `let` of a query, a side's rules) with its rates written out.
fn expand_in(value: &mut Value, pair: &str) -> Result<(), QqlError> {
    match value {
        Value::String(text) if text.contains(NAME) => *text = expand(text, pair)?,
        Value::Array(items) => {
            for item in items {
                expand_in(item, pair)?;
            }
        }
        Value::Object(map) => {
            for (_, item) in map.iter_mut() {
                expand_in(item, pair)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// An `fx_trial` query with the rates of its `let`, `long`, `short` and `trade_stats` written
/// out for its pair; `None` when it writes none (the query is read as it is), or when its
/// asset is not a pair's (the trial's own check refuses it).
pub fn written_out(query: &Value) -> Result<Option<Value>, QqlError> {
    const KEYS: [&str; 4] = ["let", "long", "short", "trade_stats"];
    let Some(pair) = query["asset"].as_str().and_then(|asset| {
        crate::fx::pair_of(asset).or_else(|| crate::fx::reference_pair_of(asset))
    }) else {
        return Ok(None);
    };
    if !KEYS
        .iter()
        .any(|key| query[*key].to_string().contains(NAME))
    {
        return Ok(None);
    }
    let mut out = query.clone();
    for key in KEYS {
        if let Some(part) = out.get_mut(key) {
            expand_in(part, pair)?;
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_is_written_out_as_the_close_it_stands_for() {
        let on = |text: &str, pair: &str| expand(text, pair).unwrap();
        // The pair's own currencies: its own close, and 1 for a currency against itself.
        assert_eq!(on("rate(base, quote)", "EUR_USD"), "m.close");
        assert_eq!(on("rate(quote, jpy)", "USD_JPY"), "(m.close / m.close)");
        // Another pair, read by its name; the pair traded by its own bars.
        assert_eq!(on("rate(base, jpy)", "EUR_USD"), "eurjpy.close");
        assert_eq!(on("rate(quote, jpy)", "EUR_USD"), "usdjpy.close");
        assert_eq!(on("rate(base, jpy)", "USD_JPY"), "m.close");
        assert_eq!(
            on("rate( EUR ,usd) / lag(rate(eur, usd), 24) - 1", "USD_JPY"),
            "eurusd.close / lag(eurusd.close, 24) - 1"
        );
        // What a literal holds is left as written (the DSL says what is wrong with it).
        assert_eq!(
            on(
                "lag(rate(base, jpy), 1, start=\"rate(base, jpy)\") + rate(base, jpy)",
                "USD_JPY"
            ),
            "lag(m.close, 1, start=\"rate(base, jpy)\") + m.close"
        );
        // A name that only holds the letters is left as it is.
        assert_eq!(
            on("pirate + rate_x + rate", "USD_JPY"),
            "pirate + rate_x + rate"
        );
    }

    #[test]
    fn a_rate_no_pair_gives_or_written_wrongly_is_refused() {
        let refused = |text: &str, pair: &str| expand(text, pair).unwrap_err();
        let none = refused("rate(quote, usd)", "USD_JPY");
        assert_eq!(none.code, NO_PAIR);
        assert!(
            none.message.contains("1 / rate(usd, jpy)"),
            "{}",
            none.message
        );
        for text in [
            "rate(base)",
            "rate(base, )",
            "rate(base, m.close)",
            "rate(base, jpy",
        ] {
            assert_eq!(
                refused(text, "USD_JPY").code,
                "QQL_INVALID_EXPRESSION",
                "{text}"
            );
        }
        assert!(
            refused("rate(base, xyz)", "USD_JPY")
                .message
                .contains("xyz")
        );
    }

    #[test]
    fn a_query_without_a_rate_is_left_as_it_is() {
        let plain = serde_json::json!({
            "asset": "gmo.fx.usdjpy.m1",
            "let": {"growth_rate": "m.close / lag(m.close, 1)"},
            "long": {"entry": "growth_rate > 1", "max_bars": 3},
        });
        // `growth_rate` holds the letters, so the texts are looked at, and come out the same.
        assert_eq!(written_out(&plain).unwrap(), Some(plain.clone()));
        let none =
            serde_json::json!({"asset": "gmo.fx.usdjpy.m1", "long": {"entry": "m.close > 1"}});
        assert_eq!(written_out(&none).unwrap(), None);
        let with = serde_json::json!({
            "asset": "gmo.fx.eurusd.m1",
            "let": {"a": "rate(base, jpy)"},
            "long": {"entry": "a > rate(quote, jpy)", "max_bars": 3},
        });
        let out = written_out(&with).unwrap().unwrap();
        assert_eq!(out["let"]["a"], "eurjpy.close");
        assert_eq!(out["long"]["entry"], "a > usdjpy.close");
    }
}
