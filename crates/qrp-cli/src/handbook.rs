//! `quantsdig handbook-data`: what the handbook (docs/handbook/) takes from the code instead of
//! copying it by hand: the DSL's functions, input fields, keywords, operators and reasons (the
//! editor's Help), the lines of a Strategy script (the tables beside its reader),
//! the ledger of approximations and conventions (`GET /api/rules`), and the worked QQL
//! queries (`qql_examples`). One JSON object on stdout; no Service, no data root.
//!
//! The handbook's build reads it, so a function or a rule added to the code is in the
//! handbook with the next build, and a name the text uses that the code does not have is
//! found by that build's check.

use std::io::Write;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::{explore, rules};

/// The shape of the object changes only with this number.
pub const SCHEMA: u32 = 2;

/// The object `quantsdig handbook-data` prints. Same bytes for the same build.
pub fn data() -> Result<Value> {
    let rules = rules::rules()
        .as_ref()
        .map_err(|reason| Error::Op(format!("rules: {reason}")))?;
    Ok(json!({
        "schema": SCHEMA,
        "help": qrp_feature::help(),
        "script": crate::features::script_help(),
        "rules": {"title": rules.title, "intro": rules.intro, "rows": rules.rows},
        "qql_examples": explore::qql_examples(None),
    }))
}

pub fn run(out: &mut dyn Write) -> Result<()> {
    let value = data()?;
    let text = serde_json::to_string_pretty(&value)
        .map_err(|error| Error::Op(format!("handbook-data: {error}")))?;
    writeln!(out, "{text}").map_err(|error| Error::Io("stdout".into(), error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_is_the_same_each_time_and_has_what_the_handbook_takes() {
        let first = data().unwrap();
        assert_eq!(first, data().unwrap());
        assert_eq!(first["schema"], SCHEMA);
        let functions = first["help"]["functions"].as_array().unwrap();
        assert!(functions.len() >= 51, "{}", functions.len());
        for function in functions {
            assert!(
                !function["summary"].as_str().unwrap().is_empty(),
                "{function}"
            );
            assert!(
                !function["example"].as_str().unwrap().is_empty(),
                "{function}"
            );
        }
        let rows = first["rules"]["rows"].as_array().unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"K1") && ids.contains(&"R1"), "{ids:?}");
        assert!(
            !first["qql_examples"]["examples"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}
