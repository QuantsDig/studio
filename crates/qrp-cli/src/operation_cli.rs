//! `quantsdig operation status | follow <id,id,…|all> <on|off> [--from <day>] --yes | check
//! <id,id,…|all> | switch <id> [name=value …] --yes`: the operations of the running Service,
//! whether each follows its Strategy's latest version, and the switch to it
//! (docs/spec/operations.md). Maintenance, not an MCP tool.
//!
//! The same work as the operation screen's settings: each command calls the Service's
//! `/api/operations`. Turning follow on or off changes the days not yet recorded only, and
//! needs `--yes`.

use std::io::Write;

use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::explore::service_json;

pub const USAGE: &str = "usage: quantsdig operation status | follow <id,id,...|all> <on|off> [--from <YYYY-MM-DD>] --yes | check <id,id,...|all> | switch <id> [name=value ...] --yes";

pub fn run(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let say = |e: std::io::Error| Error::Io("write".into(), e);
    let call = |method: &str, path: &str, body: Option<Value>| {
        service_json(method, path, body.as_ref()).map_err(Error::Op)
    };
    match args {
        ["status"] => {
            let list = call("GET", "/api/operations", None)?;
            for row in list["operations"].as_array().into_iter().flatten() {
                writeln!(out, "{}", status_line(row)).map_err(say)?;
            }
            Ok(())
        }
        ["follow", ids, mode @ ("on" | "off"), rest @ ..] => {
            let (from, confirmed) = match rest {
                ["--yes"] => (None, true),
                ["--from", day, "--yes"] | ["--yes", "--from", day] => (Some(*day), true),
                _ => (None, false),
            };
            if !confirmed {
                return Err(Error::Op(format!(
                    "`follow` needs --yes (it changes the version of the days not yet recorded). {USAGE}"
                )));
            }
            let follow = *mode == "on";
            for id in &targets(ids, &call)? {
                let mut body = json!({"follow": follow, "human_confirmed": true});
                if let Some(day) = from {
                    body["effective_from"] = json!(day);
                }
                let row = call(
                    "POST",
                    &format!("/api/operations/{id}/settings"),
                    Some(body),
                )?;
                writeln!(out, "{}", status_line(&row)).map_err(say)?;
            }
            Ok(())
        }
        ["check", ids] => {
            for id in targets(ids, &call)? {
                let plan = call(
                    "POST",
                    &format!("/api/operations/{id}/switch/check"),
                    Some(json!({})),
                )?;
                for line in check_lines(&plan) {
                    writeln!(out, "{line}").map_err(say)?;
                }
            }
            Ok(())
        }
        ["switch", id, rest @ ..] => {
            let Some((&"--yes", given)) = rest.split_last() else {
                return Err(Error::Op(format!(
                    "`switch` needs --yes (after `check` has shown what becomes of the parameters). {USAGE}"
                )));
            };
            let mut parameters = serde_json::Map::new();
            for word in given {
                let value = word.split_once('=').and_then(|(name, text)| {
                    let value = match text {
                        "true" => json!(true),
                        "false" => json!(false),
                        _ => match text.parse::<i64>() {
                            Ok(i) => json!(i),
                            Err(_) => json!(text.parse::<f64>().ok()?),
                        },
                    };
                    Some((name.trim_start_matches('$').to_owned(), value))
                });
                let Some((name, value)) = value else {
                    return Err(Error::Op(format!(
                        "`{word}` is not name=value (a number, true or false). {USAGE}"
                    )));
                };
                parameters.insert(name, value);
            }
            let row = call(
                "POST",
                &format!("/api/operations/{id}/switch"),
                Some(json!({"parameters": parameters, "human_confirmed": true})),
            )?;
            writeln!(out, "{}", status_line(&row)).map_err(say)
        }
        _ => Err(Error::Op(USAGE.into())),
    }
}

/// A call of the Service's API: the method, the path and the body.
type Call<'a> = dyn Fn(&str, &str, Option<Value>) -> Result<Value> + 'a;

/// The operations `ids` names: the ids between commas, or every operation not stopped.
fn targets(ids: &str, call: &Call<'_>) -> Result<Vec<String>> {
    if ids != "all" {
        return Ok(ids.split(',').map(str::to_owned).collect());
    }
    Ok(call("GET", "/api/operations", None)?["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["state"] != "STOPPED")
        .filter_map(|row| row["operation_id"].as_str().map(str::to_owned))
        .collect())
}

/// What a switch to the latest version would do, as lines: the versions, whether it runs,
/// and each parameter value carried, dropped or given a default.
fn check_lines(plan: &Value) -> Vec<String> {
    let id = plan["operation_id"].as_str().unwrap_or("?");
    if plan["newer"] != true {
        return vec![format!(
            "{id}  v{}  新しい保存はありません",
            plan["version"]
        )];
    }
    let mut lines = vec![format!(
        "{id}  v{} → v{}  {}",
        plan["version"],
        plan["latest_version"],
        match (plan["runnable"] == true, plan["needs_approval"] == true) {
            (false, _) => format!(
                "切り替えられません ({}: {})",
                plan["code"].as_str().unwrap_or("?"),
                plan["message"].as_str().unwrap_or("")
            ),
            (true, true) =>
                "承認が要ります (使われなくなる値があります: quantsdig operation switch)".to_owned(),
            (true, false) => "追従で切り替わります".to_owned(),
        }
    )];
    for (key, label) in [
        ("carried", "引き継ぐ"),
        ("dropped", "使われなくなる"),
        ("filled", "既定値で補う"),
    ] {
        for item in plan[key].as_array().into_iter().flatten() {
            lines.push(format!(
                "  {label}: ${} = {}",
                item["name"].as_str().unwrap_or("?"),
                item["value"]
            ));
        }
    }
    lines
}

/// One operation as a line: its id, Strategy and version in force (the one waiting for a
/// run in brackets) and whether it follows.
fn status_line(row: &Value) -> String {
    let wanted = row["wanted_version"]
        .as_u64()
        .map_or(String::new(), |v| format!(" (待ち v{v})"));
    format!(
        "{}  {} v{}{}  追従 {}  {}",
        row["operation_id"].as_str().unwrap_or("?"),
        row["strategy_id"].as_str().unwrap_or("?"),
        row["version"],
        wanted,
        if row["follow"] == true {
            "あり"
        } else {
            "なし"
        },
        row["state"].as_str().unwrap_or("?"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_tells_the_version_in_force_the_waiting_one_and_the_follow() {
        let row = json!({"operation_id": "o5", "strategy_id": "s29", "version": 4,
            "wanted_version": 6, "follow": true, "state": "RUNNING"});
        assert_eq!(
            status_line(&row),
            "o5  s29 v4 (待ち v6)  追従 あり  RUNNING"
        );
        let plain = json!({"operation_id": "o8", "strategy_id": "s1", "version": 10,
            "wanted_version": null, "follow": false, "state": "WAITING"});
        assert_eq!(status_line(&plain), "o8  s1 v10  追従 なし  WAITING");
    }

    #[test]
    fn follow_needs_yes_and_unknown_words_show_the_usage() {
        let mut out = Vec::new();
        for args in [
            vec!["follow", "o5", "on"],
            vec!["follow", "o5", "off", "--from", "2026-12-01"],
        ] {
            let error = run(&args, &mut out).unwrap_err().to_string();
            assert!(error.contains("--yes"), "{error}");
        }
        let error = run(&["switch", "o5", "pre_from=10"], &mut out)
            .unwrap_err()
            .to_string();
        assert!(error.contains("--yes"), "{error}");
        let error = run(&["switch", "o5", "pre_from", "--yes"], &mut out)
            .unwrap_err()
            .to_string();
        assert!(error.contains("name=value"), "{error}");
        let error = run(&["wat"], &mut out).unwrap_err().to_string();
        assert!(error.contains("usage: quantsdig operation"), "{error}");
    }

    #[test]
    fn a_check_tells_what_becomes_of_each_parameter() {
        let plan = json!({"operation_id": "o11", "version": 4, "latest_version": 6, "newer": true,
            "runnable": true, "needs_approval": true,
            "carried": [{"name": "w", "value": 20}],
            "dropped": [{"name": "pre_from", "value": 10}],
            "filled": [{"name": "before", "value": 5}]});
        assert_eq!(
            check_lines(&plan),
            [
                "o11  v4 → v6  承認が要ります (使われなくなる値があります: quantsdig operation switch)",
                "  引き継ぐ: $w = 20",
                "  使われなくなる: $pre_from = 10",
                "  既定値で補う: $before = 5",
            ]
        );
        let same = json!({"operation_id": "o5", "version": 9, "latest_version": 9, "newer": false});
        assert_eq!(check_lines(&same), ["o5  v9  新しい保存はありません"]);
        let refused = json!({"operation_id": "o8", "version": 1, "latest_version": 2, "newer": true,
            "runnable": false, "code": "STRATEGY_VERSION_STRUCTURE_DIFFERS", "message": "構造が違います"});
        assert_eq!(
            check_lines(&refused),
            [
                "o8  v1 → v2  切り替えられません (STRATEGY_VERSION_STRUCTURE_DIFFERS: 構造が違います)"
            ]
        );
    }
}
